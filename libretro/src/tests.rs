//! Exercise the exported ABI with a cartridge that enables pseudo-hires.

#[path = "../../tests/common/mod.rs"]
mod common;
#[path = "../../tests/common/display.rs"]
mod display;

use retroflux_libretro_export::sys;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;

// SAFETY: the SDK verifies the generated export signatures against libretro.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_input_state(cb: sys::retro_input_state_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_set_audio_sample_batch(cb: sys::retro_audio_sample_batch_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, len: usize) -> bool;
    fn retro_unserialize(data: *const c_void, len: usize) -> bool;
    fn retro_run();
    fn retro_reset();
    fn retro_unload_game();
    fn retro_deinit();
}

// The exported core has one owner thread at a time, including in tests.
static EXPORT: std::sync::Mutex<()> = std::sync::Mutex::new(());

thread_local! {
    static PIXELS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static SAMPLES: RefCell<Vec<i16>> = const { RefCell::new(Vec::new()) };
    static ACCEPT: Cell<bool> = const { Cell::new(false) };
    static SIZE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static REQUEST: Cell<Option<(u32, u32, u32)>> = const { Cell::new(None) };
}

unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    // Only accept viewport updates: a full AV reset can tear down the frontend's
    // drivers during retro_run, even though timing and buffer limits are fixed.
    if command == sys::RETRO_ENVIRONMENT_SET_GEOMETRY {
        // SAFETY: SET_GEOMETRY supplies one live geometry structure.
        let g = unsafe { *data.cast::<sys::retro_game_geometry>() };
        REQUEST.set(Some((g.base_width, g.max_width, g.base_height)));
        return ACCEPT.get();
    }
    command == sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
}

unsafe extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    if data.is_null() {
        return;
    }
    PIXELS.with_borrow_mut(|pixels| {
        pixels.clear();
        for row in 0..height as usize {
            // SAFETY: the synchronous RGB565 callback provides width pixels per row.
            let bytes = unsafe {
                std::slice::from_raw_parts(data.cast::<u8>().add(row * pitch), width as usize * 2)
            };
            pixels.extend_from_slice(bytes);
        }
    });
    SIZE.set((width, height));
}

unsafe extern "C" fn poll() {}
unsafe extern "C" fn input(_: u32, _: u32, _: u32, _: u32) -> i16 {
    0
}
unsafe extern "C" fn audio(data: *const i16, frames: usize) -> usize {
    if frames != 0 {
        // SAFETY: each frame contains two i16 samples valid during this call.
        let samples = unsafe { std::slice::from_raw_parts(data, frames * 2) };
        SAMPLES.with_borrow_mut(|all| all.extend_from_slice(samples));
    }
    frames
}

fn run_display_mode(setini: u8) {
    SIZE.set((0, 0));
    SAMPLES.with_borrow_mut(Vec::clear);
    REQUEST.set(None);
    let mut rom = vec![0u8; 0x8000];
    // Set display mode, write a red backdrop, unblank and store brightness in RAM.
    let code = [
        0xa9, setini, 0x8d, 0x33, 0x21, 0x9c, 0x21, 0x21, 0xa9, 31, 0x8d, 0x22, 0x21, 0x9c, 0x22,
        0x21, 0xa9, 15, 0x8d, 0x00, 0x21, 0x8f, 0, 0, 0x70, 0x80, 0xfe,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd6] = 2;
    rom[0x7fd7] = 5;
    rom[0x7fd8] = 3;
    rom[0x7fde..0x7fe0].fill(0xff);
    rom[0x7ffd] = 0x80;
    let mut host = TestHost::<native_core::Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(2).unwrap();
    let save = host.save_ram().unwrap();
    assert_eq!(save[0], 15);
    let game = sys::retro_game_info {
        path: ptr::null(),
        data: rom.as_ptr().cast(),
        size: rom.len(),
        meta: ptr::null(),
    };
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: callbacks are static, the ROM and AV output live through deinit,
    // and all calls occur serially on this thread without reentry.
    let av = unsafe {
        retro_set_environment(Some(environment));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_init();
        assert!(retro_load_game(&game));
        retro_get_system_av_info(info.as_mut_ptr());
        retro_run();
        retro_run();
        let id = sys::RETRO_MEMORY_SAVE_RAM;
        assert_eq!(retro_get_memory_size(id), save.len());
        let ram = retro_get_memory_data(id).cast::<u8>();
        assert!(!ram.is_null());
        // The loaded core exposes this buffer until unload.
        assert_eq!(std::slice::from_raw_parts(ram, save.len()), save);
        retro_unload_game();
        retro_deinit();
        info.assume_init()
    };
    let initial = host.av.changes().first().unwrap();
    let geometry = av.geometry;
    assert_eq!(initial.geometry.width, geometry.base_width);
    assert_eq!(initial.geometry.height, geometry.base_height);
    assert_eq!(initial.geometry.aspect_ratio, Some(geometry.aspect_ratio));
    assert_eq!(initial.frames_per_second, av.timing.fps);
    assert_eq!(initial.sample_rate_hz, av.timing.sample_rate);
    let native = host.video.last_frame().unwrap();
    let (width, height) = SIZE.get();
    assert_eq!(width, native.width);
    assert_eq!(native.height, if setini & 4 == 0 { 224 } else { 239 });
    assert!(native.data.iter().any(|&byte| byte != 0));
    // A host rejecting overscan receives only the top 224 rows.
    let visible = width as usize * height as usize * 2;
    assert!(PIXELS.with_borrow(|pixels| *pixels == native.data[..visible]));
    let samples = host.audio.samples().iter().flat_map(|s| [s.left, s.right]);
    assert!(SAMPLES.with_borrow(|audio| samples.eq(audio.iter().copied())));
    assert_eq!((geometry.base_width, geometry.max_width), (256, 512));
    assert_eq!((geometry.base_height, geometry.max_height), (224, 239));
}

