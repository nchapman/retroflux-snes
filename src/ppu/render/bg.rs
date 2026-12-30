//! Background layers of modes 0-6: tilemaps, mosaic and offset-per-tile.
//!
//! Lines with identical scroll offsets are drawn as one run so that a
//! tile is decoded once for all of its rows. The depth values follow
//! the reference: objects and backgrounds interleave by priority.

use super::color::{Colors, Effect};
use super::tile::{Depth, H_FLIP, Pass, Style, Tile, TileRun, V_FLIP, WIDTH};
use super::window::{ClipData, DO_MATH, DRAW_COLORS};
use super::{Frame, LineData, Math};

/// Priority bit of a tilemap entry.
const PRIORITY: u16 = 0x2000;

/// Where and how one background is drawn.
#[derive(Clone, Copy)]
pub(crate) struct BgSpec {
    pub layer: usize,
    /// First palette index of the layer.
    pub palette: usize,
    pub depth: Depth,
    /// Depth of tiles with the priority bit, before the screen depth.
    pub zh: u8,
    /// Depth of tiles without the priority bit.
    pub zl: u8,
    /// Offset-per-tile selection, `None` for plain layers.
    pub offset: Offset,
    /// BG3 of mode 1: the high priority depth rises to 17 when
    /// `$2105` bit 3 is set.
    pub bg3_priority: bool,
}

impl BgSpec {
    const fn new(layer: usize, palette: usize, depth: Depth, zh: u8, zl: u8) -> Self {
        Self {
            layer,
            palette,
            depth,
            zh,
            zl,
            offset: Offset::None,
            bg3_priority: false,
        }
    }

    /// Offset-per-tile layer.
    const fn offset(self, offset: Offset) -> Self {
        Self { offset, ..self }
    }

    /// BG3 whose priority depends on `$2105` bit 3.
    const fn bg3_priority(self) -> Self {
        Self {
            bg3_priority: true,
            ..self
        }
    }
}

/// Where the vertical offsets of an offset-per-tile layer come from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offset {
    /// The layer has no per-tile offsets.
    None,
    /// Bit 15 of the horizontal offset entry (mode 4).
    Bit15,
    /// The map one screen below the horizontal offsets (modes 2 and 6).
    LowerMap,
}

/// Shared drawing context of one screen pass.
pub(crate) struct Ctx<'a> {
    pub colors: &'a Colors,
    pub frame: &'a Frame<'a>,
    pub clip: &'a [ClipData; 6],
    /// Colour math of the main screen, `None` on the sub screen.
    pub math: Math,
    /// Screen depth (`D`): 32 for the main screen.
    pub d: u8,
    pub start_y: usize,
    pub end_y: usize,
}

/// One clip region of a layer, with its drawing mode resolved.
pub(super) struct Region {
    pub(super) left: usize,
    pub(super) right: usize,
    pub(super) effect: Effect,
    pub(super) clip_colors: bool,
}

impl Ctx<'_> {
    /// Clip regions of `layer` with math enabled for the layer when
    /// `enable_math` is set.
    pub(super) fn regions(
        &self,
        layer: usize,
        enable_math: Math,
    ) -> impl Iterator<Item = Region> + '_ {
        let clip = &self.clip[layer];
        (0..clip.count).map(move |i| {
            let mode = clip.draw_mode[i];
            Region {
                left: (clip.left[i]) as usize,
                right: (clip.right[i]) as usize,
                effect: Effect::resolve(
                    enable_math.filter(|_| mode & DO_MATH != 0),
                    mode & DRAW_COLORS == 0,
                ),
                clip_colors: mode & DRAW_COLORS == 0,
            }
        })
    }
}

/// A layer drawing into one clip region.
pub(super) struct Layer<'a> {
    colors: &'a Colors,
    pub(super) vram: &'a [u8],
    depth: Depth,
    hires_odd: Option<bool>,
    palette: usize,
    /// Byte address of tile 0.
    pub(super) tile_base: usize,
    /// True for 8-bit layers when `$2130` bit 0 selects direct colour.
    pub(super) direct: bool,
    effect: Effect,
    clip_colors: bool,
}

