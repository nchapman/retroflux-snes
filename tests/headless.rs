//! Headless runs of the native core through the SDK test host.

#[path = "common/display.rs"]
mod display;

use native_retroflux_snes::Core;
use retroflux_sdk::{Content, CoreError, Emulator, Step};
use retroflux_test_host::TestHost;

const ROM_PATH: &str = "RETROFLUX_SNES_ROM";

/// A cartridge image supplied by the environment. ROMs stay out of Git, so
/// these tests only run where `RETROFLUX_SNES_ROM` points at one.
fn rom() -> Option<Vec<u8>> {
    let path = std::env::var_os(ROM_PATH)?;
    Some(std::fs::read(path).expect("ROM file is readable"))
}

/// The load error for `content`, which must be rejected.
fn rejection(content: Content<'_>) -> String {
    match TestHost::<Core>::load(content) {
        Ok(_) => panic!("invalid content was accepted"),
        Err(err) => err.to_string(),
    }
}

#[test]
fn content_is_required_and_validated() {
    assert!(!rejection(Content::None).is_empty());
    assert!(rejection(Content::Bytes(&[])).contains("ROM image size 0"));
    assert!(rejection(Content::Bytes(&[0; 0x100])).contains("ROM image size 0x100"));
}

/// A LoROM that performs a sequence of byte writes, then spins.
fn register_program(writes: &[(u16, u8)]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    let mut code = Vec::new();
    for &(register, value) in writes {
        let [lo, hi] = register.to_le_bytes();
        code.extend([0xa9, value, 0x8d, lo, hi]); // LDA #value; STA register
    }
    code.extend([0x80, 0xfe]); // BRA -2
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

#[test]
fn a_dma_crossing_two_vblanks_presents_both_frames() {
    let rom = register_program(&[
        (0x2100, 0x80),
        (0x4300, 8), // fixed source, one byte per write to $2118
        (0x4301, 0x18),
        (0x4302, 0),
        (0x4303, 0x80),
        (0x4304, 0),
        (0x4305, 0), // a zero count transfers 64 KiB
        (0x4306, 0),
        (0x420b, 1), // first transfer ends partway through the next field
        (0x420b, 1),
    ]);
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    for expected in [1, 3, 4] {
        host.run_frames(1).unwrap();
        assert_eq!(host.video.presentations(), expected);
    }
}

#[test]
fn pseudo_hires_latches_at_frame_start_even_during_forced_blank() {
    // Delay SETINI until the first visible line has already started.
    let mut writes = vec![(0x2100, 0x80); 70];
    writes.push((0x2133, 8));
    let rom = register_program(&writes);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    for width in [256, 512] {
        host.run_frames(1).unwrap();
        assert_eq!(host.video.last_frame().unwrap().width, width);
        assert_eq!(host.av.changes().last().unwrap().geometry.width, 256);
    }
}

/// BG1 tile zero repeats the supplied bit pattern in red on a black backdrop.
fn wide_background(pattern: u8, extra: &[(u16, u8)]) -> Vec<u8> {
    let mut writes = vec![
        (0x2100, 0x80),
        (0x2133, 8),
        (0x2107, 4), // BG1 map away from tile zero
        (0x2116, 0),
        (0x2117, 0),
    ];
    writes.extend([(0x2118, pattern); 8]);
    writes.extend([
        (0x2121, 0),
        (0x2122, 0),
        (0x2122, 0), // black backdrop
        (0x2122, 15),
        (0x2122, 0), // red foreground
        (0x212c, 1), // BG1 on main
    ]);
    writes.extend_from_slice(extra);
    writes.push((0x2100, 15));
    register_program(&writes)
}

#[test]
fn pseudo_hires_interleaves_subscreen_before_main_screen() {
    let rom = wide_background(0xff, &[]);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(2).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!((frame.width, frame.height), (512, 224));
    let red = 0x7800u16.to_ne_bytes();
    assert!(
        frame
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&pair| pair == [0, 0, red[0], red[1]])
    );
}

#[test]
fn pseudo_hires_carries_the_main_dot_colour_math_into_the_next_sub_dot() {
    // Alternate foreground and backdrop on both screens. Add green to BG1 only.
    let rom = wide_background(0xaa, &[(0x212d, 1), (0x2131, 1), (0x2132, 0x5f)]);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(2).unwrap();
    let frame = host.video.last_frame().unwrap();
    let row = frame.data[..12].as_chunks::<2>().0;
    let dots: Vec<_> = row.iter().copied().map(u16::from_ne_bytes).collect();
    assert_eq!(dots, [0x7fe0, 0x7fe0, 0x07e0, 0, 0x7800, 0x7fe0]);
}

