//! DSP-1 high-level math. Angles are signed turns / 65536; products have
//! 15 fractional bits. Keep wider intermediates until a register boundary.

pub(super) type Vector = [i64; 3];
pub(super) type Matrix = [[i16; 3]; 3];

pub(super) fn mul(a: i64, b: i64) -> i64 {
    (a * b) >> 15
}

pub(super) fn word(n: i64) -> i64 {
    i64::from(n as i16)
}

/// Reciprocal of a divisor in 16384..32768 in half-scale Q15, rounded.
/// Seeds are generated at steps of 128.
fn seed(divisor: i64) -> i64 {
    ((1 << 29) + divisor / 2) / divisor
}

/// Approximate the square root by interpolation between adjacent 1/64
/// intervals in the normalized squared distance. Generate both endpoints
/// arithmetically, and undo the even normalization shift only at the end.
pub(super) fn radius(squared: i64) -> i64 {
    let sum = Scale::product(squared);
    if sum.mantissa == 0 {
        return 0;
    }
    let odd = (sum.exponent + 1) & 1;
    let normalized = sum.mantissa >> odd;
    // A wrapped, negative distance indexes backwards out of the square
    // roots and into the reciprocal seeds stored before them.
    let endpoint = |segment: i64| {
        if segment < 0 {
            seed((240 + segment) << 7)
        } else {
            (segment * 16_776_193).isqrt() // Just under 4096 squared.
        }
    };
    let segment = normalized >> 9;
    let base = endpoint(segment);
    let rise = endpoint(segment + 1) - base;
    shift(
        base + ((rise * (normalized & 511)) >> 9),
        (sum.exponent + 1 + odd) / 2 - 8,
    )
}

// Generate quarter-turn samples by complex multiplication, not a firmware
// lookup. The constants are cos and sin of one 256th of a turn in Q30.
const QUARTER: [i64; 65] = {
    let mut samples = [0; 65];
    let (mut x, mut y) = (1_i64 << 30, 0_i64);
    let mut i = 0;
    while i < 64 {
        samples[i] = y >> 15;
        (x, y) = (
            (x * 1_073_418_433 - y * 26_350_943) >> 30,
            (y * 1_073_418_433 + x * 26_350_943) >> 30,
        );
        i += 1;
    }
    samples[64] = 32767;
    samples
};

pub(super) fn trig(angle: i64) -> [i64; 2] {
    if angle == -32768 {
        return [0, -32768];
    }
    let magnitude = angle.unsigned_abs() as usize;
    let i = magnitude >> 8;
    let s = QUARTER[64 - i.abs_diff(64)];
    let c = QUARTER[i.abs_diff(64)] * if i > 64 { -1 } else { 1 };
    // First-order rotation through the low byte in radians (pi per unit in
    // Q15). Pi is rounded up: 113 units give 355 and 226 give 710.
    let delta = ((magnitude & 255) as i64 * 3217) >> 10;
    let sin = (s + mul(delta, c)).min(32767);
    let cos = c - mul(delta, s);
    [
        angle.signum() * sin,
        if cos < -32768 { -32767 } else { cos },
    ]
}

pub(super) fn inverse(value: i64, exponent: i64) -> [i64; 2] {
    if value == 0 {
        return [32767, 47];
    }
    let absolute = value.abs().min(32767);
    let shift = 14 - i64::from(absolute.ilog2());
    let normalized = absolute << shift;
    let scale = 1 + shift - exponent;
    if normalized == 16384 && value < 0 {
        return [-16384, scale + 1];
    }
    // Seed from the leading eight bits, then refine twice with the
    // Newton reciprocal recurrence q <- q(2 - d*q) in half-scale Q15.
    let divisor = normalized & !127;
    let mut coefficient = seed(divisor);
    for _ in 0..2 {
        coefficient = 2 * mul(coefficient, 32768 - mul(coefficient, normalized));
    }
    [value.signum() * coefficient.min(32767), scale]
}

/// A signed mantissa with a shared power-of-two scale. Quantize *before*
/// shifting the result: integer division alone misses whole raster pixels.
#[derive(Clone, Copy)]
pub(super) struct Scale {
    pub mantissa: i64,
    pub exponent: i64,
}

impl Scale {
    pub fn integer(n: i64) -> Self {
        let exponent = exponent(n);
        Self {
            mantissa: shift(n, -exponent),
            exponent,
        }
    }

