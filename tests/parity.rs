//! Run after building the workspace so we load the matching debug export.
mod common;
#[path = "common/display.rs"]
mod display;

use native_retroflux_snes::{Core, EXPORT_GEOMETRY};
use retroflux_compare::{
    Channel,
    parity::{Frame, Parity, buttons},
};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession, MemoryRegion};
use retroflux_sdk::host::SaveRam;
use retroflux_sdk::{Button, Content, CoreError, NativeSession};
use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};

fn sa1_message() -> Vec<u8> {
    // Release the SA-1 at $8100 and poll its message in the S-CPU loop.
    let mut probe = common::counter(false);
    probe[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 3]);
    probe[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    let host = [
        0x9c, 3, 0x22, 0xa9, 0x81, 0x8d, 4, 0x22, 0x9c, 0, 0x22, 0xad, 0, 0x23, 0x85, 0x10, 0x80,
        0xf9,
    ];
    probe[..host.len()].copy_from_slice(&host);
    probe[0x100..0x106].copy_from_slice(&[0xa9, 0x0b, 0x8d, 9, 0x22, 0xcb]);
    probe
}

fn workspace_export() -> std::io::Result<std::path::PathBuf> {
    let executable = std::env::current_exe()?;
    let debug = executable.parent().unwrap().parent().unwrap();
    Ok(debug.join(format!("{DLL_PREFIX}retroflux_snes_libretro{DLL_SUFFIX}")))
}

#[test]
#[ignore = "requires cargo build --locked --workspace; run by mise run check"]
fn native_and_export_share_saves_snapshots_and_cartridge_devices() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let rom = common::counter(true);
    let content = dir.path().join("counter.sfc");

    let library = workspace_export()?;
    // In debug builds each local pair reserves stack space for a whole
    // machine. Leave room for the cdylib to construct its own copy.
    let start = |image: &[u8]| -> Result<_, CoreError> {
        std::fs::write(&content, image)?;
        let native = NativeSession::<Core>::load(Content::Bytes(image))?;
        let save_size = native.battery().len();
        let dirs = Directories {
            system: dir.path().join("system"),
            save: dir.path().join("save"),
        };
        #[allow(unsafe_code, reason = "exercise the trusted workspace cdylib")]
        // SAFETY: only this workspace's synchronous export is loaded; each
        // deinit clears the export before we reinitialize it on this thread.
        let core = unsafe { LibretroCore::open_reusable(&library) }?;
        Ok(Box::new(Parity::start_with_geometry(
            native,
            EXPORT_GEOMETRY,
            |host| {
                let mut session = core.start(host, Some(&content), dirs)?;
                assert_eq!(session.save_ram_size(host)?, save_size);
                Ok(session)
            },
        )?))
    };
    check_display_modes(*start(&display::cartridge())?)?;

    let mut pair = start(&rom)?;
    let mut save = vec![0xe9; 8192];
    pair.restore_battery(&save)?;
    for _ in 0..4 {
        pair.step(Frame::default())?;
    }
    save[0] += 3;
    assert_eq!(pair.battery()?, save);
    let checkpoint = pair.checkpoint()?;
    let input = buttons(&[(0, Button::Start), (1, Button::Up)]);
    for expected_pads in [(1, 0), (0, 1)] {
        pair.step(input)?;
        save[0] += 1;
        let ram = pair.memory(Channel::System, |s, host| {
            s.read_memory(host, MemoryRegion::SystemRam)
        })?;
        assert_eq!(ram[0], save[0]);
        assert_eq!((ram[1] & 1, ram[2] & 1), expected_pads);
        assert_eq!(pair.battery()?, save);
    }
    assert!(
        !pair
            .memory(Channel::Vram, |s, host| s
                .read_memory(host, MemoryRegion::VideoRam))?
            .is_empty()
    );
    pair.restore(&checkpoint)?;
    assert!(pair.checkpoint()? == checkpoint);
    assert_eq!(pair.battery()?, save);
    pair.step(input)?;
    save[0] += 1;
    assert_eq!(pair.battery()?, save);
    pair.reset(LibretroSession::reset)?;
    assert_eq!(pair.battery()?, save);
    pair.step(Frame::default())?;
    assert_eq!(pair.battery()?, save);
    pair.checkpoint()?;
    pair.close(LibretroSession::close)?;

    let mut restarted = start(&rom)?;
    assert_ne!(restarted.battery()?, save);
    restarted.restore_battery(&save)?;
    restarted.step(Frame::default())?;
    restarted.step(Frame::default())?;
    save[0] += 1;
    assert_eq!(restarted.battery()?, save);
    restarted.close(LibretroSession::close)?;

    // The export is process-global: close each session before loading a
    // different board rather than starting parallel tests against one DLL.
    for (probe, expected) in [
        (dsp_probe(0x20, 3, 0x20, &[0]), 0x2000u16),
        (dsp_probe(0x20, 5, 0x20, &[9]), 0x4000),
        (dsp_probe(0x30, 3, 0x30, &[0, 0]), 0x4000),
        (c4_probe(), 0x105),
    ] {
        let mut pair = start(&probe)?;
        pair.step(Frame::default())?;
        let ram = pair.memory(Channel::System, |s, host| {
            s.read_memory(host, MemoryRegion::SystemRam)
        })?;
        assert_eq!(ram[0x10..0x12], expected.to_le_bytes());
        let state = pair.checkpoint()?;
        pair.reset(LibretroSession::reset)?;
        pair.restore(&state)?;
        assert!(pair.checkpoint()? == state);
        pair.step(Frame::default())?;
        pair.close(LibretroSession::close)?;
    }
    check_gsu(*start(&gsu_counter())?)?;
    check_sa1(*start(&sa1_message())?)?;

    spc7110(start)?;
    let mut clock = vec![0; 0x50_0000];
    clock[0x40_8000..0x40_8002].copy_from_slice(&[0x80, 0xfe]);
    clock[0x40_ffd5..0x40_ffd9].copy_from_slice(&[0x35, 0x55, 13, 3]);
    clock[0x40_fffd] = 0x80;
    check_srtc(*start(&clock)?)?;
    check_sdd1(*start(&sdd1_probe())?, &save)
}

