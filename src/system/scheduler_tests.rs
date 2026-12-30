//! Bus-visible transfers and deadlines, driven by the scanline scheduler.

use super::{Cartridge, System};
use crate::bus::Wrap;
use crate::clock::{H_MAX, HDMA_INIT, HDMA_START};

fn machine() -> System {
    let mut sys = System::new(Cartridge::load(&[0; 0x8000]).unwrap());
    sys.power_on();
    sys
}

fn advance_to(sys: &mut System, h: i32) {
    while sys.clock.next_event < h {
        sys.tick(sys.clock.next_event - sys.clock.cycles);
    }
    assert!(sys.clock.cycles <= h);
    sys.tick(h - sys.clock.cycles);
}

fn at_hdma_init(control: u8, table: &[u8]) -> System {
    let mut sys = machine();
    for _ in 0..225 {
        advance_to(&mut sys, H_MAX);
    }
    sys.wram[0x1000..0x1000 + table.len()].copy_from_slice(table);
    sys.poke(control, 0x4300);
    sys.poke(0x18, 0x4301);
    sys.poke(0, 0x4302);
    sys.poke(0x10, 0x4303);
    sys.poke(0x7e, 0x4304);
    sys.poke(0x7f, 0x4307);
    sys.poke(1, 0x420c);
    for _ in 225..sys.clock.v_max {
        advance_to(&mut sys, H_MAX);
    }
    sys.tick(HDMA_INIT);
    assert_eq!(sys.clock.v, 0);
    sys
}

