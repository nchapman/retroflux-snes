//! 3D point, perspective edge list and 2bpp wireframe commands.

use super::{C4, Source, math};

type Point = [i64; 2];

// Rotate the two axes perpendicular to each successive rotation axis.
// Vertices retain sixteen fractional bits between rotations.
fn rotate(point: [i64; 3], angles: [u8; 3]) -> [i64; 3] {
    let mut v = point.map(|p| p << 16);
    for (axis, angle) in angles.into_iter().enumerate() {
        let [c, s] = math::unit(u16::from(angle) * 4);
        let i = (axis + 1) % 3;
        let j = (axis + 2) % 3;
        (v[i], v[j]) = ((v[i] * c + v[j] * s) >> 30, (v[j] * c - v[i] * s) >> 30);
    }
    v
}

fn orthographic(point: [i64; 3], angles: [u8; 3], scale: i64) -> Point {
    let [x, y, _] = rotate(point, angles);
    [x, y].map(|coord| i64::from((coord * scale / (1 << 24)) as i16))
}

// Traverse the major axis one pixel at a time, including both endpoints.
fn edge([x, y]: Point, [u, v]: Point) -> (i64, Point) {
    let delta = [u - x, v - y].map(|d| i64::from(d as i16));
    let steps = delta[0].abs().max(delta[1].abs());
    (steps + 1, delta.map(|d| d * 256 / steps.max(1)))
}

impl C4 {
    pub(super) fn transform_point(&mut self) {
        let point = [0x1f81, 0x1f84, 0x1f87].map(|p| self.signed(p));
        let angles = [0x1f89, 0x1f8a, 0x1f8b].map(|p| self.ram[p]);
        let [x, y] = orthographic(point, angles, self.signed(0x1f90));
        self.put(0x1f80, x);
        self.put(0x1f83, y);
    }

    pub(super) fn project_lines(&mut self) {
        const FOCAL: i64 = 149;
        let angles = [0x1f83, 0x1f86, 0x1f89].map(|p| self.ram[p]);
        let scale = i64::from(self.ram[0x1f8c]);
        let vertices = usize::from(self.word(0x1f80)).min(0x600 / 16);
        for i in 0..vertices {
            let base = 16 * i;
            let mut point = [1, 5, 9].map(|p| self.signed(base + p));
            point[2] -= FOCAL;
            let [x, y, z] = rotate(point, angles);
            let depth = (z + (FOCAL << 16)) * 144;
            let project = |value: i64| (value * scale * FOCAL).checked_div(depth).unwrap_or(0);
            self.put(base + 1, 128 + project(x));
            self.put(base + 5, 80 + project(y));
        }
        // Two initial line records are supplied even for an empty list.
        for base in [0x600, 0x608] {
            self.put(base, 23);
            self.put(base + 2, 96);
            self.put(base + 5, 64);
        }
        let lines = usize::from(self.word(0xb00)).min((0xb00 - 0x600) / 8);
        for i in 0..lines {
            let vertex = |at| {
                let base = usize::from(self.ram[at]) * 16;
                [self.signed(base + 1), self.signed(base + 5)]
            };
            let (n, [dx, dy]) = edge(vertex(0xb02 + 2 * i), vertex(0xb03 + 2 * i));
            let at = 0x600 + 8 * i;
            self.put(at, n);
            self.put(at + 2, dx);
            self.put(at + 5, dy);
        }
    }

    pub(super) fn wireframe(&mut self, rom: &[u8]) {
        let address = self.long(0x1f80);
        let lines = Source::new(rom, address);
        let angles = [0x1f86, 0x1f87, 0x1f88].map(|p| self.ram[p]);
        let scale = i64::from(self.ram[0x1f90]);
        let vertex = |ptr: u16| {
            let data = Source::new(rom, (address & 0xff0000) | u32::from(ptr));
            let point = [0, 2, 4].map(|p| i64::from(data.big_endian(p) as i16));
            orthographic(point, angles, scale).map(|coord| coord + 48)
        };
        let mut previous = None;
        for i in 0..usize::from(self.ram[0x295]) {
            let start = lines.big_endian(i * 5);
            let end = lines.big_endian(i * 5 + 2);
            let from = if start == 0xffff {
                previous
            } else {
                Some(vertex(start))
            };
            let to = vertex(end);
            if end != 0xffff {
                previous = Some(to);
            }
            if let Some(point) = from {
                self.line(point, to, lines.byte(i * 5 + 4));
            }
        }
    }

    fn line(&mut self, from: Point, to: Point, color: u8) {
        let (n, [dx, dy]) = edge(from, to);
        let [mut x, mut y] = from.map(|v| v * 256);
        for _ in 0..n {
            let (u, v) = ((x >> 8) as usize, (y >> 8) as usize);
            if (1..96).contains(&u) && (1..96).contains(&v) {
                let row = 0x300 + (v / 8 * 12 + u / 8) * 16 + (v % 8) * 2;
                let bit = 0x80 >> (u % 8);
                for plane in 0..2 {
                    let byte = &mut self.ram[row + plane];
                    *byte &= !bit;
                    if color & (1 << plane) != 0 {
                        *byte |= bit;
                    }
                }
            }
            x += dx;
            y += dy;
        }
    }
}
