//! Pixel plotting: tile rows from VRAM and z-buffered writes with
//! colour math.
//!
//! Every drawn pixel passes the same test: it lands only when its
//! depth is above the depth buffer, and colour math (if any) combines
//! it with the subscreen pixel or the fixed colour.

use super::color::{Effect, color_add, color_add_cap, color_add_half, color_sub, color_sub_half};

/// Screen width in pixels.
pub(crate) const WIDTH: usize = 256;
/// Horizontal flip bit of a tilemap entry.
pub(crate) const H_FLIP: u16 = 0x4000;
/// Vertical flip bit of a tilemap entry.
pub(crate) const V_FLIP: u16 = 0x8000;

/// All-black palette, used where the colour window forces black.
pub(crate) const BLACK: [u16; 256] = [0; 256];

/// Tile colour depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    /// Two bits per pixel: mode 0 layers, BG3 of mode 1, BG2 of
    /// modes 4 and 5.
    Bpp2,
    /// Four bits per pixel.
    Bpp4,
    /// Eight bits per pixel: BG1 of mode 3 and the mode 7 EXTBG layer.
    Bpp8,
}

impl Depth {
    /// Address step between consecutive tile numbers.
    pub(crate) fn tile_shift(self) -> u32 {
        match self {
            Self::Bpp2 => 4,
            Self::Bpp4 => 5,
            Self::Bpp8 => 6,
        }
    }
}

// Expand a bitplane to eight byte lanes, leftmost pixel in the low byte.
const PLANE: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = 0;
        while x < 8 {
            table[i] |= (((i >> (7 - x)) & 1) as u64) << (x * 8);
            x += 1;
        }
        i += 1;
    }
    table
};

/// One tile in VRAM.
#[derive(Clone, Copy)]
pub(crate) struct Tile<'a> {
    vram: &'a [u8],
    /// Byte address of the tile, aligned to the tile size.
    addr: usize,
    depth: Depth,
    /// Second tile byte address and dot phase for modes 5/6.
    hires: Option<(u16, bool)>,
}

impl<'a> Tile<'a> {
    /// Tile `number` relative to `base`, with tile numbers from
    /// `0x100` taken from `name_select` (object name selection).
    pub(crate) fn new(
        vram: &'a [u8],
        base: usize,
        number: u16,
        name_select: usize,
        depth: Depth,
    ) -> Self {
        let mut addr = base + (usize::from(number & 0x3ff) << depth.tile_shift());
        if number & 0x100 != 0 {
            addr += name_select;
        }
        Self {
            vram,
            addr: addr & 0xffff,
            depth,
            hires: None,
        }
    }

    /// Each hires screen takes alternate dots from a pair of tiles. Wrap the
    /// tile number before adding the graphics base, just as for large tiles.
    pub(super) fn background(
        vram: &'a [u8],
        base: usize,
        entry: u16,
        depth: Depth,
        hires_odd: Option<bool>,
    ) -> Self {
        let mut tile = Self::new(vram, base, entry, 0, depth);
        if let Some(odd) = hires_odd {
            let next = usize::from(entry.wrapping_add(1) & 0x3ff);
            let addr = base + (next << depth.tile_shift());
            // Rows reverse after sampling, so a horizontal flip swaps phases too.
            tile.hires = Some((addr as u16, odd ^ (entry & H_FLIP != 0)));
        }
        tile
    }

    /// Pixel indices of one row of the tile, before any flips.
    #[inline(always)]
    pub(crate) fn row(&self, row: usize) -> [u8; 8] {
        let first = self.addr + row * 2;
        let left = self.decode_row(first);
        let Some((addr, odd)) = self.hires else {
            return left;
        };
        let right = self.decode_row(usize::from(addr) + row * 2);
        let i = usize::from(odd);
        [
            left[i],
            left[i + 2],
            left[i + 4],
            left[i + 6],
            right[i],
            right[i + 2],
            right[i + 4],
            right[i + 6],
        ]
    }

