//! Resolve palette indices once per visible pixel, after priority tests.
//! The colour window partitions every layer identically. Layer windows
//! only suppress writes, so the backdrop regions suffice to recover the
//! colour and math settings of each winning pixel.

use super::color::{color_add, color_sub};
use super::{BLACK, COLOUR_WINDOW, Ctx, DO_MATH, DRAW_COLORS, Effect, Pass, WIDTH, tile::MATH};

pub(super) fn resolve(pass: &mut Pass<'_>, ctx: &Ctx<'_>, indices: &[u8]) {
    #[cfg(feature = "profile")]
    let mut demand = Demand::new(ctx);
    let clip = &ctx.clip[COLOUR_WINDOW];
    for region in 0..clip.count {
        let mode = clip.draw_mode[region];
        let black = mode & DRAW_COLORS == 0;
        let palette = if black { &BLACK } else { &ctx.colors.screen };
        let math = ctx
            .math
            .filter(|_| mode & DO_MATH != 0 && ctx.frame.cgadsub & 0x3f != 0);
        let effect = Effect::resolve(math, black);
        let backdrop_math = ctx.frame.cgadsub & 0x20 != 0;
        let left = usize::from(clip.left[region]);
        let right = usize::from(clip.right[region]);
        let uses_sub = ctx.frame.cgwsel & 2 != 0 && ctx.frame.ts & 0x1f != 0;
        // Fixed-colour math is a second palette. Bit 6 of each winning depth
        // selects between the two, avoiding per-pixel arithmetic and branches.
        let mut fixed = [0; 512];
        let sprites_only = uses_sub && ctx.frame.ts & 0x1f == 0x10;
        // Adding or subtracting black preserves every canonical palette colour.
        // Avoid rebuilding a second palette on each short CGRAM flush.
        let identity = pass.fixed_colour == 0 && matches!(effect, Effect::Add | Effect::Sub);
        if (!uses_sub || sprites_only) && effect != Effect::None && !identity {
            fixed[..256].copy_from_slice(palette);
            for (dst, &src) in fixed[256..].iter_mut().zip(palette) {
                *dst = pass.combine(effect, src, None);
            }
            if backdrop_math {
                fixed[0] = fixed[256];
            }
        }
        for y in ctx.start_y..=ctx.end_y {
            let span = y * WIDTH + left..y * WIDTH + right;
            let fixed_only = effect != Effect::None
                && (!uses_sub
                    || (sprites_only && pass.sub_z[span.clone()].iter().all(|&z| z == 0)));
            #[cfg(feature = "profile")]
            demand.observe(pass, span.clone(), effect, backdrop_math, fixed_only);
            if effect == Effect::None || identity {
                // Resolve the palette separately so the remaining blend can
                // operate on contiguous pixels without any gather loads.
                let out = &mut pass.s[span.clone()];
                for (dst, &index) in out.iter_mut().zip(&indices[span.clone()]) {
                    *dst = palette[usize::from(index)];
                }
                if identity && !fixed_only {
                    let depth = &pass.db[span.clone()];
                    let sub = &pass.sub[span.clone()];
                    let sub_z = &pass.sub_z[span];
                    if effect == Effect::Add {
                        blend_black(out, depth, sub_z, sub, backdrop_math, color_add);
                    } else {
                        blend_black(out, depth, sub_z, sub, backdrop_math, color_sub);
                    }
                }
            } else if fixed_only {
                // No sprite supplied an operand anywhere in this span.
                for ((out, &pixel), &z) in pass.s[span.clone()]
                    .iter_mut()
                    .zip(&indices[span.clone()])
                    .zip(&pass.db[span])
                {
                    *out = fixed[usize::from(pixel) | (usize::from(z & MATH) << 2)];
                }
            } else {
                macro_rules! blend {
                    ($effect:expr) => {
                        blend_span(pass, indices, palette, span, backdrop_math, $effect)
                    };
                }
                match effect {
                    Effect::Add => blend!(Effect::Add),
                    Effect::Sub => blend!(Effect::Sub),
                    Effect::AddHalfSub => blend!(Effect::AddHalfSub),
                    Effect::SubHalfSub => blend!(Effect::SubHalfSub),
                    _ => blend!(effect),
                }
            }
        }
    }
    #[cfg(feature = "profile")]
    demand.finish(ctx);
}

// Observed use is not the same as demand. Only a pass without any
// active math is independent of all possible subscreen operands.
#[cfg(feature = "profile")]
struct Demand {
    track_sub: bool,
    active: bool,
    used: bool,
}

