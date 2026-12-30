//! Register-level behaviour of the CPU against the documented 65C816
//! semantics the reference implements.

use super::{CARRY, Cpu, DECIMAL, INDEX, IRQ_DISABLE, MEMORY, NEGATIVE, OVERFLOW, ZERO};
use crate::cpu::{ops, ops_implied, table};
use crate::system::System;

/// A powered-on machine with a minimal 32 KiB LoROM cartridge holding
/// `image`.
fn machine_with(image: [u8; 0x8000]) -> (Cpu, System) {
    let cart = crate::cart::Cartridge::load(&image).unwrap();
    let mut sys = System::new(cart);
    sys.power_on();
    let mut cpu = Cpu::new();
    cpu.power_on(&mut sys);
    (cpu, sys)
}

fn machine() -> (Cpu, System) {
    machine_with([0u8; 0x8000])
}

/// Place code in Work RAM at the bank-zero base, point the CPU at it and
/// execute exactly that code.
fn run(code: &[u8]) -> (Cpu, System) {
    run_at(0, |_, _| {}, code)
}

#[test]
fn emulation_mode_stack_round_trips_bytes_and_words() {
    let (mut cpu, mut sys) = machine();
    assert!(cpu.e);
    assert_eq!(cpu.sp, 0x01ff);
    cpu.push_byte_emu(&mut sys, 0x11);
    cpu.push_byte_emu(&mut sys, 0x22);
    assert_eq!(cpu.sp, 0x01fd);
    assert_eq!(cpu.pull_byte_emu(&mut sys), 0x22);
    assert_eq!(cpu.pull_byte_emu(&mut sys), 0x11);
    assert_eq!(cpu.sp, 0x01ff);

    cpu.push_word_emu(&mut sys, 0xbbee);
    cpu.push_word_emu(&mut sys, 0xccdd);
    assert_eq!(cpu.sp, 0x01fb);
    assert_eq!(cpu.pull_word_emu(&mut sys), 0xccdd);
    assert_eq!(cpu.pull_word_emu(&mut sys), 0xbbee);
    assert_eq!(cpu.sp, 0x01ff);

    // The low byte lands at S-1, the high byte at S, in page one.
    cpu.sp = 0x0101;
    cpu.push_word_emu(&mut sys, 0xabcd);
    assert_eq!(cpu.sp, 0x01ff);
    assert_eq!(sys.wram[0x100], 0xcd);
    assert_eq!(sys.wram[0x101], 0xab);
    assert_eq!(cpu.pull_word_emu(&mut sys), 0xabcd);
}

#[test]
fn native_stack_round_trips_bytes_and_words() {
    let (mut cpu, mut sys) = machine();
    cpu.e = false;
    cpu.sp = 0x01ff;
    cpu.push_byte(&mut sys, 0x11);
    cpu.push_byte(&mut sys, 0x22);
    assert_eq!(cpu.pull_byte(&mut sys), 0x22);
    assert_eq!(cpu.pull_byte(&mut sys), 0x11);
    cpu.push_word(&mut sys, 0xbbee);
    cpu.push_word(&mut sys, 0xccdd);
    assert_eq!(cpu.sp, 0x01fb);
    assert_eq!(cpu.pull_word(&mut sys), 0xccdd);
    assert_eq!(cpu.pull_word(&mut sys), 0xbbee);
    assert_eq!(cpu.sp, 0x01ff);
}

#[test]
fn index_registers_step_by_their_width() {
    // Native mode, REP #$10 selects 16-bit X: $00FF steps into the high byte.
    let (cpu, _) = run(&[0x18, 0xfb, 0xc2, 0x10, 0xa2, 0xff, 0x00, 0xe8]);
    assert!(!cpu.e);
    assert_eq!(cpu.x, 0x0100);
    assert_eq!(cpu.p & NEGATIVE, 0);
    assert_eq!(cpu.p & ZERO, 0);

    // DEX with 16-bit X: $0000 wraps to $FFFF.
    let (cpu, _) = run(&[0x18, 0xfb, 0xc2, 0x10, 0xca]);
    assert_eq!(cpu.x, 0xffff);
    assert_eq!(cpu.p & NEGATIVE, NEGATIVE);

    // INY with 8-bit Y (X=1) wraps within the low byte and keeps the high byte.
    let (cpu, _) = run(&[0x18, 0xfb, 0xe2, 0x10, 0xa0, 0xff, 0xc8]);
    assert_eq!(cpu.y, 0x0000);
    assert_eq!(cpu.p & ZERO, ZERO);
}

#[test]
fn rotations_shift_in_the_incoming_carry() {
    // SEC; LDA #2; ROR A -> $81 with the carry cleared by the old bit 0.
    let (cpu, _) = run(&[0x38, 0xa9, 0x02, 0x6a]);
    assert_eq!(cpu.a & 0xff, 0x81);
    assert!(!cpu.carry());
    assert_eq!(cpu.p & NEGATIVE, NEGATIVE);

    // CLC; LDA #$80; ROL A -> $00 with the carry set.
    let (cpu, _) = run(&[0x18, 0xa9, 0x80, 0x2a]);
    assert_eq!(cpu.a & 0xff, 0x00);
    assert!(cpu.carry());
    assert_eq!(cpu.p & ZERO, ZERO);

    // SEC; LDA #$40; ROL A -> $81.
    let (cpu, _) = run(&[0x38, 0xa9, 0x40, 0x2a]);
    assert_eq!(cpu.a & 0xff, 0x81);
    assert!(!cpu.carry());
}

#[test]
fn memory_rotations_use_the_incoming_carry() {
    let (mut cpu, _) = machine();
    assert!(cpu.m());
    cpu.set_carry(true);
    assert_eq!(ops::ror(&mut cpu, 0x0002), 0x0081);
    assert!(!cpu.carry());
    cpu.set_carry(false);
    assert_eq!(ops::rol(&mut cpu, 0x0080), 0x0000);
    assert!(cpu.carry());
    cpu.set_carry(true);
    assert_eq!(ops::rol(&mut cpu, 0x0001), 0x0003);
    assert!(!cpu.carry());
    // 16-bit memory operands rotate across the whole word.
    cpu.p &= !super::MEMORY;
    cpu.set_carry(false);
    assert_eq!(ops::ror(&mut cpu, 0x0002), 0x0001);
    assert!(!cpu.carry());
    cpu.set_carry(true);
    assert_eq!(ops::rol(&mut cpu, 0x8001), 0x0003);
    assert!(cpu.carry());
}

#[test]
fn index_opcodes_fetch_operands_by_index_width() {
    // Native mode, 8-bit A (M=1), 16-bit X (X=0): LDX # reads a word.
    let (cpu, _) = run(&[0x18, 0xfb, 0xc2, 0x10, 0xa2, 0x34, 0x12]);
    assert_eq!(cpu.x, 0x1234);
    assert_eq!(cpu.pc, 7);

    // 16-bit A (M=0), 8-bit X (X=1): LDX # reads a byte, LDA # a word.
    let (cpu, _) = run(&[
        0x18, 0xfb, 0xc2, 0x20, 0xe2, 0x10, 0xa2, 0x34, 0xa9, 0x78, 0x56,
    ]);
    assert_eq!(cpu.x, 0x0034);
    assert_eq!(cpu.a, 0x5678);
    assert_eq!(cpu.pc, 11);
}

#[test]
fn stores_use_the_index_width() {
    // Native mode, 16-bit X: STX abs writes both bytes of X = $5678.
    let (cpu, sys) = run(&[0x18, 0xfb, 0xc2, 0x10, 0xa2, 0x78, 0x56, 0x8e, 0x00, 0x10]);
    assert_eq!(cpu.x, 0x5678);
    assert_eq!(&sys.wram[0x1000..0x1002], &[0x78, 0x56]);

    // 8-bit X: STX abs writes the low byte only.
    let (_, sys) = run(&[0x18, 0xfb, 0xe2, 0x10, 0xa2, 0x78, 0x8e, 0x00, 0x10]);
    assert_eq!(&sys.wram[0x1000..0x1002], &[0x78, 0x55]);
}

#[test]
fn binary_byte_arithmetic_matches_widened_signed_and_unsigned_math() {
    let mut cpu = Cpu::new();
    let preserved = MEMORY | INDEX | IRQ_DISABLE;
    for (a, b, carry) in retroflux_cpu::byte_cases([false, true]) {
        for subtract in [false, true] {
            cpu.a = 0x5a00 | u16::from(a);
            cpu.p = preserved | NEGATIVE | ZERO | OVERFLOW | u8::from(carry);
            let math = |lhs: i16, rhs: i16| {
                if subtract {
                    lhs - rhs - i16::from(!carry)
                } else {
                    lhs + rhs + i16::from(carry)
                }
            };
            let unsigned = math(i16::from(a), i16::from(b));
            let signed = math(i16::from(a as i8), i16::from(b as i8));
            let result = unsigned as u8;
            let mut flags = preserved | (result & NEGATIVE);
            if result == 0 {
                flags |= ZERO;
            }
            if i8::try_from(signed).is_err() {
                flags |= OVERFLOW;
            }
            if unsigned >= (if subtract { 0 } else { 256 }) {
                flags |= CARRY;
            }
            let op = if subtract { ops::sbc } else { ops::adc };
            op(&mut cpu, u16::from(b));
            assert_eq!(
                (cpu.a, cpu.p),
                (0x5a00 | u16::from(result), flags),
                "a={a} b={b} carry={carry} subtract={subtract}"
            );
        }
    }
}

#[test]
fn packed_decimal_bytes_match_base_ten_arithmetic() {
    fn packed(n: i16) -> u16 {
        ((n / 10) << 4 | (n % 10)) as u16
    }
    let mut cpu = Cpu::new();
    for (a, b, carry) in retroflux_cpu::operand_cases(0..100, [false, true]) {
        let sum = a + b + i16::from(carry);
        let diff = a - b - i16::from(!carry);
        for (subtract, value, carry_out) in [(false, sum, sum >= 100), (true, diff, diff >= 0)] {
            let op = if subtract { ops::sbc } else { ops::adc };
            let preserved = MEMORY | INDEX | DECIMAL;
            cpu.p = preserved | u8::from(carry);
            cpu.a = 0xab00 | packed(a);
            op(&mut cpu, packed(b));
            let expected = packed(value.rem_euclid(100));
            // V samples the uncorrected top digit, tested separately below.
            let flags = preserved
                | u8::from(carry_out)
                | (expected as u8 & NEGATIVE)
                | if expected == 0 { ZERO } else { 0 };
            assert_eq!(
                (cpu.a, cpu.p & !OVERFLOW),
                (0xab00 | expected, flags),
                "decimal a={a} b={b} carry={carry} subtract={subtract} value={value}"
            );
        }
    }
}

