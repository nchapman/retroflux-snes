//! CPU-visible register behavior at bus and scheduler boundaries.

use crate::bus::Wrap;
use crate::cart::Cartridge;
use crate::clock::{H_MAX, NO_IRQ};
use crate::cpu::Cpu;
use crate::system::System;

fn machine() -> System {
    let mut sys = System::new(Cartridge::load(&[0; 0x8000]).unwrap());
    sys.power_on();
    sys
}

// Stop at each event so the refresh stall counts toward the target clock.
fn advance_to(sys: &mut System, h: i32) {
    while sys.clock.next_event < h {
        sys.tick(sys.clock.next_event - sys.clock.cycles);
    }
    assert!(sys.clock.cycles <= h);
    sys.tick(h - sys.clock.cycles);
}

#[test]
fn divide_and_multiply_share_only_the_remainder_registers() {
    let mut sys = machine();
    sys.write_word(0xabcd, 0x4204, Wrap::Bank);
    sys.write(0x10, 0x4206);
    sys.tick(16 * 8);
    assert_eq!(sys.read_word(0x4214, Wrap::Bank), 0xabc);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 0xd);

    sys.write_word(0xfeff, 0x4202, Wrap::Bank);
    sys.tick(8 * 8);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 254 * 255);
    assert_eq!(sys.read_word(0x4214, Wrap::Bank), 0xabc);

    sys.write(0, 0x4206);
    sys.tick(16 * 8);
    assert_eq!(sys.read_word(0x4214, Wrap::Bank), 0xffff);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 0xabcd);
}

#[test]
fn cpu_stores_cannot_replace_read_only_math_results() {
    let mut sys = machine();
    sys.write_word(0x1012, 0x4202, Wrap::Bank);
    sys.tick(8 * 8);
    sys.write(0xff, 0x4216);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 0x0120);
}

#[test]
fn multiplier_samples_the_other_operand_on_the_trigger_write() {
    let mut sys = machine();
    sys.write(7, 0x4202);
    sys.write_word_high_first(0x0309, 0x4202, Wrap::Bank);
    sys.tick(8 * 8);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 21);
    sys.write(3, 0x4203);
    sys.tick(8 * 8);
    assert_eq!(sys.read_word(0x4216, Wrap::Bank), 27);
}

#[test]
fn vertical_irq_on_the_current_line_is_not_postponed_by_repeated_writes() {
    let mut sys = machine();
    let mut cpu = Cpu::new();
    cpu.power_on(&mut sys);
    sys.clock.v = 257;
    sys.write_word(0xff01, 0x4209, Wrap::Bank); // Only bit zero of VTIMEH counts.
    sys.poke(0x20, 0x4200);
    sys.tick(9);
    sys.poke(0x20, 0x4200);
    sys.poke(1, 0x4209);
    sys.open_bus = 0xb5;
    assert_eq!(sys.peek(0x4211), 0x35);
    sys.tick(1);
    assert_eq!(sys.peek(0x4211), 0xb5);
    assert_eq!(sys.peek(0x4211), 0x35);
    // The next field has one short scanline before V=257.
    assert_eq!(sys.clock.next_irq_timer, 262 * H_MAX - 4 + 10);

    sys.write(0xff, 0x4209); // V=511 cannot match this field.
    assert_eq!(sys.clock.next_irq_timer, NO_IRQ);
    sys.poke(1, 0x4209);
    sys.tick(10);
    cpu.run(&mut sys, 0); // Masked IRQ remains asserted until acknowledged or disabled.
    assert!(sys.clock.irq_line);
    sys.poke(0, 0x4200);
    assert_eq!(sys.peek(0x4211), 0x35);
    assert_eq!(sys.clock.next_irq_timer, NO_IRQ);
}

#[test]
fn horizontal_irq_accounts_for_both_long_dots_and_repeats_next_line() {
    let mut sys = machine();
    sys.write_word(0xff47, 0x4207, Wrap::Bank); // H=327
    sys.write(0x10, 0x4200);
    advance_to(&mut sys, 1325);
    assert_eq!(sys.peek(0x4211), 0);
    sys.tick(1);
    assert_eq!(sys.peek(0x4211), 0x80);
    advance_to(&mut sys, H_MAX);
    advance_to(&mut sys, 1326);
    assert_eq!(sys.peek(0x4211), 0x80);
}