#[test]
fn soft_reset_can_move_a_stereo_pair_to_the_next_frame() {
    // Spin without touching the APU. The SPC's port wait loop runs past
    // the first VBlank deadline, delaying DSP output on restart.
    let rom = register_program(&[]);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(1).unwrap();
    let before = host.audio.samples().len();
    assert_eq!(before, 458);
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(host.audio.samples().len() - before, 457);
    host.run_frames(1).unwrap();
    assert_eq!(host.audio.samples().len() - before, 991);
}

#[test]
fn without_dma_each_step_presents_once_across_reset() {
    let rom = register_program(&[]);
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    assert_eq!(host.run_frames(60).unwrap(), Step::Continue);
    assert_eq!(host.video.presentations(), 60);
    host.reset().unwrap();
    assert_eq!(host.run_frames(1).unwrap(), Step::Continue);
    assert_eq!(host.video.presentations(), 61);
}

#[test]
fn a_cartridge_runs_frames_without_faulting() {
    let Some(rom) = rom() else {
        eprintln!("skipping: {ROM_PATH} is not set");
        return;
    };
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    // A cartridge can start a DMA that crosses more than one VBlank.
    for _ in 0..60 {
        let before = host.video.presentations();
        assert_eq!(host.run_frames(1).unwrap(), Step::Continue);
        assert!(host.video.presentations() > before);
    }
    let av = host.av.current().expect("geometry after the first frame");
    assert_eq!((av.geometry.width, av.geometry.height), (256, 224));
    assert_eq!(av.sample_rate_hz, 32040.0);
    assert!(host.audio.samples() > 0);

    // A front-panel reset restarts the machine in place.
    let before = host.video.presentations();
    host.reset().unwrap();
    assert_eq!(host.run_frames(1).unwrap(), Step::Continue);
    assert!(host.video.presentations() > before);

    // Work RAM and video RAM are exposed to the inspection views.
    let core = Core::load(Content::Bytes(&rom)).unwrap();
    assert_eq!(core.system_ram().len(), 128 * 1024);
    assert_eq!(core.video_ram().len(), 64 * 1024);
    let _ = CoreError::from("ok");
}

#[test]
fn battery_ram_round_trips_through_the_host_and_survives_reset() {
    let mut rom = register_program(&[]);
    // LDA $700000; INC A; STA $700000; BRA -2
    rom[..11].copy_from_slice(&[0xaf, 0, 0, 0x70, 0x1a, 0x8f, 0, 0, 0x70, 0x80, 0xfe]);
    rom[0x7fd6] = 2; // ROM + RAM + battery
    rom[0x7fd8] = 3; // 8 KiB
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut save = host.save_ram().unwrap();
    assert_eq!(save.len(), 8192);
    assert!(save.iter().all(|&b| b == 0x60));
    save[0] = 40;
    save[8191] = 9;
    host.restore_save_ram(&save).unwrap();
    for count in [41, 42] {
        host.run_frames(1).unwrap();
        save[0] = count;
        assert_eq!(host.save_ram().unwrap(), save);
        host.reset().unwrap();
    }
}

#[test]
fn volatile_and_absent_ram_are_not_persistent() {
    let mut rom = register_program(&[]);
    for (kind, size) in [(0, 0), (1, 3), (2, 0)] {
        rom[0x7fd6] = kind;
        rom[0x7fd8] = size;
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        assert!(host.save_ram().unwrap().is_empty());
    }
}

#[test]
fn snapshot_after_long_dma_keeps_the_partial_wide_raster_and_hdma_cursor() {
    // Channel 0 spends 64 KiB writing to a read-only register. The first
    // instruction boundary after VBlank is in the next field, with channel
    // 1 partway through a per-line brightness table and many rows flushed.
    let mut rom = register_program(&[
        (0x2100, 0x80),
        (0x2133, 8),
        (0x2121, 0),
        (0x2122, 31),
        (0x2122, 0),
        (0x2100, 15),
        (0x4310, 0),
        (0x4311, 0),
        (0x4312, 0),
        (0x4313, 0x82),
        (0x4314, 0),
        (0x420c, 2),
        (0x4300, 8),
        (0x4301, 0x34),
        (0x4302, 0),
        (0x4303, 0x80),
        (0x4304, 0),
        (0x4305, 0),
        (0x4306, 0),
        (0x420b, 1),
    ]);
    for block in rom[0x200..0x300].as_chunks_mut::<128>().0 {
        block[0] = 0xff;
        for (line, value) in block[1..].iter_mut().enumerate() {
            *value = line as u8 & 15;
        }
    }
    let load = || TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut live = load();
    live.run_frames(1).unwrap();
    let state = live.capture_state().unwrap();
    let mut resumed = load();
    resumed.restore_state(&state).unwrap();
    let start = live.audio.samples().len();
    live.run_frames(1).unwrap();
    resumed.run_frames(1).unwrap();
    let picture = live.video.last_frame().unwrap();
    assert_eq!(picture.width, 512);
    assert_ne!(picture.data[..1024], picture.data[1024..2048]);
    assert!(picture.data == resumed.video.last_frame().unwrap().data);
    assert!(live.audio.samples()[start..] == *resumed.audio.samples());
    assert!(live.capture_state().unwrap() == resumed.capture_state().unwrap());
}

