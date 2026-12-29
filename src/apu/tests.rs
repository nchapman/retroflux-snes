//! SPC700 and DSP tests.

use super::bus::SpcBus;
use super::smp::{Spc700, opcode_steps};

/// Cycles per step call (the fetch call carries the first step), derived
/// from the reference's step split.
const EXPECTED_STEPS: [&str; 256] = [
    "2",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "5",
    "4",
    "5",
    "4",
    "6",
    "8",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "6",
    "5",
    "2",
    "2",
    "4",
    "6",
    "2",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "5",
    "4",
    "5",
    "4",
    "5",
    "2",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "6",
    "5",
    "2",
    "2",
    "3",
    "8",
    "2",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "4",
    "4",
    "5",
    "4",
    "6",
    "6",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "4",
    "5",
    "2",
    "2",
    "4",
    "3",
    "2",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "4",
    "4",
    "5",
    "4",
    "5",
    "5",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "5",
    "5",
    "2",
    "2",
    "2|1",
    "6",
    "2",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "5",
    "4",
    "5",
    "2",
    "4",
    "3|1|1",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "5",
    "5",
    "2",
    "2",
    "12",
    "5",
    "3",
    "8",
    "4",
    "5",
    "3",
    "4",
    "3",
    "6",
    "2",
    "6",
    "3|1",
    "4",
    "5",
    "2",
    "4",
    "3|1",
    "2",
    "8",
    "4",
    "5",
    "4",
    "5",
    "5",
    "6",
    "5",
    "5",
    "2|2|1",
    "5",
    "2",
    "2",
    "3",
    "2|2",
    "3",
    "8",
    "4",
    "5",
    "2|1|1",
    "2|1|1|1",
    "2|1|1",
    "3|1|1|1|1",
    "2",
    "2|1|1|1",
    "3|2|1",
    "2|1|1",
    "2|1|1|1",
    "2",
    "4",
    "9",
    "2",
    "8",
    "4",
    "5",
    "3|1|1",
    "4|1|1",
    "4|1|1",
    "2|1|2|1|1",
    "2|1|1",
    "3|1|1",
    "2|1|1|1",
    "3|1|1",
    "2",
    "2",
    "6",
    "3",
    "2",
    "8",
    "4",
    "5",
    "2|1",
    "2|1|1",
    "2|1",
    "3|1|1|1",
    "2",
    "3|1",
    "5",
    "2|1",
    "3|1",
    "3",
    "4",
    "3",
    "2",
    "8",
    "4",
    "5",
    "3|1",
    "4|1",
    "4|1",
    "3|1|1|1",
    "2|1",
    "3|1",
    "2|1|1|1",
    "3|1",
    "2",
    "2",
    "4",
    "3",
];

