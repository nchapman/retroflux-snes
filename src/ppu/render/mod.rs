//! Line composition: backgrounds, objects, windows, colour math and
//! mode 7.
//!
//! Lines are drawn in the order objects, then each background from
//! the lowest priority to the highest, then the backdrop. Every pixel
//! is tested against a per-pixel depth; the depths follow the
//! reference's priority numbering so that layers and sprite
//! priorities interleave exactly.

mod bg;
mod bg_offset;
mod color;
mod indexed;
mod mode7;
mod obj;
mod snapshot;
#[cfg(test)]
mod tests;
mod tile;
mod window;

use crate::util::boxed_array;

use super::{Bg, LineData, MAX_LINES, Picture};
use bg::Ctx;
use color::{Colors, Effect, MathOp, build_pixel};
use obj::Objects;
use tile::{BLACK, Pass, Style, WIDTH};
use window::{ClipData, DO_MATH, DRAW_COLORS};

pub(crate) use window::WindowRegs;

/// Pixels in the largest display.
const SIZE: usize = WIDTH * MAX_LINES;
/// Depth of the main screen layers before adding the layer's own
/// priority.
const MAIN_DEPTH: u8 = 32;
/// Depth below which the backdrop is drawn.
const BACKDROP_DEPTH: u8 = 1;
/// Depth test of objects: they draw over anything not yet drawn.
pub(crate) const OBJ_TEST_DEPTH: u8 = 2;
/// Index of the object window in the clip tables.
const OBJ_WINDOW: usize = 4;
/// Index of the colour window (used by the backdrop) in the clip tables.
const COLOUR_WINDOW: usize = 5;

/// Register state and memory the pixels of the captured lines depend
/// on, read at the moment the lines are drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Frame<'a> {
    pub vram: &'a [u8],
    pub oam: &'a [u8],
    pub cgdata: &'a [u16; 256],
    pub lines: &'a [LineData],
    pub brightness: u8,
    pub forced_blanking: bool,
    pub bg_mode: u8,
    pub bg3_priority: bool,
    pub bg: [Bg; 4],
    /// Mosaic size in pixels (1 = off).
    pub mosaic: u8,
    /// Scanline the mosaic pattern started on.
    pub mosaic_start: i32,
    pub bg_mosaic: [bool; 4],
    pub obj_name_base: u16,
    pub obj_name_select: u16,
    pub obj_size_select: u8,
    pub first_sprite: u8,
    pub interlace_obj: bool,
    /// Current interlace field.
    pub interlace_field: bool,
    /// True when object priority rotation applies with an odd OAM
    /// address, the case where the first sprite rotates per line.
    pub rotation_case: bool,
    /// `$212C`: main screen layers.
    pub tm: u8,
    /// `$212D`: sub screen layers.
    pub ts: u8,
    pub window: WindowRegs,
    pub cgwsel: u8,
    pub cgadsub: u8,
    pub fixed_colour: [u8; 3],
    pub setini: u8,
    pub mode7_repeat: u8,
    pub mode7_hflip: bool,
    pub mode7_vflip: bool,
    pub pseudo_hires: bool,
    pub recompute_clip_windows: bool,
}

impl Frame<'_> {
    fn hires(&self) -> bool {
        matches!(self.bg_mode, 5 | 6)
    }

    fn direct_color(&self) -> bool {
        self.cgwsel & 1 != 0 && matches!(self.bg_mode, 3 | 4 | 7)
    }

    fn math_sourced(&self) -> bool {
        self.cgwsel & 0x30 != 0x30
            && self.cgwsel & 2 != 0
            && self.cgadsub & 0x3f != 0
            && self.ts & 0x1f != 0
    }

    fn interleaved(&self) -> bool {
        self.hires() || self.pseudo_hires
    }

    // Both colour math and black clipping carry from an odd dot to the next
    // even dot. Otherwise the raw subscreen is already the finished plane.
    fn carry_effects(&self) -> bool {
        self.interleaved() && (self.cgadsub & 0x3f != 0 || self.cgwsel & 0xc0 != 0)
    }
}

/// The colour-math operation of a layer on a screen.
pub(crate) type Math = Option<MathOp>;