#[test]
fn word_arithmetic_and_decimal_corrections_set_flags_at_the_right_stage() {
    let mut cpu = Cpu::new();
    cpu.e = false;
    // V sees the top digit before its decimal correction. Even non-BCD
    // nibbles pass only one carry or borrow to the next digit.
    for (subtract, mode, a, b, expected, flags) in [
        (false, CARRY, 0x7fff, 0, 0x8000, NEGATIVE | OVERFLOW),
        (false, CARRY, 0, 0xffff, 0, CARRY | ZERO),
        (true, 0, 0x8000, 0, 0x7fff, CARRY | OVERFLOW),
        (true, 0, 0, 0xffff, 0, ZERO),
        (
            false,
            DECIMAL | CARRY,
            0x7999,
            0,
            0x8000,
            NEGATIVE | OVERFLOW,
        ),
        (false, DECIMAL, 0x5000, 0x5000, 0, ZERO | CARRY | OVERFLOW),
        (false, DECIMAL, 0x9999, 1, 0, ZERO | CARRY),
        (true, DECIMAL, 0x8000, 0, 0x7999, CARRY | OVERFLOW),
        (true, DECIMAL, 0, 0, 0x9999, NEGATIVE),
        (false, DECIMAL | MEMORY, 0x5a0f, 0x0f, 0x5a14, 0),
        (true, DECIMAL | MEMORY, 0x5a00, 0x0f, 0x5a9a, NEGATIVE),
        (
            false,
            DECIMAL | MEMORY,
            0x5a79,
            1,
            0x5a80,
            NEGATIVE | OVERFLOW,
        ),
        (
            true,
            DECIMAL | MEMORY | CARRY,
            0x5a80,
            1,
            0x5a79,
            CARRY | OVERFLOW,
        ),
    ] {
        cpu.p = mode | INDEX;
        cpu.a = a;
        let op = if subtract { ops::sbc } else { ops::adc };
        op(&mut cpu, b);
        assert_eq!(
            (cpu.a, cpu.p),
            (expected, INDEX | (mode & !CARRY) | flags),
            "a={a:x} b={b:x} mode={mode:x} subtract={subtract}"
        );
    }
}

#[test]
fn transfers_and_comparisons_follow_destination_width_and_preserve_overflow() {
    let (mut cpu, mut sys) = machine();
    cpu.e = false;
    cpu.p = MEMORY | OVERFLOW | DECIMAL;
    cpu.a = 0x8000;
    ops_implied::tax(&mut cpu, &mut sys);
    assert_eq!(
        (cpu.x, cpu.p),
        (0x8000, MEMORY | OVERFLOW | DECIMAL | NEGATIVE)
    );
    ops::cmp_x(&mut cpu, 1);
    assert_eq!(cpu.p, MEMORY | OVERFLOW | DECIMAL | CARRY);
    ops::cmp_a(&mut cpu, 1);
    assert_eq!(cpu.p, MEMORY | OVERFLOW | DECIMAL | NEGATIVE);
    cpu.x = 0x1200;
    ops_implied::txa(&mut cpu, &mut sys);
    assert_eq!((cpu.a, cpu.p), (0x8000, MEMORY | OVERFLOW | DECIMAL | ZERO));
    cpu.p = INDEX | OVERFLOW;
    cpu.a = 0x8080;
    ops_implied::tay(&mut cpu, &mut sys);
    assert_eq!((cpu.y, cpu.p), (0x80, INDEX | OVERFLOW | NEGATIVE));
    ops::cmp_y(&mut cpu, 0x80);
    assert_eq!((cpu.y, cpu.p), (0x80, INDEX | OVERFLOW | ZERO | CARRY));
    ops_implied::tya(&mut cpu, &mut sys);
    assert_eq!((cpu.a, cpu.p), (0x80, INDEX | OVERFLOW | CARRY));
}

#[test]
fn decimal_mode_adjusts_adc_and_sbc() {
    // SED; LDA #$45; CLC; ADC #$38 -> $83, no carry.
    let (cpu, _) = run(&[0xf8, 0x18, 0xa9, 0x45, 0x69, 0x38]);
    assert_eq!(cpu.a & 0xff, 0x83);
    assert!(!cpu.carry());
    assert_eq!(cpu.p & DECIMAL, DECIMAL);

    // SEC; SBC #$27 -> $56.
    let (cpu, _) = run(&[0xf8, 0x18, 0xa9, 0x45, 0x69, 0x38, 0x38, 0xe9, 0x27]);
    assert_eq!(cpu.a & 0xff, 0x56);
    assert!(cpu.carry());
}

#[test]
fn xce_forces_narrow_operands_without_losing_the_hidden_accumulator() {
    let (mut cpu, mut sys) = wait_machine(
        0x8000,
        &[
            0xfb, 0xc2, 0x30, 0xa9, 0x80, // XCE; REP; LDA #$80 (still narrow)
            0xfb, 0xc2, 0x30, 0xa2, 0xef, 0xbe, // XCE; REP; LDX #$beef
        ],
    );
    cpu.e = false;
    cpu.p = CARRY;
    cpu.x = 0x1234;
    cpu.y = 0x5678;
    cpu.sp = 0x0432;
    cpu.run(&mut sys, 1);
    assert!(cpu.e && !cpu.carry());
    assert_eq!((cpu.x, cpu.y, cpu.sp), (0x34, 0x78, 0x0132));
    cpu.run(&mut sys, 22 + 16);
    assert_eq!(
        (cpu.pc, cpu.a, cpu.p),
        (0x8005, 0xab80, MEMORY | INDEX | NEGATIVE)
    );
    cpu.run(&mut sys, 14 + 22 + 24);
    assert!(!cpu.e && cpu.carry());
    assert_eq!((cpu.pc, cpu.x, cpu.a), (0x800b, 0xbeef, 0xab80));
}

#[test]
fn traps_skip_the_signature_and_rti_restores_the_mode_specific_frame() {
    for (emulation, opcode, vector) in [
        (true, 0x00, 0x7ffe),
        (true, 0x02, 0x7ff4),
        (false, 0x00, 0x7fe6),
        (false, 0x02, 0x7fe4),
    ] {
        let mut image = [0; 0x8000];
        image[..3].copy_from_slice(&[opcode, 0xdb, 0xe8]);
        image[vector..vector + 2].copy_from_slice(&[0x00, 0x90]);
        image[0x1000] = 0x40; // RTI
        let (mut cpu, mut sys) = machine_with(image);
        let bank = if emulation { 0 } else { 0x80 };
        cpu.set_pc_base(&mut sys, u32::from(bank) << 16 | 0x8000);
        cpu.sp = 0x0100;
        cpu.e = emulation;
        let flags = DECIMAL | if emulation { MEMORY | INDEX } else { 0 };
        cpu.p = flags;
        let start = sys.clock.absolute;
        cpu.run(&mut sys, 1);
        assert_eq!((cpu.pb, cpu.pc, sys.open_bus), (0, 0x9000, 0x90));
        assert_eq!(cpu.p, (flags & !DECIMAL) | IRQ_DISABLE);
        assert_eq!(sys.clock.absolute - start, if emulation { 56 } else { 64 });
        if emulation {
            assert_eq!(sys.wram[0x100], 0x80);
            assert_eq!(&sys.wram[0x1fe..=0x1ff], &[flags, 2]);
        } else {
            assert_eq!(&sys.wram[0xfd..=0x100], &[flags, 2, 0x80, bank]);
        }
        cpu.run(&mut sys, 1);
        assert_eq!(
            (cpu.pb, cpu.pc, cpu.sp, cpu.p),
            (bank, 0x8002, 0x0100, flags)
        );
        assert_eq!(
            sys.clock.absolute - start,
            if emulation { 100 } else { 116 }
        );
        cpu.run(&mut sys, 1);
        assert_eq!(cpu.x, 1);
    }
}

#[test]
fn irq_samples_old_mask_but_stacks_new_mask() {
    for (opcode, initial, pushed, resume, elapsed) in [
        (0x58, IRQ_DISABLE, 0, 2, 82), // CLI allows the following INX first
        (0x78, 0, IRQ_DISABLE, 1, 68), // SEI is too late to suppress entry
    ] {
        let (mut cpu, mut sys) = wait_machine(0x8000, &[opcode, 0xe8]);
        cpu.p = MEMORY | INDEX | initial;
        sys.clock.next_irq_timer = sys.clock.cycles + 14;
        let start = sys.clock.absolute;
        cpu.run(&mut sys, 15);
        assert_eq!((cpu.pc, cpu.x), (0xa000, u16::from(resume - 1)));
        assert_eq!(
            &sys.wram[0x1fd..0x200],
            &[MEMORY | INDEX | pushed, resume, 0x80]
        );
        assert_eq!(sys.clock.absolute - start, elapsed);
    }
}

#[test]
fn wai_repeats_at_bank_end_and_masked_irq_resumes_without_a_frame() {
    let mut image = [0; 0x8000];
    image[0x7fff] = 0xcb;
    let (mut cpu, mut sys) = machine_with(image);
    cpu.set_pc_base(&mut sys, 0xffff);
    sys.wram[0xffff] = 0xdb;
    sys.wram[0] = 0xe8;
    let start = sys.clock.absolute;
    cpu.run(&mut sys, 28);
    assert!(cpu.waiting_for_interrupt && !cpu.halted);
    assert_eq!(cpu.pc, 0xffff);
    sys.clock.irq_line = true;
    cpu.run(&mut sys, 0);
    assert_eq!(sys.clock.absolute - start, 42);
    assert!(!cpu.waiting_for_interrupt);
    assert_eq!((cpu.pc, cpu.sp), (0, 0x01ff));
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.x), (1, 1));
}

#[test]
fn stopped_cpu_ignores_interrupts_until_reset_restores_emulation_widths() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xdb, 0xe8]);
    cpu.e = false;
    cpu.p = 0;
    cpu.x = 0x1234;
    cpu.y = 0x5678;
    cpu.sp = 0x0401;
    let start = sys.clock.absolute;
    sys.clock.nmi_pending = true;
    sys.clock.nmi_trigger_pos = sys.clock.cycles + 8;
    cpu.run(&mut sys, 1);
    sys.clock.irq_line = true;
    cpu.run(&mut sys, 100);
    assert!(cpu.halted);
    assert_eq!((cpu.pc, cpu.sp), (0x8000, 0x0401));
    assert_eq!(sys.clock.absolute - start, 8);

    cpu.soft_reset(&mut sys);
    assert!(cpu.e && !cpu.halted && !cpu.waiting_for_interrupt);
    assert_eq!((cpu.x, cpu.y, cpu.sp), (0x34, 0x78, 0x01fe));
    assert_eq!(cpu.p, MEMORY | INDEX | IRQ_DISABLE);
    sys.wram[0] = 0xe8;
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.x), (1, 0x35));
}

