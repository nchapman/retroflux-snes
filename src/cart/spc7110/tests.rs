use crate::cart::Cartridge;
use crate::system::{System, Target};

fn image(rtc: bool) -> Vec<u8> {
    let mut image = vec![0; 0x30_0000];
    image[0xffd5..0xffd9].copy_from_slice(&[0x3a, if rtc { 0xf9 } else { 0xf5 }, 12, 3]);
    image[0xffde..0xffe0].fill(0xff);
    image[0xfffd] = 0x80;
    image[0x10_0000] = 17;
    image[0x20_0000] = 29;
    for mode in 0..3 {
        let entry = 0x10_0004 + 4 * mode;
        image[entry..entry + 4].copy_from_slice(&[mode as u8, 0, 1, 0]);
    }
    for (i, b) in image[0x10_0100..0x10_1100].iter_mut().enumerate() {
        *b = (i * 71 + 211) as u8;
    }
    image
}

fn board(rtc: bool) -> System {
    System::new(Cartridge::load(&image(rtc)).unwrap())
}

#[test]
fn spc7110_windows_battery_and_data_stream() {
    for rtc in [false, true] {
        let mut s = board(rtc);
        assert_eq!(s.cart.battery_bytes(), 8192);
        assert_eq!(s.cart.device.rtc().is_some(), rtc);
        assert_eq!(s.target(0x20_6000), Target::Open);
        assert_eq!(s.target(0x10_8000), Target::Open);
        // On the pin $4830 reads back but does not gate the write map.
        s.poke(9, 0x6010);
        assert_eq!(s.peek(0x30_6010), 9);
        s.poke(0x80, 0x4830);
        assert_eq!(s.peek(0x4830), 0x80);
        s.poke(42, 0x30_6010);
        assert_eq!(s.peek(0x6010), 42);
        s.poke(0, 0x4830);
        s.poke(2, 0x6010);
        assert_eq!(s.peek(0x6010), 2);
        assert_eq!(s.peek(0xd0_0000), 17);
        assert_eq!(s.peek(0xe0_0000), 29);
        s.poke(3, 0x80_4831);
        assert_eq!(s.peek(0xd0_0000), 29);
        s.poke(1, 0x4811);
        s.poke(0, 0x4812);
        assert_eq!(s.peek(0x4810), 0);
        s.poke(0, 0x4813);
        s.poke(10, 0x4818);
        s.poke(255, 0x4814);
        s.poke(255, 0x4815);
        assert_eq!(s.peek(0x4810), 17);
        assert_eq!(s.peek(0x4814), 0);
    }
}

#[test]
fn spc7110_signed_math_and_ready_latch() {
    let mut s = board(false);
    s.poke(1, 0x482e);
    for port in 0x4820..0x4824 {
        s.poke(255, port);
    }
    s.poke(249, 0x4820);
    s.poke(3, 0x4826);
    s.poke(0, 0x4827);
    assert_eq!(s.peek(0x4828), 254);
    assert_eq!(s.peek(0x482c), 255);
    assert_eq!(s.peek(0x482f), 128);
    assert_eq!(s.peek(0x482f), 0);
}

#[test]
fn spc7110_decode_and_seek_all_formats() {
    // Weighted sums observed on the pin for the synthetic ramp above.
    let mut s = board(false);
    for (entry, checksum) in [(1, 0x40ef64), (2, 0x4134b8), (3, 0x3f3bd0)] {
        s.poke(entry, 0x4804);
        s.poke(0, 0x4805);
        s.poke(0, 0x4806);
        assert_eq!(s.peek(0x480c), 128);
        assert_eq!(s.peek(0x480c), 0);
        let bytes: Vec<_> = (0..256).map(|i| s.peek(0x50_0000 + i)).collect();
        assert_eq!(
            bytes
                .iter()
                .enumerate()
                .map(|(i, &b)| (i + 1) * usize::from(b))
                .sum::<usize>(),
            checksum,
            "entry {entry}"
        );
        s.poke(13, 0x4805);
        s.poke(0, 0x4806);
        for &expected in &bytes[13 << (entry - 1)..] {
            assert_eq!(s.peek(0x4800), expected);
        }
    }
}