    #[inline(always)]
    fn decode_row(&self, first: usize) -> [u8; 8] {
        #[cfg(feature = "profile")]
        crate::profile::decode(first, self.depth.tile_shift());
        let pair = |offset: usize| {
            let lo = self.vram[(first + offset) & 0xffff];
            let hi = self.vram[(first + offset + 1) & 0xffff];
            PLANE[usize::from(lo)] | (PLANE[usize::from(hi)] << 1)
        };
        let mut pixels = pair(0);
        if self.depth != Depth::Bpp2 {
            pixels |= pair(16) << 2;
            if self.depth == Depth::Bpp8 {
                pixels |= (pair(32) << 4) | (pair(48) << 6);
            }
        }
        pixels.to_le_bytes()
    }
}

/// One screen pass: the buffers and tables pixels are written through.
pub(crate) struct Pass<'a> {
    /// Screen being drawn.
    pub s: &'a mut [u16],
    /// Palette indices until the winning layers are known. Direct colour and
    /// interleaved colour math instead need raw colours during drawing.
    pub indices: Option<&'a mut [u8]>,
    /// Depth buffer for `s`.
    pub db: &'a mut [u8],
    /// Sub screen pixels, read for colour math.
    pub sub: &'a [u16],
    /// Depth buffer of the sub screen.
    pub sub_z: &'a [u8],
    /// Interleaved sub-screen output, only for the wide main pass.
    pub even: Option<&'a mut [u16]>,
    /// Fixed colour of `$2132` as a pixel.
    pub fixed_colour: u16,
    /// Channel sum caps for the current brightness.
    pub cap: &'a [u8; 64],
    /// Half-subtraction lookup.
    pub zero: &'a [u16; 0x1_0000],
}

/// How a layer draws its pixels: the palette and the depth test.
#[derive(Clone, Copy)]
pub(crate) struct Style<'a> {
    /// Palette lookup from pixel index to RGB565.
    palette: &'a [u16; 256],
    /// First colour of the tile's aligned subpalette.
    base: u8,
    /// Depth required to draw over an existing pixel.
    pub z1: u8,
    /// Depth stored for drawn pixels.
    pub z2: u8,
    /// Colour math applied to drawn pixels.
    pub effect: Effect,
    /// Blacken the displayed source, preserving its raw colour as an operand.
    clipped: bool,
}

impl<'a> Style<'a> {
    /// Draw at one depth with the given palette and colour math.
    pub(crate) fn new(palette: &'a [u16; 256], z1: u8, z2: u8, effect: Effect) -> Self {
        Style {
            palette,
            base: 0,
            z1,
            z2,
            effect,
            clipped: false,
        }
    }
    pub(crate) fn with_base(mut self, base: u8) -> Self {
        self.base = base;
        self
    }

    pub(super) fn clipped(mut self, clipped: bool) -> Self {
        self.clipped = clipped;
        self
    }

    fn tagged_depth(&self) -> u8 {
        self.z2 | if self.effect == Effect::None { 0 } else { MATH }
    }

    fn colour(&self, pixel: u8) -> u16 {
        self.palette[usize::from(self.base | pixel)]
    }
}

// Depths occupy six bits. Mark math on the winning layer independently
// of its priority and of the sub-screen operand flag (bit 5).
pub(super) const MATH: u8 = 0x40;