#[test]
fn nmi_between_move_bytes_stacks_the_opcode_and_rti_refetches_banks() {
    let mut image = [0; 0x8000];
    image[0x7fea..0x7fec].copy_from_slice(&[0, 0x90]);
    image[0x1000] = 0x40; // RTI
    let (mut cpu, mut sys) = machine_with(image);
    cpu.set_pc_base(&mut sys, 0x7e_0200);
    sys.wram[0x200..0x203].copy_from_slice(&[0x54, 0x7f, 0x7e]);
    sys.wram[0x300..0x302].copy_from_slice(&[0x12, 0x34]);
    cpu.e = false;
    cpu.p = MEMORY | DECIMAL;
    cpu.a = 1;
    cpu.x = 0x300;
    cpu.y = 0x400;
    sys.clock.nmi_pending = true;
    sys.clock.nmi_trigger_pos = sys.clock.cycles + 32; // during the first transfer
    sys.clock.next_irq_timer = sys.clock.cycles + 52;
    let start = sys.clock.absolute;
    cpu.run(&mut sys, 1);
    assert_eq!(sys.clock.absolute - start, 52 + 62);
    assert!(sys.clock.irq_line && !sys.clock.nmi_pending);
    assert_eq!((cpu.pb, cpu.pc, cpu.db, cpu.a), (0, 0x9000, 0x7f, 0));
    assert_eq!(sys.wram[0x10400], 0x12);
    assert_eq!(&sys.wram[0x1fc..0x200], &[MEMORY | DECIMAL, 0, 2, 0x7e]);
    sys.clock.irq_line = false;
    sys.wram[0x201] = 0x7e;
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pb, cpu.pc, cpu.p), (0x7e, 0x200, MEMORY | DECIMAL));
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.db, cpu.a), (0x203, 0x7e, 0xffff));
    assert_eq!((cpu.x, cpu.y), (0x302, 0x402));
    assert_eq!((sys.wram[0x401], sys.open_bus), (0x34, 0x34));
}

#[test]
fn move_reads_the_source_bank_latch_before_writing_the_destination() {
    // $01:2181 is write-only. Its read observes the second bank operand,
    // not the destination bank or the value latched before opcode fetch.
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0x54, 0x7f, 0x01]);
    cpu.e = false;
    cpu.p = MEMORY;
    cpu.a = 0;
    cpu.x = 0x2181;
    sys.open_bus = 0x99;
    cpu.run(&mut sys, 1);
    assert_eq!((sys.wram[0x10000], sys.open_bus), (1, 1));
}

#[test]
fn repeated_move_at_bank_end_refetches_rom_not_the_fallthrough_window() {
    let mut image = [0; 0x8000];
    image[0x7ffd..].copy_from_slice(&[0x44, 0x7f, 0x7e]);
    let (mut cpu, mut sys) = machine_with(image);
    cpu.set_pc_base(&mut sys, 0xfffd);
    cpu.a = 1;
    cpu.x = 1;
    cpu.y = 1;
    sys.wram[..2].copy_from_slice(&[0xe8, 0x65]);
    sys.wram[0xfffd] = 0xdb;
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.a), (0xfffd, 0));
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.a, cpu.x, cpu.y), (0, 0xffff, 0xff, 0xff));
    assert_eq!(&sys.wram[0x10000..0x10002], &[0xe8, 0x65]);
    assert_eq!(sys.open_bus, 0xe8);
    cpu.run(&mut sys, 1);
    assert_eq!((cpu.pc, cpu.x), (1, 0));
}

#[test]
fn interrupts_push_the_return_address_and_enter_the_vector() {
    // The IRQ vector at $FFEE sits in the upper half of LoROM bank zero.
    let mut image = [0u8; 0x8000];
    image[0x7fee..0x7ff0].copy_from_slice(&[0xcd, 0xab]);
    let (mut cpu, mut sys) = machine_with(image);
    // Native mode with IRQs enabled.
    cpu.e = false;
    cpu.p &= !(MEMORY | INDEX | IRQ_DISABLE);
    cpu.pb = 0;
    cpu.pc = 0x1234;
    cpu.set_pc_base(&mut sys, 0x1234);
    cpu.sp = 0x01ff;
    sys.clock.irq_line = true;
    cpu.run(&mut sys, 0);
    assert_eq!(cpu.pc, 0xabcd);
    assert!(cpu.p & IRQ_DISABLE != 0);
    assert_eq!(cpu.sp, 0x01fb);
    // Program bank, return address high then low, then the status.
    assert_eq!(&sys.wram[0x1fc..0x200], &[0, 0x34, 0x12, 0x00]);
    // The pushed status is the old value, here with decimal already clear.
    let flags = sys.wram[0x1fc];
    assert_eq!(flags & (MEMORY | INDEX | DECIMAL), 0);
}

#[test]
fn pulls_and_pushes_update_flags() {
    // PLA sets Z/N from the pulled byte; PLP restores the flags.
    let (cpu, _) = run(&[0x18, 0xa9, 0x80, 0x48, 0xa9, 0x00, 0x68]);
    assert_eq!(cpu.a & 0xff, 0x80);
    assert_eq!(cpu.p & NEGATIVE, NEGATIVE);
    assert_eq!(cpu.p & ZERO, 0);
    assert_eq!(cpu.p & OVERFLOW, 0);
}

#[test]
fn carry_flag_is_pushed_in_the_status_byte() {
    let (_, sys) = run(&[0x18, 0x08, 0x38, 0x08]);
    assert_eq!(sys.wram[0x1ff] & CARRY, 0);
    assert_eq!(sys.wram[0x1fe] & CARRY, CARRY);
}

#[test]
fn tsc_copies_the_stack_pointer_and_sets_flags() {
    // TSC loads all 16 bits of S into A, even with 8-bit memory, and
    // sets N and Z from the 16-bit value.
    let (cpu, _) = run(&[0xa9, 0x00, 0x1b, 0x3b]);
    assert_eq!(cpu.a, 0x0100);
    assert_eq!(cpu.p & (NEGATIVE | ZERO), 0);

    // Only a native-mode stack can reach zero or a negative value.
    let (cpu, _) = run(&[0x18, 0xfb, 0xc2, 0x30, 0xa9, 0x00, 0x00, 0x1b, 0x3b]);
    assert_eq!(cpu.a, 0x0000);
    assert_eq!(cpu.p & ZERO, ZERO);

    let (cpu, _) = run(&[0x18, 0xfb, 0xc2, 0x30, 0xa9, 0x00, 0x80, 0x1b, 0x3b]);
    assert_eq!(cpu.a, 0x8000);
    assert_eq!(cpu.p & NEGATIVE, NEGATIVE);
}

#[test]
fn long_indirect_reads_a_single_bank_byte() {
    // LDA [dp],Y costs the opcode fetch, the direct byte, the pointer
    // word, one bank byte and the data read: six slow bus accesses.
    let (mut cpu, mut sys) = machine();
    let start = sys.clock.absolute;
    sys.wram[..2].copy_from_slice(&[0xb7, 0x10]);
    cpu.set_pc_base(&mut sys, 0);
    cpu.run(&mut sys, 1);
    assert_eq!(sys.clock.absolute - start, 6 * crate::bus::SLOW as u64);
}

#[test]
fn jml_long_charges_only_the_operand_fetches() {
    // JML adds no internal cycle beyond its three operand bytes.
    let (mut cpu, mut sys) = machine();
    let start = sys.clock.absolute;
    sys.wram[..4].copy_from_slice(&[0x5c, 0x10, 0x00, 0x00]);
    cpu.set_pc_base(&mut sys, 0);
    cpu.run(&mut sys, 1);
    assert_eq!(cpu.pb, 0);
    assert_eq!(cpu.pc, 0x0010);
    assert_eq!(sys.clock.absolute - start, 4 * crate::bus::SLOW as u64);
}

#[test]
fn word_stores_write_the_low_byte_first() {
    // Forced blank lets the write through. A 16-bit store to $2118 with
    // word increment lands as one VRAM word; writing the high byte first
    // would split it across two words.
    let (_, sys) = run(&[
        0xa9, 0x80, 0x8d, 0x00, 0x21, 0xa9, 0x80, 0x8d, 0x15, 0x21, 0xa9, 0x00, 0x8d, 0x16, 0x21,
        0xa9, 0x10, 0x8d, 0x17, 0x21, 0x18, 0xfb, 0xc2, 0x20, 0xa9, 0x34, 0x12, 0x8d, 0x18, 0x21,
    ]);
    assert_eq!(&sys.ppu.vram[0x2000..0x2004], &[0x34, 0x12, 0x00, 0x00]);
}

#[test]
fn word_bit_rebinds_operand_flags_independently_of_accumulator_overlap() {
    use retroflux_cpu::record::Expr;

    let (n, v, z) = ops::bit_flags(Expr::<u16, _>::Input(0), Expr::Input(1));
    let (mut cpu, mut sys) = machine();
    cpu.e = false;
    sys.wram[..2].copy_from_slice(&[0x24, 0x40]); // BIT $40
    let values = [0u16, 1, 0xc0, 0xff, 0x100, 0x3fff, 0x4000, 0x8000, 0xffff];
    for (a, data, initial) in retroflux_cpu::operand_cases(values, [0, NEGATIVE | OVERFLOW | ZERO])
    {
        let preserved = INDEX | DECIMAL | IRQ_DISABLE | CARRY;
        cpu.p = preserved | initial;
        cpu.a = a;
        cpu.set_pc_base(&mut sys, 0);
        sys.wram[0x40..0x42].copy_from_slice(&data.to_le_bytes());
        cpu.run(&mut sys, 1);

        let high = data.to_be_bytes()[0];
        let zero = a & data == 0;
        let expected = preserved | (high & 0xc0) | if zero { ZERO } else { 0 };
        assert_eq!(
            (cpu.a, cpu.p, cpu.pc, sys.open_bus),
            (a, expected, 2, high),
            "BIT $40 A={a:04x} data={data:04x} initial NVZ={initial:02x}"
        );
        let read = |i| [a, data][i];
        assert_eq!(
            (n.eval(read), v.eval(read), z.eval(read)),
            (data >= 0x8000, data & 0x4000 != 0, zero),
            "recorded BIT $40 A={a:04x} data={data:04x}"
        );
    }
}

