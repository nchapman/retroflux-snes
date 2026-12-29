//! Road and window rasterizers. World coordinates and scroll accumulators
//! have 16 fractional bits; acceleration has eight and perspective has 15.

use super::{Phase, Reply, project};

fn fixed(words: &[i16]) -> i32 {
    (i32::from(words[1]) << 16) | i32::from(words[0] as u16)
}

// A finite precision reciprocal matters at exact half-pixel boundaries.
// Road samples start at t=0; window edges start one step into the span.
fn sample(origin: i16, delta: i32, length: i16, t: i16, bias: i32) -> i16 {
    let reciprocal = 32768 / i32::from(length.min(63));
    let step = delta.wrapping_mul(reciprocal * 2);
    origin.wrapping_add((step.wrapping_mul(i32::from(t)).wrapping_add(bias) >> 16) as i16)
}

#[derive(Clone, Default)]
pub(super) struct Road {
    pub(super) scale: i16,
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    split: i16,
    split_step: i16,
    bottom: i16,
    top: i16,
    horizon: i16,
    center: i16,
    baseline: i16,
    cursor: i16,
    last_y: i16,
    address: i16,
    scroll: [i16; 2],
    target: [i16; 2],
    origin: [i16; 2],
    vertical: i16,
    lines: i16,
    colors: u8,
}
crate::state::record!(Road {
    scale,
    x,
    y,
    vx,
    vy,
    split,
    split_step,
    bottom,
    top,
    horizon,
    center,
    baseline,
    cursor,
    last_y,
    address,
    scroll,
    target,
    origin,
    vertical,
    lines,
    colors
});

impl Road {
    pub(super) fn lighting(&self) -> bool {
        (1..=4).contains(&self.colors) && self.lines != 0
    }

    pub(super) fn process(&mut self, op: i16, phase: Phase, p: &[i16], out: &mut Reply) -> Phase {
        // $0F/$10 prefix their unlit counterparts ($01/$07) with a word
        // and interpose four color packets between the count and HDMA data.
        let lit = matches!(op, 15 | 16);
        let branch = matches!(op, 7 | 16);
        let extra = match phase {
            Phase::Light => {
                let mut rgb = 0;
                for shift in [0, 5, 10] {
                    rgb |= (project((p[1] >> shift) & 31, p[0]) & 31) << shift;
                }
                out.word(rgb);
                self.colors -= 1;
                return self.finish(out);
            }
            Phase::Fork => {
                self.scroll[0] = self.scroll[0].wrapping_add(project(p[1], p[0]));
                self.split_step = p[2];
                self.split = p[1].wrapping_add(p[2]);
                return Phase::Depth;
            }
            Phase::Arguments => self.initialize(op, &p[usize::from(lit)..]),
            _ => p,
        };
        let (screen_x, screen_y, vertical) = if branch {
            let x = extra[2].wrapping_add(project(extra[3], self.scale));
            let y = extra[0].wrapping_add(project(extra[1], self.scale));
            out.word(x);
            out.word(y);
            // The lit branch retains its original vertical adjustment.
            let vertical = if op == 16 && phase == Phase::Branch {
                self.vertical
            } else {
                extra[4]
            };
            (x, y, vertical)
        } else {
            let (offset, change) = if phase != Phase::Arguments {
                (0, extra)
            } else if op == 13 {
                (i32::from(extra[0]) << 8, &extra[1..])
            } else {
                (fixed(extra), &extra[2..])
            };
            let (x, y) = self.advance(op, offset, change, out);
            (x, y, change[2])
        };
        self.vertical = vertical;
        self.target = [
            screen_x,
            project(self.baseline, self.scale)
                .wrapping_add(self.bottom)
                .wrapping_sub(screen_y),
        ];
        self.origin = [
            self.center.wrapping_add(self.scroll[0]),
            self.scroll[1]
                .wrapping_add(vertical)
                .wrapping_add(self.horizon),
        ];
        self.lines = self.span(screen_y, branch || op == 13);
        out.word(self.lines);
        self.colors = if lit && self.lines != 0 { 4 } else { 0 };
        self.finish(out)
    }

