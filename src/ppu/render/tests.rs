//! Pixel probes using original graphics, captured scanlines and the main screen.

use crate::ppu::Ppu;

fn scene(mode: u8) -> Ppu {
    let mut ppu = Ppu::new(false);
    ppu.forced_blanking = false;
    ppu.brightness = 15;
    ppu.tm = 1;
    ppu.bg_mode = mode;
    for i in 0..32 {
        ppu.cgdata[i] = i as u16;
    }
    ppu
}

fn draw(ppu: &mut Ppu) {
    ppu.start_frame();
    ppu.render_line(0);
    ppu.flush();
}

fn reds(ppu: &Ppu, x: usize, y: usize, levels: &[u16]) {
    for (x, level) in (x..).zip(levels) {
        assert_eq!(ppu.screen[y * 256 + x], level << 11, "pixel ({x}, {y})");
    }
}

fn hide(ppu: &mut Ppu, left: u8, right: u8) {
    ppu.tmw = 1;
    ppu.clip_window1_enable[0] = true;
    ppu.window1_left = left;
    ppu.window1_right = right;
}

fn plane() -> Ppu {
    let mut ppu = scene(7);
    ppu.mode7.matrix = [256, 0, 0, 256];
    ppu
}

fn texels(ppu: &mut Ppu, tile: usize, row: usize, pixels: &[u8]) {
    for (x, &pixel) in pixels.iter().enumerate() {
        ppu.vram[128 * tile + 16 * row + 2 * x + 1] = pixel;
    }
}

#[test]
fn mode7_window_masks_but_does_not_rebase_flipped_pixels() {
    let mut ppu = plane();
    ppu.mode7.hflip = true;
    ppu.vram[2 * 31] = 1;
    texels(&mut ppu, 1, 1, &[1, 2, 3, 4, 5, 6, 7, 8]);
    texels(&mut ppu, 0, 1, &[9, 10]);
    hide(&mut ppu, 3, 4);
    draw(&mut ppu);
    reds(&ppu, 0, 0, &[8, 7, 6, 0, 0, 3, 2, 1]);
    reds(&ppu, 254, 0, &[10, 9]);
}

#[test]
fn mode7_flipped_mosaic_samples_block_origins_even_in_partial_blocks() {
    let mut ppu = plane();
    ppu.mode7.hflip = true;
    ppu.bg_mosaic[0] = true;
    ppu.mosaic = 3;
    texels(&mut ppu, 0, 1, &[1, 2, 3, 4, 5, 6, 7, 8]);
    texels(&mut ppu, 0, 4, &[9; 8]);
    ppu.start_frame();
    for y in 0..5 {
        ppu.render_line(y);
        if y == 1 {
            ppu.flush();
        }
    }
    ppu.flush();
    for y in 0..3 {
        reds(&ppu, 0, y, &[8, 8, 8, 5, 5, 5, 2]);
        reds(&ppu, 252, y, &[4, 4, 4, 1]);
    }
    reds(&ppu, 0, 3, &[9; 6]);
    reds(&ppu, 255, 4, &[9]);
}

#[test]
fn split_mosaic_block_keeps_its_origin_only_left_of_a_window() {
    // Mode 2 with an empty offset map takes the offset-per-tile path.
    for mode in [1, 2] {
        let mut ppu = scene(mode);
        ppu.bg[0].name_base = 0x1000;
        ppu.vram[0x2002] = 0xff; // row one: colour 1
        ppu.vram[0x2005] = 0xff; // row two: colour 2
        ppu.bg_mosaic[0] = true;
        ppu.mosaic = 2;
        hide(&mut ppu, 4, 5);
        ppu.start_frame();
        for y in 0..2 {
            ppu.render_line(y);
            ppu.flush();
        }
        reds(&ppu, 0, 0, &[1, 1, 1, 1, 0, 0, 1, 1]);
        reds(&ppu, 0, 1, &[1, 1, 1, 1, 0, 0, 2, 2]);
    }
}

