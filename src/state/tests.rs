//! Exercise structural checks with valid checksums below the SDK boundary.
use super::*;
use crate::{Core, Emulator};
use retroflux_sdk::{Content, Load};

fn machine() -> Core {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0x80, 0xfe]); // BRA -2
    rom[0x7fd5] = 0x20;
    rom[0x7ffd] = 0x80;
    Load::content(Content::Bytes(&rom)).build::<Core>().unwrap()
}

fn capture(core: &Core) -> Vec<u8> {
    let mut bytes = vec![0; core.state_bytes()];
    core.serialize(&mut bytes).unwrap();
    bytes
}

#[test]
fn checksum_is_not_a_substitute_for_decoding_and_validation() {
    let mut live = machine();
    live.system.run_frame(&mut live.cpu);
    live.system.drain_audio(|_| ());
    live.system.wram[0] = 0x42;
    live.system.ppu.vram[0] = 0x81;
    let before = capture(&live);
    let mut reject = |bytes: &[u8]| {
        assert!(live.unserialize(bytes).is_err());
        assert!(before == capture(&live));
    };
    for offset in [HEADER - 1, HEADER + Cpu::SIZE - 1, HEADER + Cpu::SIZE + 12] {
        let mut bad = before.clone();
        let (payload, checksum) = bad.split_at_mut(before.len() - DIGEST);
        payload[offset] = 0xff; // noncanonical bool or unknown scheduler tag
        checksum.copy_from_slice(blake3::hash(payload).as_bytes());
        reject(&bad);
    }
    // Each candidate starts at power-on, so any partial installation would
    // change the live registers, absolute clock and the rendered picture.
    let corruptions: &[fn(&mut System)] = &[
        |s| s.clock.absolute = u64::MAX,
        |s| s.clock.v = s.clock.v_max,
        |s| s.clock.next_event = i32::MAX,
        |s| s.clock.cycles = -1,
        |s| s.clock.cycles = 0, // waiting for Render before HDMA initialization
        |s| s.cpu_pc_window = Some(PcWindow::Rom(0x40_0000)),
        |s| s.cpu_mem_speed = 0,
        |s| s.dma.channels[7].mode = 8,
        |s| s.ppu.vma.shift = 64,
        |s| s.ppu.saved_oam_addr = 0x200,
        |s| s.ppu.current_line = 255,
        |s| s.ppu.bg[0].size = 2,
        |s| s.apu.smp.clock = i64::MIN,
        |s| s.apu.bus.dsp_clock = u32::MAX,
    ];
    for corrupt in corruptions {
        let mut bad = machine();
        corrupt(&mut bad.system);
        reject(&capture(&bad));
    }
}

#[test]
fn fixed_width_writes_and_v2_layout() {
    let core = machine();
    let size = core.state_bytes();
    for len in [0, size - 1, size + 1] {
        let mut out = vec![0x5a; len];
        assert!(core.serialize(&mut out).is_err());
        assert!(out.iter().all(|&b| b == 0x5a));
    }
    // V1 could suspend inside the old sound boot overlay. Even a valid
    // checksum cannot make those program counters safe to resume in RAM.
    let mut legacy = core;
    legacy.system.io.irq_h_pos = 0;
    legacy.system.io.irq_v_pos = 0;
    let state = capture(&legacy);
    let mut v1 = state.clone();
    v1[8..10].copy_from_slice(&1u16.to_le_bytes());
    let (body, digest) = v1.split_at_mut(size - DIGEST);
    digest.copy_from_slice(blake3::hash(body).as_bytes());
    // Apart from the version and checksum the power-on layout is unchanged.
    assert_eq!(
        blake3::hash(&v1).to_hex().as_str(),
        "caddd663825653090a481be91a8e542d13b1a4b2cdfa58e93e7ed16f7cf79368"
    );
    let mut restored = machine();
    assert!(restored.unserialize(&v1).is_err());
    assert_eq!(&state[..10], b"RFLXSNES\x02\x00");
    assert_eq!(restored.system.io.irq_h_pos, 0x1ff);
    assert_eq!(restored.system.io.irq_v_pos, 0x1ff);
    restored.unserialize(&state).unwrap();
    assert!(capture(&restored) == state);
}