#[test]
fn bit_immediate_preserves_nv_while_memory_uses_the_active_width() {
    for (code, width, initial, expected) in [
        (&[0x89, 0x80][..], MEMORY, OVERFLOW, OVERFLOW | ZERO),
        (&[0x89, 0x80, 0x40], 0, NEGATIVE | ZERO, NEGATIVE),
        (&[0x24, 0x40], MEMORY, OVERFLOW, NEGATIVE | ZERO),
        (&[0x24, 0x40], 0, NEGATIVE | ZERO, OVERFLOW),
    ] {
        let (cpu, sys) = run_at(
            0,
            |cpu, sys| {
                cpu.e = false;
                cpu.p = width | initial | CARRY;
                cpu.a = 0x4001;
                sys.wram[0x40..0x42].copy_from_slice(&[0x80, 0x40]);
            },
            code,
        );
        assert_eq!(
            (cpu.a, cpu.p, sys.open_bus),
            (
                0x4001,
                width | expected | CARRY,
                if width == MEMORY { 0x80 } else { 0x40 }
            ),
            "BIT {code:02x?} M={width:02x}"
        );
    }
}

#[test]
fn byte_tsb_trb_ignore_the_hidden_accumulator_byte() {
    for (opcode, a, expected, zero) in [
        (0x0c, 0x3300, 0x33, true),
        (0x1c, 0x3300, 0x33, true),
        (0x0c, 0x3305, 0x37, false),
        (0x1c, 0x3305, 0x32, false),
    ] {
        let (cpu, sys) = run_at(
            0x100,
            |cpu, sys| {
                cpu.p |= MEMORY;
                cpu.a = a;
                sys.wram[0x300..0x302].copy_from_slice(&[0x33, 0xaa]);
            },
            &[opcode, 0, 3],
        );
        assert_eq!(cpu.p & ZERO != 0, zero);
        assert_eq!(cpu.a, a);
        assert_eq!(&sys.wram[0x300..0x302], &[expected, 0xaa]);
    }
}

#[test]
fn word_modifies_read_then_redirect_the_wram_port_before_writing_data() {
    // Reading $2180 advances the port into page 3. Write-only $2181 reads
    // the last operand byte ($21) off the CPU bus. Writing the result high
    // byte to $2181 then redirects the low-byte write within page 3.
    for (opcode, result) in [(0xee, 0x2141), (0x0c, 0x3343), (0x1c, 0x0040)] {
        let (cpu, sys) = run_at(
            0x100,
            |cpu, sys| {
                cpu.e = false;
                cpu.p &= !MEMORY;
                cpu.p |= NEGATIVE | OVERFLOW | ZERO;
                cpu.a = 0x3303;
                sys.ppu.wram = 0x2ff;
                sys.wram[0x2ff] = 0x40;
            },
            &[opcode, 0x80, 0x21],
        );
        let target = 0x300 | (result >> 8);
        assert_eq!(sys.wram[target], result as u8, "{opcode:02x}");
        assert_eq!(sys.ppu.wram, target as u32 + 1);
        assert_eq!(sys.open_bus, result as u8);
        let expected = if opcode == 0xee {
            OVERFLOW
        } else {
            OVERFLOW | NEGATIVE
        };
        assert_eq!(cpu.p & (NEGATIVE | OVERFLOW | ZERO), expected);
    }
}

#[test]
fn indexed_bank_carry_and_penalties_depend_on_the_address_source() {
    // DB:$ffff + 1 reaches the next WRAM bank. Long pointers provide
    // their own bank, and stack-relative indirection wraps S+d first.
    for (code, slow_bytes, internal) in [
        (&[0xbd, 0xff, 0xff][..], 4, 1),   // abs,X
        (&[0xb9, 0xff, 0xff], 4, 1),       // abs,Y
        (&[0xb1, 0x40], 5, 1),             // (d),Y
        (&[0xb3, 0x41], 5, 1),             // (d,S),Y
        (&[0xb7, 0x40], 6, 0),             // [d],Y
        (&[0xbf, 0xff, 0xff, 0x7e], 5, 0), // long,X
    ] {
        let mut start = 0;
        let (cpu, sys) = run_at(
            0x100,
            |cpu, sys| {
                start = sys.clock.absolute;
                cpu.e = false;
                cpu.db = if matches!(code[0], 0xb7 | 0xbf) {
                    0
                } else {
                    0x7e
                };
                cpu.sp = 0xffff;
                cpu.x = 1;
                cpu.y = 1;
                sys.wram[0x40..0x43].copy_from_slice(&[0xff, 0xff, 0x7e]);
                sys.wram[0x10000] = 0x5a;
            },
            code,
        );
        assert_eq!(cpu.a, 0x5a, "{code:02x?}");
        assert_eq!(
            sys.clock.absolute - start,
            slow_bytes * 8 + internal * 6,
            "{code:02x?}"
        );
    }
}

#[test]
fn direct_indexing_before_and_after_the_pointer_has_distinct_costs() {
    // ($fe,X) reaches the pointer at $04ff; its high byte wraps to
    // $0400 in emulation. ($fe),Y instead adds Y to the fetched $3410.
    for (opcode, wide_index, target, extra) in [
        (0xa1, false, 0x1234, 6),
        (0x81, false, 0x1234, 6),
        (0xb1, false, 0x3412, 0),
        (0x91, false, 0x3412, 6),
        (0xb1, true, 0x3412, 6),
    ] {
        let mut start = 0;
        let (cpu, sys) = run_at(
            0x100,
            |cpu, sys| {
                start = sys.clock.absolute;
                if wide_index {
                    cpu.e = false;
                    cpu.p &= !INDEX;
                }
                cpu.dp = 0x400;
                cpu.db = 0x7f;
                cpu.x = 1;
                cpu.y = 2;
                cpu.a = 0xc3;
                sys.wram[0x400] = 0x12;
                sys.wram[0x4fe..=0x500].copy_from_slice(&[0x10, 0x34, 0x56]);
                sys.wram[0x10000 + target] = 0x5a;
            },
            &[opcode, 0xfe],
        );
        if matches!(opcode, 0x81 | 0x91) {
            assert_eq!(sys.wram[0x10000 + target], 0xc3);
        } else {
            assert_eq!(cpu.a, 0x5a);
        }
        assert_eq!(sys.clock.absolute - start, 5 * 8 + extra, "{opcode:02x}");
    }
}

#[test]
fn stack_relative_operand_reads_the_stack() {
    // Native mode, 16-bit registers: PHA pushes $1234, then
    // ADC $01,S adds the word at S+1, which is that pushed value.
    let (cpu, _) = run(&[
        0x18, 0xfb, 0xc2, 0x30, 0xa9, 0x34, 0x12, 0x48, 0xa9, 0x04, 0x00, 0x18, 0x63, 0x01,
    ]);
    assert_eq!(cpu.a, 0x1238);

    // STA $03,S stores above the stack pointer without moving it.
    let (cpu, sys) = run(&[0x18, 0xfb, 0xc2, 0x30, 0xa9, 0xab, 0xcd, 0x83, 0x03]);
    assert_eq!(cpu.sp, 0x01ff);
    assert_eq!(&sys.wram[0x202..0x204], &[0xab, 0xcd]);
}

#[test]
fn direct_indirect_operand_is_a_bank_pointer() {
    // ROM byte at $00:8000 and the Work RAM byte the same offset would
    // reach through bank $7F.
    let mut image = [0u8; 0x8000];
    image[0] = 0x42;
    let (mut cpu, mut sys) = machine_with(image);
    sys.wram[0x1_8000..0x1_8002].copy_from_slice(&[0x99, 0x00]);
    // Pointer $8000 in bank $7F at direct page $10, data bank $00.
    sys.wram[0x10..0x13].copy_from_slice(&[0x00, 0x80, 0x7f]);
    cpu.e = false;
    cpu.p &= !(MEMORY | INDEX);
    cpu.db = 0;
    cpu.a = 0;
    sys.wram[..6].copy_from_slice(&[0x18, 0x67, 0x10, 0x18, 0xb7, 0x10]);
    cpu.set_pc_base(&mut sys, 0);
    for _ in 0..3 {
        cpu.run(&mut sys, 1);
    }
    // ADC [$10] reads the 24-bit pointer: $7F:8000 is Work RAM.
    assert_eq!(cpu.a, 0x99);
    cpu.run(&mut sys, 1);
    // LDA [$10],Y reads 24 bits as well.
    assert_eq!(cpu.a, 0x99);
}

#[test]
fn column_opcodes_bind_every_addressing_mode() {
    let families = ["ora", "and", "eor", "adc", "sta", "lda", "cmp", "sbc"];
    for (base, family) in (0u8..=0xe0).step_by(0x20).zip(families) {
        for (offset, mode) in [
            (0x01, "dix"),
            (0x03, "s"),
            (0x05, "d"),
            (0x07, "dil"),
            (0x0d, "abs"),
            (0x0f, "long"),
            (0x11, "diy"),
            (0x12, "di"),
            (0x13, "dsy"),
            (0x15, "dx"),
            (0x17, "dily"),
            (0x19, "absy"),
            (0x1d, "absx"),
            (0x1f, "longx"),
        ] {
            let opcode = base + offset;
            let expected = format!("{family}_{mode}");
            assert_eq!(
                table::identify(opcode),
                Some(expected.as_str()),
                "{opcode:02x}"
            );
        }
        // STA has no immediate form; its slot is BIT #imm.
        let immediate = if family == "sta" { "bit" } else { family };
        let expected = format!("{immediate}_imm");
        assert_eq!(table::identify(base + 9), Some(expected.as_str()));
    }
}

/// Run `code` from Work RAM at `pc` after `setup` has prepared the
/// processor and the machine.
fn run_at(pc: usize, setup: impl FnOnce(&mut Cpu, &mut System), code: &[u8]) -> (Cpu, System) {
    let (mut cpu, mut sys) = machine();
    setup(&mut cpu, &mut sys);
    sys.wram[pc..pc + code.len()].copy_from_slice(code);
    cpu.set_pc_base(&mut sys, pc as u32);
    while usize::from(cpu.pc) < pc + code.len() {
        assert!(!cpu.halted && !cpu.waiting_for_interrupt && !sys.clock.frame_end);
        cpu.run(&mut sys, 1);
    }
    (cpu, sys)
}