#[test]
fn opcode_steps_match_the_reference() {
    let mut mismatches = Vec::new();
    for opcode in 0..=u8::MAX {
        let mine = opcode_steps(opcode);
        let expected: Vec<usize> = EXPECTED_STEPS[usize::from(opcode)]
            .split('|')
            .map(|s| s.parse::<usize>().unwrap_or(0))
            .collect();
        if mine != expected {
            mismatches.push(format!("{opcode:02x}: mine {mine:?} expected {expected:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn opcode_cycle_counts_match_the_reference() {
    for opcode in 0..=u8::MAX {
        let expected: usize = EXPECTED_STEPS[usize::from(opcode)]
            .split('|')
            .map(|s| s.parse::<usize>().unwrap_or(0))
            .sum();
        assert_eq!(
            opcode_steps(opcode).iter().sum::<usize>(),
            expected,
            "opcode {opcode:02x}"
        );
    }
}

/// Processor with a bus whose RAM holds `program` at the reset vector
/// (the boot service is disabled).
fn run_program(program: &[u8], cycles: i64) -> (Spc700, SpcBus) {
    let mut bus = SpcBus::new();
    bus.ipl_enable = false;
    bus.ram[0xffc0..0xffc0 + program.len()].copy_from_slice(program);
    let mut smp = Spc700::new();
    smp.run(cycles, &mut bus);
    (smp, bus)
}

#[test]
fn soft_reset_keeps_the_spc_cycle_already_run_ahead_of_the_deadline() {
    let mut apu = super::Apu::new(false);
    apu.power();
    // Zero-filled RAM runs two-cycle NOPs. The first deadline requests
    // one cycle, but the SPC has already executed both.
    apu.bus.ipl_enable = false;
    apu.end_scanline(21);
    assert_eq!(apu.smp.clock, 1);

    // At 27 cycles the next NOP crosses the DSP output phase only if
    // the previous cycle was forgotten. Power-on starts with no credit.
    apu.reset();
    apu.bus.ipl_enable = false;
    apu.end_scanline(566);
    apu.bus.dsp.drain_samples(|pairs| assert!(pairs.is_empty()));
    apu.end_scanline(587);
    apu.bus
        .dsp
        .drain_samples(|pairs| assert_eq!(pairs, [[0, 0]]));
    apu.power();
    apu.bus.ipl_enable = false;
    apu.end_scanline(566);
    apu.bus
        .dsp
        .drain_samples(|pairs| assert_eq!(pairs, [[0, 0]]));
}

#[test]
fn immediate_loads_set_flags() {
    // MOV A,#$80; MOV X,#$7f; MOV Y,#0; MOV $f1,#$00 (disable ROM); BRA *
    let program = [
        0xe8, 0x80, 0xcd, 0x7f, 0x8d, 0x00, 0x8f, 0x00, 0xf1, 0x2f, 0xfe,
    ];
    let (smp, bus) = run_program(&program, 30);
    assert_eq!(smp.a, 0x80);
    assert_eq!(smp.x, 0x7f);
    assert_eq!(smp.y, 0x00);
    // N set by the last flag-setting load (Y = 0 -> Z set, N clear).
    assert_eq!(smp.psw & 0x82, 0x02);
    assert!(!bus.ipl_enable);
    assert_eq!(bus.ram[0xf1], 0x00);
}

#[test]
fn direct_page_depends_on_the_p_flag() {
    // SETP; MOV $10,#$42; CLRP; MOV A,$10 (reads $0010, zero); SETP; MOV A,$10 ($0110).
    let program = [
        0x40, 0x8f, 0x42, 0x10, 0x20, 0xe4, 0x10, 0x40, 0xe4, 0x10, 0x2f, 0xfe,
    ];
    let (smp, _) = run_program(&program, 30);
    assert_eq!(smp.a, 0x42);
}

#[test]
fn stack_push_and_pop_round_trip() {
    // MOV A,#$5a; PUSH A; MOV A,#0; POP A; MOV X,#$03; PUSH X; POP Y
    let program = [
        0xe8, 0x5a, 0x2d, 0xe8, 0x00, 0xae, 0xcd, 0x03, 0x4d, 0xee, 0x2f, 0xfe,
    ];
    let (smp, bus) = run_program(&program, 40);
    assert_eq!(smp.a, 0x5a);
    assert_eq!(smp.y, 0x03);
    // The second push landed on the same slot after the pop.
    assert_eq!(bus.ram[0x01ef], 0x03);
    assert_eq!(smp.sp, 0xef);
}

/// POP loads its register without touching N and Z (F-Zero's driver
/// pops a non-zero byte after an AND that cleared Z and branches on
/// that Z, and pops a voice number after an ADC that set N).
#[test]
fn pop_keeps_the_flags() {
    // MOV A,#$5a; PUSH A; MOV X,#$7f; PUSH X; MOV Y,#$80; PUSH Y;
    // MOV A,#0 (Z set); POP Y; POP X; POP A; BRA *
    let program = [
        0xe8, 0x5a, 0x2d, 0xcd, 0x7f, 0x4d, 0x8d, 0x80, 0x6d, 0xe8, 0x00, 0xee, 0xce, 0xae, 0x2f,
        0xfe,
    ];
    let (smp, _) = run_program(&program, 100);
    assert_eq!(
        (smp.a, smp.x, smp.y, smp.sp, smp.psw),
        (0x5a, 0x7f, 0x80, 0xef, 0x02)
    );
}

#[test]
fn call_pushes_the_return_address() {
    // $ffc0: CALL $0200; $ffc3: STOP. $0200: MOV X,SP; RTS
    let mut bus = SpcBus::new();
    bus.ipl_enable = false;
    bus.ram[0xffc0..0xffc4].copy_from_slice(&[0x3f, 0x00, 0x02, 0xff]);
    bus.ram[0x0200..0x0202].copy_from_slice(&[0x9d, 0x6f]);
    let mut smp = Spc700::new();
    smp.run(8, &mut bus);
    assert_eq!(smp.pc, 0x0200);
    assert_eq!(bus.ram[0x01ef], 0xff);
    assert_eq!(bus.ram[0x01ee], 0xc3);
    smp.run(6, &mut bus);
    assert_eq!(smp.pc, 0xffc3);
    assert_eq!(smp.sp, 0xef);
}

#[test]
fn branch_taken_costs_two_more_cycles() {
    // BEQ +0 (taken, Z set at reset): fetch(1)+fetch(1)+2 = 4 cycles land on
    // the next byte.
    let program = [0xf0, 0x00, 0xe8, 0x22];
    let (smp, _) = run_program(&program, 4);
    // Exactly the branch: the next fetch has not happened.
    assert_eq!(smp.a, 0x00);
    assert_eq!(smp.pc, 0xffc2);
    // The fifth cycle fetches the opcode and its operand together (the
    // reference runs the fetch and the first step in one go).
    let (smp, _) = run_program(&program, 5);
    assert_eq!(smp.a, 0x22);
}

#[test]
fn timer_counts_down_in_prescaled_cycles() {
    let mut bus = SpcBus::new();
    bus.ipl_enable = false;
    bus.ram[0xffc0] = 0xff; // STOP spins forever
    bus.timers[2].target = 3;
    bus.timers[2].set_enable(true);
    let mut smp = Spc700::new();
    smp.run(16 * 3, &mut bus);
    assert_eq!(bus.timers[2].read_output(), 1);
    assert_eq!(bus.timers[2].read_output(), 0);
    smp.run(16 * 6, &mut bus);
    assert_eq!(bus.timers[2].read_output(), 2);
}

/// Status word bits.
const N: u8 = 0x80;
const V: u8 = 0x40;
const H: u8 = 0x08;
const Z: u8 = 0x02;
const C: u8 = 0x01;

#[test]
fn arithmetic_flags() {
    // SETC; MOV A,#$3c; MOV $10,#$46; ADC A,$10 -> $83 with N, V and H.
    let program = [0x80, 0xe8, 0x3c, 0x8f, 0x46, 0x10, 0x84, 0x10, 0x2f, 0xfe];
    let (smp, _) = run_program(&program, 20);
    assert_eq!(smp.a, 0x83);
    assert_eq!(smp.psw & (N | V | H | Z | C), N | V | H);

    // CLRP; MOV A,#$50; MOV $10,#$60; SBC A,$10 -> $ef with N only.
    let program = [0x20, 0xe8, 0x50, 0x8f, 0x60, 0x10, 0xa4, 0x10, 0x2f, 0xfe];
    let (smp, _) = run_program(&program, 20);
    assert_eq!(smp.a, 0xef);
    assert_eq!(smp.psw & (N | V | H | Z | C), N);

    // CLRP; MOV A,#$0a; MOV $10,#$03; SBC A,$10 -> $06 with H and C.
    let program = [0x20, 0xe8, 0x0a, 0x8f, 0x03, 0x10, 0xa4, 0x10, 0x2f, 0xfe];
    let (smp, _) = run_program(&program, 20);
    assert_eq!(smp.a, 0x06);
    assert_eq!(smp.psw & (N | V | H | Z | C), H | C);

    // DAA of $9a -> $00 with Z and C.
    let program = [0xe8, 0x9a, 0xdf, 0x2f, 0xfe];
    let (smp, _) = run_program(&program, 20);
    assert_eq!(smp.a, 0x00);
    assert_eq!(smp.psw & (N | Z | C), Z | C);

    // ADDW YA,$01 with $067f + $0201 -> $0880 with H.
    let program = [
        0x20, 0xe8, 0x7f, 0x8d, 0x06, 0x8f, 0x01, 0x01, 0x8f, 0x02, 0x02, 0x7a, 0x01, 0x2f, 0xfe,
    ];
    let (smp, _) = run_program(&program, 40);
    assert_eq!((smp.y, smp.a), (0x08, 0x80));
    // The high-byte add decides H, as in the reference.
    assert_eq!(smp.psw & (N | V | H | Z | C), 0);
}

/// Replays a recorded main CPU port-write sequence (from the reference,
/// with the SPC700 cycle each write landed on) and compares the boot service's
/// port reads and writes, cycle by cycle, with the recorded ones. Set
/// `IPL_REPLAY` to a trace prefix (`<prefix>.log` holds `CW port value cpu
/// spc` lines from the main CPU, `<prefix>.log.spc` holds
/// `SR|SW addr value pc spc` lines from the SPC700).
#[test]
fn boot_rom_handshake_matches_the_recording() {
    let Ok(prefix) = std::env::var("IPL_REPLAY") else {
        return;
    };
    let cpu_writes: Vec<(u64, u8, u8)> = std::fs::read_to_string(format!("{prefix}.log"))
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("CW "))
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (
                f[4].parse().unwrap(),
                f[1].parse().unwrap(),
                u8::from_str_radix(f[2], 16).unwrap(),
            )
        })
        .collect();
    let expected: Vec<(u64, bool, u16, u8)> = std::fs::read_to_string(format!("{prefix}.log.spc"))
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("SR ") || l.starts_with("SW "))
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (
                f[4].parse().unwrap(),
                f[0] == "SW",
                u16::from_str_radix(f[1], 16).unwrap(),
                u8::from_str_radix(f[2], 16).unwrap(),
            )
        })
        .collect();
    assert!(!cpu_writes.is_empty() && !expected.is_empty());

    let mut bus = SpcBus::new();
    bus.trace = Some(Default::default());
    let mut smp = Spc700::new();
    let mut next_write = 0;
    let end = expected.last().unwrap().0;
    let mut skipped: Vec<String> = Vec::new();
    while bus.now < end {
        let now = bus.now;
        while next_write < cpu_writes.len() && cpu_writes[next_write].0 <= now {
            let (time, port, value) = cpu_writes[next_write];
            if time != now {
                // The write landed inside a step: the step layout differs.
                skipped.push(format!(
                    "write {value:02x} to port {port} at {time} applied at {now}"
                ));
            }
            bus.cpu_write_port(port, value);
            next_write += 1;
        }
        smp.run(1, &mut bus);
    }
    let actual = &bus.trace.as_ref().unwrap().events;
    let mut first_diff = None;
    for (i, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        if a != e {
            first_diff = Some((i, *a, *e));
            break;
        }
    }
    let report = |i: usize| {
        let lo = i.saturating_sub(6);
        let hi = (i + 6).min(actual.len());
        let mut text = String::new();
        for k in lo..hi {
            text.push_str(&format!(
                "  {:>3} mine {:?} ref {:?}\n",
                k,
                actual.get(k),
                expected.get(k)
            ));
        }
        text
    };
    match first_diff {
        None => {
            assert_eq!(
                actual.len(),
                expected.len(),
                "event counts differ\n{}",
                report(actual.len().saturating_sub(6))
            );
            println!(
                "{} events identical; {} writes applied inside a step",
                actual.len(),
                skipped.len()
            );
            assert!(
                skipped.is_empty(),
                "{}",
                skipped
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        Some((i, a, e)) => panic!(
            "first difference at event {i}: mine {a:?} ref {e:?}\n{}",
            report(i)
        ),
    }
}

/// Set `$10-$11` to `value`, run INCW (`$3a`) or DECW (`$1a`) on it and
/// return the resulting word and N/Z flags.
fn step_word(opcode: u8, value: u16) -> (u16, u8) {
    // MOV $10,#lo; MOV $11,#hi; INCW/DECW $10; BRA *
    let program = [
        0x8f,
        value as u8,
        0x10,
        0x8f,
        (value >> 8) as u8,
        0x11,
        opcode,
        0x10,
        0x2f,
        0xfe,
    ];
    let (smp, bus) = run_program(&program, 60);
    (
        u16::from(bus.ram[0x11]) << 8 | u16::from(bus.ram[0x10]),
        smp.psw & (N | Z),
    )
}

#[test]
fn word_steps_carry_and_borrow_into_the_high_byte() {
    assert_eq!(step_word(0x3a, 0x1dff), (0x1e00, 0));
    assert_eq!(step_word(0x3a, 0x7fff), (0x8000, N));
    // The wrapped word is zero, but the reference's 16-bit working value
    // is zero too, so both flags follow the stored result.
    assert_eq!(step_word(0x3a, 0xffff), (0x0000, Z));
    assert_eq!(step_word(0x3a, 0x00ff), (0x0100, 0));
    assert_eq!(step_word(0x1a, 0x1e00), (0x1dff, 0));
    assert_eq!(step_word(0x1a, 0x0000), (0xffff, N));
    assert_eq!(step_word(0x1a, 0x0100), (0x00ff, 0));
    assert_eq!(step_word(0x1a, 0x8000), (0x7fff, 0));
}

#[test]
fn enabled_reset_vector_points_back_to_the_service_without_destroying_ram() {
    let mut bus = SpcBus::new();
    bus.write(0xfffe, 0x34);
    bus.write(0xffff, 0x12);
    let vector = |bus: &mut SpcBus| u16::from_le_bytes([bus.read(0xfffe), bus.read(0xffff)]);
    assert_eq!(vector(&mut bus), 0xffc0);
    bus.write(0xf1, 0);
    assert_eq!(vector(&mut bus), 0x1234);
    bus.write(0xf1, 0x80);
    assert_eq!(vector(&mut bus), 0xffc0);
}

#[test]
fn boot_service_exposes_ram_outside_the_reset_vector() {
    let mut bus = SpcBus::new();
    for address in 0xffc0..0xfffe {
        bus.write(address, 0x5a);
        assert!(bus.read(address) == 0x5a);
    }
}

#[test]
fn reset_entry_runs_ram_only_after_the_host_program_disables_boot() {
    for enabled in [true, false] {
        let mut bus = SpcBus::new();
        let mut smp = Spc700::new();
        bus.write(0xffc0, 0xe8); // MOV A, #$42
        bus.write(0xffc1, 0x42);
        bus.ram[2] = 0x81;
        if !enabled {
            bus.write(0xf1, 0);
        }
        smp.run(2, &mut bus);
        if enabled {
            assert!(smp.boot_valid());
            assert_eq!(bus.ram[2], 0);
        } else {
            assert_eq!(smp.a, 0x42);
            assert_eq!(bus.ram[2], 0x81);
        }
    }
}

#[test]
fn boot_reentry_can_skip_stack_setup_or_the_entire_ram_clear() {
    for (entry, x, ready, stack, ram) in [
        (0xffc2, 0xef, 2397, 0xef, 0),
        (0xffc2, 3, 37, 3, 0),
        (0xffc9, 0, 5, 0xfb, 0x81),
    ] {
        let mut bus = SpcBus::new();
        let mut smp = Spc700::new();
        smp.pc = entry;
        smp.sp = 0xfb;
        smp.x = x;
        bus.ram[2] = 0x81;
        bus.ram[usize::from(stack) + 1] = 0x42;
        smp.run(ready - 1, &mut bus);
        assert_eq!(bus.cpu_read_port(0), 0);
        smp.run(1, &mut bus);
        assert_eq!(bus.cpu_read_port(0), 0xaa);
        assert_eq!(smp.sp, stack);
        assert_eq!(bus.ram[2], ram);
        assert_eq!(bus.ram[usize::from(stack) + 1], 0x42);
        assert!(smp.boot_valid());
        smp.run(5, &mut bus);
        assert_eq!(bus.cpu_read_port(1), 0xbb);
    }
}

#[test]
fn boot_ready_transfer_and_launch_follow_port_deadlines() {
    let mut bus = SpcBus::new();
    let mut smp = Spc700::new();
    smp.run(2398, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0);
    smp.run(1, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xaa);
    smp.run(4, &mut bus);
    assert_eq!(bus.cpu_read_port(1), 0);
    smp.run(1, &mut bus);
    assert_eq!(bus.cpu_read_port(1), 0xbb);
    bus.cpu_ports = [0xcc, 1, 0x20, 2];
    smp.run(29, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xaa);
    smp.run(1, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xcc);
    bus.cpu_ports = [0, 0x51, 0, 0];
    smp.run(24, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xcc);
    smp.run(1, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0);
    assert_eq!(bus.ram[0x220], 0);
    bus.cpu_ports = [2, 0, 0x20, 2];
    smp.run(7, &mut bus);
    assert_eq!(bus.ram[0x220], 0x51);
    smp.run(39, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 2);
    smp.run(12, &mut bus);
    assert_eq!(bus.now, 2517);
    assert_eq!(smp.pc, 0x220);
    assert_eq!((smp.a, smp.x, smp.y, smp.sp, smp.psw), (0, 0, 0, 0xef, 2));
}

#[test]
fn boot_advances_the_destination_on_sequence_wrap() {
    let mut bus = SpcBus::new();
    let mut smp = Spc700::new();
    bus.cpu_ports = [0xcc, 1, 0x80, 2];
    smp.run(2434, &mut bus);
    for index in 0..=256 {
        let token = index as u8;
        bus.cpu_ports = [token, token ^ 0x53, 0, 0];
        smp.run(if index == 256 { 31 } else { 25 }, &mut bus);
        assert_eq!(bus.cpu_read_port(0), token);
    }
    smp.run(7, &mut bus);
    assert_eq!(bus.ram[0x37f], 0xac);
    assert_eq!(bus.ram[0x380], 0x53);
    bus.cpu_ports = [4, 2, 0, 4];
    smp.run(39, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 4);
    bus.cpu_ports = [0, 0x9c, 0, 0];
    smp.run(32, &mut bus);
    assert_eq!(bus.ram[0x400], 0x9c);
}

#[test]
fn upload_wrap_into_an_upper_page_delays_the_next_ack() {
    for (page, interval) in [(0x02, 31), (0x7f, 36), (0xa4, 36)] {
        let mut bus = SpcBus::new();
        let mut smp = Spc700::new();
        bus.cpu_ports = [0xcc, 1, 0, page];
        smp.run(2434, &mut bus);
        for token in 0..=255 {
            bus.cpu_ports = [token, 0x51, 0, 0];
            smp.run(25, &mut bus);
            assert_eq!(bus.cpu_read_port(0), token);
        }
        bus.cpu_ports = [0, 0x18, 0, 0];
        smp.run(interval - 1, &mut bus);
        assert_eq!(bus.cpu_read_port(0), 255, "early ack after page {page:x}");
        smp.run(1, &mut bus);
        assert_eq!(bus.cpu_read_port(0), 0);
    }
}

#[test]
fn boot_resumes_a_pending_write_from_snapshot() {
    use crate::state::Field;
    let mut bus = SpcBus::new();
    let mut smp = Spc700::new();
    bus.cpu_ports = [0xcc, 1, 0x80, 2];
    smp.run(2434, &mut bus);
    bus.cpu_ports = [0, 0x93, 0, 0];
    smp.run(25, &mut bus);
    let mut bytes = [0; Spc700::SIZE];
    smp.save(&mut retroflux_state::Writer::new(&mut bytes))
        .unwrap();
    let mut resumed = Spc700::new();
    resumed
        .load(&mut retroflux_state::Reader::new(&bytes))
        .unwrap();
    assert!(resumed.valid());
    bus.cpu_ports = [1, 0x7e, 0, 0];
    resumed.run(32, &mut bus);
    assert_eq!(&bus.ram[0x280..0x282], &[0x93, 0x7e]);
}

#[test]
fn boot_waits_for_connect_and_can_launch_without_a_transfer() {
    let mut bus = SpcBus::new();
    let mut smp = Spc700::new();
    bus.cpu_ports = [0xcb, 0, 0x40, 2];
    smp.run(2431, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xaa);
    bus.cpu_write_port(0, 0xcc);
    smp.run(1, &mut bus);
    assert_eq!(smp.clock, 4);
    smp.run(29, &mut bus);
    assert_eq!(bus.cpu_read_port(0), 0xcc);
    smp.run(12, &mut bus);
    assert_eq!(smp.pc, 0x240);
    assert_eq!(smp.psw, 3);
}
