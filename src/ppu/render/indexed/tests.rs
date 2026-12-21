use super::*;
use crate::ppu::{Ppu, render::math_op};

#[test]
#[cfg(feature = "profile")]
fn profile_counts_supplied_sub_pixels_only_when_main_math_consumes_them() {
    let mut ppu = Ppu::new(false);
    ppu.forced_blanking = false;
    ppu.tm = 3;
    ppu.bg[1].name_base = 0x2000; // Enabled, but transparent.
    ppu.ts = 1;
    ppu.cgwsel = 2;
    ppu.bg[0].sc_base = 0x400;
    ppu.vram[..16].fill(0xaa);
    for (math, used, unused, pass) in [
        (1, 128, 0, "used"),
        (0x20, 0, 128, "no_overlap"),
        (2, 0, 0, "no_math"),
        (0, 0, 0, ""),
    ] {
        ppu.cgadsub = math;
        ppu.recompute_clip_windows = true;
        crate::profile::reset();
        ppu.start_frame();
        ppu.render_line(0);
        ppu.flush();
        let counts = crate::profile::take_summary();
        assert_eq!(counts["dist.ppu.sub_usage.used"], used);
        assert_eq!(counts["dist.ppu.sub_usage.unused"], unused);
        for bucket in ["no_math", "no_overlap", "used"] {
            assert_eq!(
                counts[format!("dist.ppu.sub_pass_pixels.{bucket}").as_str()],
                if pass == bucket { 256 } else { 0 }
            );
        }
    }
}

#[test]
fn indexed_windows_match_scalar_colour_math() {
    let mut ppu = Ppu::new(false);
    ppu.forced_blanking = false;
    ppu.tm = 1;
    ppu.bg[0].sc_base = 0x400;
    ppu.vram[..16].fill(0xaa); // Alternate BG1 colour 3 and backdrop.
    // A different subscreen pattern supplies operands to both BG1 and
    // backdrop dots, with gaps on both. Window edges split those groups.
    ppu.bg[1].sc_base = 0x400;
    ppu.bg[1].name_base = 0x2000;
    ppu.vram[0x4000..0x4010].fill(0xcc);
    ppu.cgdata[35] = 0x3e5a;
    ppu.cgdata[0] = 0x4a31;
    ppu.cgdata[3] = 0x27bc;
    for fixed in [[0, 0, 0], [11, 7, 19]] {
        ppu.fixed_colour = fixed;
        ppu.clip_window1_enable[COLOUR_WINDOW] = true;
        ppu.window1_left = 17;
        ppu.window1_right = 94;

        for (source, ts) in [(0, 0), (2, 0), (2, 1), (2, 2), (2, 0x10)] {
            ppu.ts = ts;
            for brightness in [9, 15] {
                ppu.brightness = brightness;
                for math in [0, 1, 0x20, 0x21, 0x61, 0x81, 0xa1, 0xe1] {
                    ppu.cgadsub = math;
                    for window in [0, 0x80, 0x20, 0x90] {
                        ppu.cgwsel = window | source;
                        ppu.recompute_clip_windows = true;
                        ppu.start_frame();
                        ppu.render_line(0);
                        ppu.flush();

                        let r = &ppu.render;
                        let pass = Pass {
                            s: &mut [],
                            indices: None,
                            db: &mut [],
                            sub: &[],
                            sub_z: &[],
                            even: None,
                            fixed_colour: r.fixed_colour,
                            cap: &r.colors.cap,
                            zero: &r.colors.zero,
                        };
                        let op = math_op(math, source, brightness);
                        for x in 0..WIDTH {
                            let inside = (17..=94).contains(&x);
                            let black = inside && window & 0x80 != 0;
                            let allowed = match window & 0x30 {
                                0x10 => inside,
                                0x20 => !inside,
                                _ => true,
                            };
                            let bg = x % 2 == 0;
                            let active = math & (if bg { 1 } else { 0x20 }) != 0;
                            let effect = Effect::resolve((allowed && active).then_some(op), black);
                            let main = if black {
                                0
                            } else {
                                r.colors.screen[if bg { 3 } else { 0 }]
                            };
                            let other = match ts {
                                1 if bg => Some(r.colors.screen[3]),
                                2 if x % 4 < 2 => Some(r.colors.screen[35]),
                                0x10 if r.sub_z[x] & 0x20 != 0 => Some(r.sub_screen[x]),
                                _ => None,
                            };
                            assert_eq!(
                                ppu.screen[x],
                                pass.combine(effect, main, other),
                                "x={x} source={source} ts={ts} brightness={brightness} math={math} window={window}"
                            );
                        }
                    }
                }
            }
        }
    }
}