impl Pass<'_> {
    /// Apply colour math to one output dot, falling back to the fixed colour
    /// when the other screen did not supply an operand.
    #[inline(always)]
    pub(super) fn combine(&self, effect: Effect, main: u16, other: Option<u16>) -> u16 {
        match effect {
            Effect::None => main,
            Effect::Add => color_add(main, other.unwrap_or(self.fixed_colour)),
            Effect::AddCap => color_add_cap(main, other.unwrap_or(self.fixed_colour), self.cap),
            Effect::Sub => color_sub(main, other.unwrap_or(self.fixed_colour)),
            Effect::AddHalfFixed => color_add_half(main, self.fixed_colour),
            Effect::SubHalfFixed => color_sub_half(main, self.fixed_colour, self.zero),
            Effect::AddFixed => color_add(main, self.fixed_colour),
            Effect::SubFixed => color_sub(main, self.fixed_colour),
            Effect::AddHalfSub => {
                if let Some(pixel) = other {
                    color_add_half(main, pixel)
                } else {
                    color_add(main, self.fixed_colour)
                }
            }
            Effect::AddCapHalfSub => {
                if let Some(pixel) = other {
                    color_add_half(main, pixel)
                } else {
                    color_add_cap(main, self.fixed_colour, self.cap)
                }
            }
            Effect::SubHalfSub => {
                if let Some(pixel) = other {
                    color_sub_half(main, pixel, self.zero)
                } else {
                    color_sub(main, self.fixed_colour)
                }
            }
        }
    }

    /// Write one pixel if it passes the depth test. `pos` indexes the
    /// screen from the top-left corner.
    #[inline(always)]
    pub(crate) fn put(&mut self, pos: usize, pixel: u8, style: &Style<'_>) {
        if style.z1 <= self.db[pos] & !MATH {
            return;
        }
        if let Some(indices) = &mut self.indices {
            self.db[pos] = style.tagged_depth();
            indices[pos] = style.base | pixel;
            return;
        }
        self.db[pos] = style.z2;
        let raw = style.colour(pixel);
        let main = if style.clipped { 0 } else { raw };
        let use_sub = style.effect != Effect::None && self.sub_z[pos] & 0x20 != 0;
        self.s[pos] = self.combine(style.effect, main, use_sub.then(|| self.sub[pos]));
        if self.even.is_some() {
            // The next even dot uses this main dot's math selection and raw
            // colour. At the left edge the first main dot also seeds dot zero.
            let x = pos % WIDTH;
            let other = use_sub.then_some(raw);
            if x == 0 {
                self.put_even(pos, style, other);
            }
            if x + 1 < WIDTH {
                self.put_even(pos + 1, style, other);
            }
        }
    }

    /// Resolve a sub-screen dot without replacing the raw colour used by main.
    fn put_even(&mut self, pos: usize, style: &Style<'_>, other: Option<u16>) {
        let sub = if style.clipped { 0 } else { self.sub[pos] };
        let dot = self.combine(style.effect, sub, other);
        if let Some(even) = &mut self.even {
            even[pos] = dot;
        }
    }

    /// Draw `lines` rows of `tile` from row `start_line`, columns
    /// `start..end` of each row.
    pub(crate) fn draw_tile(&mut self, run: TileRun<'_>) {
        let lo = run.start.max((-run.x0).max(0) as usize);
        let hi = run.end.min((WIDTH as i32 - run.x0).max(0) as usize);
        if lo >= hi {
            return;
        }
        let base = run.y0 + (run.x0 + lo as i32) as usize;
        if hi - lo == 8
            && let Some(indices) = &mut self.indices
        {
            #[cfg(feature = "profile")]
            crate::profile::tile(run.lines, crate::profile::TilePathIndexed);
            draw_indexed(&run, base, indices, self.db);
            return;
        }
        #[cfg(feature = "profile")]
        {
            use crate::profile::{self, TilePathClipped, TilePathOther};
            profile::tile(
                run.lines,
                if hi - lo < 8 {
                    TilePathClipped
                } else {
                    TilePathOther
                },
            );
        }
        for l in 0..run.lines {
            let row = if run.vflip {
                7 - run.start_line - l
            } else {
                run.start_line + l
            };
            let mut pixels = run.tile.row(row);
            if pixels == [0; 8] {
                continue;
            }
            if run.hflip {
                pixels.reverse();
            }
            for (i, &pixel) in pixels[lo..hi].iter().enumerate() {
                if pixel != 0 {
                    self.put(base + l * WIDTH + i, pixel, &run.style);
                }
            }
        }
    }

    /// Draw `lines` rows of one mosaic cell: the tile pixel at
    /// (`start`, `start_line`) repeated over the columns
    /// `start..end`.
    pub(crate) fn draw_mosaic_pixel(&mut self, run: TileRun<'_>) {
        let row = if run.vflip {
            7 - run.start_line
        } else {
            run.start_line
        };
        let column = if run.hflip { 7 - run.start } else { run.start };
        let pixel = run.tile.row(row)[column];
        if pixel == 0 {
            return;
        }
        let lo = (-run.x0).max(0) as usize;
        let hi = (run.end - run.start).min((WIDTH as i32 - run.x0).max(0) as usize);
        for l in 0..run.lines {
            for w in lo..hi {
                let x = run.x0 + w as i32;
                self.put(run.y0 + l * WIDTH + x as usize, pixel, &run.style);
            }
        }
    }
}

