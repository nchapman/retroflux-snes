//! Renderer behaviour on hand-built video RAM.

use super::Ppu;

/// Colour `i` of the palette: red level `i`, zero green and blue.
fn palette_colour(i: u8) -> u16 {
    u16::from(i) << 11
}

/// Mode 1 with BG3 on the main screen: tile 1 is 2bpp with row 1
/// solid colour 1 and row 2 solid colour 2; the tile appears in the
/// first and last columns of tilemap row 0 with the given palette.
/// Returns the PPU with lines 0-7 drawn.
fn draw_bg3(palette: u8) -> Ppu {
    let mut ppu = Ppu::new(false);
    for (i, colour) in ppu.cgdata.iter_mut().enumerate() {
        *colour = u16::try_from(i).unwrap_or(0);
    }
    // Tile 1 at byte $10: 2bpp rows of a plane 0 and a plane 1 byte.
    ppu.vram[0x10..0x20].fill(0);
    ppu.vram[0x12] = 0xff;
    ppu.vram[0x15] = 0xff;
    let entry = 1 | u16::from(palette) << 10;
    for column in [0usize, 31] {
        let address = 0x1000 + column * 2;
        ppu.vram[address..address + 2].copy_from_slice(&entry.to_le_bytes());
    }
    let mut fill = [0u8; 0x40];
    for (reg, value) in [
        (0x2105, 0x01),
        (0x2109, 0x0a),
        (0x210c, 0x00),
        (0x212c, 0x04),
        (0x2100, 0x80),
        (0x2100, 0x0f),
    ] {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    ppu.start_frame();
    for line in 0..=7 {
        ppu.render_line(line);
    }
    ppu.render_pending();
    ppu
}

fn draw_full_frame(ppu: &mut Ppu) {
    ppu.start_frame();
    for line in 0..224 {
        ppu.render_line(line);
    }
    ppu.flush();
}

#[test]
fn repeated_rasters_track_tile_palette_line_and_partial_flush_changes() {
    let mut ppu = draw_bg3(0);
    draw_full_frame(&mut ppu);
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(1));
    ppu.vram[0x13] = 0xff;
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(3));
    ppu.cgdata[3] = 5;
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(5));

    // The final registers are unchanged, but line zero saw another offset.
    ppu.start_frame();
    ppu.bg[2].h_offset = 8;
    ppu.render_line(0);
    ppu.bg[2].h_offset = 0;
    for line in 1..224 {
        ppu.render_line(line);
    }
    ppu.flush();
    assert_eq!(ppu.screen[0], 0);
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(5));

    ppu.start_frame();
    ppu.forced_blanking = true;
    ppu.render_line(0);
    ppu.flush();
    ppu.forced_blanking = false;
    assert_eq!(ppu.screen[0], 0);
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(5));
}

#[test]
fn four_bit_tile_updates_follow_both_plane_pairs_and_transparent_fills() {
    let mut ppu = draw_bg3(0);
    // Reuse the tilemap on the 4bpp first layer. Line zero fetches row one.
    ppu.tm = 1;
    ppu.bg[0] = ppu.bg[2];
    for (low, high, colour) in [
        (0, 0, 0),
        (0xff, 0, 1),
        (0xff, 0xff, 5),
        (0, 0, 0),
        (0, 0xff, 4),
    ] {
        ppu.vram[0x22] = low;
        ppu.vram[0x32] = high;
        draw_full_frame(&mut ppu);
        for x in [0, 7, 248, 255] {
            assert_eq!(ppu.screen[x], palette_colour(colour), "x={x}");
        }
    }
}