#[test]
fn native_jsr_pushes_the_return_address_with_a_16_bit_stack_pointer() {
    // Native mode with S = $0200: the return address lands in $01FF/$0200
    // and S becomes $01FE rather than wrapping inside page two.
    let (cpu, sys) = run_at(
        0x100,
        |cpu, _| {
            cpu.e = false;
            cpu.sp = 0x0200;
        },
        &[0x20, 0x00, 0x12],
    );
    assert_eq!(cpu.sp, 0x01fe);
    assert_eq!(&sys.wram[0x1ff..0x201], &[0x02, 0x01]);
    assert_eq!(cpu.pc, 0x1200);
}

#[test]
fn native_rts_pulls_the_return_address_with_a_16_bit_stack_pointer() {
    let (cpu, _) = run_at(
        0x100,
        |cpu, sys| {
            cpu.e = false;
            cpu.sp = 0x01fe;
            sys.wram[0x1ff] = 0x02;
            sys.wram[0x200] = 0x01;
        },
        &[0x60],
    );
    assert_eq!(cpu.sp, 0x0200);
    assert_eq!(cpu.pc, 0x0103);
}

#[test]
fn block_moves_step_sixteen_bit_indexes_across_pages() {
    // Native mode, 16-bit registers: MVN copies 32 bytes from $7E:02F0
    // to $7E:03F0, crossing the page boundary in the source and the
    // destination.
    let (cpu, sys) = run_at(
        0,
        |_, sys| {
            for i in 0..32u8 {
                sys.wram[0x2f0 + usize::from(i)] = i + 1;
            }
        },
        &[
            0x18, 0xfb, 0xc2, 0x30, 0xa2, 0xf0, 0x02, 0xa0, 0xf0, 0x03, 0xa9, 0x1f, 0x00, 0x54,
            0x7e, 0x7e,
        ],
    );
    let copied: Vec<u8> = (1..=32).collect();
    assert_eq!(&sys.wram[0x3f0..0x410], copied.as_slice());
    assert_eq!((cpu.x, cpu.y, cpu.a), (0x0310, 0x0410, 0xffff));
}

#[test]
fn block_moves_step_eight_bit_indexes_within_the_page() {
    // With 8-bit indexes only the low bytes step, so the copy wraps from
    // $xxFF back to $xx00 in the source and the destination.
    let (cpu, sys) = run_at(
        0x200,
        |_, sys| {
            for i in 0..16u8 {
                sys.wram[0xf0 + usize::from(i)] = i + 1;
                sys.wram[usize::from(i)] = i + 17;
            }
        },
        &[
            0x18, 0xfb, 0xc2, 0x20, 0xe2, 0x10, 0xa2, 0xf0, 0xa0, 0xf0, 0xa9, 0x1f, 0x00, 0x54,
            0x7f, 0x7e,
        ],
    );
    let first: Vec<u8> = (1..=16).collect();
    let second: Vec<u8> = (17..=32).collect();
    assert_eq!(&sys.wram[0x1_00f0..0x1_0100], first.as_slice());
    assert_eq!(&sys.wram[0x1_0000..0x1_0010], second.as_slice());
    assert_eq!((cpu.x, cpu.y, cpu.a), (0x0010, 0x0010, 0xffff));
}

#[test]
fn direct_page_penalty_and_wraps_follow_the_low_byte_of_d() {
    // STY $10 through a direct page whose low byte is clear, such as
    // the $2100 Turtles in Time selects, costs the same as with D = 0 in
    // the same region; setting that low byte adds one cycle.
    let cost = |dp: u16| {
        let (_, sys) = run_at(0x100, |cpu, _| cpu.dp = dp, &[0x84, 0x10]);
        sys.clock.cycles
    };
    assert_eq!(cost(0x2101), cost(0x2100) + 6);
    assert_eq!(cost(0x2001), cost(0x2000) + 6);
    assert_eq!(cost(0x0001), cost(0x0000) + 6);

    // In emulation mode, d,X and (d),Y wrap within the page only while
    // that low byte is clear.
    let load = |dp: u16, code: &[u8], setup: &dyn Fn(&mut System)| -> (Cpu, System) {
        run_at(
            0x100,
            |cpu, sys| {
                cpu.dp = dp;
                cpu.x = 0xe8;
                setup(sys);
            },
            code,
        )
    };
    let fill = |sys: &mut System| {
        sys.wram[0x1ff8] = 0x3c;
        sys.wram[0x1ff9] = 0xa5;
        sys.wram[0x0fff] = 0x34;
        sys.wram[0x0f00] = 0x12;
        sys.wram[0x1000] = 0x11;
        sys.wram[0x1234] = 0xc7;
        sys.wram[0x1134] = 0x99;
    };
    // LDA $10,X
    assert_eq!(load(0x1f00, &[0xb5, 0x10], &fill).0.a, 0x3c);
    assert_eq!(load(0x1f01, &[0xb5, 0x10], &fill).0.a, 0xa5);
    // LDA ($ff),Y and ($fe),Y with Y = 0
    assert_eq!(load(0x0f00, &[0xb1, 0xff], &fill).0.a, 0xc7);
    assert_eq!(load(0x0f01, &[0xb1, 0xfe], &fill).0.a, 0x99);
}

fn wait_machine(address: u32, code: &[u8]) -> (Cpu, System) {
    let mut rom = [0; 0x8000];
    let start = address as usize & 0x7fff;
    rom[start..start + code.len()].copy_from_slice(code);
    // Interrupt vectors lead to a stop, making entry timing observable.
    rom[0x2000] = 0xdb;
    for vector in [0x7fea, 0x7fee, 0x7ffa, 0x7ffe] {
        rom[vector..vector + 2].copy_from_slice(&0xa000u16.to_le_bytes());
    }
    let (mut cpu, mut sys) = machine_with(rom);
    sys.fast_rom = crate::bus::FAST;
    cpu.set_pc_base(&mut sys, address);
    cpu.a = 0xabcd;
    (cpu, sys)
}

/// A one-clock budget always retires at most one instruction. Compare
/// batches with that path, including latches, stack writes and deadlines.
fn check_batch(address: u32, code: &[u8], setup: impl Fn(&mut Cpu, &mut System), budgets: &[u64]) {
    let (mut cpu, mut sys) = wait_machine(address, code);
    let (mut single, mut bus) = wait_machine(address, code);
    setup(&mut cpu, &mut sys);
    setup(&mut single, &mut bus);
    for &budget in budgets {
        let deadline = bus.clock.absolute + budget;
        cpu.run(&mut sys, budget);
        while bus.clock.absolute < deadline && !bus.clock.frame_end && !single.halted {
            single.run(&mut bus, 1);
        }
        assert_eq!(cpu, single, "budget {budget}");
        assert_eq!(sys.clock, bus.clock, "budget {budget}");
        assert_eq!(sys.open_bus, bus.open_bus);
        assert_eq!(sys.cpu_pc_base, bus.cpu_pc_base);
        assert_eq!(sys.cpu_pc_window, bus.cpu_pc_window);
        assert_eq!(sys.cpu_mem_speed, bus.cpu_mem_speed);
        assert_eq!(sys.slow_fetch, bus.slow_fetch);
        assert_eq!(sys.rom_operands, bus.rom_operands);
        assert_eq!(sys.apu.bus.now, bus.apu.bus.now);
        assert_eq!(sys.cpu_irq_changing, bus.cpu_irq_changing);
        assert!(sys.wram == bus.wram);
    }
}

#[test]
fn display_polls_match_single_steps_across_blanking_and_page_boundaries() {
    for (branch, line) in [(0x10, 224), (0x30, 225)] {
        for code in [
            &[0xad, 0x12, 0x42, branch, 0xfb, 0xdb, 0][..],
            &[0xaf, 0x12, 0x42, 0x9a, branch, 0xfa, 0xdb, 0],
        ] {
            for pc in [0x80fc, 0x80_82b0, 0x8ffb] {
                check_batch(
                    pc,
                    code,
                    |_, sys| sys.clock.v = line,
                    &[190, 210, 400, 379, 221, 900],
                );
            }
        }
    }
}

#[cfg(all(
    feature = "profile",
    not(any(feature = "registers", feature = "trace"))
))]
#[test]
fn io_poll_batches_preserve_reads_and_charge_only_taken_back_edges() {
    for (code, target, width) in [
        (&[0xad, 0x12, 0x42, 0x10, 0xfb][..], "hvbjoy", 1),
        (&[0xaf, 0x12, 0x42, 0x80, 0x10, 0xfa], "hvbjoy", 1),
        (&[0xcc, 0x7d, 0x21, 0xd0, 0xfb], "apu", 1),
        (&[0xcd, 0x40, 0x21, 0xd0, 0xfb, 0xdb], "apu", 2),
    ] {
        let capture = |single| {
            let (mut cpu, mut sys) = wait_machine(0x8000, code);
            cpu.y = 0xaa;
            if width == 2 {
                cpu.e = false;
                cpu.p &= !MEMORY;
                cpu.a = 0xbbaa;
                sys.apu.smp.run(2390, &mut sys.apu.bus);
            }
            let end = sys.clock.absolute + 600;
            crate::profile::reset();
            while sys.clock.absolute < end && !cpu.halted {
                cpu.run(&mut sys, if single { 1 } else { 600 });
            }
            crate::profile::take()
        };
        let mut batch = capture(false);
        let mut single = capture(true);
        let edges = batch[format!("dist.cpu.backedge_target.{target}").as_str()];
        assert!(edges > 1);
        let compares = batch["cpu.opcode.cd"] + batch["cpu.opcode.cc"];
        let loads = batch["cpu.opcode.ad"] + batch["cpu.opcode.af"];
        assert_eq!(batch["cpu.data_read_bytes"], width * (compares + loads));
        if width == 2 {
            assert_eq!(compares, edges + 1);
        }
        assert!(batch["dist.cpu.backedge_activity.folded"] > 0);
        for counts in [&mut batch, &mut single] {
            let folded = counts.remove("dist.cpu.backedge_activity.folded").unwrap();
            let executed = counts
                .remove("dist.cpu.backedge_activity.executed")
                .unwrap();
            assert_eq!(folded + executed, edges);
            counts.retain(|name, _| !name.starts_with("dist.cpu.headroom."));
        }
        assert_eq!(batch, single);
    }
}

#[cfg(not(any(feature = "registers", feature = "trace")))]
#[test]
fn display_batch_needs_a_masked_irq_and_preserves_open_bus_bits() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xaf, 0x12, 0x42, 0x9a, 0x10, 0xfa]);
    cpu.run(&mut sys, 1);
    cpu.run(&mut sys, 1);
    sys.clock.irq_line = true;
    let start = sys.clock.absolute;
    cpu.p &= !IRQ_DISABLE;
    cpu.skip_wait(&mut sys, 120);
    assert_eq!(sys.clock.absolute, start);
    cpu.p |= IRQ_DISABLE;
    cpu.skip_wait(&mut sys, 120);
    assert_eq!(sys.clock.absolute, start + 120);
    assert_eq!(sys.open_bus & 0x3e, 0x1a);
    assert_eq!(cpu.a as u8, sys.open_bus);
}

