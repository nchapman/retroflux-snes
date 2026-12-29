//! Original synthetic register packets. All commands enter through the CPU
//! port; no chip firmware or cartridge data is required.

use super::C4;

fn run(chip: &mut C4, command: u8) {
    chip.write(0x7f4f, command, &[0]);
}

#[test]
fn transfer_crosses_a_rom_bank_and_stops_at_the_aperture_end() {
    let mut chip = C4::new();
    let mut rom = vec![0; 0x10000];
    rom[0x7ffe..0x8002].copy_from_slice(&[1, 2, 3, 4]);
    chip.put_long(0x1f40, 0xfffe);
    chip.put(0x1f43, 4);
    chip.put(0x1f45, 0x6000);
    chip.write(0x7f47, 0, &rom);
    assert_eq!(&chip.ram[..4], &[1, 2, 3, 4]);
    chip.put(0x1f45, -1);
    chip.put(0x1f43, -1);
    chip.write(0x7f47, 1, &rom);
    assert_eq!(chip.read(0x7fff), 1);
    assert_eq!(&chip.ram[..4], &[1, 2, 3, 4]);
}

#[test]
fn diagnostics_select_registers_and_checksum_only_the_low_two_kib() {
    let mut c = C4::new();
    c.write(0x7f4d, 14, &[0]);
    run(&mut c, 0x3c);
    assert_eq!(c.read(0x7f80), 15);
    run(&mut c, 0x89);
    assert_eq!(c.long(0x1f80), 0x054336);
    run(&mut c, 0x5c);
    assert_eq!(c.long(18), 1 << 23);
    assert_eq!(c.long(21), (1 << 23) - 1);
    assert_eq!(c.long(45), 0xfeff);
    c.ram[..0x801].fill(0xff);
    run(&mut c, 0x40);
    assert_eq!(c.word(0x1f80), 0xf800);
    assert_eq!(c.read(0x7f82), 5);
}

#[test]
fn fixed_point_commands_preserve_sign_scale_and_24_bit_boundaries() {
    let mut c = C4::new();
    c.put(0x1f81, 12);
    c.put(0x1f83, 4);
    run(&mut c, 5);
    assert_eq!(c.word(0x1f80), 768);
    c.put(0x1f83, 0);
    run(&mut c, 5);
    assert_eq!(c.word(0x1f80), 0);
    c.put_long(0x1f80, -0x800000);
    run(&mut c, 0x54);
    assert_eq!((c.long(0x1f83), c.long(0x1f86)), (0, 1 << 22));
    c.put(0x1f80, -3);
    c.put(0x1f83, 4);
    c.put(0x1f86, 500);
    run(&mut c, 0x0d);
    assert_eq!([c.signed(0x1f89), c.signed(0x1f8c)], [-294, 396]);
    run(&mut c, 0x15);
    assert_eq!(c.word(0x1f80), 5);
    c.put(0x1f80, -4);
    run(&mut c, 0x1f);
    assert_eq!(c.word(0x1f86), 192);
    c.put(0x1f80, 384);
    c.put(0x1f83, 128);
    run(&mut c, 0x10);
    assert_eq!(c.long(0x1f89), 0x1000000 - 126);
    run(&mut c, 0x13);
    assert_eq!(c.long(0x1f89), 0x1000000 - 32767);
}

#[test]
fn trapezoid_clips_both_window_edges_and_marks_empty_lines() {
    let mut c = C4::new();
    c.put(0x1f86, 250);
    c.put(0x1f89, 1);
    c.put(0x1f8c, 64);
    c.put(0x1f8f, 64);
    c.put(0x1f93, 4);
    run(&mut c, 0x22);
    assert_eq!(&c.ram[0x800..0x804], &[1, 250, 251, 252]);
    assert_eq!(&c.ram[0x900..0x904], &[0, 254, 255, 255]);
    assert_eq!([c.ram[0x807], c.ram[0x907]], [255, 254]);
}

#[test]
fn sprite_expansion_clips_flips_and_preserves_reserved_oam_entries() {
    let mut c = C4::new();
    c.ram[0x626] = 3;
    c.ram[0x620] = 2;
    c.ram[0x200] = 0x2a;
    c.put(0x621, 4);
    c.put(0x220, 12);
    c.put(0x222, 30);
    c.ram[0x224..0x227].copy_from_slice(&[0x40, 0xff, 3]);
    c.put_long(0x227, 0x8001);
    c.put(0x230, 66);
    // First part is off-screen. The second flips back horizontally and
    // wraps its tile number. Object two uses a single large sprite.
    let rom = [0, 2, 0, 127, 0, 1, 0x60, 2, 1, 2];
    c.write(0x7f4f, 0, &rom);
    assert_eq!(c.ram[9], 0);
    assert_eq!(&c.ram[12..20], &[246, 31, 1, 3, 62, 0, 0, 0]);
    assert_eq!(&c.ram[0x200..0x202], &[0xea, 2]);
    assert_eq!(c.ram[21], 0xe0);
    assert_eq!(c.ram[509], 0xe0);
}