#[test]
fn mode7_rotation_and_vertical_flip_use_each_lines_matrix_and_centre() {
    let mut ppu = plane();
    ppu.mode7.vflip = true;
    // Flipped scanline one is row 254. Rotate (x,254) about (4,254)
    // by a quarter turn: (4,250+x). Then halve X on the next line.
    ppu.mode7.centre_x = 4;
    ppu.mode7.centre_y = 254;
    ppu.mode7.matrix = [0, (-256i16) as u16, 256, 0];
    ppu.vram[2 * 31 * 128] = 7;
    for y in 2..=5 {
        texels(&mut ppu, 7, y, &[10, 11, 12, 13, y as u8]);
    }
    ppu.start_frame();
    ppu.render_line(0);
    ppu.mode7.centre_x = 0;
    ppu.mode7.matrix = [128, 0, 0, 256];
    ppu.render_line(1);
    ppu.flush();
    reds(&ppu, 0, 0, &[2, 3, 4, 5]);
    reds(&ppu, 0, 1, &[10, 10, 11, 11, 12, 12]);
}

#[test]
fn mode7_negative_scroll_wraps_clips_or_uses_tile_zero_outside() {
    let mut ppu = plane();
    ppu.mode7.h_offset = 0x1ffe; // -2 in 13 bits
    ppu.vram[0] = 1;
    ppu.vram[254] = 2;
    texels(&mut ppu, 1, 1, &[1, 2]);
    texels(&mut ppu, 2, 1, &[0, 0, 0, 0, 0, 0, 3, 4]);
    texels(&mut ppu, 0, 1, &[0, 0, 0, 0, 0, 0, 5, 6]);
    for (control, outside) in [(0, [3, 4]), (0x40, [3, 4]), (0x80, [0, 0]), (0xc0, [5, 6])] {
        ppu.write_reg(control, 0x211a, !control, 300, 224);
        draw(&mut ppu);
        reds(&ppu, 0, 0, &outside);
        reds(&ppu, 2, 0, &[1, 2]);
    }
}

#[test]
fn mode7_extbg_high_priority_strips_bit_seven_but_zero_is_transparent() {
    let mut ppu = plane();
    ppu.cgdata[128] = 6;
    ppu.cgdata[129] = 7;
    texels(&mut ppu, 0, 1, &[0x81, 0x80, 2, 0]);
    ppu.setini = 0x40;
    for (layers, expected) in [(1, [7, 6, 2, 0]), (2, [1, 0, 2, 0]), (3, [1, 6, 2, 0])] {
        ppu.tm = layers;
        draw(&mut ppu);
        reds(&ppu, 0, 0, &expected);
    }
    ppu.tm = 1;
    ppu.cgwsel = 1;
    draw(&mut ppu);
    assert_eq!(&ppu.screen[..4], &[0x2010, 0x10, 0x4000, 0]);
}

fn word(ppu: &mut Ppu, address: usize, value: u16) {
    ppu.vram[2 * address..2 * address + 2].copy_from_slice(&value.to_le_bytes());
}

// BG1 (or BG2) map at word $1000; solid tiles 1, 2 and 3 in repeating
// columns. BG3 supplies offsets from word $2000. Graphics start at $4000.
fn columns(mode: u8, layer: usize) -> Ppu {
    let mut ppu = scene(mode);
    ppu.tm = 1 << layer;
    ppu.bg[layer].sc_base = 0x1000;
    ppu.bg[layer].name_base = 0x4000;
    ppu.bg[2].sc_base = 0x2000;
    let stride = match (mode, layer) {
        (4, 0) => 32,
        (4, 1) => 8,
        _ => 16,
    };
    // In mode 6 fill both tiles of each map entry with the same solid colour.
    let span = if mode == 6 { 2 } else { 1 };
    for (column, planes) in [0xff, 0xff00, 0xffff].into_iter().enumerate() {
        for tile in 1 + column * span..1 + (column + 1) * span {
            for y in 0..8 {
                word(&mut ppu, 0x4000 + tile * stride + y, planes);
            }
        }
    }
    for x in 0..32 {
        word(&mut ppu, 0x1000 + x, (x % 3 * span + 1) as u16);
    }
    ppu
}

