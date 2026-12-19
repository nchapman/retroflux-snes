//! Register transactions with synthetic video memory and beam positions.

use super::Ppu;

// Supply the previous write and scanline as the system bus does.
struct Ports {
    ppu: Ppu,
    last: [u8; 0x34],
    line: u32,
}

impl Ports {
    fn new() -> Self {
        let mut last = [0; 0x34];
        last[0] = 0x80; // Start in forced blank.
        Self {
            ppu: Ppu::new(false),
            last,
            line: 0,
        }
    }

    fn write(&mut self, reg: u16, value: u8) {
        let old = &mut self.last[usize::from(reg - 0x2100)];
        self.ppu.write_reg(value, reg, *old, self.line, 224);
        *old = value;
    }

    fn read(&mut self, reg: u16) -> u8 {
        self.ppu.read_reg(reg)
    }
}

#[test]
fn active_display_drops_vram_data_but_still_steps_on_the_selected_byte() {
    let mut bus = Ports::new();
    bus.write(0x2100, 0x0e);
    bus.write(0x2115, 0x81); // Increment by 32 words after the high byte.
    bus.line = 224;
    bus.write(0x2118, 0xaa);
    assert_eq!(bus.ppu.vma.address, 0);
    bus.write(0x2119, 0xbb);
    assert_eq!(bus.ppu.vma.address, 32);
    assert_eq!(&bus.ppu.vram[..2], &[0, 0]);

    bus.line = 225;
    bus.write(0x2118, 0x12);
    bus.write(0x2119, 0x34);
    assert_eq!(&bus.ppu.vram[64..66], &[0x12, 0x34]);
    bus.line = 1;
    bus.write(0x2100, 0x83);
    bus.write(0x2118, 0x56);
    assert_eq!(bus.ppu.vram[128], 0x56);
    assert_eq!((bus.ppu.brightness, bus.ppu.max_brightness), (3, 14));
}

#[test]
fn vram_read_buffer_repeats_the_prefetched_word_across_address_wrap() {
    let mut bus = Ports::new();
    bus.write(0x2115, 0x80);
    bus.write(0x2116, 0xff);
    bus.write(0x2117, 0xff);
    bus.write(0x2118, 0x12);
    bus.write(0x2119, 0x34);
    assert_eq!(bus.ppu.vma.address, 0);
    bus.write(0x2118, 0x56);
    bus.write(0x2119, 0x78);
    assert_eq!(&bus.ppu.vram[0xfffe..], &[0x12, 0x34]);

    bus.write(0x2116, 0xff);
    bus.write(0x2117, 0xff);
    assert_eq!(bus.read(0x2139), 0x12);
    assert_eq!(bus.ppu.vma.address, 0xffff);
    assert_eq!(bus.read(0x213a), 0x34);
    assert_eq!(bus.ppu.vma.address, 0);
    assert_eq!([bus.read(0x2139), bus.read(0x213a)], [0x12, 0x34]);
    assert_eq!([bus.read(0x2139), bus.read(0x213a)], [0x56, 0x78]);
    assert_eq!(bus.read(0x2118), 0x78);

    bus.write(0x2115, 2); // Step on low, by 128 words.
    bus.write(0x2116, 0);
    assert_eq!(bus.read(0x213a), 0x78);
    assert_eq!(bus.ppu.vma.address, 0);
    assert_eq!(bus.read(0x2139), 0x56);
    assert_eq!(bus.ppu.vma.address, 128);
    bus.write(0x2118, 0xab);
    assert_eq!(bus.ppu.vram[256], 0xab);
    assert_eq!(bus.ppu.vma.address, 256);
}

#[test]
fn full_graphic_addressing_maps_row_three_of_tile_two_in_each_layout() {
    let mut bus = Ports::new();
    // All three layouts target word $0413, with a different row stride.
    for (mode, word) in [(0x84, 0x0462u16), (0x88, 0x04c2), (0x8c, 0x0582)] {
        let [low, high] = word.to_le_bytes();
        bus.write(0x2115, mode);
        bus.write(0x2116, low);
        bus.write(0x2117, high);
        bus.write(0x2118, mode);
        bus.write(0x2119, low);
        assert_eq!(&bus.ppu.vram[0x826..0x828], &[mode, low]);
        bus.write(0x2116, low);
        assert_eq!([bus.read(0x2139), bus.read(0x213a)], [mode, low]);
    }
    bus.write(0x2115, 0x80);
    bus.write(0x2116, 0x13);
    bus.write(0x2117, 4);
    assert_eq!(bus.read(0x2139), 0x8c);
}