#[test]
fn running_v2_state_matches_original_wire_image() {
    let mut live = machine();
    live.system.run_frame(&mut live.cpu);
    live.system.drain_audio(|_| ());
    assert_eq!(
        blake3::hash(&capture(&live)).to_hex().as_str(),
        "3b5b9d59d60dff3c59a8516527c4d3ff8ad982b6286538b99168dcba200f8597"
    );
}

#[test]
fn scheduler_tags_and_dsp_fields_keep_their_wire_widths() {
    use crate::clock::{Clock, Event, RENDER_START};
    let mut clock = Clock::new(false, RENDER_START);
    clock.cycles = -2;
    clock.absolute = 0x0807_0605_0403_0201;
    clock.event = Event::HdmaInit;
    clock.next_event = 20;
    let mut bytes = vec![0; Clock::SIZE + 5];
    let mut out = Writer::new(&mut bytes);
    clock.save(&mut out).unwrap();
    255usize.save(&mut out).unwrap();
    (-2i16, 0x1234i16).save(&mut out).unwrap();
    out.finish().unwrap();
    assert_eq!(
        &bytes[..17],
        &[254, 255, 255, 255, 1, 2, 3, 4, 5, 6, 7, 8, 5, 20, 0, 0, 0]
    );
    assert_eq!(&bytes[Clock::SIZE..], &[255, 254, 255, 0x34, 0x12]);
    assert!(256usize.save(&mut Writer::new(&mut [0])).is_err());
}

fn enhanced(mode: u8, chip: u8) -> Core {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0x80, 0xfe]);
    rom[0x7fd5..0x7fd9].copy_from_slice(&[mode, chip, 5, 3]);
    rom[0x7ffd] = 0x80;
    Load::content(Content::Bytes(&rom)).build::<Core>().unwrap()
}

#[test]
fn sa1_snapshot_can_resume_after_a_long_reset_hold() {
    let mut core = enhanced(0x23, 0x35);
    // A held processor advances just one internal cycle per host instruction.
    // Keep it in reset as the host crosses many scanline boundaries.
    for _ in 0..100 {
        core.system.run_frame(&mut core.cpu);
    }
    let state = capture(&core);
    core.unserialize(&state).unwrap();
    assert_eq!(capture(&core), state);
}

#[test]
fn sa1_restores_shared_ram_and_pending_reset_without_rewinding_battery() {
    for (chip, battery) in [(0x34, false), (0x35, true)] {
        let mut core = enhanced(0x23, chip);
        assert_eq!(core.system.cart.battery_bytes() != 0, battery);
        core.system.poke(0x81, 0x2204);
        core.system.poke(0, 0x2200);
        core.system.cart.sram_mut()[0] = 12;
        core.system.sa1.as_mut().unwrap().board.iram[10] = 72;
        let state = capture(&core);
        core.reset().unwrap();
        core.system.cart.sram_mut()[0] = 42;
        core.unserialize(&state).unwrap();
        let board = &core.system.sa1.as_ref().unwrap().board;
        assert_eq!(board.regs[4], 0x81);
        assert!(board.reset_pending);
        assert_eq!(core.system.peek(0x300a), 72);
        assert_eq!(core.system.cart.sram()[0], if battery { 42 } else { 12 });
    }
}

#[test]
fn dsp2_resumes_both_halves_of_a_transfer_without_rewinding_saves() {
    let mut core = enhanced(0x20, 5);
    let sys = &mut core.system;
    assert_eq!(sys.cart.battery_bytes(), 8192);
    assert_eq!(sys.peek(0x206000), 0xff);
    sys.poke(9, 0x206000);
    sys.write_word(0x1234, 0xbfbffe, bus::Wrap::Bank);
    let pending = capture(&core);
    core.reset().unwrap();
    core.system.poke(42, 0x700000);
    core.unserialize(&pending).unwrap();
    assert_eq!(core.system.peek(0x700000), 42);
    core.system.write_word(0x100, 0xa06000, bus::Wrap::Bank);
    assert_eq!(core.system.peek(0x208000), 0);
    let reading = capture(&core);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x206000), 0xff);
    core.unserialize(&reading).unwrap();
    assert_eq!(core.system.read_word(0x3f6ffe, bus::Wrap::Bank), 0x1234);
    assert_eq!(core.system.peek(0x208000), 0);
    assert_eq!(core.system.peek(0x208000), 0xff);
    assert_eq!(core.system.peek(0x1f8000), 0x80);
    assert_eq!(core.system.peek(0x20c000), 0);
}