impl Layer<'_> {
    /// Tile lookup for a tilemap entry.
    pub(super) fn tile(&self, entry: u16) -> Tile<'_> {
        Tile::background(self.vram, self.tile_base, entry, self.depth, self.hires_odd)
    }

    /// Pixel style for a tilemap entry at depth `z`.
    pub(super) fn style(&self, entry: u16, z: u8) -> Style<'_> {
        let group = (entry >> 10 & 7) as usize;
        let base = match self.depth {
            Depth::Bpp8 => 0,
            Depth::Bpp4 => self.palette + group * 16,
            Depth::Bpp2 => self.palette + group * 4,
        };
        let palette = if self.depth == Depth::Bpp8 && self.direct {
            &self.colors.direct[group]
        } else {
            &self.colors.screen
        };
        Style::new(palette, z, z, self.effect)
            .with_base(base as u8)
            .clipped(self.clip_colors)
    }
}

pub(super) fn layer<'a>(ctx: &Ctx<'a>, region: &Region, spec: &BgSpec) -> Layer<'a> {
    let frame = ctx.frame;
    Layer {
        colors: ctx.colors,
        vram: frame.vram,
        depth: spec.depth,
        // Mosaic samples the even dot on both screens, including size one.
        hires_odd: frame
            .hires()
            .then_some(ctx.math.is_some() && !frame.bg_mosaic[spec.layer]),
        palette: spec.palette,
        tile_base: usize::from(frame.bg[spec.layer].name_base) << 1,
        direct: frame.cgwsel & 1 != 0,
        effect: region.effect,
        clip_colors: region.clip_colors,
    }
}

/// The four 1KB tilemap screens of a layer, as word addresses.
pub(crate) struct Screens {
    pub(super) s: [usize; 4],
}

impl Screens {
    /// Screens from the `$2107`-`$210A` byte base and size.
    pub(crate) fn new(word_base: u16, size: u8) -> Self {
        let s0 = usize::from(word_base);
        let mut s1 = if size & 1 != 0 { s0 + 1024 } else { s0 };
        if s1 >= 0x8000 {
            s1 -= 0x8000;
        }
        let mut s2 = if size & 2 != 0 { s1 + 1024 } else { s0 };
        if s2 >= 0x8000 {
            s2 -= 0x8000;
        }
        let mut s3 = if size & 1 != 0 { s2 + 1024 } else { s2 };
        if s3 >= 0x8000 {
            s3 -= 0x8000;
        }
        Self {
            s: [s0, s1, s2, s3],
        }
    }

    /// Tilemap entry at a word address.
    pub(crate) fn entry(&self, vram: &[u8], word: usize) -> u16 {
        let byte = word * 2;
        u16::from(vram[byte]) | u16::from(vram[byte + 1]) << 8
    }
}

/// Tile geometry of a layer.
pub(crate) struct Tiles {
    /// 8 or 16 pixels wide.
    size_h: u32,
    /// 8 or 16 pixels tall.
    size_v: u32,
    pub(super) offset_mask: u32,
    pub(super) offset_shift: u32,
}

impl Tiles {
    /// Geometry from the layer's tile size bit.
    pub(crate) fn new(bg: &super::Bg, hires: bool) -> Self {
        let size_v = if bg.size != 0 { 16 } else { 8 };
        // A hires map entry always spans eight dot pairs, even for tall tiles.
        let size_h = if bg.size != 0 && !hires { 16 } else { 8 };
        Self {
            size_h,
            size_v,
            offset_mask: if size_h == 16 { 0x3ff } else { 0x1ff },
            offset_shift: if bg.size != 0 { 4 } else { 3 },
        }
    }

    /// Tilemap row bases for a scrolled row: the left and right
    /// screens' first entries.
    pub(crate) fn row_screens(&self, screens: &Screens, row: u32) -> (usize, usize) {
        let (b1, b2) = if row & 0x20 != 0 {
            (screens.s[2], screens.s[3])
        } else {
            (screens.s[0], screens.s[1])
        };
        let advance = ((row & 0x1f) as usize) << 5;
        (b1 + advance, b2 + advance)
    }

