use super::replay;
use crate::cpu::{Cpu, sa1};
use crate::system::System;

/// Put `host` in work RAM at `$0200` and the SA-1 program in ROM.
fn machine(host: &[u8], chip: &[u8]) -> (Cpu, System) {
    let mut sys = sa1::tests::machine(chip);
    sys.wram[0x200..0x200 + host.len()].copy_from_slice(host);
    let mut cpu = Cpu::new();
    cpu.p |= 0x34;
    cpu.sp = 0x1ff;
    cpu.pc = 0x200;
    cpu.set_pc_base(&mut sys, 0x200);
    (cpu, sys)
}

fn view(cpu: &Cpu, sys: &System) -> (Cpu, crate::clock::Clock, [i64; 4], Vec<u8>) {
    let mut chip = vec![0; <crate::sa1::Sa1 as crate::state::Field>::SIZE];
    let mut out = retroflux_state::Writer::new(&mut chip);
    crate::state::Field::save(&**sys.sa1.as_ref().unwrap(), &mut out).unwrap();
    let latches = [
        i64::from(sys.open_bus),
        i64::from(sys.cpu_pc_base),
        i64::from(sys.cpu_mem_speed),
        i64::from(sys.cpu_irq_changing),
    ];
    (cpu.clone(), sys.clock.clone(), latches, chip)
}

/// One S-CPU instruction and the slice that follows, as the main loop does.
/// Returns whether it ended a short loop.
fn step(cpu: &mut Cpu, sys: &mut System) -> bool {
    if sys.cartridge_irq() {
        cpu.poll_interrupts(sys);
    }
    let pc = cpu.pc;
    let opcode = cpu.fetch_opcode(sys);
    cpu.pc = cpu.pc.wrapping_add(1);
    sys.cpu_pc_base = sys.cpu_pc_base & 0xffff_0000 | u32::from(cpu.pc);
    crate::cpu::table::execute(cpu, sys, opcode);
    sa1::run(sys);
    (opcode & 0x1f == 0x10 || matches!(opcode, 0x80 | 0xcb)) && pc.wrapping_sub(cpu.pc) < 24
}

/// Try a replay after every loop and check it against executing the
/// same number of instructions. Returns how many were replayed.
fn compare(host: &[u8], chip: &[u8], prepare: impl Fn(&mut Cpu, &mut System)) -> usize {
    let (mut fast_cpu, mut fast) = machine(host, chip);
    let (mut slow_cpu, mut slow) = machine(host, chip);
    prepare(&mut fast_cpu, &mut fast);
    prepare(&mut slow_cpu, &mut slow);
    let mut replayed = 0;
    for turn in 0..700 {
        let looped = step(&mut fast_cpu, &mut fast);
        step(&mut slow_cpu, &mut slow);
        if !looped {
            continue;
        }
        let room = fast.clock.next_event - fast.clock.cycles - 1;
        let count = replay(&mut fast_cpu, &mut fast, room.min(130 + turn * 7 % 300));
        for _ in 0..count {
            step(&mut slow_cpu, &mut slow);
        }
        replayed += count;
        assert!(
            view(&fast_cpu, &fast) == view(&slow_cpu, &slow),
            "turn {turn}, {count} replayed"
        );
    }
    replayed
}

// Count in X, then store it to $3010 and start again:
// LDX #0; INX; CPX #40; BNE -5; INC $10; BRA -11
const WORK: [u8; 11] = [0xa2, 0, 0xe8, 0xe0, 40, 0xd0, 0xfb, 0xe6, 0x10, 0x80, 0xf5];

#[test]
fn a_shared_ram_flag_releases_the_host_on_time() {
    // LDA $3010; CMP $20; BEQ -7; STA $20; BRA -11
    let host = [
        0xad, 0x10, 0x30, 0xc5, 0x20, 0xf0, 0xf9, 0x85, 0x20, 0x80, 0xf5,
    ];
    let replayed = compare(&host, &WORK, |_, _| {});
    assert!(replayed > 100, "{replayed}");
}

#[test]
fn a_long_word_poll_sees_either_byte_change() {
    // REP #$20; LDA $003010; CMP $20; BEQ -8; STA $20; BRA -12
    let host = [
        0xc2, 0x20, 0xaf, 0x10, 0x30, 0, 0xc5, 0x20, 0xf0, 0xf8, 0x85, 0x20, 0x80, 0xf4,
    ];
    let replayed = compare(&host, &WORK, |cpu, _| cpu.e = false);
    assert!(replayed > 100, "{replayed}");
}

#[test]
fn message_flags_and_interrupts_end_the_wait() {
    // LDA #$80; STA $2209 (interrupt the host); INC $10; BRA -5
    let chip = [0xa9, 0x80, 0x8d, 0x09, 0x22, 0xe6, 0x10, 0x80, 0xfc];
    // BIT $2300; BPL -5; LDA #$80; STA $2202; BRA -12
    let host = [
        0x2c, 0, 0x23, 0x10, 0xfb, 0xa9, 0x80, 0x8d, 0x02, 0x22, 0x80, 0xf4,
    ];
    for (enable, mask) in [(0, 4), (0x80, 4), (0x80, 0)] {
        let replayed = compare(&host, &chip, |cpu, sys| {
            sys.poke(enable, 0x2201);
            cpu.p = cpu.p & !4 | mask;
        });
        assert!(replayed > 100, "{enable} {mask} {replayed}");
    }
}

#[test]
fn a_wait_instruction_and_a_sleeping_chip_replay() {
    // The chip holds itself: LDA #$40; STA $2200
    for chip in [&WORK[..], &[0xa9, 0x40, 0x8d, 0, 0x22, 0x80, 0xfe], &[0xcb]] {
        for host in [&[0xcb][..], &[0xa5, 0x20, 0xf0, 0xfc]] {
            let replayed = compare(host, chip, |_, sys| sys.wram[0x20] = 0);
            assert!(replayed > 100, "{host:02x?} {chip:02x?} {replayed}");
        }
    }
}

// Register coverage builds execute every read of `$4212`.
#[cfg(not(feature = "registers"))]
#[test]
fn display_waits_sample_the_beam_at_each_read() {
    for host in [
        // BIT $4212; BVC -5; BIT $4212; BVS -5; INC $20; BRA -14
        &[
            0x2c, 0x12, 0x42, 0x50, 0xfb, 0x2c, 0x12, 0x42, 0x70, 0xfb, 0xe6, 0x20, 0x80, 0xf2,
        ][..],
        // LDA $004212; BPL -6; INC $20; LDA $004212; BMI -6; BRA -16
        &[
            0xaf, 0x12, 0x42, 0, 0x10, 0xfa, 0xe6, 0x20, 0xaf, 0x12, 0x42, 0, 0x30, 0xfa, 0x80,
            0xf0,
        ],
    ] {
        let replayed = compare(host, &WORK, |_, _| {});
        assert!(replayed > 100, "{host:02x?} {replayed}");
    }
}

#[test]
fn loops_that_change_or_sample_other_state_are_executed() {
    for host in [
        &[0xad, 0x02, 0x23, 0x80, 0xfb][..], // LDA $2302 latches the timer
        &[0xad, 0x01, 0x23, 0x80, 0xfb],     // LDA $2301 may read $2302
        &[0xad, 0x10, 0x42, 0x80, 0xfb],     // LDA $4210 acknowledges NMI
        &[0xe6, 0x20, 0x80, 0xfc],           // INC $20
        &[0xe8, 0x80, 0xfd],                 // INX
    ] {
        assert_eq!(compare(host, &WORK, |_, _| {}), 0, "{host:02x?}");
    }
}