fn check_srtc(mut pair: Parity<Core, LibretroSession>) -> Result<(), CoreError> {
    pair.step(Frame::default())?;
    let rtc = pair.memory(Channel::Rtc, |s, host| {
        s.read_memory(host, MemoryRegion::Rtc)
    })?;
    assert_eq!(rtc.len(), 20);
    assert_eq!(&rtc[6..13], &[1, 0, 1, 0, 0, 10, 6]);

    // Only the prescaler rewinds. Resume one frame before the NTSC tick
    // with a different host calendar and check the entire live image.
    for _ in 1..59 {
        pair.step(Frame::default())?;
    }
    let state = pair.checkpoint()?;
    pair.step(Frame::default())?;
    let mut calendar = pair.rtc()?;
    assert_eq!(calendar[0], 1);
    calendar[0] = 7;
    pair.restore_rtc(&calendar)?;
    pair.reset(LibretroSession::reset)?;
    assert_eq!(pair.rtc()?, calendar);
    pair.restore(&state)?;
    assert_eq!(pair.rtc()?, calendar);
    pair.step(Frame::default())?;
    calendar[0] = 8;
    assert_eq!(pair.rtc()?, calendar);
    pair.close(LibretroSession::close)?;
    Ok(())
}

fn check_display_modes(mut display: Parity<Core, LibretroSession>) -> Result<(), CoreError> {
    let mut settings = vec![0; 8192];
    for (mode, width, height) in [
        (0, 256u32, 224u32),
        (8, 512, 224),
        (12, 512, 239),
        (0, 256, 224),
    ] {
        settings[0] = mode;
        display.restore_battery(&settings)?;
        display.step(Frame::default())?;
        let output = display.step(Frame::default())?;
        assert_eq!(&output.video[..4], &width.to_le_bytes());
        assert_eq!(&output.video[4..8], &height.to_le_bytes());
    }
    display.close(LibretroSession::close)?;
    Ok(())
}

