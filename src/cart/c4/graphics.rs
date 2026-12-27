//! Sprite expansion and 4bpp tile conversion in shared C4 memory.

use super::{C4, Source, math};

struct Object {
    x: i16,
    y: i16,
    tile: u8,
    flags: u8,
    large: bool,
}

impl Object {
    fn part(&self, source: &Source<'_>, at: usize) -> Option<Self> {
        let attr = source.byte(at);
        let large = attr & 0x20 != 0;
        let displacement = |byte: u8, flip| {
            let d = i16::from(byte as i8);
            if self.flags & flip == 0 {
                d
            } else {
                -d - if large { 16 } else { 8 }
            }
        };
        let x = self.x.wrapping_add(displacement(source.byte(at + 1), 0x40));
        let y = self.y.wrapping_add(displacement(source.byte(at + 2), 0x80));
        ((-16..=272).contains(&x) && (-16..=224).contains(&y)).then(|| Self {
            x,
            y,
            large,
            tile: self.tile.wrapping_add(source.byte(at + 3)),
            flags: self.flags ^ (attr & 0xc0),
        })
    }

    fn emit(&self, oam: &mut [u8], index: usize) {
        let entry = [self.x as u8, self.y as u8, self.tile, self.flags];
        oam[4 * index..4 * index + 4].copy_from_slice(&entry);
        let bits = ((self.x >> 8) as u8 & 1) | (u8::from(self.large) << 1);
        let shift = (index % 4) * 2;
        let packed = &mut oam[512 + index / 4];
        *packed = (*packed & !(3 << shift)) | (bits << shift);
    }
}

impl C4 {
    pub(super) fn objects(&mut self, rom: &[u8]) {
        let mut slot = usize::from(self.ram[0x626]).min(128);
        for entry in self.ram[slot * 4..512].as_chunks_mut::<4>().0 {
            entry[1] = 0xe0;
        }
        let count = usize::from(self.ram[0x620]).min(64);
        for i in 0..count {
            if slot == 128 {
                break;
            }
            let at = 0x220 + 16 * i;
            let object = Object {
                x: self.word(at).wrapping_sub(self.word(0x621)) as i16,
                y: self.word(at + 2).wrapping_sub(self.word(0x623)) as i16,
                tile: self.ram[at + 5],
                flags: self.ram[at + 4] | self.ram[at + 6],
                large: true,
            };
            let source = Source::new(rom, self.long(at + 7));
            let parts = usize::from(source.byte(0));
            if parts == 0 {
                object.emit(&mut self.ram[..], slot);
                slot += 1;
            }
            for n in 0..parts {
                if slot == 128 {
                    break;
                }
                if let Some(part) = object.part(&source, 1 + 4 * n) {
                    part.emit(&mut self.ram[..], slot);
                    slot += 1;
                }
            }
        }
    }

    // Packed input is low nibble first. Tile rows are pairs of plane
    // bytes; the second pair of planes is 16 bytes after the first.
    fn plot(&mut self, source: usize, x: usize, y: usize, stride: usize) {
        let pixel = self.ram[0x600 + source / 2] >> (4 * (source % 2));
        let row = (y / 8) * stride + (x / 8) * 32 + (y % 8) * 2;
        for (plane, offset) in [0, 1, 16, 17].into_iter().enumerate() {
            if pixel & (1 << plane) != 0 {
                self.ram[row + offset] |= 0x80 >> (x % 8);
            }
        }
    }

    pub(super) fn rotate_tiles(&mut self, padded: bool) {
        let w = usize::from(self.ram[0x1f89] & !7);
        let h = usize::from(self.ram[0x1f8c] & !7);
        let stride = w * 4 + if padded { 64 } else { 0 };
        let bytes = stride * (h / 8);
        // Input and output share memory. With large padded images the
        // initial clear intentionally reaches into the packed source.
        if bytes > self.ram.len() || 0x600 + w * h / 2 > self.ram.len() {
            return;
        }
        self.ram[..bytes].fill(0);
        let angle = self.word(0x1f80);
        let [cx, cy] = [0x1f83, 0x1f86].map(|p| self.signed(p));
        let [sx, sy] = [0x1f8f, 0x1f92].map(|p| i64::from(self.word(p).min(32767)));
        // Axis-aligned rotations use exact unity instead of saturated Q15.
        let [c, s] = if angle & 127 == 0 {
            math::unit(angle).map(|n| n >> 15)
        } else {
            math::trig(angle)
        };
        let (a, b) = ((c * sx) >> 15, -((s * sy) >> 15));
        let (d, e) = ((s * sx) >> 15, (c * sy) >> 15);
        for y in 0..h {
            for x in 0..w {
                let sample = |center, dx, dy| {
                    (center + (((x as i64 - center) * dx + (y as i64 - center) * dy) >> 12))
                        as usize
                };
                let u = sample(cx, a, b);
                let v = sample(cy, d, e);
                if u < w && v < h {
                    self.plot(v * w + u, x, y, stride);
                }
            }
        }
    }

    pub(super) fn scatter(&mut self) {
        let w = usize::from(self.ram[0x1f89]);
        let h = usize::from(self.ram[0x1f8c]);
        if 0x600 + (w * h).div_ceil(2) > self.ram.len() {
            return;
        }
        self.ram[..w * h / 2].fill(0);
        let [cx, cy, sx, sy] = [0x1f80, 0x1f83, 0x1f86, 0x1f8f].map(|p| self.signed(p));
        for y in 0..h {
            for x in 0..w {
                let u = (cx + (((x as i64 - cx) * sx) >> 8)) as usize;
                let v = (cy + (((y as i64 - cy) * sy) >> 8)) as usize;
                if u < w && v < h && v * w + u < 0x2000 {
                    // Only complete byte pairs advance the packed row.
                    self.plot(y * (w & !1) + x, u, v, w * 4);
                }
            }
        }
    }

    pub(super) fn wave(&mut self) {
        // Each displacement controls two adjacent columns in both planes.
        let phase = usize::from(self.ram[0x1f83]);
        for pair in 0..128 {
            let displacement = i16::from(self.ram[0xb00 + ((phase + pair) % 128)] as i8);
            let mask = 0xc0c0 >> (2 * (pair % 4));
            let texture = 0xa00 + (pair / 4 % 2) * 16;
            for y in 0..40 {
                let at = (y / 8) * 512 + (pair / 4) * 16 + (y % 8) * 2;
                let depth = y as i16 - 16 - displacement;
                let bits = match depth {
                    ..0 => 0,
                    0..8 => self.word(texture + depth as usize * 2),
                    _ => 0xff00,
                };
                self.put(at, i64::from((self.word(at) & !mask) | (bits & mask)));
            }
        }
    }
}