#[test]
fn indexed_colour_math_matches_the_main_dots_of_pseudo_hires() {
    let mut ppu = draw_bg3(2);
    ppu.ts = ppu.tm;
    ppu.fixed_colour = [4, 7, 16];
    ppu.cgdata[0] = 0x6abc;
    ppu.cgdata[9] = 0x75f0;
    ppu.clip_window1_enable[5] = true;
    ppu.window1_left = 3;
    ppu.window1_right = 138;
    for cgwsel in [0, 2, 0x42, 0x80, 0x92, 0xc2] {
        ppu.cgwsel = cgwsel;
        for cgadsub in [0, 4, 0x20, 0x24, 0x64, 0xa4, 0xe4] {
            ppu.cgadsub = cgadsub;
            for brightness in [9, 15] {
                ppu.brightness = brightness;
                let draw = |ppu: &mut Ppu, wide| {
                    ppu.pseudo_hires = wide;
                    ppu.start_frame();
                    for y in 0..4 {
                        ppu.render_line(y);
                    }
                    ppu.flush();
                    ppu.screen[..4 * 256].to_vec()
                };
                assert_eq!(
                    draw(&mut ppu, false),
                    draw(&mut ppu, true),
                    "CGWSEL={cgwsel:02x} CGADSUB={cgadsub:02x} brightness={brightness}"
                );
            }
        }
    }
}

#[test]
fn layers_without_windows_draw_across_the_full_line() {
    let ppu = draw_bg3(0);
    // Line 0 shows tile row 1 (the reference adds one to the scroll).
    // The tiles span the first and last eight columns.
    for x in [0usize, 7, 248, 255] {
        assert_eq!(ppu.screen[x], palette_colour(1), "line 0, x = {x}");
        assert_eq!(ppu.screen[256 + x], palette_colour(2), "line 1, x = {x}");
    }
    assert_eq!(ppu.screen[2 * 256], 0, "tile row 3 is transparent");
}

#[test]
fn two_bit_entries_take_their_palette_from_bits_10_to_12() {
    let ppu = draw_bg3(2);
    assert_eq!(ppu.screen[0], palette_colour(8 + 1));
    assert_eq!(ppu.screen[256 + 255], palette_colour(8 + 2));
}

/// An 8x8 sprite at the top-left corner on the main screen: tile 0 at
/// the character base, palette 4, with odd rows solid colour 1 and even
/// rows solid colour 2. Returns the PPU with lines 0-7 drawn.
fn draw_sprite() -> Ppu {
    draw_sprites(0, 0)
}