fn check_sa1(mut pair: Parity<Core, LibretroSession>) -> Result<(), CoreError> {
    pair.step(Frame::default())?;
    let ram = pair.memory(Channel::System, |s, host| {
        s.read_memory(host, MemoryRegion::SystemRam)
    })?;
    assert_eq!(ram[0x10] & 15, 11);
    let state = pair.checkpoint()?;
    pair.reset(LibretroSession::reset)?;
    pair.restore(&state)?;
    assert!(pair.checkpoint()? == state);
    pair.step(Frame::default())?;
    pair.close(LibretroSession::close)?;
    Ok(())
}

fn check_sdd1(mut pair: Parity<Core, LibretroSession>, save: &[u8]) -> Result<(), CoreError> {
    pair.step(Frame::default())?;
    let ram = pair.memory(Channel::System, |s, host| {
        s.read_memory(host, MemoryRegion::SystemRam)
    })?;
    assert_eq!(&ram[..3], &[0x4a, 0x6f, 0xeb]);
    let state = pair.checkpoint()?;
    pair.reset(LibretroSession::reset)?;
    pair.restore_battery(save)?;
    pair.restore(&state)?;
    assert_eq!(pair.battery()?, save);
    assert!(pair.checkpoint()? == state);
    pair.step(Frame::default())?;
    pair.close(LibretroSession::close)?;
    Ok(())
}

fn sdd1_probe() -> Vec<u8> {
    let mut rom = vec![0; 0x20_0000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x32, 0x45, 11, 3]);
    rom[0x7ffd] = 0x80;
    // Select page one, then decompress three bytes from $C0:0000 to WRAM.
    let mut code = Vec::new();
    for (base, bytes) in [
        (0x4804u16, &[1][..]),
        (0x4800, &[1, 1]),
        (0x4300, &[8, 0x80, 0, 0, 0xc0, 3, 0]),
        (0x420b, &[1]),
    ] {
        for (i, &value) in bytes.iter().enumerate() {
            let [lo, hi] = (base + i as u16).to_le_bytes();
            code.extend([0xa9, value, 0x8d, lo, hi]);
        }
    }
    code.extend([0x80, 0xfe]);
    rom[..code.len()].copy_from_slice(&code);
    rom[0x10_0000..0x10_0008].copy_from_slice(&[3, 92, 165, 238, 55, 128, 201, 18]);
    rom
}

fn dsp_probe(mode: u8, chip: u8, bank: u8, command: &[u8]) -> Vec<u8> {
    let mut probe = common::counter(false);
    probe[0x7fd5] = mode;
    probe[0x7fd6] = chip;
    probe[0x7ffd] = 0x90;
    let mut code = Vec::new();
    for value in command.iter().copied().chain([1, 0x40, 0, 0x40]) {
        code.extend([0xa9, value, 0x8f, 0, 0x80, bank]); // STA long to DSP
    }
    for offset in 0x10..0x12 {
        code.extend([0xaf, 0, 0x80, bank, 0x85, offset]); // reply to WRAM
    }
    code.extend([0x4c, 0, 0x80]);
    probe[0x1000..0x1000 + code.len()].copy_from_slice(&code);
    probe
}

fn c4_probe() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x20, 0xf3, 5, 0]);
    rom[0x7ffd] = 0x80;
    let code = [
        0xa9, 0xfe, 0x8d, 0, 0x60, // write two workspace bytes
        0xa9, 7, 0x8d, 1, 0x60, 0xa9, 0x40, 0x8d, 0x4f, 0x7f, // checksum
        0xaf, 0x80, 0x7f, 0xbf, 0x85, 0x10, // copy mirrored result to WRAM
        0xaf, 0x81, 0x7f, 0xbf, 0x85, 0x11, 0x80, 0xfe,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom
}