/// Eight independent lanes for full-width rows. Each lane keeps its
/// palette index and tagged priority together until the final lookup.
#[inline(always)]
pub(super) fn draw_indexed(run: &TileRun<'_>, base: usize, indices: &mut [u8], depth: &mut [u8]) {
    assert!(run.tile.vram.len() >= 65536);
    // Test all eight rows together. Transparent tilemap fills are common,
    // and need neither the per-plane expansion nor any screen access.
    let source = &run.tile.vram[run.tile.addr..];
    let blank = match run.tile.depth {
        Depth::Bpp2 => source.first_chunk::<16>() == Some(&[0; 16]),
        Depth::Bpp4 => source.first_chunk::<32>() == Some(&[0; 32]),
        Depth::Bpp8 => source.first_chunk::<64>() == Some(&[0; 64]),
    };
    if blank && run.tile.hires.is_none() {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::RowBlank, run.lines as u64);
        return;
    }
    // A complete tile starts at row zero. Check the destination span
    // once, including the stride between rows, even at the right edge.
    if run.lines == 8 {
        debug_assert_eq!(run.start_line, 0);
        const SPAN: usize = 7 * WIDTH + 8;
        let indices = &mut indices[base..base + SPAN];
        let depth = &mut depth[base..base + SPAN];
        for l in 0..8 {
            draw_indexed_row::<true>(run, l, l * WIDTH, indices, depth);
        }
        return;
    }
    for l in 0..run.lines {
        draw_indexed_row::<true>(run, run.start_line + l, base + l * WIDTH, indices, depth);
    }
}

#[inline(always)]
pub(super) fn draw_indexed_row<const DEPTH_FIRST: bool>(
    run: &TileRun<'_>,
    y: usize,
    pos: usize,
    indices: &mut [u8],
    depth: &mut [u8],
) {
    // Guard bits keep the depth subtraction and nonzero test inside
    // individual bytes. A depth wins on equality with z1 - 1.
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = ONES * 0x80;
    let limit = u64::from(0x80 | (run.style.z1 - 1)) * ONES;
    let tag = u64::from(run.style.tagged_depth()) * ONES;
    let palette = u64::from(run.style.base) * ONES;
    // Short background flushes skip the whole-tile blank test. Check
    // transparency first there to avoid touching depth for empty rows.
    let decode = || u64::from_le_bytes(run.tile.row(if run.vflip { 7 - y } else { y }));
    let mut pixels = if DEPTH_FIRST { 0 } else { decode() };
    if !DEPTH_FIRST && pixels == 0 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::RowClear, 1);
        return;
    }
    let z = &mut depth[pos..pos + 8];
    let old_z = u64::from_le_bytes(z[..].try_into().unwrap());
    let priority = limit - (old_z & (ONES * 0x3f));
    // A fully covered row needs neither plane expansion nor index traffic.
    if DEPTH_FIRST {
        if priority & HIGH == 0 {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::RowCovered, 1);
            return;
        }
        pixels = decode();
        if pixels == 0 {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::RowClear, 1);
            return;
        }
    }
    if run.hflip {
        pixels = pixels.swap_bytes();
    }
    let dst = &mut indices[pos..pos + 8];
    let opaque = ((pixels & !HIGH) + !HIGH) | pixels;
    let mask = ((priority & opaque & HIGH) >> 7) * 255;
    #[cfg(feature = "profile")]
    {
        use crate::profile::{self, RowFull, RowMiss, RowPartial};
        profile::add(
            match mask {
                0 => RowMiss,
                u64::MAX => RowFull,
                _ => RowPartial,
            },
            1,
        );
    }
    let old = u64::from_le_bytes(dst[..].try_into().unwrap());
    z.copy_from_slice(&((tag & mask) | (old_z & !mask)).to_le_bytes());
    dst.copy_from_slice(&(((palette | pixels) & mask) | (old & !mask)).to_le_bytes());
}