#[cfg(not(any(feature = "registers", feature = "trace")))]
#[test]
fn port_batch_rejects_word_crossings_and_rom_banks() {
    for (bank, lo) in [(0, 0x7f), (0x40, 0x40)] {
        let (mut cpu, mut sys) = wait_machine(0x8000, &[0xcd, lo, 0x21, 0xd0, 0xfb]);
        cpu.db = bank;
        cpu.e = false;
        cpu.p &= !MEMORY;
        cpu.run(&mut sys, 1);
        cpu.run(&mut sys, 1);
        assert_eq!(cpu.pc, 0x8000);
        let before = sys.clock.clone();
        cpu.skip_wait(&mut sys, 120);
        assert_eq!(sys.clock, before);
    }
}

#[test]
fn port_polls_match_single_steps_when_the_boot_rom_replies() {
    for opcode in [0xcd, 0xcc, 0xec] {
        for wide in [false, true] {
            for delay in [3, 8, 14, 30] {
                check_batch(
                    0x80fc,
                    &[opcode, 0x40, 0x21, 0xd0, 0xfb, 0xdb, 0],
                    |cpu, sys| {
                        if wide {
                            cpu.e = false;
                            cpu.p &= !(MEMORY | INDEX);
                        }
                        cpu.a = if wide { 0xbbaa } else { 0xaa };
                        cpu.x = cpu.a;
                        cpu.y = cpu.a;
                        sys.apu.smp.run(2399 - delay, &mut sys.apu.bus);
                    },
                    &[191, 250, 301, 500, 999],
                );
            }
        }
    }
}

#[test]
fn port_polls_compare_the_selected_register_at_its_own_width() {
    // Against zero, A is negative only when wide, Y only when narrow.
    // Three taken iterations: five ROM bytes and one internal cycle per
    // iteration, plus one or two port reads (52 or 58 clocks in total).
    for (opcode, width, clocks, negative) in [
        (0xcd, MEMORY, 156, 0),
        (0xcd, INDEX, 174, NEGATIVE),
        (0xec, MEMORY, 174, 0),
        (0xec, INDEX, 156, 0),
        (0xcc, MEMORY, 174, 0),
        (0xcc, INDEX, 156, NEGATIVE),
    ] {
        let (mut cpu, mut sys) = wait_machine(0x8000, &[opcode, 0x40, 0x21, 0xd0, 0xfb]);
        cpu.e = false;
        cpu.p = IRQ_DISABLE | width;
        cpu.a = 0x8002;
        cpu.x = 1;
        cpu.y = 0x80;
        let start = sys.clock.absolute;
        cpu.run(&mut sys, clocks);
        assert_eq!(
            (cpu.pc, cpu.p, sys.clock.absolute - start),
            (0x8000, IRQ_DISABLE | width | CARRY | negative, clocks),
            "opcode={opcode:02x} width={width:02x}"
        );
    }
}

#[test]
fn index_add_matches_single_steps_for_both_widths_and_orders() {
    for flags in [0, INDEX, MEMORY, MEMORY | INDEX, DECIMAL, MEMORY | DECIMAL] {
        for (from, to) in [(0x8a, 0xaa), (0x98, 0xa8)] {
            for prefix in [[0x18, from], [from, 0x18]] {
                let mut code = vec![prefix[0], prefix[1], 0x69, 0x19];
                if flags & MEMORY == 0 {
                    code.push(0x41);
                }
                code.extend([to, 0xdb, 0x78]);
                check_batch(
                    0x80_8000,
                    &code,
                    |cpu, _| {
                        cpu.e = false;
                        cpu.p = flags | CARRY;
                        cpu.x = 0x7987;
                        cpu.y = 0x4188;
                        cpu.after_status_load();
                    },
                    &[if flags & MEMORY == 0 { 54 } else { 48 }],
                );
            }
        }
    }
}

#[cfg(not(feature = "trace"))]
#[test]
fn index_add_requires_complete_rom_sequence_before_deadline() {
    for (pc, last, budget, deadline, folded) in [
        (0x8000, 0xa8, 50, 51, true),
        (0x8000, 0xa8, 49, 51, false),
        (0x8000, 0xa8, 50, 50, false),
        (0x8000, 0xaa, 50, 51, false),
        (0x8ff9, 0xa8, 50, 51, false),
    ] {
        let (mut cpu, mut sys) = wait_machine(pc, &[0x18, 0x98, 0x69, 1, last]);
        let opcode = cpu.fetch_opcode(&mut sys);
        sys.clock.next_irq_timer = sys.clock.cycles + deadline;
        assert_eq!(cpu.try_index_add(&mut sys, opcode, budget), folded);
    }
    check_batch(
        0x8000,
        &[0x18, 0x98, 0x69, 1, 0xa8, 0xdb],
        |_, sys| {
            sys.clock.nmi_pending = true;
            sys.clock.nmi_trigger_pos = sys.clock.cycles + 28;
        },
        &[500],
    );
}

#[test]
fn compare_polling_matches_single_steps() {
    check_batch(
        0x8000,
        &[0xcd, 0x20, 0, 0xd0, 0xfb],
        |_, _| {},
        &[512, 5000],
    );
    check_batch(
        0x80_8000,
        &[0xc5, 0x40, 0xf0, 0xfc],
        |cpu, sys| {
            cpu.e = false;
            cpu.p &= !MEMORY;
            cpu.dp = 1;
            sys.wram[0x41..=0x42].copy_from_slice(&cpu.a.to_le_bytes());
        },
        &[180, 5000],
    );
}

#[cfg(not(feature = "trace"))]
#[test]
fn compare_polling_resamples_wram_before_skipping() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xcd, 0x20, 0, 0xd0, 0xfb]);
    let start = sys.clock.absolute;
    cpu.skip_wait(&mut sys, 108);
    assert_eq!(sys.clock.absolute - start, 108);
    assert_eq!(cpu.a, 0xabcd);
    assert!(cpu.carry());
    sys.wram[0x20] = cpu.a as u8;
    cpu.skip_wait(&mut sys, 108);
    assert_eq!(sys.clock.absolute - start, 108);
    assert_eq!(sys.open_bus, 0x55);
}

#[test]
fn direct_threshold_waits_match_single_steps_at_deadlines() {
    for (branch, value) in [
        (0x90, 0x34),
        (0xb0, 0x80),
        (0xb0, 0x81),
        (0xd0, 0xff),
        (0xf0, 0x80),
    ] {
        // Emulation mode, unaligned direct page and a page-crossing branch.
        check_batch(
            0x80fc,
            &[0xa5, 0x20, 0xc9, 0x80, branch, 0xfa],
            |cpu, sys| {
                cpu.dp = 1;
                sys.wram[0x21] = value;
            },
            &[1, 73, 74, 75, 222, 500, 2000],
        );
        check_batch(
            0x80_8000,
            &[0xa5, 0x20, 0xc9, 0x12, 0x80, branch, 0xf9],
            |cpu, sys| {
                cpu.e = false;
                cpu.p &= !MEMORY;
                sys.wram[0x20..=0x21].copy_from_slice(&[0x12, value]);
                sys.clock.nmi_pending = true;
                sys.clock.nmi_trigger_pos = sys.clock.cycles + 513;
            },
            &[127, 128, 129, 500],
        );
    }
}

#[test]
fn masked_and_sign_polls_match_single_steps_in_rom_and_work_ram() {
    let loops: [(&[u8], u8); 8] = [
        (&[0xad, 0x20, 0x01, 0x30, 0xfb], 0x80), // LDA abs; BMI
        (&[0xa5, 0x20, 0x10, 0xfc], 0x7f),       // LDA dp; BPL
        (&[0x2c, 0x20, 0x01, 0xd0, 0xfb], 0xff), // BIT abs; BNE
        (&[0x24, 0x20, 0x30, 0xfc], 0xc0),       // BIT dp; BMI
        (&[0xad, 0x20, 0x01, 0x29, 0x20, 0xd0, 0xf9], 0xff), // AND #; BNE
        (&[0xad, 0x20, 0x01, 0x89, 0x20, 0xf0, 0xf9], 0x5f), // BIT #; BEQ
        (&[0xad, 0x20, 0x01, 0xc9, 0x02, 0xd0, 0xf9], 0x55), // CMP #; BNE
        (&[0xa5, 0x20, 0x29, 0x20, 0xf0, 0xfa], 0x5f),
    ];
    for (code, value) in loops {
        for pc in [0x80fb, 0x80_8000, 0x7e_3000, 0x7e_30fc] {
            check_batch(
                pc,
                code,
                |cpu, sys| {
                    if pc >= 0x7e_0000 {
                        let at = pc as usize & 0xffff;
                        sys.wram[at..at + code.len()].copy_from_slice(code);
                    }
                    cpu.dp = 0x100;
                    sys.wram[0x120] = value;
                    sys.clock.nmi_pending = true;
                    sys.clock.nmi_trigger_pos = sys.clock.cycles + 2990;
                },
                &[1, 73, 246, 301, 800, 2000],
            );
        }
    }
    // Native width: LDA abs; AND #$0120; BNE from work RAM.
    let code = [0xad, 0x20, 0x01, 0x29, 0x20, 0x01, 0xd0, 0xf8];
    check_batch(
        0x7e_3000,
        &code,
        |cpu, sys| {
            sys.wram[0x3000..0x3008].copy_from_slice(&code);
            cpu.e = false;
            cpu.p &= !MEMORY;
            sys.wram[0x121] = 1;
        },
        &[1, 246, 301, 800, 5000],
    );
}

#[cfg(not(feature = "trace"))]
#[test]
fn threshold_wait_resamples_and_leaves_the_immediate_on_the_bus() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xa5, 0x20, 0xc9, 0x80, 0x90, 0xfa]);
    let start = sys.clock.absolute;
    sys.wram[0x20] = 0x7f;
    cpu.skip_wait(&mut sys, 125);
    assert_eq!(sys.clock.absolute - start, 124);
    assert_eq!(cpu.a, 0xab7f);
    assert_eq!(sys.open_bus, 0x80);
    assert!(!cpu.carry());
    sys.wram[0x20] = 0x80;
    cpu.skip_wait(&mut sys, 124);
    assert_eq!(sys.clock.absolute - start, 124);
}