#[test]
fn dsp4_reset_drops_reply_and_restore_resumes_object_stream() {
    let mut core = enhanced(0x30, 3);
    assert_eq!(core.system.cart.battery_bytes(), 0);
    for word in [
        14, 5, 9, 100, 50, 0, 0, 255, 0, 220, 80, 0x9000, 0x8000, 10, 30, 20, 10, 16384, 55,
    ] {
        core.system.write_word(word, 0x308000, bus::Wrap::Bank);
    }
    assert_eq!(core.system.peek(0xbf8000), 40);
    let state = capture(&core);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x308000), 0xff);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.peek(0x308000), 0);
    for word in [5, 3, 0, 0x2001, 1, 4] {
        core.system.write_word(word, 0xbfbffe, bus::Wrap::Bank);
    }
    // Small tile at (124,66), relative to the projected vehicle.
    for word in [1, 0x427c, 0x2004, 0] {
        assert_eq!(core.system.read_word(0x308000, bus::Wrap::Bank), word);
    }
}

#[test]
fn obc1_keeps_object_pages_and_packed_attributes_separate_from_saves() {
    let mut core = enhanced(0x30, 0x25);
    let sys = &mut core.system;
    assert_eq!(sys.cart.battery_bytes(), 8192);
    sys.poke(0, 0x807ff5);
    sys.poke(0x85, 0x3f7ff6);
    sys.write_word(0x1020, 0xbf7ff0, bus::Wrap::Bank);
    sys.poke(0, 0x007ff4);
    assert_eq!(sys.peek(0x007c14), 0x20);
    assert_eq!(sys.peek(0x007c15), 0x10);
    assert_eq!(sys.peek(0x007e01), 0xf3);
    let state = capture(&core);
    core.system.poke(1, 0x007ff5);
    assert_eq!(core.system.peek(0x007ff0), 0xff);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x007c14), 0xff);
    core.system.poke(0x66, 0x701c14);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.peek(0x701c14), 0x66);
    assert_eq!(core.system.peek(0x007ff4), 0xf3);
    assert_eq!(core.system.read_word(0x007ff0, bus::Wrap::Bank), 0x1020);
}

#[test]
fn dsp1_mirrors_status_and_preserves_fractional_multiply_mid_packet() {
    let mut core = enhanced(0x20, 3);
    let sys = &mut core.system;
    assert_eq!(sys.cart.battery_bytes(), 0);
    assert_eq!(sys.peek(0x208000), 0x80);
    sys.poke(0, 0x208000);
    sys.write_word(0x4000, 0xbfa000, bus::Wrap::Bank);
    let state = capture(&core);
    core.reset().unwrap();
    core.unserialize(&state).unwrap();
    core.system.write_word(0xc000, 0xa08000, bus::Wrap::Bank);
    assert_eq!(core.system.peek(0x20c000), 0x80);
    assert_eq!(core.system.read_word(0x3f8000, bus::Wrap::Bank), 0xe000);
    assert_eq!(core.system.peek(0x208000), 0x80);
}

#[test]
fn srtc_preserves_host_calendar_but_restores_the_serial_cursor() {
    let mut rom = vec![0; 0x50_0000];
    rom[0x40_ffd5..0x40_ffd9].copy_from_slice(&[0x35, 0x55, 13, 3]);
    rom[0x40_fffd] = 0x80;
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(core.rtc_bytes(), 20);
    assert_eq!(core.save_ram_bytes(), 8192);
    let write = |core: &mut Core, second| {
        for digit in [0xe, 0, second, 5, 9, 5, 3, 2, 8, 2, 2, 0, 0, 10, 0xd] {
            core.system.poke(digit, 0xbf2801);
        }
    };
    write(&mut core, 9);
    assert_eq!(core.system.peek(0x002800), 15);
    let state = capture(&core);
    write(&mut core, 3);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.peek(0x802800), 3);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x802800), 15);
    assert_eq!(core.system.peek(0x802800), 3);
    for _ in 0..11 {
        core.system.peek(0x802800);
    }
    assert_eq!(core.system.peek(0x802800), 1); // Monday, Feb 28 2000
    assert_eq!(core.system.peek(0x802800), 15);
}

