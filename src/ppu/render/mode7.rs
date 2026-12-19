//! Mode 7: the rotated and scaled plane, with the optional EXTBG layer.
//!
//! The plane is sampled per pixel through the matrix captured on the
//! line. VRAM holds the tilemap in the even bytes and the graphics
//! in the odd bytes.

use super::bg::{Ctx, Region};
use super::tile::{Pass, Style, WIDTH};
use super::{LineData, Math};

/// Pixels per mode 7 tile (8 by 8, two bytes per pixel in VRAM).
const TILE: i32 = 64;

/// Draw the mode 7 planes that are enabled.
pub(crate) fn draw_mode7(pass: &mut Pass<'_>, ctx: &Ctx<'_>, layers: u8) {
    let frame = ctx.frame;
    if layers & 0x01 != 0 {
        let math = ctx.math.filter(|_| frame.cgadsub & 1 != 0);
        let mosaic = frame.bg_mosaic[0] && frame.mosaic > 1;
        draw_plane(pass, ctx, 0, math, false, mosaic);
    }
    if frame.setini & 0x40 != 0 && layers & 0x02 != 0 {
        let math = ctx.math.filter(|_| frame.cgadsub & 2 != 0);
        let mosaic = frame.bg_mosaic[1] && frame.mosaic > 1;
        draw_plane(pass, ctx, 1, math, true, mosaic);
    }
}

/// Draw one mode 7 plane.
fn draw_plane(
    pass: &mut Pass<'_>,
    ctx: &Ctx<'_>,
    plane: usize,
    math: Math,
    extbg: bool,
    mosaic: bool,
) {
    let palette = if ctx.frame.cgwsel & 1 != 0 {
        &ctx.colors.direct[0]
    } else {
        &ctx.colors.screen
    };
    for region in ctx.regions(plane, math) {
        let style = |z| Style::new(palette, z, z, region.effect).clipped(region.clip_colors);
        let full = style(ctx.d + 7);
        let low = style(ctx.d + 3);
        let high = style(ctx.d + 11);
        let styles = Styles {
            full: &full,
            low: &low,
            high: &high,
        };
        if mosaic {
            draw_mosaic(pass, ctx, &region, styles, extbg, ctx.frame.mosaic);
        } else {
            draw_lines(pass, ctx, &region, styles, extbg);
        }
    }
}

/// Styles of a plane: the EXTBG layer picks per pixel between the low
/// and high priority styles; the plain plane uses one depth.
struct Styles<'s, 'p> {
    full: &'s Style<'p>,
    low: &'s Style<'p>,
    high: &'s Style<'p>,
}

impl Styles<'_, '_> {
    #[inline]
    fn for_pixel(&self, extbg: bool, byte: u8) -> (&Style<'_>, u8) {
        if extbg {
            if byte & 0x80 != 0 {
                (self.high, byte & 0x7f)
            } else {
                (self.low, byte & 0x7f)
            }
        } else {
            (self.full, byte)
        }
    }
}

/// Mode 7 VRAM sampling.
struct Plane<'a> {
    vram: &'a [u8],
    /// `$211A` bits 6-7: 0 = the plane repeats outside, 1 is treated
    /// as 0, 2 = empty tile outside, 3 = tile 0's pixel outside.
    repeat: u8,
}

impl Plane<'_> {
    /// Byte of the plane at a scaled position, `None` where nothing
    /// is drawn.
    fn sample(&self, x: i32, y: i32) -> Option<u8> {
        if self.repeat == 0 {
            return Some(self.texel(x & 0x3ff, y & 0x3ff));
        }
        if ((x | y) & !0x3ff) == 0 {
            return Some(self.texel(x, y));
        }
        if self.repeat == 3 {
            let index = (((y & 7) << 3) + (x & 7)) * 2 + 1;
            return Some(self.vram[index as usize]);
        }
        None
    }

    /// Graphics byte of tile pixel (`x`, `y`).
    fn texel(&self, x: i32, y: i32) -> u8 {
        let map = (((y & !7) << 4) + (x >> 3)) as usize;
        let tile = usize::from(self.vram[map * 2]);
        let gfx = tile * TILE as usize + ((y & 7) << 3) as usize + (x & 7) as usize;
        self.vram[gfx * 2 + 1]
    }
}

/// Sign-extended 13-bit offset or centre register.
fn sign13(value: i16) -> i32 {
    i32::from(value) << 19 >> 19
}

/// Clip a value to 10 bits, sign-extending bit 13 when set.
fn clip10(value: i32) -> i32 {
    if value & 0x2000 != 0 {
        value | !0x3ff
    } else {
        value & 0x3ff
    }
}

/// Per-line affine transform accumulators.
struct Transform {
    aa: i32,
    bb: i32,
    cc: i32,
    dd: i32,
}