#[cfg(feature = "profile")]
impl Demand {
    fn new(ctx: &Ctx<'_>) -> Self {
        Self {
            track_sub: ctx.math.is_some() && !ctx.frame.interleaved() && ctx.frame.math_sourced(),
            active: false,
            used: false,
        }
    }

    fn observe(
        &mut self,
        pass: &Pass<'_>,
        span: std::ops::Range<usize>,
        effect: Effect,
        backdrop_math: bool,
        fixed_only: bool,
    ) {
        use crate::profile::{self, Active, Indexed, SubUnused, SubUsed};
        if fixed_only {
            profile::add(profile::Fixed, span.len() as u64);
        } else if effect != Effect::None {
            let depths = &pass.sub_z[span.clone()];
            profile::add(profile::Blend, depths.len() as u64);
            if pass.fixed_colour == 0 {
                profile::add(profile::BlackFixed, depths.len() as u64);
            }
            for chunk in depths.as_chunks::<8>().0 {
                if chunk.iter().all(|z| z & 0x20 == 0) {
                    profile::add(profile::Empty, 1);
                }
            }
            if matches!(
                effect,
                Effect::AddHalfSub | Effect::SubHalfSub | Effect::AddCapHalfSub
            ) {
                profile::add(profile::Half, depths.len() as u64);
            }
            profile::add(
                profile::Other,
                depths.iter().filter(|&&z| z & 0x20 != 0).count() as u64,
            );
        }
        profile::add(Indexed, span.len() as u64);
        let (mut active, mut supplied, mut used) = (0, 0, 0);
        for pos in span {
            let z = pass.db[pos];
            let needs_math = effect != Effect::None && (z & MATH != 0 || (z == 0 && backdrop_math));
            active += u64::from(needs_math);
            if self.track_sub && pass.sub_z[pos] & 0x20 != 0 {
                supplied += 1;
                used += u64::from(needs_math);
            }
        }
        profile::add(Active, active);
        profile::add(SubUsed, used);
        profile::add(SubUnused, supplied - used);
        self.active |= active > 0;
        self.used |= used > 0;
    }

    fn finish(self, ctx: &Ctx<'_>) {
        use crate::profile::{self, SubConsumed, SubNoMath, SubNoOverlap};
        if self.track_sub {
            let bucket = if self.used {
                SubConsumed
            } else if self.active {
                SubNoOverlap
            } else {
                SubNoMath
            };
            profile::add(bucket, ((ctx.end_y + 1 - ctx.start_y) * WIDTH) as u64);
        }
    }
}

// Specialize on the effect and fallback at the span boundary, rather
// than dispatching through every possible math operation on every dot.
#[inline(always)]
fn blend_span(
    pass: &mut Pass<'_>,
    indices: &[u8],
    palette: &[u16; 256],
    span: std::ops::Range<usize>,
    backdrop_math: bool,
    effect: Effect,
) {
    assert!(span.end <= pass.s.len() && span.end <= pass.db.len());
    assert!(
        span.end <= indices.len() && span.end <= pass.sub.len() && span.end <= pass.sub_z.len()
    );
    for pos in span {
        let pixel = palette[usize::from(indices[pos])];
        // Inactive pixels need no subscreen colour lookup or arithmetic.
        let z = pass.db[pos];
        let active = (z & MATH != 0) | ((z == 0) & backdrop_math);
        if !active {
            pass.s[pos] = pixel;
            continue;
        }
        let other = (pass.sub_z[pos] & 0x20 != 0).then_some(pass.sub[pos]);
        pass.s[pos] = pass.combine(effect, pixel, other);
    }
}

// Keep the slices independent for vectorization. Inactive dots and missing
// operands both select black, the identity for full-strength add/subtract.
#[inline(never)]
fn blend_black(
    out: &mut [u16],
    depth: &[u8],
    sub_z: &[u8],
    sub: &[u16],
    backdrop: bool,
    combine: impl Fn(u16, u16) -> u16,
) {
    assert!(out.len() == depth.len() && depth.len() == sub_z.len() && depth.len() == sub.len());
    for i in 0..out.len() {
        let z = depth[i];
        let active = (z & MATH != 0) | ((z == 0) & backdrop);
        let mask = 0u16.wrapping_sub(u16::from(active & (sub_z[i] & 0x20 != 0)));
        out[i] = combine(out[i], sub[i] & mask);
    }
}

#[cfg(test)]
mod tests;