#[test]
fn oam_low_table_commits_pairs_and_restores_rotation_on_first_vblank_line() {
    let mut bus = Ports::new();
    bus.write(0x2103, 0x80);
    bus.write(0x2102, 7);
    assert_eq!(bus.ppu.first_sprite, 3);
    bus.write(0x2104, 0x56);
    assert_eq!(bus.ppu.oam[14], 0);
    bus.write(0x2104, 0x78);
    assert_eq!(&bus.ppu.oam[14..16], &[0x56, 0x78]);
    assert_eq!(bus.ppu.first_sprite, 4);
    bus.write(0x2104, 0x9a);
    bus.line = 224;
    bus.write(0x2100, 0x80);
    assert_eq!(bus.ppu.oam_addr, 8);
    bus.line = 225;
    bus.write(0x2100, 0x0f);
    assert_eq!(bus.ppu.first_sprite, 3);
    assert_eq!([bus.read(0x2138), bus.read(0x2138)], [0x56, 0x78]);
    assert_eq!(bus.ppu.first_sprite, 4);
    bus.write(0x2103, 0);
    assert_eq!(bus.ppu.first_sprite, 0);
}

#[test]
fn high_oam_writes_land_immediately_mirror_and_wrap_to_the_low_table() {
    let mut bus = Ports::new();
    bus.write(0x2102, 0xff);
    bus.write(0x2103, 0x81);
    assert_eq!(bus.ppu.first_sprite, 127);
    bus.write(0x2104, 0x21);
    assert_eq!(bus.ppu.oam[542], 0x21);
    bus.write(0x2104, 0x43);
    assert_eq!(bus.ppu.oam_addr, 0);
    assert_eq!(bus.ppu.first_sprite, 0);
    bus.write(0x2104, 0x65);
    bus.write(0x2104, 0x87);
    bus.write(0x2102, 0x0f);
    assert_eq!([bus.read(0x2138), bus.read(0x2138)], [0x21, 0x43]);
    bus.write(0x2102, 0xff);
    assert_eq!([bus.read(0x2138), bus.read(0x2138)], [0x21, 0x43]);
    assert_eq!([bus.read(0x2138), bus.read(0x2138)], [0x65, 0x87]);
    assert_eq!(bus.read(0x2104), 0x87);
}

#[test]
fn palette_address_resets_both_phases_and_high_reads_borrow_bus_bit_seven() {
    let mut bus = Ports::new();
    bus.write(0x2122, 0x11); // Abandon the first low byte.
    bus.write(0x2121, 0xff);
    let before = bus.ppu.cgdata[255];
    bus.write(0x2122, 0x92);
    assert_eq!(bus.ppu.cgdata[255], before);
    bus.write(0x2122, 0xb4);
    assert_eq!(bus.ppu.cgdata[255], 0x3492);
    bus.write(0x2122, 0x56);
    bus.write(0x2122, 0xf8);
    assert_eq!(bus.ppu.cgdata[0], 0x7856);
    bus.write(0x2121, 0);
    assert_eq!(bus.read(0x213b), 0x56);
    bus.write(0x2121, 0xff);
    assert_eq!([bus.read(0x213b), bus.read(0x213b)], [0x92, 0xb4]);
    assert_eq!([bus.read(0x213b), bus.read(0x213b)], [0x56, 0x78]);
}

#[test]
fn beam_counters_have_independent_phases_and_share_only_the_second_bus() {
    let mut bus = Ports::new();
    bus.ppu.h_beam_latched = 0x123;
    bus.ppu.v_beam_latched = 0xaa;
    bus.ppu.range_time_over = 0xc0;
    bus.ppu.vram[0] = 0x3e;
    bus.write(0x2116, 0);
    assert_eq!(bus.read(0x2139), 0x3e);
    assert_eq!(bus.read(0x213c), 0x23);
    assert_eq!(bus.read(0x213d), 0xaa);
    assert_eq!(bus.read(0x213c), 0xab);
    assert_eq!(bus.read(0x213e), 0xd1);
    assert_eq!(bus.read(0x213d), 0xaa);
    assert_eq!(bus.read(0x2126), 0xd1);
    assert_eq!(bus.read(0x213c), 0x23);
}

