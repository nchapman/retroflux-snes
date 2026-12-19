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

#[test]
#[ignore = "requires cargo build --locked --workspace; run by mise run check"]
fn counter_keeps_host_save_across_restore_reset_and_restart() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let rom = common::counter(true);
    let content = dir.path().join("counter.sfc");
    std::fs::write(&content, &rom)?;
    let library = std::env::current_exe()?
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{DLL_PREFIX}retroflux_snes_libretro{DLL_SUFFIX}"));
    let start = || -> Result<_, CoreError> {
        let native = NativeSession::<Core>::load(Content::Bytes(&rom))?;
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
    let mut pair = start()?;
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

    let mut restarted = start()?;
    assert_ne!(restarted.battery()?, save);
    restarted.restore_battery(&save)?;
    restarted.step(Frame::default())?;
    restarted.step(Frame::default())?;
    save[0] += 1;
    assert_eq!(restarted.battery()?, save);
    restarted.close(LibretroSession::close)?;
    Ok(())
}