/// Drawing state that outlives a single flush.
pub(crate) struct Renderer {
    colors: Colors,
    snapshot: snapshot::Snapshot,
    /// Column regions per screen and layer.
    clip: Box<[[ClipData; 6]; 2]>,
    objects: Objects,
    /// Odd OAM address/flip at the last evaluation, not at the next flush.
    evaluated_rotation: bool,
    /// Preserve main winners while rendering deferred subscreen operands.
    indices: Box<[u8; SIZE]>,
    sub_indices: Box<[u8; SIZE]>,
    /// Depth buffer of the main screen.
    zbuf: Box<[u8; SIZE]>,
    /// Sub screen pixels.
    sub_screen: Box<[u16; SIZE]>,
    /// Even output dots after colour math; the raw sub screen remains an operand.
    even: Box<[u16; SIZE]>,
    /// Once a field uses both dot planes, keep its output wide until VBlank.
    wide: bool,
    /// Depth buffer of the sub screen.
    sub_z: Box<[u8; SIZE]>,
    /// Fixed colour as a pixel, updated while colour math is in use.
    fixed_colour: u16,
    /// Range/time-over flags of the last line drawn.
    pub range_time_over: u8,
}

// Flushes only draw new rows. Depth, sub-screen operands and palette indices
// are scratch for those rows. Retain both finished dot planes, not the
// whole-picture reuse cache; colours and clip tables are derived.
crate::state::record!(Renderer {
    evaluated_rotation, even, wide, fixed_colour, range_time_over,
} skip {
    colors, snapshot, clip, objects, indices, sub_indices, zbuf, sub_screen, sub_z,
});

impl Renderer {
    /// State after power-on.
    pub(crate) fn new() -> Self {
        Self {
            colors: Colors::new(),
            snapshot: snapshot::Snapshot::default(),
            clip: Box::new([[ClipData::EMPTY; 6]; 2]),
            objects: Objects::new(),
            evaluated_rotation: false,
            indices: boxed_array(0),
            sub_indices: boxed_array(0),
            zbuf: boxed_array(0),
            sub_screen: crate::util::boxed_words(0),
            even: crate::util::boxed_words(0),
            wide: false,
            sub_z: boxed_array(0),
            fixed_colour: 0,
            range_time_over: 0,
        }
    }

    /// Recreate derived lists after loading registers and memory. OAM,
    /// sprite size and first-sprite changes dirty the lists; the rotation
    /// case can also change without dirtying them (e.g. an OAM data read).
    pub(super) fn rebuild(&mut self, mut frame: Frame<'_>, obj_changed: bool) {
        *self.clip = window::compute_clip_windows(&frame.window);
        if !obj_changed && !frame.interlace_obj {
            frame.rotation_case = self.evaluated_rotation;
            self.objects.setup(&frame);
        }
    }

    /// Start of a frame: clear the depth buffers.
    pub(crate) fn start_frame(&mut self, wide: bool) {
        self.wide = wide;
        self.zbuf.fill(0);
        self.sub_z.fill(0);
    }

    /// Wide output sends each sub-screen dot before its main-screen partner.
    pub(super) fn capture(&self, screen: &[u16], height: u32, picture: &mut Picture) {
        let main = &screen[..WIDTH * height as usize];
        picture.height = height;
        picture.width = if self.wide { WIDTH * 2 } else { WIDTH };
        if self.wide {
            picture.pixels.resize(main.len() * 2, 0);
            let (pairs, _) = picture.pixels.as_chunks_mut::<2>();
            for ((pair, &sub), &pixel) in pairs.iter_mut().zip(self.even.iter()).zip(main) {
                *pair = [sub, pixel];
            }
        } else {
            picture.pixels.clear();
            picture.pixels.extend_from_slice(main);
        }
    }

    /// Draw lines `start_y..=end_y` into `screen` from the register
    /// state in `frame`.
    pub(crate) fn update_screen(
        &mut self,
        frame: &Frame<'_>,
        start_y: usize,
        end_y: usize,
        obj_changed: bool,
        screen: &mut [u16],
    ) {
        if obj_changed || frame.interlace_obj {
            self.objects.setup(frame);
            self.evaluated_rotation = frame.rotation_case;
        }
        self.range_time_over = self.objects.lines[end_y].rto_flags;

        let rows = start_y * WIDTH..(end_y + 1) * WIDTH;
        // A mid-field switch promotes already drawn low-res lines too. A
        // blanked interval alone cannot change the latched output width.
        if !self.wide && frame.interleaved() && !frame.forced_blanking {
            self.even[..rows.start].copy_from_slice(&screen[..rows.start]);
            self.wide = true;
        }
        let whole = start_y == 0 && matches!(end_y, 223 | 238);
        let reusable = whole
            && !self.wide
            && !frame.interlace_obj
            && frame.recompute_clip_windows
            && !frame.forced_blanking;
        if !reusable {
            self.snapshot.invalidate();
        }
        if frame.forced_blanking {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::Blank, (end_y + 1 - start_y) as u64);
            if self.wide {
                self.even[rows.clone()].fill(build_pixel(0, 0, 0));
            }
            screen[rows].fill(build_pixel(0, 0, 0));
            return;
        }