#[test]
fn combined_timer_tracks_the_short_line_then_rearms_in_the_next_field() {
    let mut sys = machine();
    sys.clock.v = 261;
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.peek(0x213f) & 0x80, 0x80);
    sys.clock.v = 239;
    sys.write_word(80, 0x4207, Wrap::Bank);
    sys.write_word(240, 0x4209, Wrap::Bank);
    sys.write(0x30, 0x4200);
    assert_eq!(sys.clock.next_irq_timer, H_MAX + 330);
    sys.write(241, 0x4209);
    assert_eq!(sys.clock.next_irq_timer, H_MAX + 1360 + 334);
    advance_to(&mut sys, H_MAX);
    advance_to(&mut sys, 1360);
    assert_eq!(sys.clock.v, 241);
    advance_to(&mut sys, 333);
    assert_eq!(sys.peek(0x4211), 0);
    sys.tick(1);
    assert_eq!(sys.peek(0x4211), 0x80);
    assert_eq!(sys.clock.next_irq_timer, 262 * H_MAX + 334);
}

#[test]
fn enabling_nmi_during_vblank_requires_an_unacknowledged_rising_edge() {
    let mut sys = machine();
    let mut cpu = Cpu::new();
    cpu.power_on(&mut sys);
    sys.clock.v = 224;
    advance_to(&mut sys, H_MAX);
    assert!(!sys.clock.nmi_pending);
    sys.write(0x80, 0x4200);
    cpu.run(&mut sys, 0);
    assert!(sys.clock.nmi_pending);
    sys.tick(5);
    cpu.run(&mut sys, 0);
    assert_eq!(cpu.sp, 0x1ff);
    sys.tick(1);
    cpu.run(&mut sys, 0);
    assert_eq!(cpu.sp, 0x1fc);
    sys.write(0x81, 0x4200); // No new edge.
    cpu.run(&mut sys, 0);
    assert!(!sys.clock.nmi_pending);
    sys.open_bus = 0xff;
    assert_eq!(sys.read(0x4210), 0xf2);
    assert_eq!(sys.read(0x4210), 0x72);
    sys.write(0, 0x4200);
    sys.write(0x80, 0x4200);
    cpu.run(&mut sys, 0);
    assert!(!sys.clock.nmi_pending);
}

#[test]
fn overscan_auto_poll_updates_both_words_during_the_busy_window() {
    let mut sys = machine();
    sys.joypad.buttons = [0x4240, 0x1090];
    sys.write(4, 0x2133);
    sys.write(1, 0x4200);
    sys.clock.v = 239;
    sys.open_bus = 0xff;
    advance_to(&mut sys, 1095);
    assert_eq!(sys.peek(0x4212), 0x3e);
    sys.tick(1);
    assert_eq!(sys.peek(0x4212), 0x7e);
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.peek(0x4212), 0xff);
    sys.tick(4);
    assert_eq!(sys.peek(0x4212), 0xbf);
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.read_word(0x4218, Wrap::Bank), 0);
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.read_word(0x4218, Wrap::Bank), 0x4240);
    assert_eq!(sys.read_word(0x421a, Wrap::Bank), 0x1090);
    assert_eq!(sys.read_word(0x421c, Wrap::Bank), 0);
    assert_eq!(sys.read_word(0x421e, Wrap::Bank), 0);
    assert_eq!(sys.peek(0x4212), 0xbf);
    advance_to(&mut sys, H_MAX);
    sys.tick(4);
    assert_eq!(sys.peek(0x4212), 0xbe);

    // Auto-poll consumed both serial streams. A new strobe restarts them.
    sys.open_bus = 0xa3;
    assert_eq!(sys.read(0x4016), 0xa1);
    assert_eq!(sys.read(0x4017), 0xbd);
    sys.write(1, 0x4016);
    sys.write(0, 0x4016);
    assert_eq!(sys.read(0x4016), 0xa0);
    assert_eq!(sys.read(0x4016), 0xa1);
    assert_eq!(sys.read(0x4017), 0xbc);
}

#[test]
fn wrio_falling_edge_captures_both_counters_and_gates_software_latching() {
    let mut sys = machine();
    sys.clock.v = 259;
    advance_to(&mut sys, 1312);
    sys.write(0x25, 0x4201);
    assert_eq!(sys.read(0x4213), 0x25);
    assert_eq!(sys.read(0x213f) & 0x40, 0x40);
    sys.read(0x2137);
    assert_eq!(sys.read(0x213f) & 0x40, 0);
    assert_eq!(sys.read(0x213c), 71); // Dot 327, after both long dots.
    assert_eq!(sys.read(0x213c) & 1, 1);
    assert_eq!(sys.read(0x213d), 3);
    assert_eq!(sys.read(0x213d) & 1, 1);
    assert_eq!(sys.clock.v, 260);
    sys.write(0x80, 0x4201);
    advance_to(&mut sys, 100);
    sys.peek(0x2137);
    assert_eq!(sys.peek(0x213f) & 0x40, 0x40);
    assert_eq!(sys.peek(0x213c), 25);
    assert_eq!(sys.peek(0x213d), 4);
}