#[test]
fn bg_scroll_and_mode7_use_distinct_latches_and_horizontal_fine_scroll() {
    let mut bus = Ports::new();
    bus.write(0x210d, 5);
    bus.write(0x2114, 0xab);
    bus.write(0x211b, 0x67);
    bus.write(0x210d, 0x12);
    // Coarse scroll comes from BG4's last byte, fine from BG1's own high byte.
    assert_eq!(bus.ppu.bg[0].h_offset, 0x12ad);
    assert_eq!(bus.ppu.mode7.h_offset, 0x1267);
    assert_eq!(bus.ppu.bg[3].v_offset, 0xab05);
    bus.write(0x210f, 3);
    bus.write(0x2110, 0xbc);
    bus.write(0x210f, 0x34);
    assert_eq!(bus.ppu.bg[1].h_offset, 0x34bb);
    assert_eq!(bus.ppu.bg[1].v_offset, 0xbc03);
    bus.write(0x210e, 0x56);
    assert_eq!(bus.ppu.bg[0].v_offset, 0x5634);
    assert_eq!(bus.ppu.mode7.v_offset, 0x5612);
}

#[test]
fn mode7_parameters_share_a_byte_and_only_a_and_b_change_the_signed_product() {
    let mut bus = Ports::new();
    bus.write(0x211a, 0x41);
    assert_eq!(bus.ppu.mode7.repeat, 0);
    assert!(bus.ppu.mode7.hflip && !bus.ppu.mode7.vflip);
    bus.write(0x211a, 0xc2);
    assert_eq!(bus.ppu.mode7.repeat, 3);
    assert!(!bus.ppu.mode7.hflip && bus.ppu.mode7.vflip);

    bus.write(0x211b, 0x34);
    bus.write(0x211b, 0x12);
    bus.write(0x211c, 0xfe);
    // $1234 * -2 = $ffdb98 in the three result registers.
    assert_eq!(bus.read(0x2136), 0xff);
    assert_eq!(bus.read(0x2134), 0x98);
    assert_eq!(bus.read(0x2135), 0xdb);
    assert_eq!(bus.read(0x211a), 0xdb);
    bus.write(0x211d, 0x56);
    bus.write(0x211e, 0x78);
    bus.write(0x211f, 0x9a);
    bus.write(0x2120, 0xbc);
    assert_eq!(bus.ppu.mode7.matrix, [0x1234, 0xfe12, 0x56fe, 0x7856]);
    assert_eq!(bus.ppu.mode7.centre_x, 0x9a78);
    assert_eq!(bus.ppu.mode7.centre_y, 0xbc9a);
    assert!(!bus.ppu.mode7.need_multiply);
    bus.write(0x211b, 0xff); // A = -68, B still -2.
    assert_eq!(bus.read(0x2134), 136);
    assert_eq!(bus.read(0x2136), 0);
    bus.write(0x211c, 1);
    assert_eq!(bus.read(0x2134), 0xbc);
    assert_eq!(bus.read(0x2136), 0xff);
}

#[test]
fn mode_changes_select_layer_sizes_priority_and_interlace() {
    let mut bus = Ports::new();
    bus.ppu.obj_changed = false;
    bus.write(0x2101, 0xba);
    assert_eq!(bus.ppu.obj_name_base, 0x8000);
    assert_eq!(bus.ppu.obj_name_select, 0x6000);
    assert_eq!(bus.ppu.obj_size_select, 5);
    assert!(bus.ppu.obj_changed);
    bus.write(0x2133, 0x0b);
    assert!(bus.ppu.pseudo_hires && bus.ppu.interlace_obj);
    bus.write(0x2105, 0xa9);
    assert_eq!(bus.ppu.bg_mode, 1);
    assert!(bus.ppu.bg3_priority);
    assert_eq!(bus.ppu.bg.map(|bg| bg.size), [0, 1, 0, 1]);
    assert!(!bus.ppu.interlace);
    bus.write(0x2105, 5);
    assert!(bus.ppu.interlace);
    assert!(!bus.ppu.bg3_priority);
    bus.write(0x2133, 0);
    assert!(!bus.ppu.interlace && !bus.ppu.interlace_obj && !bus.ppu.pseudo_hires);
}