    fn initialize<'a>(&mut self, op: i16, p: &'a [i16]) -> &'a [i16] {
        // The shared eleven-word header holds Y, vertical bounds and
        // origin, then X, horizontal center, HDMA pointer and base scroll.
        self.y = fixed(p);
        self.x = fixed(&p[6..]);
        self.bottom = p[2];
        self.top = p[3];
        self.center = p[8];
        self.address = p[9];
        self.baseline = p[10];
        self.horizon = p[4].wrapping_sub(p[5]).wrapping_sub(self.baseline);
        self.cursor = self.bottom;
        self.last_y = p[1];
        self.scroll = [p[7], self.baseline];
        if matches!(op, 7 | 16) {
            self.scale = p[11];
            return &p[12..];
        }
        if op != 13 {
            self.split = 0;
            self.split_step = 0;
        }
        self.vy = fixed(&p[11..]);
        self.vx = fixed(&p[13..]);
        self.scale = p[15];
        &p[17..]
    }

    fn advance(&mut self, op: i16, offset: i32, change: &[i16], out: &mut Reply) -> (i16, i16) {
        self.x = self.x.wrapping_add(offset);
        let x = (self.x >> 16) as i16;
        let y = (self.y >> 16) as i16;
        let mut sx = project(x, self.scale);
        if op != 15 {
            sx = sx.wrapping_add(project(self.split, self.scale));
        }
        let sy = project(y, self.scale);
        for word in [x, sx, y, sy] {
            out.word(word);
        }
        self.vx = self.vx.wrapping_add(i32::from(change[1]) << 8);
        self.vy = self.vy.wrapping_add(i32::from(change[0]) << 8);
        self.x = self.x.wrapping_add(self.vx);
        self.y = self.y.wrapping_add(self.vy);
        if op != 13 {
            self.split = self.split.wrapping_add(self.split_step);
        }
        (sx, sy)
    }

    fn span(&mut self, y: i16, from_last: bool) -> i16 {
        let start = if from_last { self.last_y } else { self.cursor };
        let lines = if y < self.top {
            self.last_y.max(self.top).wrapping_sub(self.top)
        } else if y < self.cursor {
            start.wrapping_sub(y)
        } else {
            0
        };
        self.cursor = self.cursor.min(y);
        self.last_y = y;
        lines
    }

    fn finish(&mut self, out: &mut Reply) -> Phase {
        if self.colors > 0 {
            return Phase::Light;
        }
        for line in 0..self.lines {
            out.word(self.address);
            self.address = self.address.wrapping_sub(4);
            for axis in [1, 0] {
                let delta = i32::from(self.target[axis]) - i32::from(self.scroll[axis]);
                out.word(sample(self.origin[axis], delta, self.lines, line, 32768));
            }
        }
        self.scroll = self.target;
        Phase::Depth
    }
}

#[derive(Clone, Default)]
struct Window {
    min: [i16; 2],
    max: [i16; 2],
    center: [i16; 2],
    address: i16,
    top: i16,
    x: i16,
    y: i16,
    scale: i16,
}
crate::state::record!(Window {
    min,
    max,
    center,
    address,
    top,
    x,
    y,
    scale
});

impl Window {
    fn edge(&self, side: usize, x: i16) -> u8 {
        x.max(self.min[side]).min(self.max[side]) as u8
    }
}

#[derive(Clone, Default)]
pub(super) struct Windows {
    pub(super) scale: i16,
    pair: [Window; 2],
}
crate::state::record!(Windows { scale, pair });

impl Windows {
    pub(super) fn start(&mut self, p: &[i16], out: &mut Reply) {
        // Parameters are grouped by property, four edges per group.
        // The last nine words are depth, two XY pairs and four widths.
        for (index, w) in self.pair.iter_mut().enumerate() {
            let data = &p[index * 2..];
            w.max = [data[0], data[1]];
            w.min = [data[4], data[5]];
            w.center = [data[16], data[17]];
            w.address = data[20];
            w.top = data[28];
            w.x = data[37];
            w.y = data[38];
            w.scale = p[36];
        }
        let first = &self.pair[0];
        for side in 0..2 {
            let edge = first.center[side]
                .wrapping_sub(first.x)
                .wrapping_add(p[41 + side]);
            out.byte(first.edge(side, edge));
        }
    }

    pub(super) fn draw(&mut self, p: &[i16], out: &mut Reply) {
        for index in 0..2 {
            let y = p[2 * index + 1];
            let window = &mut self.pair[index];
            let mut count = window.y.wrapping_sub(y).max(0);
            if count > 0 {
                window.y = y;
            }
            if y < window.top {
                count = 0;
            }
            out.word(count);
            let widths = &p[4 + index * 2..];
            // Extreme envelopes join one polygon to the other track.
            let source = if count > 0 && (widths[0] == -16383 || widths[1] == 16383) {
                1
            } else {
                index
            };
            let x = p[source * 2];
            let previous = self.pair[source].x;
            let scale = self.pair[source].scale;
            let window = &mut self.pair[index];
            window.x = x;
            if count == 0 {
                continue;
            }
            window.scale = self.scale;
            for line in 1..=count {
                out.word(window.address);
                window.address = window.address.wrapping_sub(4);
                for (side, &width) in widths[..2].iter().enumerate() {
                    let start = project(width, scale);
                    let end = project(width, self.scale);
                    let origin = window.center[side]
                        .wrapping_sub(previous)
                        .wrapping_add(start);
                    let delta =
                        i32::from(previous.wrapping_add(end)) - i32::from(x.wrapping_add(start));
                    out.byte(window.edge(side, sample(origin, delta, count, line, 0)));
                }
            }
        }
    }
}