    /// Tilemap entry address for a horizontal tile index.
    pub(crate) fn entry_address(&self, b1: usize, b2: usize, h_tile: u32) -> usize {
        if self.size_h == 8 {
            if h_tile > 31 {
                b2 + (h_tile & 0x1f) as usize
            } else {
                b1 + h_tile as usize
            }
        } else if h_tile > 63 {
            b2 + (h_tile >> 1 & 0x1f) as usize
        } else {
            b1 + (h_tile >> 1) as usize
        }
    }

    /// Advance to the next tilemap entry: (address, tile index). The
    /// index is the one before the step.
    pub(crate) fn step(&self, address: usize, h_tile: u32, b1: usize, b2: usize) -> (usize, u32) {
        let mut next = address;
        if self.size_h == 8 {
            next += 1;
            if h_tile == 31 {
                next = b2;
            } else if h_tile == 63 {
                next = b1;
            }
        } else {
            next += (h_tile & 1) as usize;
            if h_tile == 63 {
                next = b2;
            } else if h_tile == 127 {
                next = b1;
            }
        }
        (next, h_tile + 1)
    }

    /// Tile numbers of the top and bottom halves of a 16-pixel tall
    /// tile for a scrolled row.
    pub(crate) fn halves(&self, row: u32) -> (u16, u16) {
        if row & 8 != 0 { (16, 0) } else { (0, 16) }
    }
}

/// Add a tile offset, wrapping within 10 bits and keeping the flags.
pub(crate) fn tile_plus(entry: u16, offset: u16) -> u16 {
    entry & !0x3ff | (entry.wrapping_add(offset) & 0x3ff)
}

/// Depth of a tilemap entry from its priority bit.
pub(crate) fn entry_depth(entry: u16, zh: u8, zl: u8) -> u8 {
    if entry & PRIORITY != 0 { zh } else { zl }
}

/// Tilemap entry with the 16-pixel tall half applied.
pub(crate) fn tall_entry(entry: u16, size_v: u32, (t1, t2): (u16, u16)) -> u16 {
    if size_v == 16 {
        tile_plus(entry, if entry & V_FLIP != 0 { t2 } else { t1 })
    } else {
        entry
    }
}

/// Tilemap entry with the 16-pixel wide half applied.
pub(crate) fn wide_entry(entry: u16, size_h: u32, h_tile: u32) -> u16 {
    if size_h == 16 {
        let half = if entry & H_FLIP == 0 {
            h_tile & 1
        } else {
            1 - (h_tile & 1)
        };
        tile_plus(entry, half as u16)
    } else {
        entry
    }
}

/// Backgrounds of each video mode in drawing order.
const MODES: [&[BgSpec]; 8] = [
    &[
        BgSpec::new(0, 0, Depth::Bpp2, 15, 11),
        BgSpec::new(1, 32, Depth::Bpp2, 14, 10),
        BgSpec::new(2, 64, Depth::Bpp2, 7, 3),
        BgSpec::new(3, 96, Depth::Bpp2, 6, 2),
    ],
    &[
        BgSpec::new(0, 0, Depth::Bpp4, 15, 11),
        BgSpec::new(1, 0, Depth::Bpp4, 14, 10),
        BgSpec::new(2, 0, Depth::Bpp2, 7, 3).bg3_priority(),
    ],
    &[
        BgSpec::new(0, 0, Depth::Bpp4, 15, 7).offset(Offset::LowerMap),
        BgSpec::new(1, 0, Depth::Bpp4, 11, 3).offset(Offset::LowerMap),
    ],
    &[
        BgSpec::new(0, 0, Depth::Bpp8, 15, 7),
        BgSpec::new(1, 0, Depth::Bpp4, 11, 3),
    ],
    &[
        BgSpec::new(0, 0, Depth::Bpp8, 15, 7).offset(Offset::Bit15),
        BgSpec::new(1, 0, Depth::Bpp2, 11, 3).offset(Offset::Bit15),
    ],
    &[
        BgSpec::new(0, 0, Depth::Bpp4, 15, 7),
        BgSpec::new(1, 0, Depth::Bpp2, 11, 3),
    ],
    &[BgSpec::new(0, 0, Depth::Bpp4, 15, 7).offset(Offset::LowerMap)],
    &[],
];