#[test]
fn wide_frames_fit_the_advertised_buffer_with_or_without_overscan() {
    let _guard = EXPORT.lock().unwrap();
    ACCEPT.set(false);
    run_display_mode(8);
    assert_eq!(REQUEST.get(), None);
    assert_eq!(SIZE.get(), (512, 224));

    run_display_mode(12);
    assert_eq!(REQUEST.get(), Some((256, 512, 239)));
    assert_eq!(SIZE.get(), (512, 224));

    ACCEPT.set(true);
    run_display_mode(12);
    assert_eq!(REQUEST.get(), Some((256, 512, 239)));
    assert_eq!(SIZE.get(), (512, 239));
}

#[test]
fn live_mode_switches_and_reset_keep_the_same_host_save() {
    let _guard = EXPORT.lock().unwrap();
    let rom = display::cartridge();
    let game = sys::retro_game_info {
        path: ptr::null(),
        data: rom.as_ptr().cast(),
        size: rom.len(),
        meta: ptr::null(),
    };
    // SAFETY: serialized calls with live ROM and static callbacks. The host
    // owns the checked save region from successful load through unload.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_init();
        assert!(retro_load_game(&game));
        let id = sys::RETRO_MEMORY_SAVE_RAM;
        assert_eq!(retro_get_memory_size(id), 8192);
        let ram = retro_get_memory_data(id).cast::<u8>();
        assert!(!ram.is_null());
        *ram.add(1) = 40;
        *ram.add(8191) = 99;
        for (mode, accept, width, height, request) in [
            (0, false, 256, 224, None),
            (8, false, 512, 224, None),
            (4, false, 256, 224, Some(239)),
            (12, true, 512, 239, Some(239)),
            (0, false, 256, 239, Some(224)),
            (0, true, 256, 224, Some(224)),
        ] {
            *ram = mode;
            ACCEPT.set(accept);
            REQUEST.set(None);
            SAMPLES.with_borrow_mut(Vec::clear);
            retro_run();
            SIZE.set((0, 0));
            retro_run();
            assert_eq!(SIZE.get(), (width, height));
            assert_eq!(REQUEST.get(), request.map(|h| (256, 512, h)));
            assert!(SAMPLES.with_borrow(|audio| !audio.is_empty()));
            PIXELS.with_borrow(|pixels| {
                assert_eq!(pixels.len(), width as usize * height as usize * 2);
                let rows = if mode & 4 == 0 { 224 } else { height };
                let visible = (width * rows * 2) as usize;
                let red = 0x7800u16.to_ne_bytes();
                let pattern: &[u8] = if width == 512 {
                    &[0, 0, red[0], red[1], 0, 0, 0, 0]
                } else {
                    &[red[0], red[1], 0, 0]
                };
                assert!(
                    pixels[..visible]
                        .chunks(pattern.len())
                        .all(|dots| dots == pattern)
                );
                assert!(pixels[visible..].iter().all(|&byte| byte == 0));
            });
            assert_eq!(*ram.add(1), 41);
        }
        *ram = 12;
        retro_reset();
        assert_eq!(retro_get_memory_data(id).cast::<u8>(), ram);
        assert_eq!(*ram.add(1), 41);
        retro_run();
        retro_run();
        assert_eq!(SIZE.get(), (512, 239));
        assert_eq!(*ram.add(1), 42);
        assert_eq!(*ram.add(8191), 99);
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn snapshots_cross_the_abi_in_both_directions_without_touching_battery() {
    let _guard = EXPORT.lock().unwrap();
    cross_restore(false);
    cross_restore(true);
}

fn cross_restore(battery: bool) {
    let rom = common::counter(battery);
    let load = || TestHost::<native_core::Core>::load(Content::Bytes(&rom)).unwrap();
    let mut native = load();
    native.run_frames(4).unwrap();
    let state = native.capture_state().unwrap();
    let size = state.len();
    let mut exported = vec![0; size];
    let game = sys::retro_game_info {
        path: ptr::null(),
        data: rom.as_ptr().cast(),
        size: rom.len(),
        meta: ptr::null(),
    };
    ACCEPT.set(true);
    // SAFETY: static callbacks and live ROM and state buffers; all ABI calls
    // are serialized on this thread and the memory views end before unload.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_init();
        assert!(retro_load_game(&game));
        assert_eq!(retro_serialize_size(), size);
        assert!(!retro_serialize(ptr::null_mut(), size));
        assert!(!retro_unserialize(state.as_ptr().cast(), size - 1));
        let id = sys::RETRO_MEMORY_SAVE_RAM;
        let ram = retro_get_memory_data(id).cast::<u8>();
        if battery {
            // The receiving host has a newer save than the snapshot's author.
            assert_eq!(retro_get_memory_size(id), 8192);
            assert!(!ram.is_null());
            *ram = 17;
            native
                .restore_save_ram(std::slice::from_raw_parts(ram, 8192))
                .unwrap();
        }
        assert!(retro_unserialize(state.as_ptr().cast(), size));
        if battery {
            assert_eq!(retro_get_memory_data(id).cast::<u8>(), ram);
            assert_eq!(*ram, 17);
        }
        assert!(retro_serialize(exported.as_mut_ptr().cast(), size));
        assert!(state == exported);
        compare_step(&mut native);
        assert!(retro_serialize(exported.as_mut_ptr().cast(), size));
        assert!(exported != state);
        assert!(native.capture_state().unwrap() == exported);
        let mut resumed = load();
        if battery {
            assert_eq!(*ram, 18);
            resumed
                .restore_save_ram(&native.save_ram().unwrap())
                .unwrap();
        }
        resumed.restore_state(&exported).unwrap();
        compare_step(&mut resumed);
        if battery {
            assert_eq!(*ram, 19);
        }
        check_rejection(&mut resumed, exported);
        retro_unload_game();
        retro_deinit();
    }
}