#[test]
fn byte_sign_polls_match_single_steps_across_width_changes_and_deadlines() {
    for (branch, value) in [(0x10, 0), (0x30, 0x80)] {
        let code = [0xe2, MEMORY, 0xad, 0x35, 0x01, branch, 0xf9];
        for pc in [0x80fa, 0x80_8100, 0x8ffa] {
            check_batch(
                pc,
                &code,
                |cpu, sys| {
                    if pc > 0xffff {
                        cpu.e = false;
                        cpu.p &= !(MEMORY | INDEX);
                        cpu.x = 0x4321;
                        cpu.db = 0x7e;
                    }
                    sys.wram[0x135] = value;
                    sys.clock.nmi_pending = true;
                    sys.clock.nmi_trigger_pos = sys.clock.cycles + 990;
                },
                &[246, 301, 800],
            );
        }
    }
}

#[cfg(not(feature = "trace"))]
#[test]
fn byte_sign_poll_requires_stable_width_and_resamples_only_wram() {
    let code = [0xe2, MEMORY, 0xad, 0x10, 0x42, 0x10, 0xf9];
    let (mut cpu, mut sys) = wait_machine(0x8000, &code);
    let start = sys.clock.absolute;
    cpu.skip_wait(&mut sys, 152); // I/O, not WRAM.
    assert_eq!(sys.clock.absolute, start);
    cpu.db = 0x7e;
    cpu.e = false;
    cpu.p &= !MEMORY;
    cpu.skip_wait(&mut sys, 152);
    assert_eq!(sys.clock.absolute, start);
    cpu.p |= MEMORY;
    sys.wram[0x4210] = 0x7f;
    sys.clock.next_irq_timer = sys.clock.cycles + 152;
    cpu.skip_wait(&mut sys, 152);
    assert_eq!(sys.clock.absolute - start, 76);
    assert_eq!((cpu.a, sys.open_bus), (0xab7f, 0x7f));
    sys.clock.next_irq_timer += 1;
    sys.wram[0x4210] = 0x80;
    cpu.skip_wait(&mut sys, 152);
    assert_eq!(sys.clock.absolute - start, 76);
    assert_eq!((cpu.a, sys.open_bus), (0xab7f, 0x7f));
}

#[test]
fn polling_matches_single_steps_across_budgets_refresh_and_scanlines() {
    const BUDGETS: &[u64] = &[1, 53, 54, 55, 107, 108, 109, 512, 1955, 5000];
    // Emulation mode branch crosses a page, but not a mapping block.
    check_batch(
        0x80fb,
        &[0xad, 0x40, 0, 0xf0, 0xfb],
        |_, sys| sys.wram[0x40] = 0,
        BUDGETS,
    );
    // FastROM and a native word with a nonzero high byte in full WRAM.
    check_batch(
        0x80_8080,
        &[0xad, 0x40, 0x84, 0xd0, 0xfb],
        |cpu, sys| {
            cpu.e = false;
            cpu.p &= !MEMORY;
            cpu.db = 0x7f;
            sys.wram[0x18440..=0x18441].copy_from_slice(&[0, 0x80]);
        },
        BUDGETS,
    );
    // An unaligned direct page adds an internal cycle and wraps at $ffff.
    check_batch(
        0x80_8000,
        &[0xa5, 0x40, 0xd0, 0xfc],
        |cpu, _| cpu.dp = 0xfff1,
        BUDGETS,
    );
    check_batch(0x8000, &[0xcb], |_, _| {}, BUDGETS);
}

#[test]
fn waits_stop_before_interrupts_and_frame_end() {
    for code in [&[0xcb, 0xdb][..], &[0xad, 0x20, 0, 0xd0, 0xfb]] {
        for clocks in [107, 108, 109, 203] {
            check_batch(
                0x8000,
                code,
                |_, sys| {
                    sys.clock.nmi_pending = true;
                    sys.clock.nmi_trigger_pos = sys.clock.cycles + clocks;
                },
                &[500],
            );
            check_batch(
                0x8000,
                code,
                |cpu, sys| {
                    cpu.p &= !IRQ_DISABLE;
                    sys.clock.next_irq_timer = sys.clock.cycles + clocks;
                },
                &[500],
            );
        }
        check_batch(0x8000, code, |_, sys| sys.clock.v = 224, &[3000]);
    }
    // A masked, already asserted line must still wake WAI. Ordinary
    // status polls may batch, but cannot run past an NMI.
    for code in [&[0xcb, 0xdb][..], &[0xaf, 0x12, 0x42, 0, 0x10, 0xfa]] {
        check_batch(
            0x8000,
            code,
            |_, sys| {
                sys.clock.irq_line = true;
                sys.clock.nmi_pending = true;
                sys.clock.nmi_trigger_pos = sys.clock.cycles + 329;
            },
            &[210, 400],
        );
    }
    // Even a masked timer IRQ wakes WAI.
    check_batch(
        0x8000,
        &[0xcb, 0xdb],
        |_, sys| {
            sys.clock.next_irq_timer = sys.clock.cycles + 123;
        },
        &[500],
    );
}

#[cfg(not(feature = "trace"))]
#[test]
fn wait_shortcut_advances_only_complete_stable_iterations() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xad, 0x20, 0, 0xd0, 0xfb]);
    let start = sys.clock.absolute;
    cpu.skip_wait(&mut sys, 3 * 54 - 1);
    assert_eq!(sys.clock.absolute - start, 2 * 54);
    assert_eq!(cpu.a, 0xab55);
    assert_eq!(sys.open_bus, 0x55);
    // A write by HDMA at the previous event can break the loop.
    sys.wram[0x20] = 0;
    cpu.skip_wait(&mut sys, 200);
    assert_eq!(sys.clock.absolute - start, 2 * 54);
    assert_eq!(cpu.a, 0xab55);
    assert_eq!(sys.open_bus, 0x55);
}

// Stepping one clock at a time would poll twice between instructions, and
// see an NMI early if waking from WAI reaches it. Compare whole runs.
#[cfg(not(feature = "trace"))]
#[test]
fn masked_wait_loops_match_executing_them() {
    use super::wait::tests::EXECUTE_MASKED_WAIT;
    for (e, flags) in [(false, IRQ_DISABLE), (true, IRQ_DISABLE), (false, 0)] {
        for pc in [0x8000, 0x80_80fe, 0x8ffb, 0x8ffc] {
            for clocks in 300..400 {
                let run = |execute| {
                    EXECUTE_MASKED_WAIT.set(execute);
                    let (mut cpu, mut sys) = wait_machine(pc, &[0xcb, 0x80, 0xfd]);
                    cpu.e = e;
                    cpu.p = cpu.p & !IRQ_DISABLE | flags;
                    sys.clock.irq_line = true;
                    sys.clock.nmi_pending = true;
                    sys.clock.nmi_trigger_pos = sys.clock.cycles + clocks;
                    let mut states = Vec::new();
                    for budget in [43, 44, 45, 210, 400, 1500] {
                        cpu.run(&mut sys, budget);
                        states.push((
                            cpu.clone(),
                            sys.clock.clone(),
                            (sys.open_bus, sys.cpu_pc_base, sys.cpu_mem_speed),
                            (sys.slow_fetch, sys.rom_operands, sys.cpu_irq_changing),
                            sys.wram.clone(),
                        ));
                    }
                    states
                };
                let (fast, slow) = (run(false), run(true));
                EXECUTE_MASKED_WAIT.set(false);
                assert!(fast == slow, "{pc:x} e={e} flags={flags:02x} {clocks}");
            }
        }
    }
}

#[cfg(not(feature = "trace"))]
#[test]
fn masked_wait_shortcut_advances_complete_loops() {
    let (mut cpu, mut sys) = wait_machine(0x8000, &[0xcb, 0x80, 0xfd]);
    cpu.e = false;
    cpu.p |= IRQ_DISABLE;
    sys.clock.irq_line = true;
    let opcode = cpu.fetch_opcode(&mut sys);
    cpu.pc += 1;
    table::execute(&mut cpu, &mut sys, opcode);
    assert!(cpu.waiting_for_interrupt);
    let start = sys.clock.absolute;
    let period = 26 + 3 * sys.cpu_mem_speed as u64;
    cpu.skip_wait(&mut sys, 3 * period - 1);
    assert_eq!(sys.clock.absolute - start, 2 * period);
}

#[cfg(not(feature = "trace"))]
#[test]
fn wait_shortcut_rejects_io_crossings_and_other_branches() {
    for (pc, code) in [
        (0x8000, [0xad, 0x10, 0x42, 0xd0, 0xfb]),
        (0x8000, [0xad, 0x40, 0x21, 0xd0, 0xfb]),
        (0x8000, [0xad, 0xff, 0x1f, 0xd0, 0xfb]),
        (0x8ffb, [0xad, 0x10, 0, 0xd0, 0xfb]),
        (0x8000, [0xad, 0x10, 0, 0xd0, 0xfa]),
        (0x8000, [0xad, 0x10, 0, 0x50, 0xfb]),
        (0x8000, [0xce, 0x10, 0, 0xd0, 0xfb]),
    ] {
        let (mut cpu, mut sys) = wait_machine(pc, &code);
        cpu.e = false;
        cpu.p &= !MEMORY;
        let before = sys.clock.clone();
        cpu.skip_wait(&mut sys, 200);
        assert_eq!(sys.clock, before);
        assert_eq!(cpu.a, 0xabcd);
    }
}

#[test]
fn rom_prefetch_matches_window_reads_for_every_opcode() {
    let mut rom = [0; 0x8000];
    for opcode in 0..=255u8 {
        let start = usize::from(opcode) * 4;
        rom[start..start + 4].copy_from_slice(&[opcode, 0x7e, 0x01, 0x7f]);
    }
    let (_, mut cached) = machine_with(rom);
    let (_, mut plain) = machine_with(rom);
    for (emulation, flags) in [
        (true, MEMORY | INDEX),
        (false, CARRY),
        (false, CARRY | MEMORY),
        (false, CARRY | INDEX),
        (false, CARRY | MEMORY | INDEX),
    ] {
        for opcode in 0..=255u8 {
            let address = 0x808000 + u32::from(opcode) * 4;
            let execute = |sys: &mut System, prefetch: bool| {
                let mut cpu = Cpu::new();
                cpu.e = emulation;
                cpu.p = flags;
                cpu.set_pc_base(sys, address);
                let op = if prefetch {
                    cpu.fetch_opcode(sys)
                } else {
                    cpu.fetch_uncached(sys)
                };
                assert_eq!(op, opcode);
                cpu.pc += 1;
                sys.cpu_pc_base += 1;
                table::execute(&mut cpu, sys, op);
                cpu
            };
            assert_eq!(
                execute(&mut cached, true),
                execute(&mut plain, false),
                "opcode={opcode:02x} E={emulation} P={flags:02x}"
            );
            let bus = |sys: &System| {
                (
                    sys.open_bus,
                    sys.cpu_pc_base,
                    sys.cpu_pc_window,
                    sys.cpu_mem_speed,
                )
            };
            assert_eq!(
                (&cached.clock, bus(&cached)),
                (&plain.clock, bus(&plain)),
                "opcode={opcode:02x} E={emulation} P={flags:02x}"
            );
            if cached.wram != plain.wram {
                let offset = cached
                    .wram
                    .iter()
                    .zip(plain.wram.iter())
                    .position(|(a, b)| a != b)
                    .unwrap();
                assert_eq!(
                    cached.wram[offset], plain.wram[offset],
                    "opcode={opcode:02x} E={emulation} P={flags:02x} WRAM+{offset:05x}"
                );
            }
        }
    }
}

