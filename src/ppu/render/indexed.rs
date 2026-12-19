//! Resolve palette indices once per visible pixel, after priority tests.
//! The colour window partitions every layer identically. Layer windows
//! only suppress writes, so the backdrop regions suffice to recover the
//! colour and math settings of each winning pixel.

use super::{BLACK, COLOUR_WINDOW, Ctx, DO_MATH, DRAW_COLORS, Effect, Pass, WIDTH, tile::MATH};

pub(super) fn resolve(pass: &mut Pass<'_>, ctx: &Ctx<'_>, indices: &[u8]) {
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
        if (!uses_sub || sprites_only) && effect != Effect::None {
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
            if effect == Effect::None {
                for (out, &pixel) in pass.s[span.clone()].iter_mut().zip(&indices[span]) {
                    *out = palette[usize::from(pixel)];
                }
            } else if !uses_sub
                || (sprites_only && pass.sub_z[span.clone()].iter().all(|&z| z == 0))
            {
                // No sprite supplied an operand anywhere in this span.
                for ((out, &pixel), &z) in pass.s[span.clone()]
                    .iter_mut()
                    .zip(&indices[span.clone()])
                    .zip(&pass.db[span])
                {
                    *out = fixed[usize::from(pixel) | (usize::from(z & MATH) << 2)];
                }
            } else {
                let mut blend = |effect| {
                    assert!(span.end <= pass.s.len() && span.end <= pass.db.len());
                    assert!(
                        span.end <= indices.len()
                            && span.end <= pass.sub.len()
                            && span.end <= pass.sub_z.len()
                    );
                    for pos in span.clone() {
                        let pixel = palette[usize::from(indices[pos])];
                        let z = pass.db[pos];
                        let active = (z & MATH != 0) | ((z == 0) & backdrop_math);
                        let other = (pass.sub_z[pos] & 0x20 != 0).then_some(pass.sub[pos]);
                        let result = pass.combine(effect, pixel, other);
                        pass.s[pos] = if active { result } else { pixel };
                    }
                };
                match effect {
                    Effect::Add => blend(Effect::Add),
                    Effect::Sub => blend(Effect::Sub),
                    Effect::AddHalfSub => blend(Effect::AddHalfSub),
                    Effect::SubHalfSub => blend(Effect::SubHalfSub),
                    _ => blend(effect),
                }
            }
        }
    }
}
