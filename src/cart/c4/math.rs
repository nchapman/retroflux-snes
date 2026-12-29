//! Angular units are 1/512 turn. Generate a quarter-circle at compile time
//! by rotating a Q48 unit vector, then round to Q30 for 3D coordinates.

use super::C4;

const SINE: [i64; 129] = {
    let mut samples = [0; 129];
    let (mut x, mut y) = (1_i128 << 48, 0_i128);
    let (c, s) = (281_453_782_162_583, 3_454_130_953_177); // cos,sin(π/256) in Q48
    let mut n = 0;
    while n <= 128 {
        samples[n] = ((y + (1 << 17)) >> 18) as i64;
        (x, y) = ((x * c - y * s) >> 48, (x * s + y * c) >> 48);
        n += 1;
    }
    samples
};

pub(super) fn unit(angle: u16) -> [i64; 2] {
    let n = usize::from(angle & 127);
    let (s, c) = (SINE[n], SINE[128 - n]);
    match (angle >> 7) & 3 {
        0 => [c, s],
        1 => [-s, c],
        2 => [-c, -s],
        _ => [s, -c],
    }
}

pub(super) fn trig(angle: u16) -> [i64; 2] {
    unit(angle).map(|v| (v / 32768).clamp(-32767, 32767))
}

fn direction(x: i64, y: i64) -> i64 {
    if x == 0 {
        return if y > 0 { 128 } else { 384 };
    }
    // The unsigned slope increases monotonically over one quadrant.
    let n = (1..=128)
        .take_while(|&angle| {
            let [c, s] = trig(angle);
            x.abs() * s <= y.abs() * c
        })
        .count() as i64;
    let bearing = if x < 0 { 256 - n } else { n };
    if y < 0 { (-bearing) & 511 } else { bearing }
}

fn gradient(angle: u16) -> i64 {
    let [c, s] = trig(angle);
    (s << 16).checked_div(c).unwrap_or(i64::from(i32::MIN))
}

impl C4 {
    pub(super) fn math(&mut self, command: u8) {
        let x = self.signed(0x1f80);
        let y = self.signed(0x1f83);
        match command {
            0x05 => {
                let reciprocal = 65536_i64
                    .checked_div(i64::from(self.word(0x1f83)))
                    .unwrap_or(0);
                self.put(0x1f80, (reciprocal * i64::from(self.word(0x1f81))) >> 8);
            }
            0x0d => {
                let length = (((x * x + y * y) as u64) << 32).isqrt();
                let target = self.signed(0x1f86) << 16;
                let divisor = length.max(1) as i64 * 100;
                self.put(0x1f89, x * target * 98 / divisor);
                self.put(0x1f8c, y * target * 99 / divisor);
            }
            0x10 | 0x13 => {
                let [c, s] = trig(x as u16);
                let (radius, shift) = if command == 0x10 {
                    (y, 15)
                } else {
                    (i64::from(y as u16), 7)
                };
                let dy = (radius * s) >> shift;
                self.put_long(0x1f86, (radius * c) >> shift);
                self.put_long(0x1f89, if command == 0x10 { dy - (dy >> 6) } else { dy });
            }
            0x15 => self.put(0x1f80, (x * x + y * y).isqrt()),
            0x1f => self.put(0x1f86, direction(x, y)),
            0x22 => self.trapezoid(),
            0x25 => {
                let product = i64::from(self.long(0x1f80)) * i64::from(self.long(0x1f83));
                self.put_long(0x1f80, product);
            }
            0x54 => {
                let input = (self.long(0x1f80) << 8) as i32 >> 8;
                let square = i64::from(input).pow(2);
                self.ram[0x1f83..0x1f89].copy_from_slice(&square.to_le_bytes()[..6]);
            }
            _ => (),
        }
    }

    fn trapezoid(&mut self) {
        let x = self.signed(0x1f86) - self.signed(0x1f80);
        let y = self.signed(0x1f83) - self.signed(0x1f89);
        let width = self.signed(0x1f93);
        let slopes = [0x1f8c, 0x1f8f].map(|at| gradient(self.word(at)));
        for row in 0..225 {
            let height = i64::from((y + row as i64) as i16);
            let [a, b] = slopes.map(|m| x + ((m * height) >> 16));
            let (left, right) = (a as i16, (b + width) as i16);
            // An inverted window denotes an empty scanline.
            let (lo, hi) = if height < 0 || left.max(right) < 0 {
                (1, 0)
            } else if left.min(right) > 255 {
                (255, 254)
            } else {
                (left.clamp(0, 255) as u8, right.clamp(0, 255) as u8)
            };
            self.ram[0x800 + row] = lo;
            self.ram[0x900 + row] = hi;
        }
    }
}