#[test]
fn spc7110_dma_holds_source_and_counts_bytes() {
    let mut s = board(false);
    s.poke(1, 0x4804);
    s.poke(0, 0x4806);
    s.poke(4, 0x4809);
    for (i, value) in [0, 0x80, 0, 0x48, 0, 4, 0].into_iter().enumerate() {
        s.poke(value, 0x4300 + i as u32);
    }
    s.dma_transfer(0);
    assert_eq!(s.dma.channels[0].a_address, 0x4800);
    assert_eq!(s.peek(0x4809), 0);
    assert_eq!(&s.wram[..4], &[0xc0, 0xc1, 9, 13]);
}

#[test]
fn expanded_board_does_not_mirror_data_into_empty_program_socket() {
    let mut rom = image(true);
    rom.resize(0x50_0000, 0);
    rom[0xffd7] = 13;
    rom[0x40_0020] = 0x84;
    rom[0x40_ffd5] = 0x35;
    rom[0x40_ffd7] = 13;
    rom[0x40_fffd] = 0x80;
    let mut s = System::new(Cartridge::load(&rom).unwrap());
    assert_eq!(s.peek(0x40_0020), 0);
    s.poke(3, 0x4833);
    assert_eq!(s.peek(0xf0_0020), 0x84);
    rom.truncate(0x10_0000);
    assert!(Cartridge::load(&rom).is_err());
}

#[test]
fn spc7110_math_reset_zero_divisor_and_overflow() {
    let mut s = board(false);
    for i in 0..=5 {
        s.poke(255, 0x4820 + i);
    }
    let result =
        |s: &mut System| u32::from_le_bytes(std::array::from_fn(|i| s.peek(0x4828 + i as u32)));
    assert_eq!(result(&mut s), 0xfffe0001);
    s.poke(0, 0x4827);
    assert_eq!(result(&mut s), 0);
    assert_eq!([s.peek(0x482c), s.peek(0x482d)], [255; 2]);
    s.poke(1, 0x482e);
    for i in 0..14 {
        assert_eq!(s.peek(0x4820 + i), 0);
    }
    s.poke(128, 0x4823);
    s.poke(255, 0x4826);
    s.poke(255, 0x4827);
    assert_eq!(result(&mut s), 0x80000000);
}

#[test]
fn direct_read_steps_and_adjustment_latches() {
    let mut s = board(false);
    s.poke(0xff, 0x4818);
    assert_eq!(s.peek(0x4818), 0);
    for port in 0x4811..=0x4813 {
        s.poke(0, port);
    }
    s.poke(0x05, 0x4818);
    s.poke(255, 0x4816);
    s.poke(255, 0x4817);
    assert_eq!(s.peek(0x4810), 17);
    for i in 0..3 {
        assert_eq!(s.peek(0x4811 + i), 255);
    }
    s.poke(0x42, 0x4818);
    s.poke(0, 0x4815);
    assert_eq!(s.peek(0x4811), 255);
    s.poke(1, 0x4814);
    for i in 0..3 {
        assert_eq!(s.peek(0x4811 + i), 0);
    }
    s.poke(0x62, 0x4818);
    s.poke(1, 0x4815);
    s.poke(0, 0x4814);
    assert_eq!(s.peek(0x481a), 211);
    assert_eq!(s.peek(0x4812), 1);
    s.poke(0x70, 0x4818);
    s.peek(0x481a);
    assert_eq!(s.peek(0x4815), 2);
}

fn select(s: &mut System, mode: u8, index: u8) {
    s.poke(1, 0x4840);
    s.poke(mode, 0x4841);
    s.poke(index, 0x4841);
}

