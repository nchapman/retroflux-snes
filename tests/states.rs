//! ROM-free machine snapshot checks through the native SDK.
mod common;

use native_retroflux_snes::Core;
use retroflux_sdk::{Button, Content, Emulator, Load, Region};
use retroflux_test_host::TestHost;

#[test]
fn volatile_counter_resumes_with_identical_pixels_sound_and_ram() {
    check_counter(0, Region::Ntsc);
}

#[test]
fn restored_audio_uses_the_cartridges_pal_clock_ratio() {
    check_counter(2, Region::Pal);
}

fn check_counter(region_code: u8, region: Region) {
    let mut rom = common::counter(false);
    rom[0x7fd9] = region_code;
    let load = || TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut live = load();
    assert_eq!(live.session().region(), region);
    live.run_frames(4).unwrap();
    assert!(
        live.audio
            .samples()
            .iter()
            .any(|s| s.left != 0 && s.left != s.right)
    );
    assert!(
        live.video
            .last_frame()
            .unwrap()
            .data
            .iter()
            .any(|&b| b != 0)
    );
    assert_eq!(live.session().system_ram()[0], 0x63);
    let state = live.capture_state().unwrap();
    assert!(!state.is_empty());
    let mut resumed = load();
    resumed.restore_state(&state).unwrap();
    assert!(state == resumed.capture_state().unwrap());
    // Each field shifts one bit. After three reads, Start is next on port
    // one, then Up on port two. New input must not reset the shift indices.
    for count in 0x64..=0x67 {
        for host in [&mut live, &mut resumed] {
            host.input.push(
                [
                    ((0, Button::Start.control()), 1),
                    ((1, Button::Up.control()), 1),
                ]
                .into(),
            );
        }
        let start = live.audio.samples().len();
        let resumed_start = resumed.audio.samples().len();
        live.run_frames(1).unwrap();
        resumed.run_frames(1).unwrap();
        let ram = resumed.session().system_ram();
        assert_eq!(ram[0], count);
        assert_eq!(ram[1] & 1, u8::from(count == 0x64));
        assert_eq!(ram[2] & 1, u8::from(count == 0x65));
        assert_eq!(
            resumed.session().video_ram()[usize::from(count - 0x61) * 2],
            count
        );
        assert!(live.session().system_ram() == resumed.session().system_ram());
        assert!(live.session().video_ram() == resumed.session().video_ram());
        assert!(live.video.last_frame().unwrap().data == resumed.video.last_frame().unwrap().data);
        assert!(live.audio.samples()[start..] == resumed.audio.samples()[resumed_start..]);
        assert!(live.capture_state().unwrap() == resumed.capture_state().unwrap());
    }
}

#[test]
fn restore_neither_contains_nor_rewinds_host_battery() {
    let rom = common::counter(true);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut save = vec![0xe9; 8192];
    host.restore_save_ram(&save).unwrap();
    host.run_frames(3).unwrap();
    let state = host.capture_state().unwrap();
    assert!(!state.windows(64).any(|w| w == [0xe9; 64]));
    save[0] = 20;
    host.restore_save_ram(&save).unwrap();
    let mut corrupt = state.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(host.restore_state(&corrupt).is_err());
    assert!(host.capture_state().unwrap() == state);
    assert_eq!(host.save_ram().unwrap(), save);
    host.restore_state(&state).unwrap();
    assert_eq!(host.save_ram().unwrap(), save);
    host.run_frames(1).unwrap();
    save[0] += 1;
    assert_eq!(host.save_ram().unwrap(), save);
    assert_eq!(host.session().system_ram()[0], 21);
}

#[test]
fn startup_option_matches_live_selection_and_rejects_invalid_values() {
    let rom = common::counter(false);
    let load = Load::content(Content::Bytes(&rom));
    let key = "opposing_directions";
    let mut live = TestHost::<Core>::load(load).unwrap();
    let mut enabled = TestHost::<Core>::load(load.options(&[(key, "enabled")])).unwrap();
    let snapshot = enabled.capture_state().unwrap();
    assert!(live.restore_state(&snapshot).is_err());
    live.session_mut().set_option(key, "enabled").unwrap();
    live.restore_state(&snapshot).unwrap();
    assert!(TestHost::<Core>::load(load.options(&[(key, "invalid")])).is_err());
}