/// Draw every enabled background of the current mode.
pub(crate) fn draw_backgrounds(pass: &mut Pass<'_>, ctx: &Ctx<'_>, layers: u8) {
    if ctx.frame.bg_mode == 7 {
        super::mode7::draw_mode7(pass, ctx, layers);
        return;
    }
    for spec in MODES[usize::from(ctx.frame.bg_mode & 7)] {
        if layers & (1 << spec.layer) != 0 {
            draw_layer(pass, ctx, *spec);
        }
    }
}

/// Draw one background, selecting the mosaic and offset-per-tile
/// variants and the depth boost of BG3 in mode 1.
fn draw_layer(pass: &mut Pass<'_>, ctx: &Ctx<'_>, spec: BgSpec) {
    let frame = ctx.frame;
    let enable_math = ctx.math.filter(|_| frame.cgadsub & (1 << spec.layer) != 0);
    let boost = spec.bg3_priority && frame.bg3_priority;
    let spec = BgSpec {
        zh: if boost { 17 } else { spec.zh },
        ..spec
    };
    let mosaic = frame.bg_mosaic[spec.layer] && frame.mosaic > 1;
    match (spec.offset, mosaic) {
        (Offset::None, false) => draw_plain(pass, ctx, spec, enable_math),
        (Offset::None, true) => draw_mosaic(pass, ctx, spec, enable_math),
        (_, false) => super::bg_offset::draw_offset(pass, ctx, spec, enable_math),
        (_, true) => super::bg_offset::draw_offset_mosaic(pass, ctx, spec, enable_math),
    }
}

/// Geometry of a layer's tilemap, shared by its runs.
pub(crate) struct Map {
    pub(super) screens: Screens,
    pub(super) tiles: Tiles,
    /// Depth of priority tiles.
    pub(super) zh: u8,
    /// Depth of the other tiles.
    pub(super) zl: u8,
}

impl Map {
    pub(super) fn new(ctx: &Ctx<'_>, spec: &BgSpec) -> Self {
        let bg = &ctx.frame.bg[spec.layer];
        Self {
            screens: Screens::new(bg.sc_base, bg.sc_size),
            tiles: Tiles::new(bg, ctx.frame.hires()),
            zh: ctx.d + spec.zh,
            zl: ctx.d + spec.zl,
        }
    }

    /// Tilemap entry of a column, with the tall and wide tile halves
    /// applied, and its pixel style.
    pub(super) fn entry<'s>(
        &'s self,
        layer: &'s Layer<'s>,
        address: usize,
        h_tile: u32,
        halves: (u16, u16),
    ) -> (u16, Style<'s>) {
        let entry = tall_entry(
            self.screens.entry(layer.vram, address),
            self.tiles.size_v,
            halves,
        );
        let style = layer.style(entry, entry_depth(entry, self.zh, self.zl));
        (wide_entry(entry, self.tiles.size_h, h_tile), style)
    }
}

/// One run of lines sharing their scroll offsets, in one clip region.
struct Run<'a> {
    map: &'a Map,
    layer: &'a Layer<'a>,
    /// First line of the run.
    y: usize,
    /// Lines in the run.
    count: usize,
    /// Vertical scroll of the lines.
    v_offset: u16,
    /// Horizontal scroll of the lines.
    h_offset: u16,
    /// First tile row to draw (0-8), before multiplying by the row
    /// stride.
    virt_align: usize,
    left: usize,
    right: usize,
}

impl Run<'_> {
    /// First tile row to draw, as a row index (0-7).
    fn start_line(&self) -> usize {
        self.virt_align
    }
}

/// Draw a layer without mosaic or offset-per-tile.
fn draw_plain(pass: &mut Pass<'_>, ctx: &Ctx<'_>, spec: BgSpec, enable_math: Math) {
    let map = Map::new(ctx, &spec);
    for region in ctx.regions(spec.layer, enable_math) {
        let layer = layer(ctx, &region, &spec);
        let mut y = ctx.start_y;
        while y <= ctx.end_y {
            let (v_offset, h_offset) = offsets(ctx.frame.lines, y, spec.layer);
            let virt_align = ((y as u32 + u32::from(v_offset)) & 7) as usize;
            let mut count = 1;
            while count < 8 - virt_align
                && y + count <= ctx.end_y
                && offsets(ctx.frame.lines, y + count, spec.layer) == (v_offset, h_offset)
            {
                count += 1;
            }
            let run = Run {
                map: &map,
                layer: &layer,
                y,
                count,
                v_offset,
                h_offset,
                virt_align,
                left: region.left,
                right: region.right,
            };
            // Select the hot loop once per span, not for every column.
            match count {
                1 => draw_plain_run::<1>(pass, &run),
                2 => draw_plain_run::<2>(pass, &run),
                _ => draw_plain_run::<0>(pass, &run),
            }
            y += count;
        }
    }
}