#[test]
fn indexed_flushes_match_full_tile_runs_with_flips_and_clipping() {
    for mode in [1, 5] {
        let render = |batch| {
            let mut ppu = columns(mode, 0);
            ppu.ts = 1;
            ppu.bg[0].h_offset = 5;
            hide(&mut ppu, 13, 29);
            // Distinguish rows, horizontal phases and transparent dots.
            for row in 0..8 {
                word(&mut ppu, 0x4010 + row, 0x4081_u16.rotate_left(row as u32));
            }
            for x in 0..32 {
                word(&mut ppu, 0x1000 + x, 1 | ((x as u16 & 3) << 14));
            }
            ppu.start_frame();
            for line in 0..8 {
                ppu.render_line(line);
                if (line + 1) % batch == 0 {
                    ppu.flush();
                }
            }
            ppu.end_frame(8);
            ppu
        };
        let full = render(8);
        let expected = &full.pictures()[0].pixels;
        assert!(expected.iter().any(|&pixel| pixel != 0));
        for batch in 1..8 {
            let short = render(batch);
            assert_eq!(
                &short.pictures()[0].pixels,
                expected,
                "mode {mode}, batch {batch}"
            );
        }
    }
}

#[test]
fn offset_columns_match_scanline_flushes_across_scroll_and_tile_boundaries() {
    for mode in [2, 4, 6] {
        let render = |single_line| {
            let mut ppu = columns(mode, 0);
            let vertical = if mode == 4 { 0x2000 } else { 0x2020 };
            // Neighbouring columns cross into the next tile on different lines.
            word(&mut ppu, vertical, 0xa003);
            word(&mut ppu, vertical + 1, 0xa006);
            word(&mut ppu, 0x1021, 1);
            word(&mut ppu, 0x1022, 1);
            hide(&mut ppu, 11, 14);
            ppu.start_frame();
            for y in 0..19 {
                ppu.bg[0].h_offset = if y < 6 { 0 } else { 3 };
                ppu.bg[2].h_offset = if y < 10 { 0 } else { 8 };
                ppu.bg[2].v_offset = if y < 14 { 0 } else { 8 };
                ppu.render_line(y);
                if single_line {
                    ppu.flush();
                }
            }
            ppu.flush();
            ppu
        };
        let batched = render(false);
        let single = render(true);
        assert!(single.screen[..19 * 256].iter().any(|&pixel| pixel != 0));
        assert_eq!(
            &batched.screen[..19 * 256],
            &single.screen[..19 * 256],
            "mode {mode}"
        );
    }
}

#[test]
fn offset_window_resuming_mid_tile_keeps_the_same_scroll_entry() {
    let mut ppu = columns(2, 0);
    ppu.bg[0].h_offset = 3;
    word(&mut ppu, 0x2000, 0x200f); // coarse +8, retain BG1's fine 3
    hide(&mut ppu, 7, 9);
    draw(&mut ppu);
    reds(&ppu, 4, 0, &[1, 3, 3, 0, 0, 0, 3, 3, 3, 3]);
}

#[test]
fn offset_mosaic_window_resumes_with_the_blocks_original_scroll() {
    let mut ppu = columns(2, 0);
    ppu.mosaic = 6;
    ppu.bg_mosaic[0] = true;
    word(&mut ppu, 0x2000, 0x2008);
    hide(&mut ppu, 7, 8);
    draw(&mut ppu);
    reds(&ppu, 6, 0, &[1, 0, 0, 1, 1, 1, 3, 3, 3, 3, 3, 3]);
}

#[test]
fn offset_mosaic_wraps_back_to_the_left_screen() {
    let mut ppu = columns(2, 0);
    ppu.bg[2].sc_size = 1;
    ppu.bg[2].h_offset = 504;
    ppu.mosaic = 4;
    ppu.bg_mosaic[0] = true;
    word(&mut ppu, 0x2000, 0x2008);
    draw(&mut ppu);
    reds(&ppu, 15, 0, &[2, 1, 1, 1, 1]);
}

