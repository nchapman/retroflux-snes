use super::super::{run, tests::machine};
use crate::system::System;

/// Everything the loop or the host could observe.
fn view(sys: &System) -> (crate::cpu::Cpu, [i64; 5], Vec<u8>) {
    let chip = sys.sa1.as_ref().unwrap();
    let mut board = vec![0; <crate::sa1::Sa1 as crate::state::Field>::SIZE];
    let mut out = retroflux_state::Writer::new(&mut board);
    crate::state::Field::save(&**chip, &mut out).unwrap();
    let latches = [
        i64::from(chip.cycles),
        i64::from(chip.open_bus),
        i64::from(chip.pc_base),
        i64::from(chip.mem_speed),
        chip.last_clock as i64,
    ];
    (chip.cpu.clone(), latches, board)
}

/// Run `code` with and without the shortcut in uneven slices, applying the
/// same host actions, and return how many slices were replayed.
fn compare(code: &[u8], mut host: impl FnMut(usize, &mut System)) -> usize {
    let mut fast = machine(code);
    let mut slow = machine(code);
    slow.sa1.as_mut().unwrap().watch.disabled = true;
    let mut replayed = 0;
    for slice in 0..600 {
        for sys in [&mut fast, &mut slow] {
            host(slice, sys);
            sys.clock.absolute += [6, 14, 2, 22, 40][slice % 5];
        }
        replayed += usize::from(fast.sa1.as_ref().unwrap().watch.active());
        run(&mut fast);
        run(&mut slow);
        assert!(view(&fast) == view(&slow), "slice {slice}");
    }
    replayed
}

// LDA $10; BEQ -4; INC $20; STZ $10; BRA -10
const FLAG: [u8; 10] = [0xa5, 0x10, 0xf0, 0xfc, 0xe6, 0x20, 0x64, 0x10, 0x80, 0xf6];

#[test]
fn polling_replays_until_a_shared_ram_write_releases_it() {
    let replayed = compare(&FLAG, |slice, sys| {
        if slice % 50 == 49 {
            sys.poke(1, 0x3010);
        }
    });
    assert!(replayed > 500, "{replayed}");
    let mut sys = machine(&FLAG);
    for slice in 0..100 {
        if slice % 50 == 49 {
            sys.poke(1, 0x3010);
        }
        sys.clock.absolute += 40;
        run(&mut sys);
    }
    // I-RAM starts at $30, so the first pass is released immediately.
    assert_eq!(sys.sa1.as_ref().unwrap().board.iram[0x20], 0x30 + 3);
}

#[test]
fn polling_banked_ram_notices_byte_and_word_host_writes() {
    // LDA $6000; BPL -5; STZ $6000; BRA -10
    let code = [0xad, 0, 0x60, 0x10, 0xfb, 0x9c, 0, 0x60, 0x80, 0xf6];
    let replayed = compare(&code, |slice, sys| {
        if slice == 0 {
            sys.poke(0x80, 0x2226); // both processors may write BW-RAM
            sys.poke(0x80, 0x2227);
        }
        match slice % 80 {
            20 => sys.poke(0x80, 0x6000),
            60 => sys.write_word(0x0080, 0x40_0000, crate::bus::Wrap::Bank),
            _ => {}
        }
    });
    assert!(replayed > 400, "{replayed}");
}

#[test]
fn two_flags_with_a_forward_branch_form_one_loop() {
    // BIT $300a; BMI +5; BIT $300e; BMI -10 ($300e starts positive, so
    // the branch at the end is BPL); INC $20; BRA -14
    let code = [
        0x2c, 0x0a, 0x30, 0x30, 0x05, 0x2c, 0x0e, 0x30, 0x10, 0xf6, 0xe6, 0x20, 0x80, 0xf2,
    ];
    let replayed = compare(&code, |slice, sys| {
        if slice % 90 == 70 {
            sys.poke(0x80, 0x300a);
        } else if slice % 90 == 75 {
            sys.poke(0, 0x300a);
        }
    });
    assert!(replayed > 400, "{replayed}");
}

#[test]
fn interrupts_and_waits_end_a_replay() {
    // CLI; WAI; INC $20; BRA -5 with RTI at the NMI vector
    let code = [0x58, 0xcb, 0xe6, 0x20, 0x80, 0xfb];
    let replayed = compare(&code, |slice, sys| match slice % 60 {
        30 => sys.poke(0x10, 0x2200),
        45 => {
            let regs = &mut sys.sa1.as_mut().unwrap().board.regs;
            regs[0x0b] &= !0x10; // acknowledge, without cancelling
            regs[0] = 0;
        }
        50 => sys.poke(0x20, 0x2200),
        52 => sys.poke(0, 0x2200),
        _ => {}
    });
    assert!(replayed > 200, "{replayed}");
}

#[test]
fn loops_with_effects_or_port_reads_are_never_replayed() {
    for code in [
        &[0xa5, 0x10, 0x85, 0x11, 0x80, 0xfa][..], // LDA; STA; BRA
        &[0xad, 0x01, 0x23, 0x80, 0xfb],           // LDA $2301; BRA
        &[0xad, 0x0d, 0x23, 0x80, 0xfb],           // LDA $230d; BRA
        &[0xe8, 0x80, 0xfd],                       // INX; BRA
        &[0x48, 0x68, 0x80, 0xfc],                 // PHA; PLA; BRA
    ] {
        assert_eq!(compare(code, |_, _| {}), 0, "{code:02x?}");
    }
}
