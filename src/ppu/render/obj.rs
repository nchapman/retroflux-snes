//! Objects: per-line sprite lists with range/time-over accounting and
//! the sprite tile drawing.
//!
//! Sprites are evaluated once per flush. Each line keeps the first 32
//! sprites in OAM order starting from the first sprite, and a budget
//! of tiles: sprites beyond the budget are dropped, which the game
//! can read back from `$213E`.

use super::bg::Ctx;
use super::color::{Colors, Effect};
use super::tile::{BLACK, Depth, Pass, Style, Tile, TileRun, WIDTH};
use super::window::{DO_MATH, DRAW_COLORS};
use super::{Frame, MAX_LINES, Math, OBJ_TEST_DEPTH, OBJ_WINDOW};

/// Sprite selected for a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    /// Sprite index, or `None` at the end of the list.
    sprite: Option<u8>,
    /// Row of the sprite in 8-pixel units, after vertical flip.
    line: u8,
}

const END: Entry = Entry {
    sprite: None,
    line: 0,
};

/// Sprites selected for one line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ObjLine {
    entries: [Entry; SPRITE_LIMIT + 1],
    /// Tile budget left after subtracting every sprite on the line.
    tiles: i16,
    /// Range/time-over flags, cumulative over the lines above.
    pub rto_flags: u8,
}

const EMPTY_LINE: ObjLine = ObjLine {
    entries: [END; SPRITE_LIMIT + 1],
    tiles: SPRITE_TILE_BUDGET,
    rto_flags: 0,
};

/// Sprite decoded from OAM.
#[derive(Clone, Copy, Debug)]
struct Sprite {
    h_pos: i16,
    v_pos: u8,
    h_flip: bool,
    v_flip: bool,
    name: u16,
    priority: u8,
    /// Palette number 0-7.
    palette: u8,
    size: bool,
}

/// Per-line sprite lists and the scratch needed to build them.
pub(crate) struct Objects {
    /// Sprite lists for every line.
    pub lines: Box<[ObjLine]>,
    widths: [u8; 128],
    visible_tiles: [u8; 128],
    /// Scratch of which sprites fall on each line, for the case where
    /// the first sprite rotates per line.
    on_line: Box<[[u8; 128]]>,
    sprites: Box<[Sprite; 128]>,
}

/// Sprites evaluated per line before range time over.
const SPRITE_LIMIT: usize = 32;
/// Tile budget per line before sprites drop out.
const SPRITE_TILE_BUDGET: i16 = 34;
/// Flag: more than 32 sprites on a line.
const RTO_SPRITES: u8 = 0x40;
/// Flag: more than 34 tiles of sprites on a line.
const RTO_TILES: u8 = 0x80;
/// Marker in `on_line` for a sprite present on a line.
const ON_LINE: u8 = 0x80;

impl Objects {
    /// State after power-on: no sprites on any line.
    pub(crate) fn new() -> Self {
        Self {
            lines: vec![EMPTY_LINE; MAX_LINES].into_boxed_slice(),
            widths: [0; 128],
            visible_tiles: [0; 128],
            on_line: vec![[0; 128]; MAX_LINES].into_boxed_slice(),
            sprites: Box::new(
                [Sprite {
                    h_pos: 0,
                    v_pos: 0,
                    h_flip: false,
                    v_flip: false,
                    name: 0,
                    priority: 0,
                    palette: 0,
                    size: false,
                }; 128],
            ),
        }
    }

    /// Decode OAM and build the per-line sprite lists.
    pub(crate) fn setup(&mut self, frame: &Frame<'_>) {
        for s in 0..128 {
            let base = s * 4;
            let high = frame.oam[512 + s / 4] >> (s % 4 * 2);
            let (x, y, tile, properties) = (
                frame.oam[base],
                frame.oam[base + 1],
                frame.oam[base + 2],
                frame.oam[base + 3],
            );
            let h_pos = i16::from(x) - if high & 1 != 0 { 256 } else { 0 };
            self.sprites[s] = Sprite {
                h_pos,
                v_pos: y,
                h_flip: properties & 0x40 != 0,
                v_flip: properties & 0x80 != 0,
                name: u16::from(tile) | (u16::from(properties & 1) << 8),
                priority: properties >> 4 & 3,
                palette: properties >> 1 & 7,
                size: high & 2 != 0,
            };
        }
        let sizes = sizes(frame.obj_size_select);
        for (s, sprite) in self.sprites.iter().enumerate() {
            self.widths[s] = width_of(sprite, sizes);
        }
        let step = if frame.interlace_obj { 2 } else { 1 };
        let start = usize::from(frame.interlace_obj && frame.interlace_field);
        let scan = Scan {
            step,
            start,
            sizes,
            first: frame.first_sprite & 0x7f,
        };
        if frame.rotation_case {
            self.setup_rotating(&scan);
        } else {
            self.setup_fixed(&scan);
        }
    }