/// Where and how to draw tile rows.
pub(crate) struct TileRun<'a> {
    pub tile: Tile<'a>,
    /// Screen column of tile column zero.
    pub x0: i32,
    /// Buffer index of column zero on the first row.
    pub y0: usize,
    /// First tile column to draw (0-8).
    pub start: usize,
    /// End tile column to draw, exclusive (0-8).
    pub end: usize,
    /// First tile row to draw (0-8).
    pub start_line: usize,
    /// Rows to draw.
    pub lines: usize,
    pub hflip: bool,
    pub vflip: bool,
    pub style: Style<'a>,
}

#[cfg(test)]
mod tests {
    use super::{Depth, Effect, Pass, Style, Tile, TileRun, WIDTH};
    use crate::ppu::render::color::Colors;

    #[test]
    #[cfg(feature = "profile")]
    fn indexed_profile_partitions_every_requested_row_by_actual_outcome() {
        use crate::profile;
        let mut vram = vec![0; 65536];
        vram[0] = 0xff; // fully written
        vram[2] = 0x80; // partial
        vram[4] = 0xff; // occluded before decode
        vram[6] = 0x80; // only visible dot loses
        let mut run = TileRun {
            tile: Tile::new(&vram, 0, 0, 0, Depth::Bpp4),
            x0: 0,
            y0: 0,
            start: 0,
            end: 8,
            start_line: 0,
            lines: 8,
            hflip: false,
            vflip: false,
            style: Style::new(&[0; 256], 9, 12, Effect::None),
        };
        let mut indices = [0; WIDTH * 8];
        let mut depth = [0; WIDTH * 8];
        depth[2 * WIDTH..2 * WIDTH + 8].fill(9);
        depth[3 * WIDTH] = 9;
        profile::reset();
        super::draw_indexed(&run, 0, &mut indices, &mut depth);
        run.tile = Tile::new(&vram, 0, 1, 0, Depth::Bpp4);
        super::draw_indexed(&run, 0, &mut indices, &mut depth);
        super::draw_indexed_row::<false>(&run, 0, 0, &mut indices, &mut depth);
        let counts = profile::take_summary();
        for (bucket, expected) in [
            ("full", 1),
            ("partial", 1),
            ("covered", 1),
            ("masked", 1),
            ("transparent", 5),
            ("blank_tile", 8),
        ] {
            assert_eq!(
                counts[format!("dist.ppu.indexed_rows.{bucket}").as_str()],
                expected
            );
        }
        assert_eq!(counts["dist.ppu.row_reuse.cold"], 8);
    }

    #[test]
    fn indexed_rows_respect_tagged_occlusion_and_single_lane_wins() {
        let mut vram = vec![0; 65536];
        let mut indices = [0x55; WIDTH * 8];
        let mut depth = [super::MATH | 9; WIDTH * 8];
        let base = WIDTH - 8;
        // Alternate completely covered rows and rows with just one
        // lower-priority dot. A math tag is not part of the priority.
        for y in 0..8 {
            vram[2 * y] = 0xff;
            if y % 2 != 0 {
                depth[base + y * WIDTH + y] = super::MATH | 8;
            }
        }
        let run = TileRun {
            tile: Tile::new(&vram, 0, 0, 0, Depth::Bpp4),
            x0: base as i32,
            y0: 0,
            start: 0,
            end: 8,
            start_line: 0,
            lines: 8,
            hflip: false,
            vflip: false,
            style: Style::new(&[0; 256], 9, 12, Effect::None).with_base(0x20),
        };
        super::draw_indexed(&run, base, &mut indices, &mut depth);
        for y in 0..8 {
            for x in 0..WIDTH {
                let pos = y * WIDTH + x;
                let won = y % 2 != 0 && x == base + y;
                assert_eq!(indices[pos], if won { 0x21 } else { 0x55 });
                assert_eq!(depth[pos], if won { 12 } else { super::MATH | 9 });
            }
        }
    }

