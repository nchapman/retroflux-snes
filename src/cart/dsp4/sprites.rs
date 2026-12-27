//! Project object anchors and expand relative tile lists. The main OAM
//! bytes travel in the reply; the two high bits are collected separately.

use super::{END, Phase, Reply, project};

const VEHICLE: i16 = 0x9000_u16 as i16;

#[derive(Clone, Default)]
pub(super) struct Sprites {
    high: [u8; 32],
    used: u8,
    rows: [u8; 32],
    limit: u8,
    center: (i16, i16),
    left: i16,
    right: i16,
    top: i16,
    bottom: i16,
    closest: i16,
    clip: i16,
    raster: i16,
    scale: i16,
    anchor: (i16, i16),
    base: i16,
    large: bool,
    attribute: i16,
}
crate::state::record!(Sprites {
    high,
    used,
    rows,
    limit,
    center,
    left,
    right,
    top,
    bottom,
    closest,
    clip,
    raster,
    scale,
    anchor,
    base,
    large,
    attribute
});

impl Sprites {
    pub(super) fn valid(&self) -> bool {
        self.used <= 128
            && matches!(self.limit, 0 | 16 | 33)
            && self.rows.iter().all(|&n| n <= self.limit)
    }

    pub(super) fn process(&mut self, op: i16, phase: Phase, p: &[i16], out: &mut Reply) -> Phase {
        match op {
            3 | 14 => {
                self.limit = if op == 3 { 33 } else { 16 };
                self.rows.fill(0);
            }
            5 => {
                self.high.fill(0);
                self.used = 0;
            }
            6 => {
                for byte in self.high {
                    out.byte(byte);
                }
            }
            11 => {
                if !self.emit(p[0], p[1], p[2], false, out) {
                    out.word(0);
                }
            }
            _ => return self.object(phase, p, out),
        }
        Phase::Command
    }

    fn object(&mut self, phase: Phase, p: &[i16], out: &mut Reply) -> Phase {
        use Phase::*;
        match phase {
            Arguments => {
                self.center = (p[0], p[1]);
                self.left = p[3];
                self.right = p[4];
                self.top = p[5];
                self.bottom = p[6];
                self.closest = 256;
                Object
            }
            Object => {
                self.raster = p[0];
                if self.raster < self.closest {
                    self.closest = self.raster;
                    self.clip = self.center.1.wrapping_add(self.raster);
                }
                self.scale = p[1];
                match self.scale {
                    END => Command,
                    0 => Object,
                    VEHICLE => Vehicle,
                    _ => Scenery,
                }
            }
            Vehicle => {
                // Blend impact displacement using an unsigned 0.16 weight.
                let blend = |a: i16, b: i16| {
                    (((i64::from(a) - i64::from(b)) * i64::from(p[0] as u16)) >> 16) as i16
                };
                let x = p[6].wrapping_sub(p[4]).wrapping_sub(blend(p[3], p[4]));
                let y = p[2].wrapping_sub(blend(p[2], p[1]));
                self.anchor = (
                    self.center.0.wrapping_add(project(x, p[5])),
                    self.center.1.wrapping_add(project(y, p[5])),
                );
                out.word(x);
                VehicleTile
            }
            VehicleTile => {
                self.anchor.1 = self.anchor.1.wrapping_add(p[0]);
                self.base = p[1];
                self.large = true;
                Tile
            }
            Scenery => {
                self.anchor.0 = self
                    .center
                    .0
                    .wrapping_sub(p[0])
                    .wrapping_add(project(p[2], self.scale));
                self.anchor.1 = self
                    .center
                    .1
                    .wrapping_add(self.raster)
                    .wrapping_add(project(p[3], self.scale));
                self.base = p[4];
                self.large = true;
                Tile
            }
            Tile => match p[0] {
                END => Command,
                0 if self.large => {
                    self.large = false;
                    Tile
                }
                attr if matches!(
                    attr.to_be_bytes()[0],
                    0x20 | 0x2e | 0x40 | 0x60 | 0xa0 | 0xc0 | 0xe0
                ) =>
                {
                    self.attribute = self.base.wrapping_add(attr);
                    Offset
                }
                _ => Object,
            },
            _ => {
                self.draw(
                    self.anchor.0.wrapping_add(p[1]),
                    self.anchor.1.wrapping_add(p[0]),
                    out,
                );
                out.word(0);
                Tile
            }
        }
    }

    fn draw(&mut self, x: i16, y: i16, out: &mut Reply) {
        let extent = if self.large { 15 } else { 7 };
        let reaches = |start: i16, bound: i16| i32::from(start) + extent >= i32::from(bound);
        if !reaches(x, self.left) || x > self.right || y > self.clip {
            return;
        }
        // A tile straddling the clipping line needs an obscuring tile first.
        if reaches(y, self.clip)
            && reaches(self.clip, self.top)
            && self.clip <= self.bottom
            && !self.emit(x, self.clip, 0xee, self.large, out)
        {
            return;
        }
        if reaches(y, self.top) && y <= self.bottom {
            self.emit(x, y, self.attribute, self.large, out);
        }
    }

    fn emit(&mut self, x: i16, y: i16, attr: i16, large: bool, out: &mut Reply) -> bool {
        let row = (y as usize >> 3) & 31;
        let next = (row + 1) & 31;
        let size = 1 + u8::from(large);
        if self.used >= 128
            || (y >= 0 && y & 511 >= 235)
            || self.rows[row] + size > self.limit
            || (large && self.rows[next] + size > self.limit)
        {
            return false;
        }
        self.rows[row] += size;
        if large {
            self.rows[next] += size;
        }
        let flags = u8::from(!(0..=255).contains(&x)) | (u8::from(large) << 1);
        self.high[usize::from(self.used / 4)] |= flags << (2 * (self.used % 4));
        self.used += 1;
        out.word(1);
        out.byte(x as u8);
        out.byte(y as u8);
        out.word(attr);
        true
    }
}