/// The top-left sprite of `draw_sprite`, optionally followed by a
/// second 8x8 sprite four pixels to its right (tile 1, palette 5,
/// every row solid colour 1) once `oamaddl` is 2, with the object
/// address registers set to `oamaddl` and `oamaddh`. Every other
/// sprite is parked below the screen.
fn draw_sprites(oamaddl: u8, oamaddh: u8) -> Ppu {
    let mut ppu = Ppu::new(false);
    // Park every sprite below the screen before placing the test ones.
    for y in ppu.oam.iter_mut().skip(1).step_by(4) {
        *y = 0xf0;
    }
    // 4bpp tile: planes 0 and 1 in bytes $00-$0f, row n at byte 2n.
    for row in 0..8 {
        ppu.vram[row * 2] = if row % 2 == 1 { 0xff } else { 0 };
        ppu.vram[row * 2 + 1] = if row % 2 == 0 { 0xff } else { 0 };
    }
    if oamaddl == 2 {
        for row in 0..8 {
            ppu.vram[32 + row * 2] = 0xff;
        }
        ppu.oam[4..8].copy_from_slice(&[4, 0, 1, 5 << 1]);
        ppu.cgdata[128 + 16 * 5 + 1] = 3;
    }
    ppu.oam[..4].copy_from_slice(&[0, 0, 0, 4 << 1]);
    ppu.cgdata[128 + 16 * 4 + 1] = 1;
    ppu.cgdata[128 + 16 * 4 + 2] = 2;
    let mut fill = [0u8; 0x40];
    for (reg, value) in [
        (0x2100, 0x80),
        (0x2101, 0x00),
        (0x212c, 0x10),
        (0x2102, oamaddl),
        (0x2103, oamaddh),
        (0x2100, 0x0f),
    ] {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    ppu.start_frame();
    for line in 0..=7 {
        ppu.render_line(line);
    }
    ppu.render_pending();
    ppu
}

#[test]
fn pseudo_hires_keeps_sub_dots_independent_when_layer_windows_differ() {
    let mut ppu = draw_bg3(0);
    ppu.pseudo_hires = true;
    ppu.ts = ppu.tm;
    ppu.clip_window1_enable[2] = true;
    ppu.clip_window1_inside[2] = true;
    ppu.window1_left = 1;
    ppu.window1_right = 3;
    let red = palette_colour(1);
    for (tmw, tsw, pair) in [(0, 0, [red, red]), (4, 0, [red, 0]), (0, 4, [0, red])] {
        ppu.tmw = tmw;
        ppu.tsw = tsw;
        ppu.begin_step();
        ppu.start_frame();
        ppu.render_line(0);
        ppu.end_frame(1);
        let dots = &ppu.pictures()[0].pixels;
        assert_eq!(&dots[..2], &[red, red]);
        assert_eq!(&dots[2..4], &pair);
        assert_eq!(&dots[8..10], &[red, red]);
    }
}

#[test]
fn sprite_only_operand_uses_fixed_colour_in_gaps_and_on_empty_lines() {
    let mut ppu = draw_sprite();
    ppu.ts = 0x10;
    ppu.tm = 0;
    ppu.cgdata[0] = 4;
    ppu.fixed_colour = [1, 0, 0];
    ppu.cgwsel = 2;
    ppu.cgadsub = 0x60; // Average backdrop with a sprite, otherwise add fixed colour.
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(3));
    assert_eq!(ppu.screen[8], palette_colour(5));
    assert_eq!(ppu.screen[8 * 256], palette_colour(5));

    ppu.oam[0] = 12;
    ppu.obj_changed = true;
    draw_full_frame(&mut ppu);
    assert_eq!(ppu.screen[0], palette_colour(5));
    assert_eq!(ppu.screen[12], palette_colour(3));
}

#[test]
fn sprites_take_each_row_from_the_sprite_line() {
    let ppu = draw_sprite();
    for y in 0..8usize {
        let expected = palette_colour(if y % 2 == 1 { 1 } else { 2 });
        for x in [0usize, 3, 7] {
            assert_eq!(ppu.screen[y * 256 + x], expected, "line {y}, x = {x}");
        }
        assert_eq!(ppu.screen[y * 256 + 8], 0, "line {y} beyond the sprite");
    }
}

#[test]
fn the_rotating_first_sprite_is_half_the_even_object_address() {
    // Priority rotation from object address 2 starts the order at
    // sprite 1, so it covers sprite 0 where they overlap.
    let ppu = draw_sprites(2, 0x80);
    for y in 0..8usize {
        let sprite_0 = palette_colour(if y % 2 == 1 { 1 } else { 2 });
        for x in 0..4usize {
            assert_eq!(ppu.screen[y * 256 + x], sprite_0, "line {y}, x = {x}");
        }
        for x in [4usize, 5, 7, 8, 11] {
            assert_eq!(
                ppu.screen[y * 256 + x],
                palette_colour(3),
                "line {y}, x = {x}"
            );
        }
        assert_eq!(ppu.screen[y * 256 + 12], 0, "line {y} beyond the sprites");
    }
}

#[test]
fn without_rotation_the_lower_object_index_covers_the_overlap() {
    let ppu = draw_sprites(2, 0x00);
    for y in 0..8usize {
        let sprite_0 = palette_colour(if y % 2 == 1 { 1 } else { 2 });
        for x in 0..8usize {
            assert_eq!(ppu.screen[y * 256 + x], sprite_0, "line {y}, x = {x}");
        }
        for x in [8usize, 11] {
            assert_eq!(
                ppu.screen[y * 256 + x],
                palette_colour(3),
                "line {y}, x = {x}"
            );
        }
    }
}

