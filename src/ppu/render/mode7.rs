//! Mode 7: the rotated and scaled plane, with the optional EXTBG layer.
//!
//! The plane is sampled per pixel through the matrix captured on the
//! line. VRAM holds the tilemap in the even bytes and the graphics
//! in the odd bytes.

use super::bg::{Ctx, Region};
use super::tile::{MATH, Pass, Style, WIDTH};
use super::{Effect, LineData, Math};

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
    /// Outside the plane, wrap the map coordinates, return a transparent
    /// pixel, or skip the map and use tile zero. Both layers skip byte 0.
    #[inline(always)]
    fn sample(&self, x: i32, y: i32) -> u8 {
        let tile = if self.repeat != 0 && (x | y) & !0x3ff != 0 {
            if self.repeat != 3 {
                return 0;
            }
            0
        } else {
            let map = ((y & 0x3f8) << 4) | ((x >> 3) & 0x7f);
            i32::from(self.vram[(map * 2) as usize])
        };
        let gfx = tile * TILE + ((y & 7) << 3) + (x & 7);
        self.vram[(gfx * 2 + 1) as usize]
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
    // Both the map and the graphics fit in the first 32 KiB. Check
    // the slice once rather than checking both lookups per pixel.
    assert!(plane.vram.len() >= 0x8000);
    let (hflip, vflip) = (frame.mode7_hflip, frame.mode7_vflip);
    let startx = source_x(region.left, hflip);
    // Indexed Mode 7 has no palette base and tests and stores the same
    // priority. Only the winner supplies the deferred math flag.
    let tag = if region.effect == Effect::None {
        0
    } else {
        MATH
    };
    let (low, high, mask) = if extbg {
        (styles.low.z1, styles.high.z1, 0x7f)
    } else {
        (styles.full.z1, styles.full.z1, 0xff)
    };
    for y in ctx.start_y..=ctx.end_y {
        let line = &frame.lines[y];
        let t = Transform::new(line, y, startx, vflip);
        let (step_a, step_c) = steps(line, hflip);
        let mut sx = t.aa + t.bb;
        let mut sy = t.cc + t.dd;
        let row = y * WIDTH;
        if let Some(indices) = &mut pass.indices {
            let span = row + region.left..row + region.right;
            let depth = &mut pass.db[span.clone()];
            let indices = &mut indices[span];
            for (index, z) in indices.iter_mut().zip(depth) {
                let byte = plane.sample(sx >> 8, sy >> 8);
                let pixel = byte & mask;
                let priority = if byte & 0x80 == 0 { low } else { high };
                if pixel != 0 && priority > (*z & !MATH) {
                    *index = pixel;
                    *z = priority | tag;
                }
                sx += step_a;
                sy += step_c;
            }
            continue;
        }
        for x in region.left..region.right {
            let byte = plane.sample(sx >> 8, sy >> 8);
            let (style, pixel) = styles.for_pixel(extbg, byte);
            if pixel != 0 {
                pass.put(row + x, pixel, style);
            }
            sx += step_a;
            sy += step_c;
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
            let byte = plane.sample((aa + t.bb) >> 8, (cc + t.dd) >> 8);
            let (style, pixel) = styles.for_pixel(extbg, byte);
            if pixel != 0 {
                for h in skip..step_y {
                    for w in x.max(region.left)..(x + mosaic).min(region.right) {
                        pass.put(offset + w + h * WIDTH, pixel, style);
                    }
                }
            }
            aa += step_a * mosaic as i32;
            cc += step_c * mosaic as i32;
        }
        skip = 0;
    }
}

#[cfg(test)]
mod tests {
    use crate::ppu::Ppu;

    #[test]
    fn indexed_math_follows_the_winning_plane() {
        let mut ppu = Ppu::new(false);
        ppu.forced_blanking = false;
        ppu.brightness = 15;
        ppu.bg_mode = 7;
        ppu.mode7.matrix = [256, 0, 0, 256];
        ppu.tm = 3;
        ppu.setini = 0x40;
        ppu.fixed_colour = [4, 0, 0];
        ppu.cgdata[1] = 1;
        ppu.cgdata[0x81] = 2;
        ppu.cgdata[0x80] = 3;
        // BG1 wins against low EXTBG and transparent high EXTBG. Only
        // the second pixel gets replaced by an opaque high EXTBG pixel.
        for (x, byte) in [1, 0x81, 0x80, 0].into_iter().enumerate() {
            ppu.vram[17 + x * 2] = byte;
        }
        for (math, reds) in [(1, [5, 1, 7, 0]), (2, [1, 5, 3, 0])] {
            ppu.cgadsub = math;
            ppu.start_frame();
            ppu.render_line(0);
            ppu.flush();
            assert_eq!(ppu.screen[..4], reds.map(|red| red << 11));
        }
    }
}