    /// The common case: the sprite order starts at the first sprite
    /// on every line.
    fn setup_fixed(&mut self, scan: &Scan) {
        let mut counts = [0u8; MAX_LINES];
        self.lines.fill(EMPTY_LINE);
        let first = scan.first;
        let mut s = first;
        loop {
            let sprite = self.sprites[usize::from(s)];
            let width = self.widths[usize::from(s)];
            let height = height_of(&sprite, scan.sizes);
            let mut h_pos = sprite.h_pos;
            if h_pos == -256 {
                h_pos = 0;
            }
            if h_pos > -i16::from(width) && h_pos <= 256 {
                self.visible_tiles[usize::from(s)] = visible_tiles(h_pos, width);
                let mut y = usize::from(sprite.v_pos);
                let mut line = scan.start;
                while line < usize::from(height) {
                    if y < MAX_LINES {
                        let count = &mut counts[y];
                        if *count >= SPRITE_LIMIT as u8 {
                            self.lines[y].rto_flags |= RTO_SPRITES;
                        } else {
                            let entry = &mut self.lines[y];
                            entry.tiles -= i16::from(self.visible_tiles[usize::from(s)]);
                            if entry.tiles < 0 {
                                entry.rto_flags |= RTO_TILES;
                            }
                            // A flipped row indexes by the width, not
                            // the height: sprites twice as tall as wide
                            // flip as two square halves.
                            entry.entries[usize::from(*count)] = Entry {
                                sprite: Some(s),
                                line: if sprite.v_flip {
                                    line as u8 ^ (width - 1)
                                } else {
                                    line as u8
                                },
                            };
                            *count += 1;
                        }
                    }
                    y = (y + 1) % 256;
                    line += scan.step;
                }
            }
            s = s.wrapping_add(1) & 0x7f;
            if s == first {
                break;
            }
        }
        for y in 1..MAX_LINES {
            self.lines[y].rto_flags |= self.lines[y - 1].rto_flags;
        }
    }

    /// Priority rotation with an odd OAM address: the first sprite
    /// of each line is `OAMADDR / 2 + line`.
    fn setup_rotating(&mut self, scan: &Scan) {
        let mut any = [false; MAX_LINES];
        self.on_line.fill([0; 128]);
        for s in 0..128 {
            let sprite = self.sprites[s];
            let width = self.widths[s];
            let height = height_of(&sprite, scan.sizes);
            let mut h_pos = sprite.h_pos;
            if h_pos == -256 {
                h_pos = 256;
            }
            if h_pos > -i16::from(width) && h_pos <= 256 {
                self.visible_tiles[s] = if h_pos < 0 {
                    ((i32::from(width) + i32::from(h_pos) + 7) >> 3) as u8
                } else if h_pos + i16::from(width) >= 257 {
                    ((257 - i32::from(h_pos) + 7) >> 3) as u8
                } else {
                    width >> 3
                };
                let mut y = usize::from(sprite.v_pos);
                let mut line = scan.start;
                while line < usize::from(height) {
                    if y < MAX_LINES {
                        any[y] = true;
                        self.on_line[y][s] = ON_LINE
                            | if sprite.v_flip {
                                line as u8 ^ (width - 1)
                            } else {
                                line as u8
                            };
                    }
                    y = (y + 1) % 256;
                    line += scan.step;
                }
            }
        }
        let mut previous = 0;
        for ((y, line), any) in self.lines.iter_mut().enumerate().zip(any.iter()) {
            *line = EMPTY_LINE;
            line.rto_flags = previous;
            let mut j = 0;
            if *any {
                let first = scan.first.wrapping_add(y as u8) & 0x7f;
                let mut s = first;
                loop {
                    if self.on_line[y][usize::from(s)] != 0 {
                        if j >= SPRITE_LIMIT {
                            line.rto_flags |= RTO_SPRITES;
                            break;
                        }
                        line.tiles -= i16::from(self.visible_tiles[usize::from(s)]);
                        if line.tiles < 0 {
                            line.rto_flags |= RTO_TILES;
                        }
                        line.entries[j] = Entry {
                            sprite: Some(s),
                            line: self.on_line[y][usize::from(s)] & !ON_LINE,
                        };
                        j += 1;
                    }
                    s = s.wrapping_add(1) & 0x7f;
                    if s == first {
                        break;
                    }
                }
            }
            line.entries[j] = END;
            previous = line.rto_flags;
        }
    }
}