/// Mode 1 with BG3 on the main screen: tile 1 is 2bpp with row `n`
/// solid colour `n % 3 + 1`, filling the first tilemap row. Returns the
/// configured PPU after the extra register `writes`, before its first
/// frame, and the register shadow it was left with.
fn bg3_rows(writes: &[(u16, u8)]) -> (Ppu, [u8; 0x40]) {
    let mut ppu = Ppu::new(false);
    for (i, colour) in ppu.cgdata.iter_mut().enumerate() {
        *colour = u16::try_from(i).unwrap_or(0);
    }
    // Tile 1 at byte $10: rows of a plane 0 and a plane 1 byte.
    for row in 0..8 {
        let colour = row % 3 + 1;
        ppu.vram[0x10 + row * 2] = if colour & 1 != 0 { 0xff } else { 0 };
        ppu.vram[0x11 + row * 2] = if colour & 2 != 0 { 0xff } else { 0 };
    }
    let entry = 1u16;
    for column in 0..32 {
        let address = 0x1000 + column * 2;
        ppu.vram[address..address + 2].copy_from_slice(&entry.to_le_bytes());
    }
    let mut fill = [0u8; 0x40];
    let setup = [
        (0x2105, 0x01),
        (0x2109, 0x0a),
        (0x210c, 0x00),
        (0x212c, 0x04),
        (0x2100, 0x80),
    ];
    for (reg, value) in setup.iter().copied().chain(writes.iter().copied()) {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    ppu.write_reg(0x0f, 0x2100, fill[0], 300, 224);
    (ppu, fill)
}

/// [`bg3_rows`] with lines 0-7 drawn.
fn draw_bg3_rows(writes: &[(u16, u8)]) -> Ppu {
    let (mut ppu, _) = bg3_rows(writes);
    ppu.start_frame();
    for line in 0..=7 {
        ppu.render_line(line);
    }
    ppu.render_pending();
    ppu
}

/// Draw lines 0-3, apply `writes` at line 4, then draw lines 4-7.
/// `setup` holds register writes made before the frame.
fn draw_lines_around_a_change_at_line_4(setup: &[(u16, u8)], writes: &[(u16, u8)]) -> Ppu {
    let (mut ppu, mut fill) = bg3_rows(setup);
    ppu.start_frame();
    for line in 0..=3 {
        ppu.render_line(line);
    }
    for (reg, value) in writes.iter().copied() {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 4, 224);
        fill[index] = value;
    }
    for line in 4..=7 {
        ppu.render_line(line);
    }
    ppu.render_pending();
    ppu
}

#[test]
fn mosaic_blocks_repeat_the_first_line_of_each_block() {
    // Mosaic size 2 on BG3: lines 0-1 repeat tile row 1, lines 2-3 row 3,
    // lines 4-5 row 5 and lines 6-7 row 7, each sampled from the first
    // line of the block. Line 0 shows tile row 1 (the reference adds one
    // to the scroll).
    let ppu = draw_bg3_rows(&[(0x2106, 0x14)]);
    for (y, colour) in [2, 2, 1, 1, 3, 3, 2, 2].iter().enumerate() {
        assert_eq!(ppu.screen[y * 256], palette_colour(*colour), "line {y}");
    }
}

#[test]
fn mosaic_blocks_hold_when_every_line_is_flushed_on_its_own() {
    // As above, but a palette write after each line flushes it before
    // the next is captured: each block still repeats its first line.
    let (mut ppu, _) = bg3_rows(&[(0x2106, 0x14)]);
    ppu.start_frame();
    for line in 0..=7 {
        ppu.render_line(line);
        ppu.write_reg(0xfe, 0x2121, 0, u32::from(line), 224);
        ppu.write_reg(line, 0x2122, 0, u32::from(line), 224);
        ppu.write_reg(0x7f, 0x2122, 0, u32::from(line), 224);
        ppu.render_pending();
    }
    for (y, colour) in [2, 2, 1, 1, 3, 3, 2, 2].iter().enumerate() {
        assert_eq!(ppu.screen[y * 256], palette_colour(*colour), "line {y}");
    }
}