/// Offsets captured for a line.
pub(crate) fn offsets(lines: &[LineData], y: usize, layer: usize) -> (u16, u16) {
    (lines[y].bg[layer].v_offset, lines[y].bg[layer].h_offset)
}

/// Draw one run of lines sharing their offsets.
fn draw_plain_run<const SHORT: usize>(pass: &mut Pass<'_>, run: &Run<'_>) {
    let tiles = &run.map.tiles;
    let row = run.y as u32 + u32::from(run.v_offset);
    let halves = tiles.halves(row);
    let (b1, b2) = tiles.row_screens(&run.map.screens, row >> tiles.offset_shift);
    let h_pos = (u32::from(run.h_offset) + run.left as u32) & tiles.offset_mask;
    let mut h_tile = h_pos >> 3;
    let mut address = tiles.entry_address(b1, b2, h_tile);
    let mut width = run.right - run.left;
    let mut x = run.left as i32;
    if h_pos & 7 != 0 {
        let l = h_pos & 7;
        let w = (8 - l).min(width as u32);
        x -= l as i32;
        pass.draw_tile(entry_run(
            run,
            address,
            h_tile,
            halves,
            Columns {
                x,
                start: l,
                end: l + w,
            },
        ));
        (address, h_tile) = tiles.step(address, h_tile, b1, b2);
        x += 8;
        width -= w as usize;
    }

    // Complete columns are already clipped. Draw indexed runs here
    // without rechecking the bounds in draw_tile. Short palette flushes
    // still avoid the whole-tile blank test.
    assert!(run.layer.vram.len() >= 65536);
    while width >= 8 {
        let tile = entry_run(
            run,
            address,
            h_tile,
            halves,
            Columns {
                x,
                start: 0,
                end: 8,
            },
        );
        if let Some(indices) = &mut pass.indices {
            let pos = tile.y0 + x as usize;
            if SHORT != 0 {
                #[cfg(feature = "profile")]
                crate::profile::tile(tile.lines, crate::profile::TilePathDirect);
                super::tile::draw_indexed_row::<false>(
                    &tile,
                    tile.start_line,
                    pos,
                    indices,
                    pass.db,
                );
                if SHORT == 2 {
                    super::tile::draw_indexed_row::<false>(
                        &tile,
                        tile.start_line + 1,
                        pos + WIDTH,
                        indices,
                        pass.db,
                    );
                }
            } else {
                #[cfg(feature = "profile")]
                crate::profile::tile(tile.lines, crate::profile::TilePathIndexed);
                super::tile::draw_indexed(&tile, pos, indices, pass.db);
            }
        } else {
            pass.draw_tile(tile);
        }
        (address, h_tile) = tiles.step(address, h_tile, b1, b2);
        x += 8;
        width -= 8;
    }

    if width != 0 {
        let end = width as u32;
        pass.draw_tile(entry_run(
            run,
            address,
            h_tile,
            halves,
            Columns { x, start: 0, end },
        ));
    }
}

/// Tile columns to draw from one tilemap entry.
struct Columns {
    /// Screen column of the entry's column zero.
    x: i32,
    start: u32,
    end: u32,
}

/// Select the columns `start..end` of one tilemap entry.
#[inline(always)]
fn entry_run<'a>(
    run: &'a Run<'_>,
    address: usize,
    h_tile: u32,
    halves: (u16, u16),
    columns: Columns,
) -> TileRun<'a> {
    let (entry, style) = run.map.entry(run.layer, address, h_tile, halves);
    TileRun {
        tile: run.layer.tile(entry),
        x0: columns.x,
        y0: run.y * WIDTH,
        start: columns.start as usize,
        end: columns.end as usize,
        start_line: run.start_line(),
        lines: run.count,
        hflip: entry & H_FLIP != 0,
        vflip: entry & V_FLIP != 0,
        style,
    }
}