/// Evaluation parameters shared by both setup paths.
struct Scan {
    /// Row step within a sprite (2 with interlaced objects).
    step: usize,
    /// First row within a sprite for the current field.
    start: usize,
    sizes: (u8, u8, u8, u8),
    /// First sprite in OAM order.
    first: u8,
}

/// Small and large sprite dimensions for an object size selection:
/// (small width, small height, large width, large height).
fn sizes(select: u8) -> (u8, u8, u8, u8) {
    match select {
        0 => (8, 8, 16, 16),
        1 => (8, 8, 32, 32),
        2 => (8, 8, 64, 64),
        3 => (16, 16, 32, 32),
        4 => (16, 16, 64, 64),
        6 => (16, 32, 32, 64),
        7 => (16, 32, 32, 32),
        _ => (32, 32, 64, 64),
    }
}

fn width_of(sprite: &Sprite, sizes: (u8, u8, u8, u8)) -> u8 {
    if sprite.size { sizes.2 } else { sizes.0 }
}

fn height_of(sprite: &Sprite, sizes: (u8, u8, u8, u8)) -> u8 {
    if sprite.size { sizes.3 } else { sizes.1 }
}

/// Visible 8-pixel tiles of a sprite whose left edge is `h_pos`.
fn visible_tiles(h_pos: i16, width: u8) -> u8 {
    if h_pos < 0 {
        ((i32::from(width) + i32::from(h_pos) + 7) >> 3) as u8
    } else if i32::from(h_pos) + i32::from(width) > 255 {
        ((256 - i32::from(h_pos) + 7) >> 3) as u8
    } else {
        width >> 3
    }
}

/// Draw the sprites of the lines in `ctx` with colour math `math`.
pub(crate) fn draw_objs(pass: &mut Pass<'_>, objects: &Objects, ctx: &Ctx<'_>, math: Math) {
    for y in ctx.start_y..=ctx.end_y {
        let row = y * WIDTH;
        let line = &objects.lines[y];
        let mut tiles = line.tiles;
        for entry in line.entries {
            let Some(s) = entry.sprite else { break };
            tiles += i16::from(objects.visible_tiles[usize::from(s)]);
            if tiles <= 0 {
                continue;
            }
            let sprite = &objects.sprites[usize::from(s)];
            let draw = SpriteDraw {
                sprite,
                width: objects.widths[usize::from(s)],
                z2: ctx.d + 4 + sprite.priority * 4,
                math: math.filter(|_| sprite.palette & 4 != 0),
            };
            draw_sprite(pass, ctx, &draw, entry.line, tiles, row);
        }
    }
}

/// A sprite being drawn on a line.
struct SpriteDraw<'a> {
    sprite: &'a Sprite,
    /// Width in pixels.
    width: u8,
    /// Depth stored for drawn pixels.
    z2: u8,
    /// Colour math for sprites that take it.
    math: Math,
}