#[test]
fn spc7110_rtc_serial_calendar_hold_and_rounding() {
    let mut s = board(true);
    select(&mut s, 3, 0);
    for digit in [9, 5, 9, 5, 3, 2, 8, 2, 2, 0, 0, 0, 1, 1] {
        s.poke(digit, 0x4841);
    }
    assert_eq!(s.peek(0x4842), 128);
    assert_eq!(s.peek(0x4842), 0);
    for _ in 0..60 {
        s.cart.device.frame(false);
    }
    select(&mut s, 12, 0);
    assert_eq!(s.peek(0x4841), 9);
    select(&mut s, 3, 13);
    s.poke(8, 0x4841);
    select(&mut s, 12, 0);
    for digit in [0, 0, 0, 0, 0, 0, 9, 2, 2, 0, 0, 0, 2] {
        assert_eq!(s.peek(0x4841), digit);
    }
    for _ in 0..60 {
        s.cart.device.frame(false);
    }
    s.poke(0, 0x4841);
    assert_eq!(s.peek(0x4841), 1);
    select(&mut s, 3, 15);
    s.poke(1, 0x4841);
    assert_eq!(s.peek(0x4841), 0);
    s.poke(0, 0x4840);
    assert_eq!(s.peek(0x4841), 0);
    let mut no_clock = board(false);
    no_clock.open_bus = 0x77;
    assert_eq!(no_clock.peek(0x4841), 0x77);
}

#[test]
fn spc7110_snapshot_resumes_partial_tiles_and_excludes_persistent_bytes() {
    use crate::Core;
    use retroflux_sdk::{Content, Load};
    let rom = image(true);
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    for entry in 1..=3 {
        let s = &mut core.system;
        s.poke(entry, 0x4804);
        s.poke(0, 0x4806);
        s.poke(1, 0x4831);
        for _ in 0..5 {
            s.peek(0x4800);
        }
        select(s, 12, 6);
        let mut state = vec![0; core.snapshot_size()];
        core.save_snapshot(&mut state).unwrap();
        let drain = |s: &mut System| (0..200).map(|_| s.peek(0x4800)).collect::<Vec<_>>();
        let expected = drain(&mut core.system);
        core.system.soft_reset();
        assert_eq!(core.system.peek(0x4800), 0);
        assert_eq!(core.system.peek(0xd0_0000), 17);
        core.system.cart.sram_mut()[0] = entry;
        core.system.cart.device.rtc_mut().unwrap()[6] = entry + 4;
        core.restore_snapshot(&state).unwrap();
        assert_eq!(core.system.peek(0x6000), entry);
        assert_eq!(core.system.peek(0x4841), entry + 4);
        assert_eq!(core.system.peek(0xd0_0000), 29);
        assert_eq!(drain(&mut core.system), expected);
        // A corrupt tile cursor must not be accepted even with a new digest.
        let (payload, checksum) = state.split_at_mut(core.snapshot_size() - 32);
        payload[payload.len() - 4] = 255; // tile cursor precedes three serial fields
        checksum.copy_from_slice(blake3::hash(payload).as_bytes());
        assert!(core.restore_snapshot(&state).is_err());
    }
}

#[test]
fn incomplete_page_does_not_alias_the_start_of_the_data_chip() {
    let mut rom = image(false);
    rom.truncate(0x28_0000);
    let mut s = System::new(Cartridge::load(&rom).unwrap());
    assert_eq!(s.peek(0xe0_0000), 29);
    assert_eq!(s.peek(0xe8_0000), 0);
    // Directory, sequential and compressed bit reads wrap instead.
    s.poke(0x18, 0x4813);
    s.poke(0, 0x4811);
    s.poke(0, 0x4812);
    assert_eq!(s.peek(0x4810), 17);
    s.poke(0x18, 0x4803);
    s.poke(1, 0x4804);
    s.poke(0, 0x4806);
    assert_eq!(s.peek(0x4800), 0xc0);
    // The first record has an invalid format; it must not reuse the old tile.
    s.poke(0, 0x4804);
    s.poke(0xff, 0x4806);
    assert_eq!(s.peek(0x4800), 0);
    assert_eq!(s.peek(0x4809), 0xfe);
    assert_eq!(s.peek(0x480a), 0xff);
}