/// Draw a layer with mosaic enabled.
fn draw_mosaic(pass: &mut Pass<'_>, ctx: &Ctx<'_>, spec: BgSpec, enable_math: Math) {
    let map = Map::new(ctx, &spec);
    let mosaic = usize::from(ctx.frame.mosaic);
    // Shared by the regions, like the reference: only the first region of
    // a split block keeps the block's origin. Later ones sample afresh.
    let mut skip = mosaic_start(ctx, mosaic);
    for region in ctx.regions(spec.layer, enable_math) {
        let layer = layer(ctx, &region, &spec);
        // Like the reference, a first block that starts above the range
        // wraps past `end_y` and the layer is not drawn in this flush.
        let mut y = ctx.start_y.wrapping_sub(skip);
        while y <= ctx.end_y {
            let mut count = mosaic - skip;
            if y + skip + count > ctx.end_y {
                count = ctx.end_y - y - skip + 1;
            }
            let (v_offset, h_offset) = offsets(ctx.frame.lines, y + skip, spec.layer);
            let virt_align = (y + usize::from(v_offset)) & 7;
            draw_mosaic_block(
                pass,
                &layer,
                &map,
                Block {
                    y: y + skip,
                    sample_y: y,
                    count,
                    v_offset,
                    h_offset,
                    start_line: virt_align,
                    mosaic,
                    left: region.left,
                    right: region.right,
                },
            );
            skip = 0;
            y += mosaic;
        }
    }
}

/// Lines skipped at the top of the first mosaic block.
pub(crate) fn mosaic_start(ctx: &Ctx<'_>, mosaic: usize) -> usize {
    ((ctx.start_y as u32).wrapping_sub(ctx.frame.mosaic_start as u32) % mosaic as u32) as usize
}

/// One mosaic block of lines, in one clip region.
pub(crate) struct Block {
    /// First line of the block that is drawn.
    pub y: usize,
    /// First line of the block, which may lie above the drawn range and
    /// whose offsets and tile row the whole block repeats.
    pub sample_y: usize,
    /// Lines in the block.
    pub count: usize,
    pub v_offset: u16,
    pub h_offset: u16,
    /// First tile row to draw (0-7).
    pub start_line: usize,
    /// Mosaic size in pixels.
    pub mosaic: usize,
    pub left: usize,
    pub right: usize,
}

/// Draw one mosaic block of lines sharing their offsets.
fn draw_mosaic_block(pass: &mut Pass<'_>, layer: &Layer<'_>, map: &Map, block: Block) {
    let tiles = &map.tiles;
    let row = block.sample_y as u32 + u32::from(block.v_offset);
    let halves = tiles.halves(row);
    let (b1, b2) = tiles.row_screens(&map.screens, row >> tiles.offset_shift);
    let aligned = block.left - block.left % block.mosaic;
    let h_pos = (u32::from(block.h_offset) + aligned as u32) & tiles.offset_mask;
    let mut h_tile = h_pos >> 3;
    let mut address = tiles.entry_address(b1, b2, h_tile);
    let mut pixel = h_pos & 7;
    let mut width = block.right - block.left;
    let mut x = block.left;
    while x < block.right {
        let w = (block.mosaic - x % block.mosaic).min(width);
        let (entry, style) = map.entry(layer, address, h_tile, halves);
        pass.draw_mosaic_pixel(TileRun {
            tile: layer.tile(entry),
            x0: x as i32,
            y0: block.y * WIDTH,
            start: pixel as usize,
            end: pixel as usize + w,
            start_line: block.start_line,
            lines: block.count,
            hflip: entry & H_FLIP != 0,
            vflip: entry & V_FLIP != 0,
            style,
        });
        pixel += block.mosaic as u32;
        while pixel >= 8 {
            pixel -= 8;
            (address, h_tile) = tiles.step(address, h_tile, b1, b2);
        }
        width -= w;
        x += w;
    }
}