#[test]
fn mosaic_cells_sample_the_column_at_the_left_of_each_cell() {
    // Mosaic size 2 on BG3 with BG3 scrolled 3 pixels right (the first
    // write to $2111 carries the high byte, the second the coarse low
    // byte): tile 1 has
    // every row coloured 1, 1, 2, 2, 3, 3, 1, 1 across its columns. Each
    // cell repeats the tile column under its left pixel.
    let mut ppu = Ppu::new(false);
    for (i, colour) in ppu.cgdata.iter_mut().enumerate() {
        *colour = u16::try_from(i).unwrap_or(0);
    }
    for row in 0..8 {
        ppu.vram[0x10 + row * 2] = 0xcf;
        ppu.vram[0x11 + row * 2] = 0x3c;
    }
    let entry = 1u16;
    for column in 0..32 {
        let address = 0x1000 + column * 2;
        ppu.vram[address..address + 2].copy_from_slice(&entry.to_le_bytes());
    }
    let mut fill = [0u8; 0x40];
    for (reg, value) in [
        (0x2105, 0x01),
        (0x2109, 0x0a),
        (0x210c, 0x00),
        (0x212c, 0x04),
        (0x2106, 0x14),
        (0x2111, 0x03),
        (0x2111, 0x00),
        (0x2100, 0x80),
    ] {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    ppu.write_reg(0x0f, 0x2100, fill[0], 300, 224);
    ppu.start_frame();
    for line in 0..=7 {
        ppu.render_line(line);
    }
    ppu.render_pending();
    for (x, colour) in [2, 2, 3, 3, 1, 1, 1, 1, 2, 2, 3, 3, 1, 1]
        .iter()
        .enumerate()
    {
        assert_eq!(ppu.screen[x], palette_colour(*colour), "x = {x}");
        assert_eq!(
            ppu.screen[256 + x],
            palette_colour(*colour),
            "x = {x}, line 1"
        );
    }
}

#[test]
fn mode7_product_sign_extends_both_parameters() {
    // -1024 times -127 (the high byte of $8100, signed) is 130048: the
    // product registers read $00, $fc, $01.
    let mut ppu = Ppu::new(false);
    let mut fill = [0u8; 0x40];
    for (reg, value) in [
        (0x211b, 0x00),
        (0x211b, 0xfc),
        (0x211c, 0x00),
        (0x211c, 0x81),
    ] {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    assert_eq!(ppu.read_reg(0x2134), 0x00);
    assert_eq!(ppu.read_reg(0x2135), 0xfc);
    assert_eq!(ppu.read_reg(0x2136), 0x01);
}

#[cfg(feature = "profile")]
#[test]
fn profile_vram_counts_only_landed_writes() {
    let mut ppu = Ppu::new(false);
    ppu.forced_blanking = false;
    ppu.block_invalid_vram = true;
    crate::profile::reset();
    for (value, line) in [(1, 100), (9, 300), (9, 300)] {
        ppu.write_reg(value, 0x2119, 0, line, 224);
    }
    let counts = crate::profile::take_summary();
    assert_eq!(counts["dist.ppu.vram_write.changed"], 1);
    assert_eq!(counts["dist.ppu.vram_write.unchanged"], 1);
}

#[test]
fn dropped_vram_writes_outside_blanking_advance_like_written_ones() {
    // A dropped write leaves VRAM alone but advances the address after
    // the low half with $2115 bit 7 clear and after the high half with
    // it set, like a write that lands.
    let mut ppu = Ppu::new(false);
    let mut fill = [0u8; 0x40];
    for (reg, value) in [
        (0x2100, 0x80),
        (0x2100, 0x0f),
        (0x2115, 0x00),
        (0x2116, 0x00),
        (0x2117, 0x22),
    ] {
        let index = usize::from(reg - 0x2100);
        ppu.write_reg(value, reg, fill[index], 300, 224);
        fill[index] = value;
    }
    ppu.write_reg(0x11, 0x2118, fill[0x18], 100, 224);
    assert_eq!(ppu.vma.address, 0x2201);
    ppu.write_reg(0x11, 0x2119, fill[0x19], 100, 224);
    assert_eq!(ppu.vma.address, 0x2201);
    let old = fill[0x15];
    ppu.write_reg(0x80, 0x2115, old, 300, 224);
    ppu.write_reg(0x11, 0x2118, fill[0x18], 100, 224);
    assert_eq!(ppu.vma.address, 0x2201);
    ppu.write_reg(0x11, 0x2119, fill[0x19], 100, 224);
    assert_eq!(ppu.vma.address, 0x2202);
    assert_eq!(ppu.vram.iter().filter(|&&byte| byte != 0).count(), 0);
}

#[test]
fn lines_scanned_before_a_layer_change_keep_the_old_main_screen() {
    // BG3 switches off at line 4: lines 0-3 keep it, lines 4-7 are the
    // black backdrop.
    let ppu = draw_lines_around_a_change_at_line_4(&[], &[(0x212c, 0x00)]);
    // Line 0 shows tile row 1 (the reference adds one to the scroll).
    for (y, colour) in [2, 3, 1, 2].iter().enumerate() {
        assert_eq!(ppu.screen[y * 256], palette_colour(*colour), "line {y}");
    }
    for y in 4..8usize {
        assert_eq!(ppu.screen[y * 256], 0, "line {y}");
    }
}

#[test]
fn forced_blank_preserves_pending_colour_window_changes() {
    let mut ppu = Ppu::new(false);
    ppu.cgdata[0] = 1;
    ppu.write_reg(0x0f, 0x2100, 0x80, 300, 224);
    ppu.write_reg(0x20, 0x2131, 0, 300, 224); // Add fixed colour to backdrop.
    ppu.write_reg(0x81, 0x2132, 0, 300, 224);
    ppu.write_reg(0x30, 0x2130, 0, 300, 224); // Prevent math everywhere.
    ppu.start_frame();
    ppu.render_line(0);
    ppu.render_pending();
    assert_eq!(ppu.screen[0], palette_colour(1));

    // Enable math during blanking, then unblank after the first line.
    ppu.write_reg(0x8f, 0x2100, 0x0f, 225, 224);
    ppu.write_reg(0, 0x2130, 0x30, 225, 224);
    ppu.start_frame();
    ppu.render_line(0);
    ppu.write_reg(0x0f, 0x2100, 0x8f, 1, 224);
    ppu.render_line(1);
    ppu.render_pending();
    assert_eq!(ppu.screen[0], 0);
    assert_eq!(ppu.screen[256], palette_colour(1) | 1);
}

#[test]
fn lines_scanned_before_a_colour_math_change_keep_the_old_result() {
    // Colour math starts adding the fixed colour to BG3 at line 4: lines
    // 0-3 show the palette colour alone, lines 4-7 show the colour sum.
    // The fixed colour is blue level 1, so the added colour gains blue.
    let ppu = draw_lines_around_a_change_at_line_4(&[(0x2132, 0x81)], &[(0x2131, 0x04)]);
    assert_eq!(ppu.screen[0], palette_colour(2), "line 0");
    assert_eq!(ppu.screen[4 * 256], palette_colour(3) | 1, "line 4");
}

#[test]
fn layer_offsets_are_written_to_the_vertical_register_on_even_addresses() {
    // BG3 vertical scroll 2: line 0 shows tile row 1 + 2, the rows below
    // the tile are transparent.
    let ppu = draw_bg3_rows(&[(0x2112, 0x02), (0x2112, 0x00)]);
    let rows = [1, 2, 3, 1, 2, 0, 0, 0];
    for (y, row) in rows.iter().enumerate() {
        assert_eq!(ppu.screen[y * 256], palette_colour(*row), "line {y}");
        assert_eq!(ppu.screen[y * 256 + 255], palette_colour(*row), "line {y}");
    }
}