#[test]
fn layer_bases_discard_unused_bits_and_mosaic_restarts_only_on_change() {
    let mut bus = Ports::new();
    bus.write(0x2107, 0x85);
    bus.write(0x2108, 0x22);
    bus.write(0x2109, 0x4b);
    bus.write(0x210a, 0xfc);
    bus.write(0x210b, 0xa9);
    bus.write(0x210c, 0xfe);
    assert_eq!(
        bus.ppu.bg.map(|bg| (bg.sc_base, bg.sc_size, bg.name_base)),
        [
            (0x0400, 1, 0x1000),
            (0x2000, 2, 0x2000),
            (0x4800, 3, 0x6000),
            (0x7c00, 0, 0x7000),
        ]
    );
    bus.line = 77;
    bus.write(0x2106, 0x95);
    assert_eq!(bus.ppu.mosaic, 10);
    assert_eq!(bus.ppu.bg_mosaic, [true, false, true, false]);
    bus.line = 225;
    bus.write(0x2106, 0x95);
    assert_eq!(bus.ppu.mosaic_start, 77);
    bus.write(0x2106, 0xf5);
    assert_eq!(bus.ppu.mosaic_start, 0);
    assert_eq!(bus.ppu.mosaic, 16);
}

#[test]
fn window_select_pairs_and_screen_masks_route_to_independent_targets() {
    let mut bus = Ports::new();
    bus.write(0x2123, 0xc2);
    bus.write(0x2124, 0x38);
    bus.write(0x2125, 0xaf);
    bus.write(0x212a, 0xe4);
    bus.write(0x212b, 0x06);
    let p = &bus.ppu;
    assert_eq!(
        p.clip_window1_enable,
        [true, false, false, true, true, true]
    );
    assert_eq!(
        p.clip_window1_inside,
        [true, true, true, false, false, true]
    );
    assert_eq!(
        p.clip_window2_enable,
        [false, true, true, false, true, true]
    );
    assert_eq!(
        p.clip_window2_inside,
        [true, false, true, true, false, true]
    );
    assert_eq!(p.clip_window_overlap_logic, [0, 1, 2, 3, 2, 1]);
    bus.ppu.recompute_clip_windows = false;
    bus.write(0x2125, 0xaf);
    assert!(!bus.ppu.recompute_clip_windows);
    bus.write(0x212c, 0x11);
    bus.write(0x212d, 0x02);
    bus.write(0x212e, 0x04);
    bus.write(0x212f, 0x18);
    let p = &bus.ppu;
    assert_eq!((p.tm, p.ts, p.tmw, p.tsw), (0x11, 2, 4, 0x18));
    assert!(p.recompute_clip_windows);
}

#[test]
fn overlapping_colour_windows_limit_fixed_colour_math_until_the_next_line() {
    let mut bus = Ports::new();
    bus.write(0x2100, 0x0f);
    bus.write(0x2125, 0xa0); // Colour inside both windows.
    bus.write(0x2126, 10);
    bus.write(0x2127, 30);
    bus.write(0x2128, 20);
    bus.write(0x2129, 40);
    bus.write(0x212b, 4); // AND
    bus.write(0x2130, 0x10); // Prevent math outside the colour window.
    bus.write(0x2131, 0x20); // Add fixed colour to black backdrop.
    bus.write(0x2132, 0xe3);
    bus.write(0x2132, 0x40);
    bus.write(0x2132, 0x85);
    assert_eq!(bus.ppu.fixed_colour, [3, 0, 5]);
    bus.ppu.start_frame();
    bus.ppu.render_line(0);
    bus.line = 1;
    bus.write(0x212b, 8); // XOR: keep only the two non-overlapping strips.
    bus.ppu.render_line(1);
    bus.ppu.flush();
    let colour = (3 << 11) | 5;
    for x in 0..256 {
        let first = if (20..=30).contains(&x) { colour } else { 0 };
        let second = if matches!(x, 10..=19 | 31..=40) {
            colour
        } else {
            0
        };
        assert_eq!(bus.ppu.screen[x], first, "AND at x={x}");
        assert_eq!(bus.ppu.screen[256 + x], second, "XOR at x={x}");
    }
}