#[test]
fn vertical_offset_partner_wraps_across_the_end_of_vram() {
    let mut ppu = columns(2, 0);
    ppu.bg[2].sc_size = 3;
    ppu.bg[2].h_offset = 256;
    ppu.bg[2].v_offset = 248;
    // Horizontal entry in top-right row 31; vertical entry in bottom-right
    // row 0. Either the latter screen or the former can start at word 0.
    for (base, vertical) in [(0x7400, 0), (0x7c00, 0x800)] {
        ppu.bg[2].sc_base = base;
        word(&mut ppu, vertical, 0x2008);
        word(&mut ppu, 0x1021, 3);
        draw(&mut ppu);
        reds(&ppu, 7, 0, &[1, 3, 3]);
    }
}

#[test]
fn mode4_bg2_uses_one_entry_per_column_with_direction_and_layer_bits() {
    let mut ppu = columns(4, 1);
    word(&mut ppu, 0x2000, 0x2008); // not enabled for BG2
    word(&mut ppu, 0x2001, 0x4008); // horizontal
    word(&mut ppu, 0x2002, 0xc008); // vertical
    word(&mut ppu, 0x1023, 3);
    draw(&mut ppu);
    for (x, expected) in [(0, 1), (8, 2), (16, 1), (24, 3)] {
        reds(&ppu, x, 0, &[expected; 8]);
    }
}

#[test]
fn modes_two_and_six_combine_both_offsets_after_the_first_column() {
    for mode in [2, 6] {
        let mut ppu = columns(mode, 0);
        word(&mut ppu, 0x2000, 0x2008);
        word(&mut ppu, 0x2020, 0x2008);
        word(&mut ppu, 0x1022, 1);
        draw(&mut ppu);
        reds(&ppu, 7, 0, &[1, 1, 1, 1, 1, 1, 1, 1, 1, 3]);
    }
}

#[test]
fn mode7_mosaic_write_before_first_capture_still_composes_the_backdrop() {
    let mut ppu = plane();
    ppu.cgdata[0] = 12;
    ppu.start_frame();
    ppu.write_reg(0x11, 0x2106, 0, 1, 224);
    ppu.render_line(0);
    ppu.flush();
    reds(&ppu, 0, 0, &[12; 8]);
}

#[test]
fn offset_table_fine_scroll_does_not_shift_the_first_entry_between_mosaic_and_plain() {
    let mut ppu = columns(2, 0);
    ppu.bg[2].h_offset = 7;
    word(&mut ppu, 0x2000, 0x2008);
    for size in [2, 1] {
        ppu.mosaic = size;
        ppu.bg_mosaic[0] = true;
        draw(&mut ppu);
        reds(&ppu, 8, 0, &[3; 8]);
    }
}

#[test]
fn offset_mosaic_retains_the_sample_lines_scroll_across_flushes() {
    let mut ppu = columns(2, 0);
    ppu.mosaic = 4;
    ppu.bg_mosaic[0] = true;
    word(&mut ppu, 0x2000, 0x2008);
    word(&mut ppu, 0x2001, 0x2010);
    for split in [false, true] {
        ppu.start_frame();
        for y in 0..6 {
            ppu.bg[0].h_offset = if y < 2 { 0 } else { 8 };
            ppu.bg[2].h_offset = ppu.bg[0].h_offset;
            ppu.render_line(y);
            if split && y == 1 {
                ppu.flush();
            }
        }
        ppu.flush();
        for y in 0..4 {
            reds(&ppu, 7, y, &[1, 3]);
        }
        for y in 4..6 {
            reds(&ppu, 7, y, &[2, 1]);
        }
    }
}

#[test]
fn mode7_scaled_coordinates_cross_the_bottom_right_texel() {
    let mut ppu = plane();
    ppu.mode7.matrix = [512, 0, 0, 256];
    ppu.mode7.h_offset = 0x3ff;
    ppu.mode7.v_offset = 0x3fe;
    // At 2x scale start at x=1023 by scaling about x=1023 itself.
    ppu.mode7.centre_x = 1023;
    ppu.vram[0x7ffe] = 255;
    ppu.vram[0x7fff] = 1;
    ppu.vram[2 * 127 * 128] = 2;
    texels(&mut ppu, 2, 7, &[0, 2, 0, 3]);
    texels(&mut ppu, 0, 7, &[4; 8]);
    for (repeat, expected) in [(0, [1, 2, 3]), (2, [1, 0, 0]), (3, [1, 4, 4])] {
        ppu.mode7.repeat = repeat;
        draw(&mut ppu);
        reds(&ppu, 0, 0, &expected);
    }
}