    /// Normalize a double-width product, which wraps to 31 bits. One scale
    /// loses the low half: a mantissa taken 11 bits up keeps only its
    /// leading 11 bits.
    pub fn product(n: i64) -> Self {
        let mut scale = Self::integer(i64::from((n << 1) as i32) >> 1);
        if scale.exponent == 11 {
            scale.mantissa &= !15;
        }
        scale
    }

    /// The mantissa at a larger exponent. The nearest scale is 32767/32768
    /// rather than one, the factor 12 bits down is lost, and factors
    /// below one bit are zero.
    pub fn aligned(self, exponent: i64) -> i64 {
        match exponent - self.exponent {
            1 => mul(self.mantissa >> 1, 32767),
            12 => self.mantissa >> 15,
            17.. => 0,
            bits => self.mantissa >> bits,
        }
    }

    pub fn divide(self, denominator: i64) -> Self {
        let d = Self::integer(denominator);
        let [q, e] = inverse(d.mantissa, d.exponent);
        Self {
            mantissa: mul(self.mantissa, q),
            exponent: self.exponent + e - 15,
        }
    }

    pub fn scaled(self, bits: i64) -> i64 {
        let normal = Self::integer(self.mantissa);
        match self.exponent + normal.exponent + bits {
            0 => normal.mantissa,
            // Scale factors below one bit are zero, not a sign extension.
            ..=-16 => 0,
            bits => shift(normal.mantissa, bits).clamp(-32767, 32767),
        }
    }
}

pub(super) fn exponent(n: i64) -> i64 {
    let magnitude = if n < 0 { !n } else { n };
    magnitude
        .checked_ilog2()
        .map_or(-15, |bits| i64::from(bits) - 14)
}

pub(super) fn shift(n: i64, bits: i64) -> i64 {
    if bits < 0 {
        n >> (-bits).min(62)
    } else {
        n << bits.min(31)
    }
}

pub(super) fn rotate(x: i64, y: i64, angle: i64) -> [i64; 2] {
    let [s, c] = trig(angle);
    [word(mul(x, c) + mul(y, s)), word(mul(y, c) - mul(x, s))]
}

pub(super) fn polar([z, y, x]: Vector, [a, b, c]: Vector) -> Vector {
    let [a, b] = rotate(a, b, z);
    let [c, a] = rotate(c, a, y);
    let [b, c] = rotate(b, c, x);
    [a, b, c]
}

pub(super) fn attitude(scale: i64, [z, y, x]: Vector) -> Matrix {
    let [sz, cz] = trig(z);
    let [sy, cy] = trig(y);
    let [sx, cx] = trig(x);
    let m = scale >> 1;
    let (right, forward) = (mul(m, cz), mul(m, sz));
    // Compose yaw, pitch and roll, truncating at each rotation.
    let row = |a, b| {
        [
            mul(forward, a) + mul(mul(right, b), sy),
            mul(right, a) - mul(mul(forward, b), sy),
            -mul(mul(m, b), cy),
        ]
    };
    let first = [mul(right, cy), -mul(forward, cy), mul(m, sy)];
    let mut last = row(sx, 0);
    last[0] -= mul(mul(right, cx), sy);
    last[1] += mul(mul(forward, cx), sy);
    last[2] = mul(mul(m, cx), cy);
    [first, row(cx, sx), last].map(|v| v.map(|n| n as i16))
}

pub(super) fn transform(matrix: Matrix, point: Vector, transpose: bool) -> Vector {
    std::array::from_fn(|i| {
        point
            .iter()
            .enumerate()
            .map(|(j, &p)| {
                let coefficient = if transpose {
                    matrix[j][i]
                } else {
                    matrix[i][j]
                };
                mul(p, i64::from(coefficient))
            })
            .sum()
    })
}

pub(super) fn gyrate([z, x, y]: Vector, [up, forward, left]: Vector) -> Vector {
    let [sy, cy] = trig(y);
    let [sx, cx] = trig(x);
    let yaw = Scale::product(up * cy - forward * sy).divide(cx).scaled(0);
    // Normalize the sine separately to preserve precision near level flight.
    let sine = Scale::integer(sx);
    let tilt = Scale::product(up * cy + forward * sy);
    let tangent = sine.divide(cx);
    let roll = Scale {
        mantissa: -mul(tilt.mantissa, tangent.mantissa),
        exponent: tilt.exponent + tangent.exponent,
    }
    .scaled(0);
    [z + yaw, x + mul(up, sy) + mul(forward, cy), y + left + roll]
}