#[test]
fn rejected_stream_positions_leave_the_live_transfer_untouched() {
    // Offset of the input cursor in each device suffix.
    for (mode, chip, offset) in [(0x20, 3, 15), (0x20, 5, 512), (0x30, 3, 3)] {
        let mut core = enhanced(mode, chip);
        let port = if mode == 0x30 { 0x308000 } else { 0x208000 };
        core.system.poke(if chip == 3 { 0 } else { 9 }, port);
        let before = capture(&core);
        let mut bad = before.clone();
        let (payload, digest) = bad.split_at_mut(before.len() - DIGEST);
        let index = FIXED - DIGEST + core.system.cart.volatile_bytes() + offset;
        payload[index] = 0xff;
        digest.copy_from_slice(blake3::hash(payload).as_bytes());
        assert!(core.unserialize(&bad).is_err());
        assert!(capture(&core) == before);
    }
}

#[test]
fn standalone_adx_snapshot_rewinds_only_the_unexported_ram_tail() {
    let mut rom = vec![0; 0x4_0000];
    rom[..14].copy_from_slice(b"BANDAI SFC-ADX");
    rom[0x10..0x1e].copy_from_slice(b"SFC-ADX BACKUP");
    rom[0x7fd5] = 0x30;
    rom[0x7ffd] = 0x80;
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    core.system.write_word(0x4321, 0x70bfff, bus::Wrap::Bank);
    let state = capture(&core);
    core.reset().unwrap();
    assert_eq!(core.system.read_word(0xf3bfff, bus::Wrap::Bank), 0x4321);
    core.system.write_word(0x6543, 0xf3bfff, bus::Wrap::Bank);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.read_word(0x70bfff, bus::Wrap::Bank), 0x4343);
}

#[test]
fn c4_dma_and_math_resume_from_volatile_ports_without_a_save() {
    let mut rom = vec![0; 0x10000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x20, 0xf3, 6, 0]);
    rom[0x7ffd] = 0x80;
    rom[0x6000] = 0x5a;
    rom[0x8001..0x8007].copy_from_slice(&[0xfe, 0xff, 0xff, 7, 0, 0]);
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    let sys = &mut core.system;
    assert_eq!(sys.cart.battery_bytes(), 0);
    assert!(!sys.cart.has_sram());
    sys.poke(0x33, 0x006000);
    assert_eq!(sys.peek(0xbf6000), 0x33);
    assert_eq!(sys.peek(0x406000), 0x5a);
    assert_eq!(sys.peek(0xc06000), 0x5a);
    sys.write_word(0x8001, 0x807f40, bus::Wrap::Bank);
    sys.poke(1, 0x3f7f42);
    sys.poke(6, 0xbf7f43);
    sys.write_word(0x7f80, 0x007f45, bus::Wrap::Bank);
    sys.poke(0xff, 0x007f5e);
    assert_eq!(sys.peek(0x807f5e), 0);
    let state = capture(&core);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x007f43), 0);
    assert_eq!(core.system.peek(0x006000), 0);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.peek(0x006000), 0x33);
    core.system.poke(1, 0x007f47);
    core.system.poke(0x25, 0x007f4f);
    assert_eq!(core.system.read_word(0xbf7f80, bus::Wrap::Bank), 0xfff2);
    assert_eq!(core.system.peek(0x007f82), 0xff);
    core.system.poke(0x54, 0x007f4f);
    assert_eq!(core.system.peek(0x3f7f83), 196);
    assert_eq!(core.system.peek(0x007f88), 0);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x007f83), 0);
}

fn seta(chip: u8, size: u8) -> Core {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0x80, 0xfe]);
    rom[0x7fd5..=0x7fd8].copy_from_slice(&[0x30, chip, size, 0]);
    rom[0x7ffd] = 0x80;
    let core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(core.save_ram_bytes(), 4096);
    let mut save = vec![0xff; 4096];
    core.init_save_ram(&mut save);
    assert_eq!(save, vec![0; 4096]);
    core
}