#[test]
fn indirect_mode_five_transfers_two_pairs_per_line_across_bank_wrap() {
    let mut sys = at_hdma_init(0x45, &[0x82, 0xfe, 0xff, 0]);
    sys.poke(0x80, 0x2100); // Force blank for VRAM access.
    sys.poke(0x80, 0x2115); // Advance VRAM after the high byte.
    sys.wram[0x1fffe..].copy_from_slice(&[1, 2]);
    sys.wram[0x10000..0x10006].copy_from_slice(&[3, 4, 5, 6, 7, 8]);
    advance_to(&mut sys, HDMA_START);
    assert_eq!(&sys.ppu.vram[..4], &[1, 2, 3, 4]);
    assert_eq!(sys.clock.cycles, HDMA_START + 18 + 4 * 8 + 8);
    assert_eq!(sys.peek(0x4305), 2);
    assert_eq!(sys.peek(0x4306), 0);
    assert_eq!(sys.peek(0x430a), 0x81);
    advance_to(&mut sys, H_MAX);
    advance_to(&mut sys, HDMA_START);
    assert_eq!(&sys.ppu.vram[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(sys.dma.hdma_channels, 0);
}

// CPU synchronization, channel setup and three bytes.
const DMA_LEAD: i32 = 18 + 8 + 3 * 8;

fn program_dma(sys: &mut System, base: u32, control: u8, port: u8) {
    // Six bytes at $7E:2000. The first three fit before the deadline.
    for (offset, value) in [control, port, 0, 0x20, 0x7e, 6, 0].into_iter().enumerate() {
        sys.poke(value, base + offset as u32);
    }
}

#[test]
fn hblank_hdma_interrupts_only_the_shared_channel_and_preserves_timer_irq() {
    for channel in [0, 1] {
        let mut sys = at_hdma_init(0, &[1, 0xab, 0]);
        sys.poke(0x80, 0x2100);
        sys.poke(0, 0x2115); // Step on low-byte writes from both channels.
        sys.wram[0x2000..0x2006].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let base = 0x4300 + channel * 16;
        program_dma(&mut sys, base, 0, 0x18);
        sys.poke(19, 0x4207);
        sys.poke(1, 0x4208); // H=275: IRQ becomes due during HDMA.
        sys.poke(0x10, 0x4200);
        advance_to(&mut sys, HDMA_START - DMA_LEAD);
        assert_eq!(sys.peek(0x4212) & 0x40, 0);
        assert_eq!(sys.peek(0x4211) & 0x80, 0);
        sys.write(1 << channel, 0x420b);
        assert_eq!(sys.peek(0x4212) & 0x40, 0x40);
        assert_eq!(sys.peek(0x4211) & 0x80, 0x80);
        assert_eq!(sys.peek(0x4211) & 0x80, 0);
        assert_eq!(sys.peek(0x4308), 3); // Table terminator consumed.
        let moved = if channel == 0 { 3 } else { 6 };
        assert_eq!(sys.peek(base + 2), moved);
        assert_eq!(sys.peek(base + 5), 6 - moved);
        let words: Vec<_> = sys.ppu.vram[..14].iter().step_by(2).copied().collect();
        if channel == 0 {
            assert_eq!(words, [1, 2, 3, 0xab, 0, 0, 0]);
        } else {
            assert_eq!(words, [1, 2, 3, 0xab, 4, 5, 6]);
        }
    }
}

#[test]
fn reverse_dma_latches_the_new_scanline_and_defers_nmi_until_bus_release() {
    let mut sys = machine();
    let mut cpu = crate::cpu::Cpu::new();
    cpu.power_on(&mut sys);
    cpu.jump_in_bank(&mut sys, 0x8123);
    sys.poke(0x80, 0x4200);
    program_dma(&mut sys, 0x4300, 0x80, 0x37); // Read SLHV every byte.
    for _ in 0..224 {
        advance_to(&mut sys, H_MAX);
    }
    advance_to(&mut sys, H_MAX - DMA_LEAD);
    sys.write(1, 0x420b);
    assert!(sys.clock.frame_end);
    assert_eq!((sys.clock.v, sys.clock.cycles), (225, 30));
    // Last read was at clock 16, before the final byte and CPU write charges.
    assert_eq!(sys.peek(0x213c), 4);
    assert_eq!(sys.peek(0x213d), 225);
    assert_eq!(sys.peek(0x213f) & 0x40, 0x40);
    assert_eq!(sys.peek(0x213f) & 0x40, 0);
    assert_eq!(sys.peek(0x4210) & 0x80, 0x80);
    assert_eq!(sys.peek(0x4210) & 0x80, 0);

    // Acknowledging RDNMI does not cancel entry 24 clocks after DMA.
    sys.tick(17);
    cpu.run(&mut sys, 0);
    assert_eq!(cpu.sp, 0x1ff);
    sys.tick(1);
    cpu.run(&mut sys, 0);
    assert_eq!(cpu.sp, 0x1fc);
    assert_eq!(&sys.wram[0x1fe..=0x1ff], &[0x23, 0x81]);
    assert!(!sys.clock.nmi_pending);
}

fn sa1_machine() -> System {
    let mut rom = vec![0; 0x8000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 8]);
    rom[0x7ffd] = 0x80;
    let mut sys = System::new(Cartridge::load(&rom).unwrap());
    sys.power_on();
    sys.poke(0x80, 0x2226); // Let the main CPU write BW-RAM.
    sys
}

#[test]
fn sa1_memory_words_land_whole_before_events_but_ports_go_byte_by_byte() {
    // HDMA setup falls due between the bytes and reads the high byte as
    // its line count.
    for (address, lines) in [
        (0x3000, 0xbb),    // I-RAM
        (0x6000, 0xbb),    // BW-RAM window
        (0x40_2200, 0xbb), // linear BW-RAM, not a port
        (0x2400, 0x24),    // register space, still at its power-on value
    ] {
        for high_first in [false, true] {
            let mut sys = sa1_machine();
            for _ in 0..sys.clock.v_max {
                advance_to(&mut sys, H_MAX);
            }
            sys.poke(0x18, 0x4301);
            sys.poke(address as u8 + 1, 0x4302);
            sys.poke((address >> 8) as u8, 0x4303);
            sys.poke((address >> 16) as u8, 0x4304);
            sys.poke(1, 0x420c);
            sys.tick(HDMA_INIT - 6 - sys.clock.cycles);
            if high_first {
                sys.write_word_high_first(0xbbaa, address, Wrap::Bank);
            } else {
                sys.write_word(0xbbaa, address, Wrap::Bank);
            }
            let lines = if high_first { 0xbb } else { lines };
            assert_eq!(sys.peek(0x430a), lines, "{address:06x} {high_first}");
            assert_eq!(sys.read_word(address, Wrap::Bank), 0xbbaa);
        }
    }
}

#[test]
fn sa1_memory_word_reads_reach_the_scanline_end_in_one_step() {
    // The sound clock samples the overshoot at every scanline end.
    for (address, access) in [(0x3000, 12), (0x6000, 16), (0x40_0000, 16)] {
        let mut read = sa1_machine();
        let mut whole = sa1_machine();
        for _ in 0..64 {
            for sys in [&mut read, &mut whole] {
                advance_to(sys, H_MAX - access / 2);
            }
            read.read_word(address, Wrap::Bank);
            whole.tick(access);
            assert_eq!(read.clock, whole.clock);
            assert_eq!(read.apu.bus.now, whole.apu.bus.now, "{address:06x}");
        }
    }
}

#[test]
fn a_title_can_move_the_point_where_lines_sample_their_registers() {
    for (title, sample) in [(&b"NHL '94"[..], 32), (b"DESERT FIGHTER", 128), (b"", 512)] {
        let mut rom = vec![0; 0x8000];
        rom[0x7fc0..0x7fd6].fill(b' ');
        rom[0x7fc0..0x7fc0 + title.len()].copy_from_slice(title);
        rom[0x7ffd] = 0x80;
        let mut sys = System::new(Cartridge::load(&rom).unwrap());
        sys.power_on();
        for reset in [false, true] {
            if reset {
                sys.soft_reset();
            }
            sys.tick(0); // Reset can leave the first render already due.
            // Scroll once just before the sample and once just after it.
            advance_to(&mut sys, H_MAX);
            sys.tick(sample - 1 - sys.clock.cycles);
            sys.ppu.bg[0].h_offset = 5;
            sys.tick(1);
            sys.ppu.bg[0].h_offset = 9;
            advance_to(&mut sys, H_MAX);
            assert_eq!(sys.ppu.line_data[0].bg[0].h_offset, 5, "{sample} {reset}");
        }
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_transferred_bytes_when_hdma_aborts_dma() {
    let mut sys = at_hdma_init(0, &[1, 0xab, 0]);
    program_dma(&mut sys, 0x4300, 0, 0x18);
    advance_to(&mut sys, HDMA_START - DMA_LEAD);
    let start = sys.clock.absolute;
    crate::profile::reset();
    sys.write(1, 0x420b);
    advance_to(&mut sys, H_MAX);
    let counts = crate::profile::take();
    assert_eq!(counts["dma.transfers"], 1);
    assert_eq!(counts["dma.bytes"], 3);
    assert_eq!(counts["hdma.transfers"], 1);
    assert_eq!(counts["hdma.bytes"], 1);
    assert_eq!(counts["cpu.data_write_bytes"], 1);
    assert_eq!(counts["cpu.data_read_bytes"], 0);
    assert_eq!(
        counts["scheduler.master_clocks"],
        sys.clock.absolute - start
    );
    assert_eq!(counts["ppu.lines"], 1);
    assert!(counts["scheduler.events"] >= 2);
    assert!(counts["spc700.cycles"] > 0);
    assert_eq!(counts["spc700.instructions"], 0); // Boot service.
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_split_words_once_and_excludes_fetches() {
    let mut sys = machine();
    crate::profile::reset();
    sys.write_word(123, 0xfff, Wrap::Bank);
    sys.write_word_high_first(321, 0x20, Wrap::Bank);
    sys.read_word(0xfff, Wrap::Bank);
    sys.read_instruction_word(0xfff, Wrap::Bank);
    sys.read_instruction(0x20);
    let counts = crate::profile::take();
    assert_eq!(counts["cpu.data_write_bytes"], 4);
    assert_eq!(counts["cpu.data_read_bytes"], 2);
}
