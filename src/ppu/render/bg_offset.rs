//! Offset-per-tile backgrounds: modes 2, 4 and 6.
//!
//! Each tile column takes its scroll offsets from an entry of the
//! BG3 tilemap. BG3's vertical scroll selects the horizontal offset
//! row. Modes 2 and 6 fetch the vertical offset eight pixels below;
//! mode 4 uses bit 15 to select the direction of a single offset.

use super::bg::{BgSpec, Ctx, Layer, Map, Offset, Region, Screens, layer, offsets};
use super::tile::{H_FLIP, Pass, Style, TileRun, V_FLIP, WIDTH};
use super::{Bg, LineData, Math};

/// Flag enabling the offset of a tile column, shifted to the layer.
const OFFSET_ENABLE: u16 = 0x2000;
/// Flag enabling the vertical offset of a tile column (mode 4).
const VERTICAL_FLAG: u16 = 0x8000;

/// Tilemap lookups for the offset entries.
struct OffsetMap {
    screens: Screens,
    /// 8 or 16 pixels per offset entry.
    size_h: u32,
    shift: u32,
    mask: u32,
    /// `OFFSET_ENABLE` shifted to the layer's bit.
    enable: u16,
    /// True where vertical offsets come from the lower map.
    lower_map: bool,
}

impl OffsetMap {
    fn new(bg2: &Bg, spec: &BgSpec) -> Self {
        let size_h = if bg2.size != 0 { 16 } else { 8 };
        Self {
            screens: Screens::new(bg2.sc_base, bg2.sc_size),
            size_h,
            shift: if size_h == 16 { 4 } else { 3 },
            mask: if size_h == 16 { 0x3ff } else { 0x1ff },
            enable: OFFSET_ENABLE << spec.layer,
            lower_map: spec.offset == Offset::LowerMap,
        }
    }

    /// Address of the horizontal offset entry of a tile column.
    fn entry_address(&self, s1: usize, s2: usize, tile: u32) -> usize {
        if self.size_h == 8 {
            if tile > 31 {
                s2 + (tile & 0x1f) as usize
            } else {
                s1 + tile as usize
            }
        } else if tile > 63 {
            s2 + (tile >> 1 & 0x1f) as usize
        } else {
            s1 + (tile >> 1) as usize
        }
    }

    /// The map rows holding the offsets of a line: the horizontal
    /// (`s1`, `s2`) and vertical (`s`) rows.
    fn rows(&self, bg2_v: u32) -> Rows {
        let h_row = bg2_v >> self.shift;
        let v_row = bg2_v.wrapping_add(if self.lower_map { 8 } else { 0 }) >> self.shift;
        let (s1, s2) = if h_row & 0x20 != 0 {
            (self.screens.s[2], self.screens.s[3])
        } else {
            (self.screens.s[0], self.screens.s[1])
        };
        let advance = ((h_row & 0x1f) as usize) << 5;
        let v_base = if v_row & 0x20 != 0 {
            self.screens.s[2]
        } else {
            self.screens.s[0]
        };
        Rows {
            s1: s1 + advance,
            s2: s2 + advance,
            s: v_base + (((v_row & 0x1f) as usize) << 5),
        }
    }

    /// Offsets of the tile column whose horizontal entry is at
    /// `address`, from the layer's own offsets where the entry does
    /// not enable them.
    fn column_offsets(
        &self,
        vram: &[u8],
        rows: &Rows,
        address: usize,
        own: (u32, u32),
    ) -> (u32, u32) {
        let mut h_cell = self.screens.entry(vram, address);
        let v_cell = if self.lower_map {
            // A screen boundary can also cross the 32K-word VRAM boundary.
            self.screens
                .entry(vram, (address + rows.s).wrapping_sub(rows.s1) & 0x7fff)
        } else if h_cell & VERTICAL_FLAG != 0 {
            let flagged = h_cell;
            h_cell = 0;
            flagged
        } else {
            0
        };
        let (own_v, own_h) = own;
        let v_offset = if v_cell & self.enable != 0 {
            u32::from(v_cell) + 1
        } else {
            own_v
        };
        let h_offset = if h_cell & self.enable != 0 {
            u32::from(h_cell) & !7 | (own_h & 7)
        } else {
            own_h
        };
        (v_offset, h_offset)
    }
}