        if frame.recompute_clip_windows {
            *self.clip = window::compute_clip_windows(&frame.window);
        }

        self.colors.update_palette(frame.cgdata, frame.brightness);
        let [r, g, b] = frame.fixed_colour;
        if frame.cgwsel & 0x30 != 0x30 && frame.cgadsub & 0x3f != 0 {
            let xb = &self.colors.xb;
            self.fixed_colour = build_pixel(
                xb[usize::from(r & 0x1f)],
                xb[usize::from(g & 0x1f)],
                xb[usize::from(b & 0x1f)],
            );
        }
        if frame.cgwsel & 1 != 0 {
            self.colors.prepare_direct();
        }

        if reusable && self.snapshot.unchanged(frame, end_y + 1, obj_changed) {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::Reused, (end_y + 1 - start_y) as u64);
            return;
        }
        let math_sourced = frame.math_sourced();
        // Without colour math, identical layers and windows yield the
        // same dot on both screens. The main depth bias is uniform.
        let duplicate = frame.pseudo_hires
            && !frame.hires()
            && !frame.carry_effects()
            && frame.tm == frame.ts
            && self.clip[0] == self.clip[1];
        let defer = math_sourced && !frame.interleaved() && !frame.direct_color();
        if !duplicate && !defer && (frame.interleaved() || math_sourced) {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::Subscreen, (end_y + 1 - start_y) as u64);
            self.render_screen(frame, start_y, end_y, true, screen);
        }
        #[cfg(feature = "profile")]
        crate::profile::mode_lines(frame.bg_mode, (end_y + 1 - start_y) as u64);
        if defer {
            self.render_deferred(frame, start_y, end_y, screen);
        } else {
            self.render_screen(frame, start_y, end_y, false, screen);
        }
        if self.wide && (!frame.interleaved() || duplicate) {
            // Low-resolution lines still span the latched output width.
            self.even[rows.clone()].copy_from_slice(&screen[rows]);
        } else if self.wide && !frame.carry_effects() {
            self.even[rows.clone()].copy_from_slice(&self.sub_screen[rows]);
        }
    }

    // Indexed drawing records winners without reading the operand plane.
    // Wait until those winners are known before building that plane.
    fn render_deferred(
        &mut self,
        frame: &Frame<'_>,
        start_y: usize,
        end_y: usize,
        screen: &mut [u16],
    ) {
        let (mut pass, ctx, objects) = self.screen_pass(frame, start_y, end_y, false, screen);
        pass.indices.as_mut().unwrap()[start_y * WIDTH..(end_y + 1) * WIDTH].fill(0);
        Self::draw_layers(&mut pass, &ctx, objects, frame.tm, false);
        let depth = &pass.db[start_y * WIDTH..(end_y + 1) * WIDTH];
        let backdrop = frame.cgadsub & 0x20 != 0;
        let needed = depth
            .iter()
            .any(|&z| z & tile::MATH != 0 || (backdrop && z == 0));
        if needed {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::Subscreen, (end_y + 1 - start_y) as u64);
            self.render_screen(frame, start_y, end_y, true, screen);
        }
        let (mut pass, ctx, _) = self.screen_pass(frame, start_y, end_y, false, screen);
        let indices = pass.indices.take().unwrap();
        indexed::resolve(&mut pass, &ctx, indices);
    }

    fn screen_pass<'a>(
        &'a mut self,
        frame: &'a Frame<'a>,
        start_y: usize,
        end_y: usize,
        sub: bool,
        screen: &'a mut [u16],
    ) -> (Pass<'a>, Ctx<'a>, &'a Objects) {
        let (draw, depth, sub_pixels, sub_depth) = if sub {
            (
                &mut self.sub_screen[..],
                &mut self.sub_z[..],
                &[][..],
                &[][..],
            )
        } else {
            (
                screen,
                &mut self.zbuf[..],
                &self.sub_screen[..],
                &self.sub_z[..],
            )
        };
        let direct = frame.direct_color();
        let carry_effects = !sub && frame.carry_effects();
        // A sprite-only operand screen is sparse. Resolve its dots as
        // they are written; the main pass ignores pixels with zero depth.
        let sprites_only = sub && !frame.interleaved() && frame.ts & 0x1f == 0x10;
        let indexed = !direct && !carry_effects && !sprites_only;
        let indices = if sub {
            &mut self.sub_indices
        } else {
            &mut self.indices
        };
        let pass = Pass {
            indices: indexed.then_some(&mut indices[..]),
            s: draw,
            db: depth,
            sub: sub_pixels,
            sub_z: sub_depth,
            even: carry_effects.then_some(&mut self.even[..]),
            fixed_colour: self.fixed_colour,
            cap: &self.colors.cap,
            zero: &self.colors.zero,
        };
        let ctx = Ctx {
            colors: &self.colors,
            frame,
            clip: &self.clip[usize::from(sub)],
            math: if sub {
                None
            } else {
                Some(math_op(frame.cgadsub, frame.cgwsel, frame.brightness))
            },
            d: if sub {
                (frame.cgwsel & 2) << 4
            } else {
                MAIN_DEPTH
            },
            start_y,
            end_y,
        };
        (pass, ctx, &self.objects)
    }

    fn draw_layers(
        pass: &mut Pass<'_>,
        ctx: &Ctx<'_>,
        objects: &Objects,
        layers: u8,
        sprites_only: bool,
    ) {
        if layers & 0x10 != 0 {
            let math = ctx.math.filter(|_| ctx.frame.cgadsub & 0x10 != 0);
            obj::draw_objs(pass, objects, ctx, math);
        }
        if !sprites_only {
            bg::draw_backgrounds(pass, ctx, layers);
        }
    }

    fn render_screen(
        &mut self,
        frame: &Frame<'_>,
        start_y: usize,
        end_y: usize,
        sub: bool,
        screen: &mut [u16],
    ) {
        let (mut pass, ctx, objects) = self.screen_pass(frame, start_y, end_y, sub, screen);
        if let Some(indices) = &mut pass.indices {
            indices[start_y * WIDTH..(end_y + 1) * WIDTH].fill(0);
        }
        let layers = if sub { frame.ts } else { frame.tm };
        let sprites_only = sub && !frame.interleaved() && frame.ts & 0x1f == 0x10;
        Self::draw_layers(&mut pass, &ctx, objects, layers, sprites_only);
        if sprites_only {
            return;
        }

        if let Some(indices) = pass.indices.take() {
            indexed::resolve(&mut pass, &ctx, indices);
            return;
        }
        let backdrop = &ctx.clip[COLOUR_WINDOW];
        let math = ctx.math.filter(|_| frame.cgadsub & 0x20 != 0);
        for region in 0..backdrop.count {
            let mode = backdrop.draw_mode[region];
            let effect = Effect::resolve(
                math.filter(|_| mode & DO_MATH != 0),
                mode & DRAW_COLORS == 0,
            );
            let style = Style::new(&ctx.colors.screen, BACKDROP_DEPTH, BACKDROP_DEPTH, effect)
                .clipped(mode & DRAW_COLORS == 0);
            for y in start_y..=end_y {
                let row = y * WIDTH;
                for x in usize::from(backdrop.left[region])..usize::from(backdrop.right[region]) {
                    pass.put(row + x, 0, &style);
                }
            }
        }
    }
}

/// Colour operation of the main screen for this flush.
fn math_op(cgadsub: u8, cgwsel: u8, brightness: u8) -> MathOp {
    let dim = brightness != 0xf;
    match (cgadsub & 0x80 != 0, cgadsub & 0x40 != 0, cgwsel & 2 != 0) {
        (false, false, _) if dim => MathOp::AddBrightness,
        (false, false, _) => MathOp::Add,
        (false, true, true) if dim => MathOp::AddS1_2Brightness,
        (false, true, true) => MathOp::AddS1_2,
        (false, true, false) => MathOp::AddF1_2,
        (true, false, _) => MathOp::Sub,
        (true, true, true) => MathOp::SubS1_2,
        (true, true, false) => MathOp::SubF1_2,
    }
}