#[test]
fn mode4_wide_offset_entries_span_two_columns_on_either_side_of_a_screen_edge() {
    let mut ppu = columns(4, 0);
    ppu.bg[2].size = 1;
    ppu.bg[2].sc_size = 3;
    ppu.bg[2].h_offset = 496;
    ppu.bg[2].v_offset = 512;
    word(&mut ppu, 0x281f, 0x2008);
    word(&mut ppu, 0x2c00, 0x2010);
    draw(&mut ppu);
    for (x, expected) in [(0, 1), (8, 3), (16, 1), (24, 3), (32, 1)] {
        reds(&ppu, x, 0, &[expected; 8]);
    }
}

#[test]
fn hires_pairs_wrap_the_tile_number_and_flip_as_a_unit() {
    let mut ppu = scene(5);
    ppu.ts = 1;
    ppu.bg[0].sc_base = 0x400;
    // Tile 1023 is transparent; its partner is tile zero, not tile 1024.
    // A blank left tile must not suppress the right one in the indexed pass.
    word(&mut ppu, 0x400, 0x03ff);
    word(&mut ppu, 0x401, 0x43ff);
    word(&mut ppu, 1, 0x8055);
    ppu.start_frame();
    ppu.render_line(0);
    ppu.end_frame(1);
    let dots = &ppu.pictures()[0].pixels;
    let right = [2, 1, 0, 1, 0, 1, 0, 1].map(|r| r << 11);
    assert_eq!(&dots[..8], &[0; 8]);
    assert_eq!(&dots[8..16], &right);
    assert!(dots[..16].iter().eq(dots[16..32].iter().rev()));
}

#[test]
fn wide_colour_window_clips_the_next_even_dot_but_not_its_operand() {
    let mut ppu = scene(5);
    ppu.ts = 1;
    ppu.bg[0].sc_base = 0x400;
    word(&mut ppu, 1, 0x55aa); // even dots red 1, odd dots red 2
    ppu.clip_window1_enable[5] = true;
    ppu.window1_left = 1;
    ppu.window1_right = 2;
    ppu.cgwsel = 0x82; // clip inside; subscreen math
    for (math, expected) in [(0, [1, 2, 1, 0, 0, 0, 0, 2]), (1, [3, 3, 3, 1, 2, 1, 2, 3])] {
        ppu.cgadsub = math;
        ppu.begin_step();
        ppu.start_frame();
        ppu.render_line(0);
        ppu.end_frame(1);
        assert_eq!(&ppu.pictures()[0].pixels[..8], &expected.map(|r| r << 11));
    }
}

#[test]
fn hires_mosaic_samples_the_even_dot_even_at_size_one() {
    for mode in [5, 6] {
        let mut ppu = scene(mode);
        ppu.ts = 1;
        ppu.bg[0].sc_base = 0x400;
        ppu.bg[2].sc_base = 0x800;
        word(&mut ppu, 1, 0x55aa);
        ppu.bg_mosaic[0] = true;
        ppu.mosaic = 1;
        ppu.start_frame();
        ppu.render_line(0);
        ppu.end_frame(1);
        assert_eq!(&ppu.pictures()[0].pixels[..8], &[1 << 11; 8]);
    }
}

#[test]
fn last_main_dot_can_request_a_distinct_subscreen_operand() {
    let mut ppu = scene(1);
    ppu.ts = 2;
    ppu.cgwsel = 2;
    ppu.cgadsub = 1;
    ppu.bg[0].sc_base = 0x400;
    ppu.bg[1].sc_base = 0x400;
    ppu.bg[1].name_base = 0x2000;
    for row in 0..8 {
        ppu.vram[2 * row] = 0xff; // Main index 1.
        ppu.vram[0x4000 + 2 * row + 1] = 0xff; // Sub index 2.
    }
    hide(&mut ppu, 0, 254);
    draw(&mut ppu);
    reds(&ppu, 254, 0, &[0, 3]);
}