#[test]
fn tile_conversion_interleaves_planes_and_observes_row_padding() {
    for (mode, stride) in [(3, 32), (7, 96), (11, 32)] {
        let mut c = C4::new();
        c.ram[0x1f4d] = mode;
        c.ram[0x1f89] = 8;
        c.ram[0x1f8c] = 16;
        c.ram[0x600] = 0xa5;
        c.ram[0x620] = 0xf0;
        if mode == 11 {
            c.put(0x1f86, 256);
            c.put(0x1f8f, 256);
        } else {
            c.put(0x1f8f, 4096);
            c.put(0x1f92, 4096);
        }
        run(&mut c, 0);
        assert_eq!([0, 1, 16, 17].map(|p| c.ram[p]), [128, 64, 128, 64]);
        assert_eq!([0, 1, 16, 17].map(|p| c.ram[p + stride]), [64; 4]);
    }
}

#[test]
fn wave_offsets_apply_to_pairs_of_pixels_across_tile_rows() {
    let mut c = C4::new();
    c.ram[0x1f4d] = 12;
    c.ram[0x1f83] = 127;
    c.ram[0xb7f] = 0xff;
    c.ram[0xa00] = 0xff;
    c.ram[0xa11] = 0xff;
    run(&mut c, 0);
    assert_eq!(c.word(0x20e), 0xc0);
    assert_eq!(c.word(0x400), 0x3f);
    assert_eq!(c.word(0x410), 0xff00);
    assert_eq!(c.word(0x600), 0xff00);
}

#[test]
fn rotation_and_perspective_produce_signed_line_increments() {
    let mut c = C4::new();
    c.put(0x1f81, 6);
    c.put(0x1f84, -2);
    c.ram[0x1f8b] = 32;
    c.put(0x1f90, 128);
    run(&mut c, 0x2d);
    assert_eq!([c.signed(0x1f80), c.signed(0x1f83)], [-1, -3]);
    let mut c = C4::new();
    c.ram[0x1f4d] = 5;
    c.ram[0x1f8c] = 144;
    c.put(0x1f80, 2);
    c.put(1, 77); // first point at zero depth projects to center
    c.put(17, 4);
    c.put(21, -2);
    c.put(25, 149);
    c.put(0xb00, 1);
    c.ram[0xb03] = 1;
    run(&mut c, 0);
    assert_eq!([1, 5, 17, 21].map(|p| c.word(p)), [128, 80, 132, 78]);
    assert_eq!([0x600, 0x602, 0x605].map(|p| c.signed(p)), [5, 256, -128]);
}

#[test]
fn wireframe_continuations_overpaint_both_planes_without_clearing_overlay() {
    let mut c = C4::new();
    let mut rom = [0; 32];
    rom[..10].copy_from_slice(&[0x80, 10, 0x80, 16, 1, 0xff, 0xff, 0x80, 22, 2]);
    rom[17] = 8;
    rom[23] = 8;
    rom[25] = 4;
    c.ram[0x295] = 2;
    c.ram[0x1f90] = 128;
    c.ram[0x300] = 77;
    c.write(0x7f4f, 1, &rom);
    assert_eq!(c.ram[0x300], 0);
    let at = 0x300 + 16 * (6 * 12 + 6);
    assert_eq!(&c.ram[at..at + 6], &[0xf0, 8, 0, 8, 0, 8]);
    c.ram[0x300] = 77;
    c.ram[0x1f4d] = 8;
    c.write(0x7f4f, 0, &rom);
    assert_eq!(c.ram[0x300], 77);
}

#[test]
fn tile_scratch_can_overlap_input_and_scatter_can_end_mid_tile() {
    let mut c = C4::new();
    c.ram[0x1f4d] = 7;
    c.ram[0x1f89] = 64;
    c.ram[0x1f8c] = 48;
    c.put(0x1f8f, 4096);
    c.put(0x1f92, 4096);
    c.ram[0x600] = 1;
    c.ram[0x800] = 1;
    run(&mut c, 0);
    // Six padded tile rows clear the first 384 packed bytes before sampling.
    assert_eq!(c.ram[0], 0);
    assert_eq!(c.ram[640], 0x80);
    let mut c = C4::new();
    c.ram[0x1f4d] = 11;
    c.ram[0x1f89] = 9;
    c.ram[0x1f8c] = 3;
    c.put(0x1f86, 256);
    c.put(0x1f8f, 256);
    c.ram[0x604] = 1;
    run(&mut c, 0);
    assert_eq!((c.ram[32], c.ram[2]), (0x80, 0x80));
}