#[test]
fn export_keeps_the_last_accepted_width_and_retries_after_rejection() {
    use native_retroflux_snes::ExportCore;
    use retroflux_core::{AvInfo, AvSink};
    use retroflux_sdk::NativeSession;

    // The pinned libretro bridge normally accepts width locally. Exercise a
    // stricter exact-size SDK sink that rejects the first wide pictures.
    struct FixedWidth(u32);
    impl AvSink for FixedWidth {
        fn configure(&mut self, info: AvInfo) -> bool {
            info.geometry.width == self.0
        }
    }
    let rom = display::cartridge();
    let content = Content::Bytes(&rom);
    let recorder = TestHost::<Core>::load(content).unwrap();
    let mut host = TestHost::from_session(
        NativeSession::<ExportCore>::load(content).unwrap(),
        recorder.video,
        recorder.audio,
        FixedWidth(256),
    );
    let mut save = vec![0; 8192];
    save[0] = 12; // reject the width but accept overscan
    host.restore_save_ram(&save).unwrap();
    host.run_frames(2).unwrap();
    let narrow = host.video.last_frame().unwrap();
    assert_eq!((narrow.width, narrow.height), (256, 239));
    let red = 0x7800u16.to_ne_bytes();
    assert!(
        narrow
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&pair| pair == [red[0], red[1], 0, 0])
    );
    let before = host.audio.samples().len();
    host.av.0 = 512;
    host.run_frames(1).unwrap();
    assert_eq!(host.video.last_frame().unwrap().width, 512);
    assert!(host.audio.samples().len() > before);

    save[0] = 0;
    host.restore_save_ram(&save).unwrap();
    host.run_frames(2).unwrap();
    let doubled = host.video.last_frame().unwrap();
    assert_eq!((doubled.width, doubled.height), (512, 224));
    assert!(
        doubled
            .data
            .as_chunks::<8>()
            .0
            .iter()
            .all(|&pair| pair == [red[0], red[1], red[0], red[1], 0, 0, 0, 0])
    );
    host.av.0 = 256;
    host.run_frames(1).unwrap();
    assert_eq!(host.video.last_frame().unwrap().width, 256);
}

#[test]
fn dsp1_diagnostic_rom_dump_stops_instead_of_returning_fabricated_data() {
    let mut rom = register_program(&[]);
    rom.resize(0x18_0000, 0);
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x30, 5, 11, 3]);
    let mut code = vec![0xa9, 0x42, 0x8f, 0, 0, 0x70]; // store before the dump
    for byte in [0x1f, 0, 0] {
        code.extend([0xa9, byte, 0x8f, 0, 0, 0x60]);
    }
    code.extend([0xa9, 0x99, 0x8f, 0, 0, 0x70, 0x80, 0xfe]); // unreachable
    rom[..code.len()].copy_from_slice(&code);
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    let error = host.run_frames(1).unwrap_err();
    assert!(error.to_string().contains("DSP-1 diagnostic ROM dump"));
    // The SDK poisons the failed session, so inspect the exported cells directly.
    assert_eq!(host.session().battery()[0].get(), 0x42);
}

#[test]
fn st010_runs_word_commands_against_the_host_save_across_reset() {
    let mut rom = register_program(&[]);
    rom[0x7fd5..=0x7fd8].copy_from_slice(&[0x30, 0xf6, 10, 0]);
    let program = [
        0x8f, 0, 0, 0x60, // enable ST010
        0x18, 0xfb, 0xc2, 0x20, // native, 16-bit accumulator
        0xa9, 6, 0x80, 0x8f, 0x20, 0, 0x68, // opcode and trigger in one STA
        0x80, 0xfe,
    ];
    rom[..program.len()].copy_from_slice(&program);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut save = host.save_ram().unwrap();
    assert_eq!(save, vec![0; 4096]);
    save[2] = 13;
    for x in [2, 11] {
        save[0] = x;
        host.restore_save_ram(&save).unwrap();
        host.run_frames(1).unwrap();
        save[0x20] = 6;
        save[0x10..0x14].copy_from_slice(&(u32::from(x) * 26).to_le_bytes());
        assert_eq!(host.save_ram().unwrap(), save);
        host.reset().unwrap();
    }
}