    #[test]
    fn tile_runs_match_individual_bitplane_and_depth_tests() {
        let vram: Vec<u8> = (0..65536u32)
            .map(|i| (i.wrapping_mul(0x45d9f3b) >> 24) as u8)
            .collect();
        let colors = Colors::new();
        let palette = std::array::from_fn::<_, 256, _>(|i| i as u16 * 251);
        let mut screen = [0u16; WIDTH * 8];
        let mut indices = [0u8; WIDTH * 8];
        let mut depth = [0u8; WIDTH * 8];
        for (format, planes) in [(Depth::Bpp2, 2), (Depth::Bpp4, 4), (Depth::Bpp8, 8)] {
            for (x, hflip, vflip) in [
                (0, false, false),
                (13, true, false),
                (1, false, true),
                (248, true, true),
                (-2, true, true),
                (251, false, false),
            ] {
                indices.fill(123);
                for (i, z) in depth.iter_mut().enumerate() {
                    *z = (i % 13) as u8;
                }
                let mut expected = indices;
                let mut expected_depth = depth;
                for y in 0..8 {
                    for col in 0..8 {
                        let dest = x + col;
                        if !(0..256).contains(&dest) {
                            continue;
                        }
                        let pos = y * WIDTH + dest as usize;
                        let mut pixel = 0;
                        for p in 0..planes {
                            let addr =
                                0xffc0 + 2 * (if vflip { 7 - y } else { y }) + p / 2 * 16 + p % 2;
                            let bit = if hflip { col } else { 7 - col };
                            pixel |= usize::from((vram[addr] >> bit) & 1) << p;
                        }
                        if pixel != 0 && expected_depth[pos] < 9 {
                            expected[pos] = pixel as u8;
                            expected_depth[pos] = 36;
                        }
                    }
                }
                Pass {
                    s: &mut screen,
                    indices: Some(&mut indices),
                    db: &mut depth,
                    sub: &[],
                    sub_z: &[],
                    even: None,
                    fixed_colour: 0,
                    cap: &colors.cap,
                    zero: &colors.zero,
                }
                .draw_tile(TileRun {
                    tile: Tile::new(&vram, 0xffc0, 0, 0, format),
                    x0: x,
                    y0: 0,
                    start: 0,
                    end: 8,
                    start_line: 0,
                    lines: 8,
                    hflip,
                    vflip,
                    style: Style::new(&palette, 9, 36, Effect::None),
                });
                assert_eq!(expected, indices);
                assert_eq!(expected_depth, depth);
            }
        }
    }

    fn tile(depth: Depth, bytes: &[(usize, u8)]) -> ([u8; 8], Vec<u8>) {
        let mut vram = vec![0u8; 0x10000];
        for &(offset, value) in bytes {
            vram[offset] = value;
        }
        (Tile::new(&vram, 0, 1, 0, depth).row(0), vram)
    }

    #[test]
    fn four_bit_rows_take_the_high_planes_from_the_second_block() {
        let (row, _) = tile(
            Depth::Bpp4,
            &[(32, 0x80), (33, 0x40), (48, 0x20), (49, 0x10)],
        );
        assert_eq!(row, [1, 2, 4, 8, 0, 0, 0, 0]);
    }

    #[test]
    fn eight_bit_rows_take_the_upper_planes_from_the_second_half() {
        let (row, _) = tile(
            Depth::Bpp8,
            &[(64, 0x80), (80, 0x40), (96, 0x20), (112, 0x10)],
        );
        assert_eq!(row, [1, 4, 0x10, 0x40, 0, 0, 0, 0]);
    }

    #[test]
    fn two_bit_rows_use_the_two_contiguous_planes() {
        let (row, _) = tile(Depth::Bpp2, &[(16, 0xf0), (17, 0xcc)]);
        assert_eq!(row, [3, 3, 1, 1, 2, 2, 0, 0]);
    }
}