fn check_rejection(resumed: &mut TestHost<native_core::Core>, mut exported: Vec<u8>) {
    let size = exported.len();
    let save = resumed.save_ram().unwrap();
    let id = sys::RETRO_MEMORY_SAVE_RAM;
    // SAFETY: cross_restore holds exclusive access to the loaded export.
    // State buffers live through each call and save RAM is checked before use.
    unsafe {
        let ram = retro_get_memory_data(id).cast::<u8>();
        // An exact-size checksum failure reaches the machine, unlike a short buffer.
        let before = resumed.capture_state().unwrap();
        exported[size - 1] ^= 1;
        assert!(!retro_unserialize(exported.as_ptr().cast(), size));
        assert!(retro_serialize(exported.as_mut_ptr().cast(), size));
        assert!(exported == before);
        if !save.is_empty() {
            assert!(!ram.is_null());
            assert_eq!(retro_get_memory_size(id), save.len());
            assert_eq!(retro_get_memory_data(id).cast::<u8>(), ram);
            assert_eq!(std::slice::from_raw_parts(ram, save.len()), save);
        }
        compare_step(resumed);
        assert!(retro_serialize(exported.as_mut_ptr().cast(), size));
        assert!(exported == resumed.capture_state().unwrap());
        if !save.is_empty() {
            assert_eq!(retro_get_memory_data(id).cast::<u8>(), ram);
            assert_eq!(*ram, 20);
        }
    }
}

fn compare_step(host: &mut TestHost<native_core::Core>) {
    let start = host.audio.samples().len();
    host.run_frames(1).unwrap();
    SAMPLES.with_borrow_mut(Vec::clear);
    PIXELS.with_borrow_mut(Vec::clear);
    // SAFETY: called with a loaded export, synchronous static callbacks and
    // exclusive access. Each memory view is read before the next ABI call.
    unsafe {
        retro_run();
        for id in [sys::RETRO_MEMORY_SYSTEM_RAM, sys::RETRO_MEMORY_VIDEO_RAM] {
            let bytes = if id == sys::RETRO_MEMORY_SYSTEM_RAM {
                host.session().system_ram()
            } else {
                host.session().video_ram()
            };
            assert_eq!(retro_get_memory_size(id), bytes.len());
            let ram = retro_get_memory_data(id).cast::<u8>();
            assert!(!ram.is_null());
            assert!(std::slice::from_raw_parts(ram, bytes.len()) == bytes);
        }
    }
    let frame = host.video.last_frame().unwrap();
    assert_eq!(SIZE.get(), (frame.width, frame.height));
    assert_eq!(SIZE.get(), (512, 239));
    assert!(PIXELS.with_borrow(|pixels| *pixels == frame.data));
    let samples = host.audio.samples()[start..]
        .iter()
        .flat_map(|s| [s.left, s.right]);
    assert!(SAMPLES.with_borrow(|audio| audio.iter().any(|&s| s != 0) && samples.eq(audio.iter().copied())));
}