/// Offset entries of one line.
struct Rows {
    /// First horizontal entry of the left screen.
    s1: usize,
    /// First horizontal entry of the right screen.
    s2: usize,
    /// First vertical entry.
    s: usize,
}

/// Scroll of the layer and of BG3 on a line, BG3's vertical scroll
/// being one unit lower than the captured value.
#[derive(PartialEq, Eq)]
struct Scroll {
    /// The layer's own offsets: (vertical, horizontal).
    own: (u32, u32),
    bg2_v: u32,
    bg2_h: u32,
}

impl Scroll {
    fn new(lines: &[LineData], y: usize, layer: usize) -> Self {
        let (v, h) = offsets(lines, y, layer);
        let (bg2_v, bg2_h) = offsets(lines, y, 2);
        Self {
            own: (u32::from(v), u32::from(h)),
            bg2_v: u32::from(bg2_v).wrapping_sub(1),
            bg2_h: u32::from(bg2_h),
        }
    }

    /// Offset entries lag the layer's tile grid by one column. The first
    /// (possibly partial) tile always uses the layer's own scroll.
    fn column(&self, vram: &[u8], map: &OffsetMap, rows: &Rows, left: usize) -> (u32, u32) {
        let x = left as u32 + (self.own.1 & 7);
        if x < 8 {
            return self.own;
        }
        let tile = ((x - 8 + (self.bg2_h & !7)) & map.mask) >> 3;
        map.column_offsets(
            vram,
            rows,
            map.entry_address(rows.s1, rows.s2, tile),
            self.own,
        )
    }
}

/// One line of an offset-per-tile layer.
struct Line<'a> {
    layer: &'a Layer<'a>,
    map: &'a Map,
    region: &'a Region,
    /// Lines of the flush.
    lines: &'a [LineData],
    y: usize,
    /// Line whose tile row is sampled: the first line of the mosaic
    /// block, or `y` without mosaic.
    sample_y: usize,
    /// Index of the layer, for its captured offsets.
    index: usize,
    /// Mosaic size, zero without mosaic.
    mosaic: usize,
}

impl Line<'_> {
    /// A partial flush still repeats the block origin's layer and BG3 scroll.
    fn scroll(&self) -> Scroll {
        Scroll::new(self.lines, self.sample_y, self.index)
    }

    /// Tilemap entry and style for the column at `left` under the
    /// offsets. Mosaic columns sample the tile at the mosaic grid.
    fn tile_entry(&self, v_offset: u32, h_offset: u32, left: usize) -> (u16, Style<'_>) {
        let tiles = &self.map.tiles;
        let row = v_offset.wrapping_add(self.sample_y as u32);
        let halves = tiles.halves(row);
        let (b1, b2) = tiles.row_screens(&self.map.screens, row >> tiles.offset_shift);
        let h_pos = (h_offset + left as u32) & tiles.offset_mask;
        let h_tile = h_pos >> 3;
        self.map.entry(
            self.layer,
            tiles.entry_address(b1, b2, h_tile),
            h_tile,
            halves,
        )
    }

    /// Entry drawn for the column at `left`.
    fn entry(&self, map: &OffsetMap, rows: &Rows, scroll: &Scroll, left: usize) -> Entry<'_> {
        let (v_offset, h_offset) = scroll.column(self.layer.vram, map, rows, left);
        let (entry, style) = self.tile_entry(v_offset, h_offset, left);
        Entry {
            v_offset,
            h_offset,
            entry,
            style,
        }
    }

    /// Start tile row of the tile under the offsets.
    fn start_line(&self, v_offset: u32) -> usize {
        (v_offset.wrapping_add(self.sample_y as u32) & 7) as usize
    }
}

/// Entry drawn for a column.
struct Entry<'a> {
    v_offset: u32,
    h_offset: u32,
    entry: u16,
    style: Style<'a>,
}

/// Draw an offset-per-tile layer.
pub(super) fn draw_offset(pass: &mut Pass<'_>, ctx: &Ctx<'_>, spec: BgSpec, enable_math: Math) {
    let map = Map::new(ctx, &spec);
    let offset_map = OffsetMap::new(&ctx.frame.bg[2], &spec);
    for region in ctx.regions(spec.layer, enable_math) {
        let layer = layer(ctx, &region, &spec);
        let mut y = ctx.start_y;
        while y <= ctx.end_y {
            let scroll = Scroll::new(ctx.frame.lines, y, spec.layer);
            let mut end = y + 1;
            while end <= ctx.end_y && Scroll::new(ctx.frame.lines, end, spec.layer) == scroll {
                end += 1;
            }
            let line = Line {
                layer: &layer,
                map: &map,
                region: &region,
                lines: ctx.frame.lines,
                y,
                sample_y: y,
                index: spec.layer,
                mosaic: 0,
            };
            draw_columns(pass, &offset_map, &line, &scroll, end);
            y = end;
        }
    }
}