#[test]
fn wram_port_wraps_in_both_directions_of_transfer_and_aliases_low_ram() {
    let mut sys = machine();
    sys.write_word(0xffff, 0x2181, Wrap::Bank);
    sys.write(0xff, 0x2183);
    sys.write(0xab, 0x2180);
    sys.write(0xcd, 0x2180);
    assert_eq!(sys.read(0x7f_ffff), 0xab);
    assert_eq!(sys.read(0x80_0000), 0xcd);
    sys.write(1, 0x2183);
    sys.write_word(0xffff, 0x2181, Wrap::Bank);
    assert_eq!(sys.read(0x2180), 0xab);
    assert_eq!(sys.read(0x2180), 0xcd);
    sys.write(0xef, 0x2180);
    assert_eq!(sys.read(0x7e_0001), 0xef);
}

#[test]
fn memsel_changes_fetch_time_only_in_fast_rom_banks() {
    let mut sys = machine();
    sys.cpu_pc_base = 0x80_8000;
    for (setting, clocks) in [(1, 6), (0xfe, 8)] {
        sys.write(setting, 0x420d);
        let start = sys.clock.absolute;
        sys.fetch_byte(0x80_8000);
        assert_eq!(sys.clock.absolute - start, clocks);
        sys.read(0x00_8000);
        assert_eq!(sys.clock.absolute - start, clocks + 8);
    }
}

#[test]
fn horizontal_compare_already_passed_moves_to_the_short_scanline() {
    let mut sys = machine();
    sys.clock.v = 261;
    advance_to(&mut sys, H_MAX);
    sys.clock.v = 239;
    advance_to(&mut sys, 402); // Past dot 100 but before its IRQ delay expires.
    sys.poke(100, 0x4207);
    sys.poke(0, 0x4208);
    sys.poke(0x10, 0x4200);
    advance_to(&mut sys, 414);
    assert_eq!(sys.peek(0x4211), 0);
    advance_to(&mut sys, H_MAX);
    advance_to(&mut sys, 409);
    assert_eq!(sys.peek(0x4211), 0);
    sys.tick(1);
    assert_eq!(sys.peek(0x4211), 0x80);
}

#[test]
fn interlace_keeps_line_240_full_length_and_adds_a_line_every_other_field() {
    let mut sys = machine();
    sys.write(5, 0x2105);
    sys.write(1, 0x2133);
    sys.clock.v = 261;
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.peek(0x213f) & 0x80, 0x80);
    sys.clock.v = 239;
    sys.write_word(241, 0x4209, Wrap::Bank);
    sys.write(0x20, 0x4200);
    advance_to(&mut sys, H_MAX);
    advance_to(&mut sys, 1360);
    assert_eq!(sys.clock.v, 240);
    advance_to(&mut sys, H_MAX);
    sys.tick(10);
    assert_eq!(sys.peek(0x4211), 0x80);
    sys.write(0, 0x4200);
    sys.clock.v = 261;
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.peek(0x213f) & 0x80, 0);
    sys.clock.v = 261;
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.clock.v, 262);
    advance_to(&mut sys, H_MAX);
    assert_eq!(sys.clock.v, 0);
}

#[test]
fn vblank_restores_rotated_oam_address_unless_forced_blank_is_active() {
    for blank in [false, true] {
        let mut sys = machine();
        sys.write(if blank { 0x80 } else { 0x0f }, 0x2100);
        sys.write_word(0x8006, 0x2102, Wrap::Bank);
        for byte in [1, 2, 3, 4, 5] {
            sys.write(byte, 0x2104);
        }
        assert_eq!(sys.ppu.first_sprite, 4);
        sys.clock.v = 224;
        advance_to(&mut sys, H_MAX);
        assert_eq!(sys.ppu.first_sprite, if blank { 4 } else { 3 });
        assert_eq!(sys.ppu.oam_flip, u8::from(blank));
        assert_eq!(sys.read(0x2138), if blank { 0 } else { 1 });
    }
}

#[test]
fn soft_reset_reenables_beam_latching_and_resets_timer_compares() {
    let mut sys = machine();
    sys.write(0, 0x4201);
    sys.write_word(0, 0x4207, Wrap::Bank);
    sys.write_word(0, 0x4209, Wrap::Bank);
    sys.soft_reset();
    assert_eq!(sys.read(0x4213), 0xff);
    sys.read(0x2137);
    assert_eq!(sys.read(0x213f) & 0x40, 0x40);
    sys.write(0x20, 0x4200);
    assert_eq!(sys.clock.next_irq_timer, NO_IRQ); // V=511 is outside the field.
    sys.write(0x10, 0x4200);
    assert_eq!(sys.clock.next_irq_timer, 511 * 4 + 4 + 14);
}
