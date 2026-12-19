//! Original LoROM programs for dot ordering and display changes during a field.

use native_retroflux_snes::Core;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

/// Write byte registers in bank zero, then spin without touching the PPU.
fn cartridge(writes: &[(u16, u8)]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    for (instruction, &(register, value)) in rom.as_chunks_mut::<5>().0.iter_mut().zip(writes) {
        let [lo, hi] = register.to_le_bytes();
        *instruction = [0xa9, value, 0x8d, lo, hi];
    }
    rom[writes.len() * 5..][..2].copy_from_slice(&[0x80, 0xfe]);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fde..0x7fe0].fill(0xff);
    rom[0x7ffd] = 0x80;
    rom
}

fn stripes(mode: u8) -> Vec<(u16, u8)> {
    let mut writes = vec![
        (0x2100, 0x80),
        (0x2105, mode),
        (0x2107, 4), // BG1 map at word $0400
        (0x2109, 8), // BG3 offset table away from graphics
        (0x2116, 0),
        (0x2117, 0),
    ];
    // Consecutive 4bpp tiles: alternating dots with opposite phases.
    for pattern in [0xaa, 0x55] {
        writes.extend([(0x2118, pattern); 8]);
        writes.extend([(0x2118, 0); 8]);
    }
    writes.extend([
        (0x2121, 0),
        (0x2122, 0),
        (0x2122, 0),
        (0x2122, 31),
        (0x2122, 0),
        (0x212c, 1),
        (0x212d, 1),
    ]);
    writes
}

#[test]
fn hires_pairs_two_tiles_even_with_identical_layer_masks() {
    for mode in [5, 6] {
        let mut writes = stripes(mode);
        writes.push((0x2100, 15));
        let rom = cartridge(&writes);
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        host.run_frames(2).unwrap();
        let frame = host.video.last_frame().unwrap();
        assert_eq!((frame.width, frame.height), (512, 224));
        for (x, dot) in frame.data.as_chunks::<2>().0.iter().enumerate() {
            let red = (x % 16 < 8) == (x % 2 == 0);
            assert_eq!(u16::from_ne_bytes(*dot), if red { 0xf800 } else { 0 });
        }
    }
}

#[test]
fn active_hires_interval_widens_the_whole_field_but_not_the_next() {
    let mut writes = stripes(1);
    writes.push((0x2100, 15));
    // Repeated writes occupy several visible lines on each side of BGMODE.
    writes.extend([(0x2100, 15); 150]);
    writes.push((0x2105, 5));
    writes.extend([(0x2100, 15); 150]);
    writes.push((0x2105, 1));
    let rom = cartridge(&writes);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(1).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!(frame.width, 512);
    // The register writes occur partway through scanlines. The first row
    // still shows forced blank; only rows 6 through 10 use paired tiles.
    for (y, row) in frame.data.as_chunks::<1024>().0.iter().enumerate() {
        let expected = match y {
            0 => [0, 0],
            6..=10 => [0xf800, 0],
            _ => [0xf800; 2],
        };
        let pair = [
            u16::from_ne_bytes([row[0], row[1]]),
            u16::from_ne_bytes([row[2], row[3]]),
        ];
        assert_eq!(pair, expected, "line {y}");
    }
    host.run_frames(1).unwrap();
    assert_eq!(host.video.last_frame().unwrap().width, 256);
}

#[test]
fn hires_sprites_keep_low_resolution_and_carry_math_to_the_next_even_dot() {
    let mut writes = stripes(5);
    writes.extend([(0x2116, 32), (0x2117, 0)]);
    writes.extend([(0x2118, 0xff); 8]);
    writes.extend([(0x2102, 0), (0x2103, 0)]);
    // Adjacent blue sprites: palette zero bypasses math, palette four adds green.
    for byte in [32, 40, 2, 0x30, 40, 40, 2, 0x38] {
        writes.push((0x2104, byte));
    }
    for _ in 2..128 {
        writes.extend([(0x2104, 0), (0x2104, 230), (0x2104, 0), (0x2104, 0)]);
    }
    writes.extend([(0x2104, 0); 32]);
    for index in [129, 193] {
        writes.extend([(0x2121, index), (0x2122, 0), (0x2122, 0x7c)]);
    }
    writes.extend([
        (0x212c, 17),
        (0x212d, 17),
        (0x2131, 16),
        (0x2132, 0x5f),
        (0x2100, 15),
    ]);
    let rom = cartridge(&writes);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(2).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!(frame.width, 512);
    let row = &frame.data.as_chunks::<2>().0[40 * 512..];
    let dots: Vec<_> = row[64..98]
        .iter()
        .copied()
        .map(u16::from_ne_bytes)
        .collect();
    assert_eq!(&dots[..17], &[0x001f; 17]);
    assert_eq!(&dots[17..32], &[0x07ff; 15]);
    assert_eq!(&dots[32..], &[0xffe0, 0]); // green added to BG1, then no math
}