/// Spread a sprite's tiles over its columns, honouring the tile
/// budget `tiles` left for this sprite.
fn draw_sprite(
    pass: &mut Pass<'_>,
    ctx: &Ctx<'_>,
    draw: &SpriteDraw<'_>,
    line: u8,
    tiles: i16,
    row: usize,
) {
    let sprite = draw.sprite;
    let base_tile = ((u32::from(line) << 1) + u32::from(sprite.name & 0xf0)) & 0xf0
        | u32::from(sprite.name & 0x100)
        | u32::from(sprite.palette) << 10;
    let start_line = usize::from(line & 7);
    let mut tile_x = i32::from(sprite.name & 0x0f);
    let mut tile_inc = 1;
    if sprite.h_flip {
        tile_x = (tile_x + i32::from(draw.width >> 3) - 1) & 0x0f;
        tile_inc = -1;
    }
    let mut x = i32::from(sprite.h_pos);
    if x == -256 {
        x = 256;
    }
    let mut budget = tiles;
    while x <= 256 && x < i32::from(sprite.h_pos) + i32::from(draw.width) {
        if x >= -7 {
            budget -= 1;
            if budget >= 0 && x != 256 {
                let tile = Tile::new(
                    ctx.frame.vram,
                    usize::from(ctx.frame.obj_name_base),
                    (base_tile | (tile_x as u32 & 0x0f)) as u16,
                    usize::from(ctx.frame.obj_name_select),
                    Depth::Bpp4,
                );
                draw_column(
                    pass,
                    ctx,
                    &Column {
                        tile,
                        sprite,
                        z2: draw.z2,
                        math: draw.math,
                        x,
                        row,
                        start_line,
                    },
                );
            }
        }
        tile_x = (tile_x + tile_inc) & 0x0f;
        x += 8;
    }
}

/// One sprite tile column on a line.
struct Column<'a> {
    tile: Tile<'a>,
    sprite: &'a Sprite,
    z2: u8,
    math: Math,
    /// Screen column of the tile's left pixel.
    x: i32,
    /// Buffer index of column zero on the line.
    row: usize,
    start_line: usize,
}

impl<'a> Column<'a> {
    /// Style of an object window region.
    fn style<'c>(&self, colors: &'c Colors, draw_mode: u8) -> Style<'c> {
        let clip_colors = draw_mode & DRAW_COLORS == 0;
        let effect = Effect::resolve(self.math.filter(|_| draw_mode & DO_MATH != 0), clip_colors);
        Style::new(&colors.screen, OBJ_TEST_DEPTH, self.z2, effect)
            .with_base(128 + self.sprite.palette * 16)
            .clipped(clip_colors)
    }

    /// Tile run of the columns `start..end` in `style`.
    fn run(&self, start: usize, end: usize, style: Style<'a>) -> TileRun<'a> {
        TileRun {
            tile: self.tile,
            x0: self.x,
            y0: self.row,
            start,
            end,
            start_line: self.start_line,
            lines: 1,
            hflip: self.sprite.h_flip,
            vflip: false,
            style,
        }
    }
}

/// Draw the 8 pixels of one sprite tile column, split along the
/// object window regions. Columns outside every region are skipped.
fn draw_column(pass: &mut Pass<'_>, ctx: &Ctx<'_>, column: &Column<'_>) {
    let clip = &ctx.clip[OBJ_WINDOW];
    let x = column.x;
    let mut region = 0usize;
    let mut next_clip = -1000;
    let mut draw_mode = 0;
    let mut style = Style::new(&BLACK, OBJ_TEST_DEPTH, column.z2, Effect::None);
    let mut px = x;
    while px < x + 8 {
        if px >= next_clip {
            while region < clip.count && i32::from(clip.left[region]) <= px {
                region += 1;
            }
            if region == 0 || px >= i32::from(clip.right[region - 1]) {
                draw_mode = 0;
                next_clip = if region < clip.count {
                    i32::from(clip.left[region])
                } else {
                    1000
                };
            } else {
                draw_mode = clip.draw_mode[region - 1];
                next_clip = i32::from(clip.right[region - 1]);
                style = column.style(ctx.colors, draw_mode);
            }
        }
        if draw_mode == 0 {
            if px + 8 < next_clip {
                px += 8;
            } else {
                px = next_clip.min(x + 8);
            }
        } else if px == x && px + 8 < next_clip {
            pass.draw_tile(column.run(0, 8, style));
            px += 8;
        } else {
            let end = next_clip.min(x + 8);
            pass.draw_tile(column.run((px - x) as usize, (end - x) as usize, style));
            px = end;
        }
    }
}