#[test]
fn invalid_states_are_atomic_at_the_machine_boundary() {
    let mut rom = common::counter(false);
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    let mut good = vec![0; core.state_bytes()];
    core.serialize(&mut good).unwrap();
    let mut unchanged = vec![0; good.len()];
    let mut reject = |bad: &[u8]| {
        assert!(core.unserialize(bad).is_err());
        core.serialize(&mut unchanged).unwrap();
        assert!(unchanged == good);
    };
    reject(&[]);
    reject(&good[..good.len() - 1]);
    reject(&vec![0; good.len() + 1]);
    for position in [0, 8, good.len() / 2, good.len() - 1] {
        let mut bad = good.clone();
        bad[position] ^= 0x80;
        reject(&bad);
    }
    let mut other = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    other.set_option("opposing_directions", "enabled").unwrap();
    let mut incompatible = vec![0; good.len()];
    other.serialize(&mut incompatible).unwrap();
    reject(&incompatible);
    rom[0x6010] ^= 1; // same header, size, mapper and program
    let other = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    other.serialize(&mut incompatible).unwrap();
    reject(&incompatible);
}

#[test]
fn image_identity_precedes_loader_padding_and_snapshots_do_not_embed_rom() {
    let mut rom = common::counter(false);
    rom[0x3000..0x4000].fill(0xd7);
    rom.push(0);
    let first = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    let mut state = vec![0; first.state_bytes()];
    first.serialize(&mut state).unwrap();
    assert!(!state.windows(64).any(|bytes| bytes == [0xd7; 64]));
    rom.push(0); // same mapped bytes after 8 KiB rounding
    let mut second = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(first.state_bytes(), second.state_bytes());
    assert!(second.unserialize(&state).is_err());
}

#[test]
fn hirom_maximum_volatile_sram_and_live_option_survive_restore_across_reset() {
    let mut rom = vec![0; 0x10000];
    // Increment $20:6000 on each boot; the soft reset retains volatile SRAM.
    rom[0x8000..0x800d].copy_from_slice(&[
        0xaf, 0, 0x60, 0x20, 0x1a, 0x8f, 0, 0x60, 0x20, 0x85, 0, 0x80, 0xfe,
    ]);
    rom[0xffc0..0xffd5].fill(b' ');
    rom[0xffd5..0xffd9].copy_from_slice(&[0x21, 1, 6, 9]);
    rom[0xffde..0xffe0].fill(0xff);
    rom[0xfffd] = 0x80;
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let option = "opposing_directions";
    host.session_mut().set_option(option, "enabled").unwrap();
    let size = host.session().state_bytes();
    assert!(host.save_ram().unwrap().is_empty());
    host.run_frames(1).unwrap();
    assert_eq!(host.session().system_ram()[0], 0x61);
    let first = host.capture_state().unwrap();
    assert_eq!(first.len(), size);
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(host.session().system_ram()[0], 0x62);
    let second = host.capture_state().unwrap();
    host.restore_state(&first).unwrap();
    assert_eq!(host.session().system_ram()[0], 0x61);
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    assert!(second == host.capture_state().unwrap());
    rom[0xffd6] = 2; // battery-backed storage is not in the payload
    let battery = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(size - battery.state_bytes(), 512 * 1024);
}

#[test]
fn vblank_interrupt_wakes_the_restored_waiting_cpu() {
    let mut rom = common::counter(false);
    rom[..10].copy_from_slice(&[
        0x64, 0, 0xa9, 0x80, 0x8d, 0, 0x42, // STZ $00; enable VBlank NMI
        0xcb, 0x80, 0xfd, // WAI; BRA back to WAI
    ]);
    rom[0x1000..0x1003].copy_from_slice(&[0xe6, 0, 0x40]); // INC $00; RTI
    rom[0x7ffa..0x7ffc].copy_from_slice(&0x9000u16.to_le_bytes());
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(1).unwrap();
    let pending = host.capture_state().unwrap();
    host.run_frames(3).unwrap();
    let after = host.capture_state().unwrap();
    assert_eq!(host.session().system_ram()[0], 3);
    host.restore_state(&pending).unwrap();
    host.run_frames(3).unwrap();
    assert!(host.capture_state().unwrap() == after);
}

#[test]
fn host_clock_restore_survives_snapshot_and_ticks_on_the_resumed_prescaler() {
    let mut rom = vec![0; 0x50_0000];
    rom[0x40_8000..0x40_8002].copy_from_slice(&[0x80, 0xfe]);
    rom[0x40_ffd5..0x40_ffd9].copy_from_slice(&[0x35, 0x55, 13, 3]);
    rom[0x40_fffd] = 0x80;
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    host.run_frames(59).unwrap();
    let state = host.capture_state().unwrap();
    host.run_frames(2).unwrap();
    let mut rtc = host.rtc().unwrap();
    assert_eq!(rtc[0], 1);
    rtc[0] = 7;
    host.restore_rtc(&rtc).unwrap();
    host.restore_state(&state).unwrap();
    host.run_frames(1).unwrap();
    rtc[0] = 8;
    assert_eq!(host.rtc().unwrap(), rtc);
}