#[cfg(feature = "profile")]
#[test]
fn subscreen_requires_a_possible_consumer_or_interleaved_output() {
    for (math, pseudo, lines) in [(2, false, 0), (1, false, 0), (0x20, false, 1), (2, true, 1)] {
        let mut ppu = scene(1);
        ppu.ts = 2;
        ppu.cgwsel = 2;
        ppu.cgadsub = math;
        ppu.pseudo_hires = pseudo;
        crate::profile::reset();
        draw(&mut ppu);
        assert_eq!(crate::profile::take_summary()["ppu.subscreen_lines"], lines);
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_separates_screen_passes_blank_and_reused_lines() {
    let mut ppu = scene(1);
    crate::profile::reset();
    for _ in 0..2 {
        ppu.start_frame();
        for line in 0..224 {
            ppu.render_line(line);
        }
        ppu.flush();
    }
    ppu.bg_mode = 5;
    draw(&mut ppu);
    ppu.forced_blanking = true;
    draw(&mut ppu);
    let counts = crate::profile::take();
    assert_eq!(counts["ppu.mode1_lines"], 224);
    assert_eq!(counts["ppu.reused_lines"], 224);
    assert_eq!(counts["ppu.mode5_lines"], 1);
    assert_eq!(counts["ppu.subscreen_lines"], 1);
    assert_eq!(counts["ppu.blank_lines"], 1);
}

#[cfg(feature = "profile")]
#[test]
fn profile_tiles_count_direct_and_clipped_runs_once_not_per_row() {
    for (lines, bucket, path) in [
        (1, "1", "direct"),
        (2, "2", "direct"),
        (5, "3-7", "indexed"),
        (8, "8", "indexed"),
    ] {
        let mut ppu = columns(1, 0);
        ppu.bg[0].v_offset = 7;
        ppu.bg[0].h_offset = 3;
        crate::profile::reset();
        ppu.start_frame();
        for line in 0..lines {
            ppu.render_line(line);
        }
        ppu.end_frame(lines.into());
        let counts = crate::profile::take_summary();
        assert_eq!(
            counts[format!("dist.ppu.tile_height.{bucket}").as_str()],
            33
        );
        assert_eq!(counts[format!("dist.ppu.tile_path.{path}").as_str()], 31);
        assert_eq!(counts["dist.ppu.tile_path.clipped"], 2);
        for group in ["dist.ppu.tile_height.", "dist.ppu.tile_path."] {
            assert_eq!(
                counts
                    .iter()
                    .filter(|(k, _)| k.starts_with(group))
                    .map(|(_, n)| n)
                    .sum::<u64>(),
                33
            );
        }
    }
}

#[cfg(feature = "profile")]
#[test]
fn profile_flush_counts_only_visible_work_at_the_trigger() {
    let mut ppu = scene(1);
    crate::profile::reset();
    ppu.start_frame();
    ppu.render_line(0);
    ppu.write_reg(12, 0x2122, 0, 1, 224);
    ppu.render_line(1);
    ppu.write_reg(0, 0x2122, 0, 2, 224);
    ppu.write_reg(1, 0x2126, 0, 2, 224); // no pending lines
    ppu.render_line(2);
    ppu.write_reg(2, 0x2126, 1, 3, 224);
    for line in 3..224 {
        ppu.render_line(line);
    }
    ppu.end_frame(224);
    ppu.render_line(224);
    ppu.flush(); // outside visible height
    let counts = crate::profile::take_summary();
    for key in [
        "flush_cause.cgram",
        "flush_cause.window",
        "flush_cause.frame",
        "flush_size.1",
        "flush_size.2",
        "flush_size.8plus",
    ] {
        assert_eq!(counts[format!("dist.ppu.{key}").as_str()], 1, "{key}");
    }
    assert_eq!(counts["dist.ppu.flush_cause.other"], 0);
}
