//! Command-level DSP-1. The public arithmetic and projection operations
//! use integer geometry rather than executing or embedding microcode.

mod camera;
mod math;

use camera::Camera;
use math::{Matrix, attitude, gyrate, inverse, mul, polar, rotate, transform, trig};

#[derive(Clone, Copy)]
pub(crate) enum Mapping {
    Small,
    Large,
    Hi,
}

impl Mapping {
    pub(super) fn mapped(self, bank: u8, offset: u16) -> bool {
        match self {
            Self::Small => bank & 0x60 == 0x20 && offset >= 0x8000,
            Self::Large => bank & 0x70 == 0x60 && offset < 0x8000,
            Self::Hi => bank & 0x60 == 0 && (0x6000..0x8000).contains(&offset),
        }
    }

    pub(super) fn data(self, offset: u16) -> bool {
        offset
            < match self {
                Self::Small => 0xc000,
                Self::Large => 0x4000,
                Self::Hi => 0x7000,
            }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Dsp1 {
    opcode: u8,
    input: [u8; 14],
    remaining: u8,
    output: [u8; 8],
    next: u8,
    end: u8,
    matrices: [Matrix; 3],
    camera: Camera,
    line: i16,
    pub(super) rom_requested: bool,
}

crate::state::record!(Dsp1 {
    opcode,
    input,
    remaining,
    output,
    next,
    end,
    matrices,
    camera,
    line,
    rom_requested
});

// Decode the command aliases before framing; the fourth matrix selector
// wraps to A, and the two low-bit variants share the same operation.
fn command(byte: u8) -> u8 {
    if byte >= 64 {
        return 0x80;
    }
    match byte & 15 {
        1 | 5 | 9 | 13 | 3 | 11 => {
            let bank = (byte >> 4) % 3;
            let op = match byte & 15 {
                5 => 1,
                9 => 13,
                op => op,
            };
            bank << 4 | op
        }
        2 | 6 | 10 | 14 => byte & 15,
        4 | 12 => byte & 31,
        7 | 15 if byte & 16 != 0 => 0x1f,
        7 | 15 => byte | 8,
        0 if byte == 0x30 => 0x10,
        _ => byte,
    }
}

fn input_size(op: u8) -> u8 {
    match op {
        0x0a | 0x0f | 0x1f | 0x2f => 2,
        0x00 | 0x20 | 0x10 | 0x04 | 0x0e => 4,
        0x06 | 0x08 | 0x28 | 0x0c | 0x03 | 0x13 | 0x23 | 0x0b | 0x1b | 0x2b | 0x0d | 0x1d
        | 0x2d => 6,
        0x01 | 0x11 | 0x21 | 0x18 | 0x38 => 8,
        0x14 | 0x1c => 12,
        0x02 => 14,
        _ => 0,
    }
}

impl Dsp1 {
    pub(super) fn valid(&self) -> bool {
        self.remaining <= input_size(self.opcode) && self.next <= self.end && self.end <= 8
    }

    pub(super) fn read(&mut self) -> u8 {
        if self.next == self.end {
            return 0x80;
        }
        let byte = self.output[usize::from(self.next)];
        self.next += 1;
        if self.next == self.end && self.opcode == 0x0a {
            self.raster();
        }
        byte
    }

    pub(super) fn write(&mut self, byte: u8) {
        if self.remaining == 0 {
            // Writes clock out unread raster bytes without initiating the
            // next scanline. This is how software terminates the stream.
            if self.opcode == 0x0a && self.next < self.end {
                self.next += 1;
                return;
            }
            self.opcode = command(byte);
            self.remaining = input_size(self.opcode);
            self.next = 0;
            self.end = 0;
            return;
        }
        let index = input_size(self.opcode) - self.remaining;
        self.input[usize::from(index)] = byte;
        self.remaining -= 1;
        if self.remaining == 0 {
            self.execute();
        }
    }

    fn reply<const N: usize>(&mut self, words: [i64; N]) {
        self.next = 0;
        self.end = (N * 2) as u8;
        for (pair, word) in self.output.as_chunks_mut::<2>().0.iter_mut().zip(words) {
            pair.copy_from_slice(&(word as i16).to_le_bytes());
        }
    }

    fn raster(&mut self) {
        self.reply(self.camera.raster(self.line));
        self.line = self.line.wrapping_add(1);
    }

    fn execute(&mut self) {
        let args =
            std::array::from_fn(|i| i16::from_le_bytes([self.input[i * 2], self.input[i * 2 + 1]]));
        let [a, b, c, d, e, f, _] = args.map(i64::from);
        let point = [a, b, c];
        let squared = a * a + b * b + c * c;
        let bank = usize::from(self.opcode >> 4);
        match self.opcode {
            0x00 | 0x20 => self.reply([mul(a, b) | i64::from(self.opcode >> 5)]),
            0x10 => self.reply(inverse(a, b)),
            0x04 => self.reply(trig(a).map(|n| mul(n, b))),
            0x08 => self.reply([squared << 1, squared >> 15]),
            0x18 | 0x38 => self.reply([((squared - d * d) >> 15) + i64::from(self.opcode >> 5)]),
            0x28 => self.reply([math::radius(squared)]),
            0x0c => self.reply(rotate(b, c, a)),
            0x1c => self.reply(polar(point, [d, e, f])),
            0x14 => self.reply(gyrate(point, [d, e, f])),
            0x01 | 0x11 | 0x21 => self.matrices[bank] = attitude(a, [b, c, d]),
            0x03 | 0x13 | 0x23 => self.reply(transform(self.matrices[bank], point, true)),
            0x0d | 0x1d | 0x2d => self.reply(transform(self.matrices[bank], point, false)),
            0x0b | 0x1b | 0x2b => {
                let row = self.matrices[bank][0];
                let dot: i64 = point
                    .into_iter()
                    .zip(row)
                    .map(|(n, k)| n * i64::from(k))
                    .sum();
                self.reply([dot >> 15]);
            }
            0x02 => {
                let view = self.camera.configure(args);
                self.reply(view);
            }
            0x0a => {
                self.line = args[0];
                self.raster();
            }
            0x06 => self.reply(self.camera.project(point)),
            0x0e => self.reply(self.camera.target(a, b)),
            0x0f => self.reply([0]),   // RAM test
            0x2f => self.reply([256]), // revision
            0x1f => self.rom_requested = true,
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(dsp: &mut Dsp1, opcode: u8, words: &[i16]) {
        dsp.write(opcode);
        for &n in words {
            for b in n.to_le_bytes() {
                dsp.write(b);
            }
        }
    }
    fn read<const N: usize>(dsp: &mut Dsp1) -> [i16; N] {
        std::array::from_fn(|_| i16::from_le_bytes([dsp.read(), dsp.read()]))
    }

    #[test]
    fn fractional_reciprocal_and_raster_quantize_before_scaling() {
        let mut dsp = Dsp1::default();
        issue(&mut dsp, 0x30, &[3, 0]);
        assert_eq!(read(&mut dsp), [21846, 14]);
        issue(&mut dsp, 2, &[512, 512, 0, 64, 256, 0, 13024]);
        assert_eq!(read(&mut dsp), [0, -86, 512, 514]);
        issue(&mut dsp, 0x1a, &[-74]);
        assert_eq!(read(&mut dsp), [510, 0, 0, 1615]);
        assert_ne!(read::<4>(&mut dsp), [510, 0, 0, 1615]);
        for _ in 0..8 {
            dsp.write(0);
        }
        issue(&mut dsp, 0x20, &[1, 32767]);
        assert_eq!(read(&mut dsp), [1]);
    }

    #[test]
    fn projected_points_share_a_fixed_point_exponent() {
        let mut dsp = Dsp1::default();
        issue(&mut dsp, 2, &[29, 43, 0, 0, 512, 2048, 16256]);
        let _ = read::<4>(&mut dsp);
        issue(&mut dsp, 6, &[12, 11, 64]);
        assert_eq!(read(&mut dsp), [-438, -1216, 4854]);
    }

    #[test]
    fn matrix_aliases_and_rotations_keep_their_axis_order() {
        let mut dsp = Dsp1::default();
        let point = [1234, -4567, 8192];
        issue(&mut dsp, 0x15, &[32767, 8192, 4096, 2048]);
        issue(&mut dsp, 0x1d, &point);
        assert_eq!(read(&mut dsp), [3460, -1742, 2711]);
        issue(&mut dsp, 0x13, &point);
        assert_eq!(read(&mut dsp), [-1824, -216, 4358]);
        issue(&mut dsp, 0x1b, &point);
        assert_eq!(read(&mut dsp), [3461]);
        issue(&mut dsp, 0x0d, &point);
        assert_eq!(read(&mut dsp), [0; 3]);
        let rotation = [8192, 4096, 2048, 1234, -4567, 8192];
        issue(&mut dsp, 0x1c, &rotation);
        assert_eq!(read(&mut dsp), [-5313, -2724, 7337]);
        issue(&mut dsp, 0x14, &rotation);
        assert_eq!(read(&mut dsp), [10466, -144, 10107]);
    }

    #[test]
    fn radius_interpolates_before_truncation() {
        let mut dsp = Dsp1::default();
        issue(&mut dsp, 0x28, &[3, 4, 12]);
        assert_eq!(read(&mut dsp), [12]);
        issue(&mut dsp, 0x08, &[3, 4, 12]);
        assert_eq!(read(&mut dsp), [338, 0]);
        issue(&mut dsp, 0x38, &[3, 4, 12, 13]);
        assert_eq!(read(&mut dsp), [1]);
    }

    #[test]
    fn target_projects_the_ground_relative_to_the_camera() {
        let mut dsp = Dsp1::default();
        issue(&mut dsp, 0x32, &[128, 256, 512, 1024, 320, -16384, 8192]);
        assert_eq!(read(&mut dsp), [0, -320, -383, 256]);
        issue(&mut dsp, 0x2e, &[17, 30]);
        assert_eq!(read(&mut dsp), [-172, 341]);
        issue(&mut dsp, 0x16, &[99, 23, 87]);
        assert_eq!(read(&mut dsp), [55, 66, 60]);
    }

    fn answer<const N: usize>(dsp: &mut Dsp1, opcode: u8, words: &[i16]) -> [i16; N] {
        issue(dsp, opcode, words);
        read(dsp)
    }

    #[test]
    fn trigonometry_interpolates_with_a_quantized_low_angle() {
        let mut dsp = Dsp1::default();
        assert_eq!(answer(&mut dsp, 0x04, &[113, -32768]), [-354, -32767]);
        assert_eq!(answer(&mut dsp, 0x04, &[226, -32768]), [-709, -32767]);
    }

    #[test]
    fn radius_wraps_a_large_squared_distance() {
        let mut dsp = Dsp1::default();
        assert_eq!(answer(&mut dsp, 0x28, &[5000, -3000, 700]), [5871]);
        assert_eq!(answer(&mut dsp, 0x28, &[181, 0, 0]), [180]);
        assert_eq!(answer(&mut dsp, 0x28, &[30000; 3]), [23504]);
    }

    #[test]
    fn gyration_drops_tiny_corrections_and_wraps_large_ones() {
        let mut dsp = Dsp1::default();
        assert_eq!(answer(&mut dsp, 0x14, &[-1, 1, 0, 1, 0, 0]), [-1, 1, 0]);
        let steep = [-18759, 31157, -30894, 27840, 30615, 16004];
        assert_eq!(answer(&mut dsp, 0x14, &steep), [3427, -3945, -9803]);
    }

    #[test]
    fn steep_cameras_shift_the_viewport_by_the_excess_tilt() {
        let mut dsp = Dsp1::default();
        let mut view = [707, 3918, 326, 32, 256, 2143, 16539];
        assert_eq!(answer(&mut dsp, 0x02, &view), [50, -47, 1069, 2175]);
        assert_eq!(answer(&mut dsp, 0x0e, &[0, -80]), [184, 6418]);
        view[6] = -16539;
        assert_eq!(answer(&mut dsp, 0x02, &view), [-49, 46, 343, 5661]);
        assert_eq!(answer(&mut dsp, 0x0e, &[0, 80]), [1227, 1417]);
    }

    #[test]
    fn viewport_shift_starts_just_past_the_clip_limit() {
        let mut dsp = Dsp1::default();
        let mut view = [0, 0, 24576, 0, -32768, 0, 14515];
        assert_eq!(answer(&mut dsp, 0x02, &view), [0, 5935, 0, -32245]);
        view[6] = 14517;
        assert_eq!(answer(&mut dsp, 0x02, &view), [-1, 5932, 0, -32246]);
        view[6] = -14516;
        assert_eq!(answer(&mut dsp, 0x02, &view), [2, -5935, 0, 32247]);
    }

    #[test]
    fn projection_aligns_and_underflows_each_component() {
        let mut dsp = Dsp1::default();
        // A vertical axis built from products.
        let _: [i16; 4] = answer(&mut dsp, 2, &[2732, 1657, 501, 2038, 1209, 19248, -13226]);
        assert_eq!(answer(&mut dsp, 6, &[1457, 1562, 54]), [91, -19, 91]);
        // A depth offset too small to survive its guard bit.
        let _: [i16; 4] = answer(&mut dsp, 2, &[3899, 1253, 620, 392, 1707, 9030, -6864]);
        assert_eq!(answer(&mut dsp, 6, &[917, 306, 240]), [-2654, 1078, 255]);
        // A tiny negative component beside a large one.
        let _: [i16; 4] = answer(&mut dsp, 2, &[0, 0, 28337, 0, 25808, 0, 10947]);
        assert_eq!(answer(&mut dsp, 6, &[-1, 2525, -17515]), [0, 32767, 319]);
    }
}