fn spc7110(
    start: impl FnOnce(&[u8]) -> Result<Box<Parity<Core, LibretroSession>>, CoreError>,
) -> Result<(), CoreError> {
    // SPC7110: stream a byte to battery RAM and set an RTC digit. A reset
    // must restart the device without taking either save away from the host.
    let mut board = vec![0; 0x20_0000];
    board[0xffd5..0xffd9].copy_from_slice(&[0x3a, 0xf9, 11, 3]);
    board[0xffde..0xffe0].fill(0xff);
    board[0xfffd] = 0x80;
    board[0x10_0000..0x10_0004].copy_from_slice(&[0, 0, 1, 0]);
    board[0x10_0100..0x10_0102].copy_from_slice(&[211, 26]);
    let mut program = vec![
        0x9c, 6, 0x48, // start directory entry zero
        0xad, 0, 0x48, // first decoded byte
        0x8d, 0, 0x60, // store in SRAM
    ];
    for (port, value) in [(0x40, 1), (0x41, 3), (0x41, 0), (0x41, 7)] {
        program.extend([0xa9, value, 0x8d, port, 0x48]);
    }
    program.extend([0x80, 0xfe]);
    board[0x8000..0x8000 + program.len()].copy_from_slice(&program);
    let mut pair = start(&board)?;
    pair.step(Frame::default())?;
    let state = pair.checkpoint()?;
    assert_eq!(pair.battery()?[0], 0xc0);
    let newer = vec![0xab; 8192];
    pair.restore_battery(&newer)?;
    pair.reset(LibretroSession::reset)?;
    pair.restore(&state)?;
    assert_eq!(pair.battery()?, newer);
    let calendar = pair.rtc()?;
    assert_eq!(calendar.len(), 20);
    assert_eq!(calendar[0], 7);
    assert!(pair.checkpoint()? == state);
    pair.step(Frame::default())?;
    assert_eq!(pair.battery()?, newer);
    pair.close(LibretroSession::close)?;

    Ok(())
}

fn gsu_counter() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x20, 0x15, 5, 0]);
    rom[0x7ffc..].copy_from_slice(&[0, 0x80, 0, 0x81]);
    let program = [
        0xa9, 0x18, 0x8d, 0x3a, 0x30, // grant ROM and RAM
        0xa9, 0x82, 0x8d, 0x1f, 0x30, // start at $8200
        0x58, 0xcb, // CLI; WAI
        0xad, 0, 0x60, 0x85, 0x11, // read result through the small RAM window
        0x80, 0xfe,
    ];
    rom[..program.len()].copy_from_slice(&program);
    rom[0x100..0x106].copy_from_slice(&[0xad, 0x31, 0x30, 0x85, 0x10, 0x40]);
    rom[0x200..0x400].fill(1); // NOPs span the end of the first GSU slice
    rom[0x400..0x404].copy_from_slice(&[0x41, 0xd0, 0x31, 0]); // LDW (R1); INC R0; STW (R1); STOP
    rom
}

fn check_gsu(mut pair: Parity<Core, LibretroSession>) -> Result<(), CoreError> {
    // Wait for a GSU interrupt after a multi-line RAM update. The IRQ
    // handler acknowledges SFR before returning to the waiting main CPU.

    let mut save = vec![0; 0x8000];
    save[0] = 41;
    pair.restore_battery(&save)?;
    pair.step(Frame::default())?;
    save[0] += 1;
    assert_eq!(pair.battery()?, save);
    let ram = pair.memory(Channel::System, |s, host| {
        s.read_memory(host, MemoryRegion::SystemRam)
    })?;
    assert_eq!(&ram[0x10..0x12], &[0x80, 42]);
    let state = pair.checkpoint()?;
    pair.reset(LibretroSession::reset)?;
    pair.step(Frame::default())?;
    save[0] += 1;
    pair.restore(&state)?;
    assert_eq!(pair.battery()?, save);
    assert!(pair.checkpoint()? == state);
    pair.close(LibretroSession::close)?;

    Ok(())
}