#[test]
fn instruction_lengths_follow_memory_and_index_widths() {
    // Independent narrow lengths in opcode order, one row per high nibble.
    let narrow = [
        b"2222222212113334",
        b"2222222213113334",
        b"3242222212113334",
        b"2222222213113334",
        b"1222322212113334",
        b"2222322213114334",
        b"1232222212113334",
        b"2222222213113334",
        b"2232222212113334",
        b"2222222213113334",
        b"2222222212113334",
        b"2222222213113334",
        b"2222222212113334",
        b"2222222213113334",
        b"2222222212113334",
        b"2222322213113334",
    ];
    let mut cpu = Cpu::new();
    for flags in [0, INDEX, MEMORY, INDEX | MEMORY] {
        cpu.e = false;
        cpu.p = flags;
        for opcode in 0u8..=255 {
            let length = narrow[usize::from(opcode >> 4)][usize::from(opcode & 15)] - b'0';
            let extra = match opcode {
                0x09 | 0x29 | 0x49 | 0x69 | 0x89 | 0xa9 | 0xc9 | 0xe9 => flags & MEMORY == 0,
                0xa0 | 0xa2 | 0xc0 | 0xe0 => flags & INDEX == 0,
                _ => false,
            };
            assert_eq!(
                table::op_length(opcode, &cpu),
                length + u8::from(extra),
                "opcode={opcode:02x} P={flags:02x}"
            );
        }
    }
}

#[test]
fn immediate_fetch_uses_live_width_at_bank_boundary() {
    // At $fffd a two-byte instruction fits; a three-byte instruction
    // advances the PC into the wrapped window and must use timed reads.
    let (mut cpu, mut sys) = machine();
    for (emulation, flags, wide_a, wide_index) in [
        (true, MEMORY | INDEX, false, false),
        (false, MEMORY | INDEX, false, false),
        (false, MEMORY, false, true),
        (false, INDEX, true, false),
        (false, 0, true, true),
    ] {
        cpu.e = emulation;
        cpu.p = flags;
        for (opcode, wide) in [(0xa9, wide_a), (0xa2, wide_index)] {
            cpu.set_pc_base(&mut sys, 0x7e_fffd);
            cpu.a = 0;
            cpu.x = 0;
            sys.wram[0xfffd..=0xffff].copy_from_slice(&[opcode, 0x34, 0x12]);
            let start = sys.clock.absolute;
            let before = sys.clock.cycles;
            assert_eq!(cpu.fetch_opcode(&mut sys), opcode);
            assert_eq!(
                sys.slow_fetch, wide,
                "opcode={opcode:02x} E={emulation} P={flags:02x}"
            );
            assert_eq!(sys.clock.cycles, before + sys.cpu_mem_speed);
            cpu.pc += 1;
            sys.cpu_pc_base += 1;
            table::execute(&mut cpu, &mut sys, opcode);
            let value = if opcode == 0xa9 { cpu.a } else { cpu.x };
            assert_eq!(value, if wide { 0x1234 } else { 0x34 });
            assert_eq!(sys.open_bus, if wide { 0x12 } else { 0x34 });
            assert_eq!(cpu.pc, if wide { 0 } else { 0xffff });
            let accesses = if wide { 3 } else { 2 };
            assert_eq!(
                sys.clock.absolute - start,
                accesses * crate::bus::SLOW as u64
            );
        }
    }
}

#[test]
fn windowed_opcode_checks_length_only_near_mapping_boundaries() {
    // At $7e:fffc, only a four-byte instruction needs to look ahead
    // into the wrapped bank. Opcode timing is deferred in either case.
    let (mut cpu, mut sys) = machine();
    for (opcode, length) in [(0xea, 1), (0x80, 2), (0xad, 3), (0x5c, 4)] {
        for offset in 0xfffb..=0xffffu32 {
            cpu.set_pc_base(&mut sys, 0x7e_0000 | offset);
            sys.wram[offset as usize] = opcode;
            sys.clock.cycles = sys.clock.next_event - 1;
            let event = sys.clock.event;
            assert_eq!(cpu.fetch_opcode(&mut sys), opcode);
            assert_eq!(sys.slow_fetch, offset + length >= 0x10000);
            assert_eq!(
                sys.clock.cycles,
                sys.clock.next_event - 1 + sys.cpu_mem_speed
            );
            assert_eq!(sys.clock.event, event);
        }
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_headroom_precedes_fetch_and_stops_before_the_deadline() {
    for (budget, until_event, bucket) in [
        (512, 1, "blocked"),
        (1, 513, "1-47"),
        (512, 48, "1-47"),
        (48, 513, "48-95"),
        (512, 96, "48-95"),
        (96, 513, "96-255"),
        (512, 256, "96-255"),
        (256, 513, "256plus"),
    ] {
        let (mut cpu, mut sys) = wait_machine(0x8000, &[0xdb]); // STP
        sys.clock.next_event = sys.clock.cycles + until_event;
        sys.slow_fetch = true; // Previous instruction, not a scheduler constraint.
        crate::profile::reset();
        cpu.run(&mut sys, budget);
        let counts = crate::profile::take_summary();
        assert_eq!(counts[format!("dist.cpu.headroom.{bucket}").as_str()], 1);
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_the_same_guest_work_with_and_without_batches() {
    for (code, budget, instructions, dispatches) in [
        (&[0x18, 0x8a, 0x69, 1, 0xaa][..], 58, 4, 1),
        (&[0xcd, 0x20, 0, 0xd0, 0xfb], 216, 8, 2),
        (&[0xa5, 0x20, 0xc9, 0x80, 0x90, 0xfa], 186, 9, 3),
        (&[0xe2, MEMORY, 0xad, 0x35, 1, 0x10, 0xf9], 228, 9, 3),
        (&[0xcb], 140, 10, 1),
    ] {
        let run = |single| {
            let (mut cpu, mut sys) = wait_machine(0x8000, code);
            let start = sys.clock.absolute;
            crate::profile::reset();
            while sys.clock.absolute - start < budget {
                cpu.run(&mut sys, if single { 1 } else { budget });
            }
            crate::profile::take()
        };
        let mut counts = run(false);
        assert_eq!(counts["cpu.instructions"], instructions);
        assert_eq!(counts["scheduler.master_clocks"], budget);
        assert_eq!(
            counts["cpu.data_read_bytes"],
            counts["cpu.opcode.cd"] + counts["cpu.opcode.a5"] + counts["cpu.opcode.ad"]
        );
        let mut single = run(true);
        // Dispatch headroom and the activity split depend on the interpreter budget.
        let edges = counts["cpu.opcode.d0"] + counts["cpu.opcode.90"] + counts["cpu.opcode.10"];
        for (map, batched) in [
            (&mut counts, !cfg!(feature = "trace")),
            (&mut single, false),
        ] {
            let samples: u64 = map
                .iter()
                .filter(|(name, _)| name.starts_with("dist.cpu.headroom."))
                .map(|(_, count)| count)
                .sum();
            assert_eq!(samples, if batched { dispatches } else { instructions });
            map.retain(|name, _| !name.starts_with("dist.cpu.headroom."));
            let folded = map.remove("dist.cpu.backedge_activity.folded").unwrap();
            let executed = map.remove("dist.cpu.backedge_activity.executed").unwrap();
            assert_eq!(executed + folded, edges);
            assert_eq!(folded, if batched { edges.saturating_sub(1) } else { 0 });
            assert_eq!(map["dist.cpu.backedge_target.wram"], edges);
            assert_eq!(
                map["dist.cpu.backedge_pattern.compare"],
                map["cpu.opcode.cd"]
            );
            assert_eq!(
                map["dist.cpu.backedge_pattern.threshold"],
                map["cpu.opcode.90"]
            );
        }
        assert_eq!(counts, single);
    }
}

#[cfg(feature = "profile")]
#[test]
fn backedge_sources_respect_long_banks_and_index_compares() {
    for (code, target) in [
        (&[0xaf, 0x12, 0x42, 0x80, 0x50, 0xfa][..], "hvbjoy"),
        (&[0xcf, 0x12, 0x42, 0x7e, 0x50, 0xfa], "wram"),
        (&[0xec, 0x40, 0x21, 0x50, 0xfb], "apu"),
    ] {
        let (mut cpu, mut sys) = wait_machine(0x8000, code);
        crate::profile::reset();
        cpu.run(&mut sys, 1);
        cpu.run(&mut sys, 1);
        let counts = crate::profile::take_summary();
        let key = format!("dist.cpu.backedge_target.{target}");
        assert_eq!(counts[key.as_str()], 1);
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_cpu_backedges_exclude_unconditional_and_fallthrough() {
    for (code, edges, apu) in [
        (&[0xad, 0x7f, 0x21, 0x50, 0xfb][..], 1, 1), // LDA port mirror; BVC
        (&[0xea, 0x50, 0xfd], 1, 0),                 // NOP; BVC
        (&[0xea, 0x70, 0xfd], 0, 0),                 // BVS not taken
        (&[0xea, 0x80, 0xfd], 0, 0),                 // BRA
        (&[0xea, 0x50, 1], 0, 0),                    // forward BVC
    ] {
        let (mut cpu, mut sys) = wait_machine(0x8000, code);
        crate::profile::reset();
        cpu.run(&mut sys, 1);
        cpu.run(&mut sys, 1);
        let counts = crate::profile::take_summary();
        assert_eq!(counts["dist.cpu.backedge_activity.executed"], edges);
        assert_eq!(counts["dist.cpu.backedge_pattern.load"], apu);
        assert_eq!(counts["dist.cpu.backedge_target.apu"], apu);
        assert_eq!(counts["dist.cpu.backedge_pattern.other"], edges - apu);
        assert_eq!(counts["dist.cpu.backedge_target.other"], edges - apu);
    }
}
