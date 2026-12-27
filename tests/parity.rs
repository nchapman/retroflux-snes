//! Run after building the workspace so we load the matching debug export.
mod common;

use native_retroflux_snes::Core;
use retroflux_compare::{
    Channel,
    parity::{Frame, Parity, buttons},
};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession, MemoryRegion};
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

#[test]
#[ignore = "requires cargo build --locked --workspace; run by mise run check"]
fn native_and_export_share_saves_snapshots_and_cartridge_devices() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let rom = common::counter(true);
    let content = dir.path().join("counter.sfc");

    let library = std::env::current_exe()?
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{DLL_PREFIX}retroflux_snes_libretro{DLL_SUFFIX}"));
    let start = |image: &[u8]| -> Result<_, CoreError> {
        std::fs::write(&content, image)?;
        let native = NativeSession::<Core>::load(Content::Bytes(image))?;
        let dirs = Directories {
            system: dir.path().join("system"),
            save: dir.path().join("save"),
        };
        #[allow(unsafe_code, reason = "exercise the trusted workspace cdylib")]
        // SAFETY: only this workspace's synchronous export is loaded; each
        // deinit clears the export before we reinitialize it on this thread.
        let core = unsafe { LibretroCore::open_reusable(&library) }?;
        Ok(Parity::start(native, |host| {
            core.start(host, Some(&content), dirs)
        })?)
    };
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
    for (chip, command, expected) in [(3, 0, 0x2000u16), (5, 9, 0x4000)] {
        let mut probe = common::counter(false);
        probe[0x7fd6] = chip;
        probe[0x7ffd] = 0x90;
        let mut code = Vec::new();
        for value in [command, 1, 0x40, 0, 0x40] {
            code.extend([0xa9, value, 0x8f, 0, 0x80, 0x20]); // STA $208000
        }
        for offset in 0x10..0x12 {
            code.extend([0xaf, 0, 0x80, 0x20, 0x85, offset]); // reply to WRAM
        }
        code.extend([0x4c, 0, 0x80]);
        probe[0x1000..0x1000 + code.len()].copy_from_slice(&code);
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
    let probe = sa1_message();
    let mut pair = start(&probe)?;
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

    let mut clock = vec![0; 0x50_0000];
    clock[0x40_8000..0x40_8002].copy_from_slice(&[0x80, 0xfe]);
    clock[0x40_ffd5..0x40_ffd9].copy_from_slice(&[0x35, 0x55, 13, 3]);
    clock[0x40_fffd] = 0x80;
    let mut pair = start(&clock)?;
    pair.step(Frame::default())?;
    let rtc = pair.memory(Channel::Rtc, |s, host| {
        s.read_memory(host, MemoryRegion::Rtc)
    })?;
    assert_eq!(rtc.len(), 20);
    assert_eq!(&rtc[6..13], &[1, 0, 1, 0, 0, 10, 6]);
    pair.close(LibretroSession::close)?;
    Ok(())
}