/// With both scrolls fixed, each column keeps its offsets throughout
/// the run. Its vertical offset determines its own tile boundaries.
fn draw_columns(
    pass: &mut Pass<'_>,
    offset_map: &OffsetMap,
    line: &Line<'_>,
    scroll: &Scroll,
    end: usize,
) {
    let rows = offset_map.rows(scroll.bg2_v);
    let mut left = line.region.left;
    while left < line.region.right {
        let (v_offset, h_offset) = scroll.column(line.layer.vram, offset_map, &rows, left);
        let l = (h_offset as usize + left) & 7;
        let w = (8 - l).min(line.region.right - left);
        let mut y = line.y;
        while y < end {
            let sample = Line {
                sample_y: y,
                ..*line
            };
            let (entry, style) = sample.tile_entry(v_offset, h_offset, left);
            let start_line = sample.start_line(v_offset);
            let lines = (8 - start_line).min(end - y);
            pass.draw_tile(TileRun {
                tile: line.layer.tile(entry),
                x0: left as i32 - l as i32,
                y0: y * WIDTH,
                start: l,
                end: l + w,
                start_line,
                lines,
                hflip: entry & H_FLIP != 0,
                vflip: entry & V_FLIP != 0,
                style,
            });
            y += lines;
        }
        left += w;
    }
}

/// Draw an offset-per-tile layer with mosaic enabled.
pub(super) fn draw_offset_mosaic(
    pass: &mut Pass<'_>,
    ctx: &Ctx<'_>,
    spec: BgSpec,
    enable_math: Math,
) {
    let map = Map::new(ctx, &spec);
    let offset_map = OffsetMap::new(&ctx.frame.bg[2], &spec);
    let mosaic = usize::from(ctx.frame.mosaic);
    // Same shared skip as the plain mosaic layer.
    let mut skip = super::bg::mosaic_start(ctx, mosaic);
    for region in ctx.regions(spec.layer, enable_math) {
        let layer = layer(ctx, &region, &spec);
        // Same wrapped block start as the plain mosaic layer.
        let mut y = ctx.start_y.wrapping_sub(skip);
        while y <= ctx.end_y {
            let mut count = mosaic - skip;
            if y + skip + count > ctx.end_y {
                count = ctx.end_y - y - skip + 1;
            }
            let line = Line {
                layer: &layer,
                map: &map,
                region: &region,
                lines: ctx.frame.lines,
                y: y + skip,
                sample_y: y,
                index: spec.layer,
                mosaic,
            };
            draw_mosaic_block(pass, &offset_map, &line, count);
            skip = 0;
            y += mosaic;
        }
    }
}

/// Draw one mosaic block of an offset-per-tile layer.
fn draw_mosaic_block(pass: &mut Pass<'_>, offset_map: &OffsetMap, line: &Line<'_>, count: usize) {
    let mosaic = line.mosaic;
    let scroll = line.scroll();
    let rows = offset_map.rows(scroll.bg2_v);
    let mut left = line.region.left;
    let mut width = line.region.right - line.region.left;
    while left < line.region.right {
        let sample_x = left - left % mosaic;
        let Entry {
            v_offset,
            h_offset,
            entry,
            style,
        } = line.entry(offset_map, &rows, &scroll, sample_x);
        let start_line = line.start_line(v_offset);
        let h_pos = (h_offset + sample_x as u32) & line.map.tiles.offset_mask;
        let w = (mosaic - left % mosaic).min(width);
        pass.draw_mosaic_pixel(TileRun {
            tile: line.layer.tile(entry),
            x0: left as i32,
            y0: line.y * WIDTH,
            start: (h_pos & 7) as usize,
            end: (h_pos & 7) as usize + w,
            start_line,
            lines: count,
            hflip: entry & H_FLIP != 0,
            vflip: entry & V_FLIP != 0,
            style,
        });
        width -= w;
        left += w;
    }
}