#[test]
fn seta_st010_control_and_execute_are_latches_not_battery_bytes() {
    let mut core = seta(0xf6, 10);
    let s = &mut core.system;
    s.open_bus = 0x55;
    for addr in [0x40_0000, 0x60_4000, 0x67_7fff, 0xe8_0000] {
        assert_eq!(s.peek(addr), 0x55);
    }
    assert_eq!(s.peek(0x40_8000), 0x80);
    assert_eq!(s.peek(0x67_3fff), 0x80);
    s.poke(6, 0x68_0020);
    s.poke(0x80, 0x68_0021);
    assert_eq!(s.peek(0x68_0020), 0);
    assert_eq!(s.peek(0x70_0021), 0x80);
    s.poke(0, 0x67_3fff);
    s.poke(6, 0x6f_7020);
    s.poke(3, 0x68_0021);
    let state = capture(&core);
    core.system.poke(4, 0x68_0020);
    core.system.poke(7, 0xf0_8000);
    core.unserialize(&state).unwrap();
    core.reset().unwrap();
    let s = &mut core.system;
    assert_eq!(s.peek(0x68_1020), 6);
    assert_eq!(s.peek(0x68_1021), 3);
    assert_eq!(s.peek(0x68_0000), 7);
    s.poke(9, 0x68_0002);
    s.poke(0x80, 0x6f_7021);
    assert_eq!(s.peek(0x70_0010), 126);
    assert_eq!(s.peek(0x70_0020), 4);
    assert_eq!(s.peek(0x70_0021), 0x80);
    assert_eq!(s.peek(0x68_0020), 0);
    assert_eq!(s.peek(0x68_0021), 0);
}

#[test]
fn seta_st011_snapshot_resumes_packet_and_volatile_tail_only() {
    let mut core = seta(0xf6, 9);
    let s = &mut core.system;
    s.poke(3, 0x60_0001);
    assert_eq!(s.peek(0x68_0001), 0xff);
    assert_eq!(s.peek(0x70_0001), 3);
    s.poke(8, 0x6f_7fff);
    s.poke(1, 0x60_0000);
    for _ in 0..127 {
        s.poke(4, 0x68_0000);
    }
    let state = capture(&core);
    core.system.poke(0, 0x68_7fff);
    core.system.poke(0, 0x68_0000);
    core.system.poke(42, 0x70_012c);
    core.unserialize(&state).unwrap();
    let s = &mut core.system;
    assert_eq!(s.peek(0x68_7fff), 8);
    s.poke(5, 0x68_0000);
    assert_eq!(s.peek(0x68_012c), 42);
    s.poke(2, 0x68_0000);
    for _ in 0..4 {
        s.poke(4, 0x68_0000);
    }
    assert_eq!(s.peek(0x68_012c), 42);
    s.poke(42, 0x68_012d);
    s.poke(42, 0x68_012e);
    s.poke(5, 0x68_0000);
    assert_eq!(&s.cart.sram()[0x12c..0x12f], &[0, 42, 0]);
    s.poke(42, 0x68_012e);
    assert_eq!(s.peek(0x68_012e), 0);
    s.poke(42, 0x70_012e);
    s.poke(14, 0x68_0000);
    assert_eq!(&s.cart.sram()[0x12c..0x12f], &[0, 0, 42]);
}

#[test]
fn seta_st018_status_and_handshake_override_only_system_bank_ports() {
    let mut core = seta(0xf5, 9);
    let s = &mut core.system;
    assert_eq!(s.peek(0x40_0000), 0x80);
    assert_eq!(s.peek(0x00_3804), 0x81);
    for opcode in [1, 0xff] {
        for byte in [0, opcode, 0] {
            s.poke(byte, 0xbf_3804);
        }
        assert_eq!(s.peek(0x80_3800), 0);
        for _ in 0..2 {
            s.poke(0xff, 0x3f_3802);
            for _ in 0..3 {
                assert_eq!(s.peek(0x00_3804), 0x81);
            }
        }
        assert_eq!(s.peek(0x00_3802), 0);
        assert_eq!(s.peek(0x70_0802), 0);
    }
}

#[test]
fn seta_rejects_busy_latch_or_impossible_packet_length_atomically() {
    for size in [9, 10] {
        let mut core = seta(0xf6, size);
        core.system.poke(1, 0x60_0000);
        core.system.poke(4, 0x68_0020);
        let before = capture(&core);
        let mut bad = before.clone();
        let (payload, digest) = bad.split_at_mut(before.len() - DIGEST);
        // ST010 completes synchronously; ST011 packets never exceed 128 bytes.
        *payload.last_mut().unwrap() = 0xff;
        digest.copy_from_slice(blake3::hash(payload).as_bytes());
        assert!(core.unserialize(&bad).is_err());
        assert!(capture(&core) == before);
    }
}