impl Transform {
    /// Transform of the line at zero-based row `y`, with the
    /// horizontal accumulators starting at column `startx`.
    fn new(line: &LineData, y: usize, startx: i32, vflip: bool) -> Self {
        let [ma, mb, mc, md] = line.matrix.map(i32::from);
        let h_offset = sign13(line.m7_offset.0);
        let v_offset = sign13(line.m7_offset.1);
        let centre_x = sign13(line.centre.0);
        let centre_y = sign13(line.centre.1);
        let mut starty = (y + 1) as u8;
        if vflip {
            starty ^= 0xff;
        }
        let starty = i32::from(starty);
        let yy = clip10(v_offset.wrapping_sub(centre_y));
        let xx = clip10(h_offset.wrapping_sub(centre_x));
        Self {
            aa: ma * startx + ((ma * xx) & !63),
            bb: ((mb * starty) & !63)
                .wrapping_add((mb * yy) & !63)
                .wrapping_add(centre_x.wrapping_shl(8)),
            cc: mc * startx + ((mc * xx) & !63),
            dd: ((md * starty) & !63)
                .wrapping_add((md * yy) & !63)
                .wrapping_add(centre_y.wrapping_shl(8)),
        }
    }
}

/// Flip around the full display, not the visible part of a window.
fn source_x(left: usize, hflip: bool) -> i32 {
    if hflip {
        (WIDTH - 1 - left) as i32
    } else {
        left as i32
    }
}

/// Draw the plane line by line.
fn draw_lines(
    pass: &mut Pass<'_>,
    ctx: &Ctx<'_>,
    region: &Region,
    styles: Styles<'_, '_>,
    extbg: bool,
) {
    let frame = ctx.frame;
    let plane = Plane {
        vram: frame.vram,
        repeat: frame.mode7_repeat,
    };
    let (hflip, vflip) = (frame.mode7_hflip, frame.mode7_vflip);
    let startx = source_x(region.left, hflip);
    for y in ctx.start_y..=ctx.end_y {
        let line = &frame.lines[y];
        let t = Transform::new(line, y, startx, vflip);
        let (step_a, step_c) = steps(line, hflip);
        let mut aa = t.aa;
        let mut cc = t.cc;
        let row = y * WIDTH;
        for x in region.left..region.right {
            if let Some(byte) = plane.sample((aa + t.bb) >> 8, (cc + t.dd) >> 8) {
                let (style, pixel) = styles.for_pixel(extbg, byte);
                if pixel != 0 {
                    pass.put(row + x, pixel, style);
                }
            }
            aa += step_a;
            cc += step_c;
        }
    }
}

/// Per-pixel accumulator steps (negated with horizontal flip).
fn steps(line: &LineData, hflip: bool) -> (i32, i32) {
    let (a, c) = (i32::from(line.matrix[0]), i32::from(line.matrix[2]));
    if hflip { (-a, -c) } else { (a, c) }
}

/// Draw the plane with mosaic enabled.
fn draw_mosaic(
    pass: &mut Pass<'_>,
    ctx: &Ctx<'_>,
    region: &Region,
    styles: Styles<'_, '_>,
    extbg: bool,
    mosaic: u8,
) {
    let frame = ctx.frame;
    let plane = Plane {
        vram: frame.vram,
        repeat: frame.mode7_repeat,
    };
    let (hflip, vflip) = (frame.mode7_hflip, frame.mode7_vflip);
    let mosaic = usize::from(mosaic);
    let mut skip = super::bg::mosaic_start(ctx, mosaic);
    let start_y = ctx.start_y.wrapping_sub(skip);
    let left = region.left - region.left % mosaic;
    let startx = source_x(left, hflip);
    for y in (start_y..=ctx.end_y).step_by(mosaic) {
        let offset = y * WIDTH;
        let step_y = mosaic.min(ctx.end_y - y + 1);
        let line = &frame.lines[y];
        let t = Transform::new(line, y, startx, vflip);
        let (step_a, step_c) = steps(line, hflip);
        let mut aa = t.aa;
        let mut cc = t.cc;
        for x in (left..region.right).step_by(mosaic) {
            if let Some(byte) = plane.sample((aa + t.bb) >> 8, (cc + t.dd) >> 8) {
                let (style, pixel) = styles.for_pixel(extbg, byte);
                if pixel != 0 {
                    for h in skip..step_y {
                        for w in x.max(region.left)..(x + mosaic).min(region.right) {
                            pass.put(offset + w + h * WIDTH, pixel, style);
                        }
                    }
                }
            }
            aa += step_a * mosaic as i32;
            cc += step_c * mosaic as i32;
        }
        skip = 0;
    }
}
