//! SETA command interfaces. Both DSPs share their first 4 KiB with the
//! ordinary LoROM save window; only the port accesses have side effects.

#[cfg(test)]
mod tests;

use crate::util::boxed_array;

#[derive(Clone)]
pub(crate) struct St011 {
    tail: Box<[u8; 0x7000]>,
    command: u8,
    remaining: u8,
}

crate::state::record!(St011 {
    tail,
    command,
    remaining
});

impl St011 {
    pub(super) fn new() -> Self {
        Self {
            tail: boxed_array(0),
            command: 0,
            remaining: 0,
        }
    }

    fn payload_size(&self) -> u8 {
        match self.command {
            1 => 128,
            2 => 4,
            _ => 0,
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.remaining <= self.payload_size()
    }

    pub(super) fn read(&self, port: u16, save: &[u8]) -> u8 {
        match usize::from(port) {
            1 => 0xff,
            i @ 0..0x1000 => save[i],
            i => self.tail[i - 0x1000],
        }
    }

    pub(super) fn write(&mut self, port: u16, value: u8, save: &mut [u8]) {
        let i = usize::from(port);
        if i >= save.len() {
            self.tail[i - save.len()] = value;
        } else {
            save[i] = value;
        }
        if port == 0 {
            // Board uploads and four-byte packets consume data, but no
            // observable reply in the pinned implementation uses it.
            if self.remaining == 0 {
                self.command = value;
                self.remaining = self.payload_size();
            } else {
                self.remaining -= 1;
            }
        }
        // A completed operation keeps driving its result on subsequent
        // writes through either DSP window, until the next command.
        match (self.command, self.remaining) {
            (4 | 5, 0) => {
                save[0x12c] = 0;
                save[0x12e] = 0;
            }
            (14, 0) => save[0x12c..=0x12d].fill(0),
            _ => (),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct St010 {
    enabled: bool,
    opcode: u8,
    control: u8,
}

crate::state::record!(St010 {
    enabled,
    opcode,
    control
});

impl St010 {
    pub(super) fn valid(&self) -> bool {
        self.control < 0x80 && (self.enabled || (self.opcode == 0 && self.control == 0))
    }

    pub(super) fn read(&self, port: u16, save: &[u8]) -> u8 {
        if port == 0x8000 {
            return 0x80;
        }
        match port & 0xfff {
            0x20 => self.opcode,
            0x21 => self.control,
            i => save[usize::from(i)],
        }
    }

    pub(super) fn write(&mut self, port: u16, value: u8, save: &mut [u8]) {
        if port == 0x8000 {
            self.enabled = true;
            return;
        }
        let i = usize::from(port & 0xfff);
        // Only the enabled execution register suppresses RAM writes.
        if self.enabled && i == 0x21 {
            if value < 0x80 {
                self.control = value;
            } else {
                Work(save).execute(self.opcode);
                self.opcode = 0;
                self.control = 0;
            }
        } else {
            save[i] = value;
            if self.enabled && i == 0x20 {
                self.opcode = value;
            }
        }
    }
}

/// Shared parameter block. All offsets are byte addresses, including the
/// four-byte fixed-point coordinates and products.
struct Work<'a>(&'a mut [u8]);

impl Work<'_> {
    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }

    fn put(&mut self, at: usize, value: u16) {
        self.0[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn long(&mut self, at: usize, value: i32) {
        self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn execute(&mut self, opcode: u8) {
        let x = i32::from(self.word(0) as i16);
        let y = i32::from(self.word(2) as i16);
        let arg = self.word(4);
        match opcode {
            1 => {
                let [a, b, q, angle] = bearing(x as i16, y as i16);
                self.put(0, a);
                self.put(2, b);
                self.put(4, q);
                self.put(6, y as u16);
                self.put(16, angle);
            }
            2 => self.rank(),
            3 => {
                let factor = i32::from(arg as i16);
                self.long(16, (x * factor) << 1);
                self.long(20, (y * factor) << 1);
            }
            4 => self.put(16, ((x * x) as u32 + (y * y) as u32).isqrt() as u16),
            5 => self.navigate(),
            6 => self.long(16, (x * y) << 1),
            7 => self.raster(x as u16),
            8 => {
                let (sin, cos) = rotation(arg);
                self.put(16, (((x * cos) >> 15) + ((y * sin) >> 15)) as u16);
                self.put(18, (((y * cos) >> 15) - ((x * sin) >> 15)) as u16);
            }
            _ => (),
        }
    }

    fn rank(&mut self) {
        // Two parallel 32-word arrays. Include the starting position in
        // the key so equal scores retain their order without allocation.
        let count = usize::from(self.word(0x24)).min(32);
        let mut entries = [(0, 0, 0); 32];
        for (i, entry) in entries[..count].iter_mut().enumerate() {
            *entry = (!self.word(0x40 + 2 * i), i, self.word(0x80 + 2 * i));
        }
        entries[..count].sort_unstable();
        for (i, &(key, _, id)) in entries[..count].iter().enumerate() {
            self.put(0x40 + 2 * i, !key);
            self.put(0x80 + 2 * i, id);
        }
    }

    fn raster(&mut self, angle: u16) {
        let (sin, cos) = rotation(angle);
        for line in 0..176 {
            // Reciprocal depth, starting at 3.5 in 8.8 format and
            // reaching unit scale at line 22. Round before rotation.
            let scale = (896_i32 * 44 + (44 + 5 * line) / 2) / (44 + 5 * line);
            let a = ((scale * cos) >> 15) as u16;
            let b = ((scale * sin) >> 15) as u16;
            let i = 2 * line as usize;
            self.put(0xf0 + i, a);
            self.put(0x250 + i, b);
            self.put(0x3b0 + i, if b == 0 { 0 } else { !b });
            self.put(0x510 + i, a);
        }
        self.put(0, angle >> 8);
    }

    fn navigate(&mut self) {
        // Parameter order is vertical first. Bearing uses the integer
        // position, but the arrival gate includes the fractional part.
        let target = [self.word(0xc0), self.word(0xc2)];
        let pos =
            [0xc4, 0xc8].map(|at| u32::from(self.word(at)) | (u32::from(self.word(at + 2)) << 16));
        let delta = |i: usize| target[i].wrapping_sub((pos[i] >> 16) as u16) as i16;
        let goal = bearing(delta(0), delta(1))[3];
        let heading = self.word(0xcc);
        let turn = i32::from(goal) - i32::from(heading);
        let error = if turn.abs() > 32768 {
            turn - turn.signum() * 65536
        } else {
            turn
        };
        let heading = match error {
            ..=-128 => heading.wrapping_sub(640),
            129.. => heading.wrapping_add(640),
            _ => heading,
        };
        let speed = self.speed(error.unsigned_abs() as u16);
        let distance = |i: usize| delta(i).wrapping_sub(i16::from(pos[i] as u16 != 0));
        let axis = usize::from(self.word(0xda) == 0);
        if (-8..=6).contains(&distance(axis)) && (-128..=126).contains(&distance(1 - axis)) {
            self.put(0xc0, self.word(0xde));
            self.put(0xc2, self.word(0xe0) & 0x7fff);
            self.put(0xdc, self.word(0xdc) | 8);
        }
        self.put(0xda, 0);
        self.put(0xd2, 0xffff);
        self.put(0xcc, heading);
        self.put(0xd4, speed);
        let (sin, cos) = rotation(heading);
        for (i, projection) in [sin, cos].into_iter().enumerate() {
            let movement = (projection >> 5) * i32::from(speed >> 8) * 2;
            self.long(
                0xc4 + 4 * i,
                (pos[i] as i32).wrapping_sub(movement) & 0x1fff_ffff,
            );
        }
    }

    fn speed(&self, deviation: u16) -> u16 {
        let old = self.word(0xd4);
        let next = match deviation {
            0x8000 => 0x100,
            0x1000.. => old.wrapping_sub(deviation >> 4),
            _ => old.wrapping_add(self.word(0xd6)).min(self.word(0xd8)),
        };
        if old.abs_diff(next) <= 0x8000 {
            next
        } else if next > old {
            0
        } else {
            0xff00
        }
    }
}

// A quarter turn in half-phase increments. Even indices give rotation
// samples; the odd ones separate nearest-phase sectors for inverse angles.
// Use Q30 complex rotation by 2*pi/512 to avoid host floating point.
const QUARTER: [i64; 129] = {
    let mut samples = [0; 129];
    let (mut x, mut y) = (1_i64 << 30, 0_i64);
    let (cos, sin) = (1_073_660_973, 13_176_464);
    let mut i = 0;
    while i < 128 {
        samples[i] = y;
        (x, y) = ((x * cos - y * sin) >> 30, (x * sin + y * cos) >> 30);
        i += 1;
    }
    samples[128] = 1 << 30;
    samples
};

fn rotation(angle: u16) -> (i32, i32) {
    let sine = |phase: u8| {
        let i = 64 - usize::from(phase & 127).abs_diff(64);
        let magnitude = ((QUARTER[2 * i] * 32767 + (1 << 29)) >> 30) as i32;
        if phase < 128 { magnitude } else { -magnitude }
    };
    let phase = (angle >> 8) as u8;
    (sine(phase), sine(phase.wrapping_add(64)))
}

fn sector(a: u16, b: u16) -> u16 {
    if b == 0 {
        return 0;
    }
    let mut lo = 0;
    let mut hi = 64;
    while lo < hi {
        let mid = (lo + hi) / 2;
        let boundary = 2 * mid + 1;
        // Compare the slope with the sector boundary without dividing.
        if i64::from(a) * QUARTER[128 - boundary] > i64::from(b) * QUARTER[boundary] {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo as u16
}

/// Reduce a signed vector to the five-bit coordinates also exposed in
/// the input block. A nonzero minor component never disappears.
fn bearing(x: i16, y: i16) -> [u16; 4] {
    let bits = 16 - x.unsigned_abs().max(y.unsigned_abs()).leading_zeros();
    let shift = bits.saturating_sub(5);
    let reduce = |v: i16| (v.unsigned_abs() >> shift).max(u16::from(v != 0));
    let mut a = reduce(x);
    let mut b = reduce(y);
    if (x < 0) != (y < 0) {
        std::mem::swap(&mut a, &mut b);
    }
    let quarter = match (x < 0, y < 0) {
        (false, false) => 0u16,
        (false, true) => 1,
        (true, true) => 2,
        (true, false) => 3,
    } + u16::from(b == 0);
    let q = quarter << 14;
    [a, b, q, ((128 + sector(a, b)) << 8) ^ q]
}