#[test]
fn gsu_runs_from_rom_and_restores_only_volatile_ram() {
    let mut rom = vec![0; 0x10000];
    rom[0x7fd5] = 0x20;
    rom[0x7fd6] = 0x15;
    rom[0x7ffd] = 0x80;
    // IWT R0,#$1234; IBT R2,#3; STW (R2); STOP
    rom[..7].copy_from_slice(&[0xf0, 0x34, 0x12, 0xa2, 3, 0x32, 0]);
    let mut live = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(live.system.cart.battery_bytes(), 0x8000);
    live.system.poke(0x18, 0x303a);
    live.system.poke(0x80, 0x80301f);
    assert_eq!(live.system.peek(0x6003), 0x34);
    assert_eq!(live.system.peek(0xf00002), 0x12);
    live.system.poke(0xaa, 0x710004);
    let bytes = capture(&live);
    live.system.poke(0xbb, 0x700003);
    live.system.poke(0xcc, 0x710004);
    live.system.peek(0x3031);
    live.unserialize(&bytes).unwrap();
    assert_eq!(live.system.peek(0x700003), 0xbb);
    assert_eq!(live.system.peek(0xf10004), 0xaa);
    assert_eq!(live.system.peek(0x3031) & 0x80, 0x80);
    assert_eq!(live.system.peek(0x3031) & 0x80, 0);
}

#[test]
fn pal_fields_give_the_gsu_and_apu_all_312_scanlines() {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0x80, 0xfe]);
    rom[0x7fd5..0x7fda].copy_from_slice(&[0x20, 0x14, 5, 0, 2]);
    rom[0x7ffd] = 0x80;
    // Count four-instruction loops: IWT R13,#$8103; INC R2; NOP; JMP R13; NOP.
    rom[0x100..0x107].copy_from_slice(&[0xfd, 3, 0x81, 0xd2, 1, 0x9d, 1]);
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    core.system.poke(0x18, 0x303a);
    core.system.poke(0x81, 0x301f);
    assert_eq!(core.system.clock.v_max, 312);
    core.system.run_frame(&mut core.cpu);
    core.system.drain_audio(|_| ());
    // The pinned automatic-region mode has 476 two-clock dispatches
    // per line in either region, including the initial pipeline fill.
    assert_eq!(core.system.read_word(0x3004, bus::Wrap::Bank), 26775);
    let start = core.system.clock.absolute;
    core.system.run_frame(&mut core.cpu);
    core.system.drain_audio(|_| ());
    assert!((312 * 1364 - 32..312 * 1364 + 32).contains(&(core.system.clock.absolute - start)));
    let state = capture(&core);
    core.reset().unwrap();
    assert_eq!(core.system.clock.v_max, 312);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.clock.v_max, 312);
    core.system.clock.v_max = 262;
    let bad = capture(&core);
    assert!(core.unserialize(&bad).is_err());
}

/// Both processors run while the S-CPU spins in work RAM on the status
/// register, whose high byte also acknowledges the STOP interrupt.
#[cfg(not(feature = "trace"))]
#[test]
fn polling_the_gsu_status_matches_single_steps() {
    for (code, wide, expected) in [
        (
            &[0xad, 0x30, 0x30, 0x29, 0x20, 0xd0, 0xf9, 0xdb][..],
            false,
            0x7e_3007,
        ),
        (&[0x2c, 0x30, 0x30, 0xd0, 0xfb, 0xdb][..], true, 0x7e_3005),
    ] {
        let build = || {
            let mut core = enhanced(0x20, 0x14);
            let (sys, cpu) = (&mut core.system, &mut core.cpu);
            sys.cart.sram_mut()[0x10000..0x10800].fill(1); // NOPs, then STOP
            sys.cart.sram_mut()[0x10800] = 0;
            sys.wram[0x3000..0x3000 + code.len()].copy_from_slice(code);
            cpu.set_pc_base(sys, 0x7e_3000);
            cpu.p |= crate::cpu::IRQ_DISABLE;
            if wide {
                cpu.e = false;
                cpu.p &= !crate::cpu::MEMORY;
            }
            cpu.a = 0x20;
            sys.poke(0x71, 0x3034);
            sys.poke(8, 0x303a);
            sys.poke(0, 0x301f);
            core
        };
        let (mut batch, mut single) = (build(), build());
        for budget in [1, 97, 1000, 1364, 5000, 40_000] {
            let deadline = single.system.clock.absolute + budget;
            batch.cpu.run(&mut batch.system, budget);
            while single.system.clock.absolute < deadline && !single.cpu.halted {
                single.cpu.run(&mut single.system, 1);
            }
            assert_eq!(batch.cpu, single.cpu, "budget {budget}");
            assert!(capture(&batch) == capture(&single), "budget {budget}");
        }
        assert!(batch.cpu.halted);
        assert_eq!(
            u32::from(batch.cpu.pb) << 16 | u32::from(batch.cpu.pc),
            expected
        );
    }
}

#[test]
fn gsu_snapshot_preserves_a_prefetched_instruction_and_line_budget() {
    let mut core = enhanced(0x20, 0x14);
    let sys = &mut core.system;
    assert_eq!(sys.cart.battery_bytes(), 0);
    sys.cart.sram_mut()[0x10000..0x101d9].fill(1);
    // Pause after TO R3; ALT2 with ADD #7 in the pipeline.
    sys.cart.sram_mut()[0x101d9..0x101dd].copy_from_slice(&[0x13, 0x3e, 0x57, 0]);
    sys.poke(0x71, 0x3034);
    sys.poke(8, 0x303a);
    sys.poke(0x80, 0x3037); // mask STOP interrupt
    sys.poke(0, 0x301f);
    assert_eq!(sys.peek(0x3030) & 0x20, 0x20);
    let checkpoint = capture(&core);
    let finish = |core: &mut Core| {
        let sys = &mut core.system;
        // Changing the RAM byte must not affect an instruction already fetched.
        sys.poke(0, 0x7101db);
        sys.cart.end_scanline();
        assert_eq!(sys.peek(0x3030) & 0x20, 0x20);
        sys.cart.end_scanline();
        assert_eq!(sys.peek(0x3030) & 0x20, 0);
        assert_eq!(sys.peek(0x3006), 7);
        assert!(!sys.cart.device.irq());
        capture(core)
    };
    let completed = finish(&mut core);
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x3006), 0);
    core.unserialize(&checkpoint).unwrap();
    assert!(finish(&mut core) == completed);
    let mut bad = checkpoint;
    let size = bad.len();
    let (body, digest) = bad.split_at_mut(size - DIGEST);
    let source = FIXED - DIGEST + core.system.cart.volatile_bytes() + 32 + 2 + 0x300;
    body[source] = 16;
    digest.copy_from_slice(blake3::hash(body).as_bytes());
    assert!(core.unserialize(&bad).is_err());
    assert!(capture(&core) == completed);
}

#[test]
fn a_moved_render_event_survives_restore_only_at_its_own_position() {
    use crate::clock::{Event, RENDER_START};
    let load = |title: &[u8]| {
        let mut rom = vec![0; 0x8000];
        rom[..2].copy_from_slice(&[0x80, 0xfe]); // BRA -2
        rom[0x7fc0..0x7fd6].fill(b' ');
        rom[0x7fc0..0x7fc0 + title.len()].copy_from_slice(title);
        rom[0x7ffd] = 0x80;
        Load::content(Content::Bytes(&rom)).build::<Core>().unwrap()
    };
    let mut live = load(b"NHL '94");
    let mut plain = load(b"");
    assert_eq!(live.state_bytes(), plain.state_bytes());

    // Reset starts past an early render position; its vector fetch catches up.
    let cold = capture(&live);
    live.unserialize(&cold).unwrap();
    assert!(cold == capture(&live));
    for core in [&mut live, &mut plain] {
        core.system.run_frame(&mut core.cpu);
        core.system.drain_audio(|_| ());
        while core.system.clock.event != Event::Render {
            core.system.tick(2);
        }
    }
    assert_eq!(live.system.clock.next_event, 32);
    assert_eq!(plain.system.clock.next_event, RENDER_START);

    let before = capture(&live);
    let finish = |core: &mut Core| {
        core.system.run_frame(&mut core.cpu);
        core.system.drain_audio(|_| ());
        capture(core)
    };
    let after = finish(&mut live);
    live.unserialize(&before).unwrap();
    assert!(before == capture(&live));
    assert!(after == finish(&mut live));

    live.unserialize(&before).unwrap();
    live.system.clock.next_event = RENDER_START;
    let misplaced = capture(&live);
    live.unserialize(&before).unwrap();
    assert!(live.unserialize(&misplaced).is_err());
    assert!(before == capture(&live));
}
