//! Ground-plane perspective. The longitudinal camera axis points back
//! towards the eye. Raster and targeting share the same ray/plane scale.

use super::math::{Scale, Vector, exponent, mul, shift, trig, word};

#[derive(Clone, Default)]
pub(super) struct Camera {
    eye: [i16; 3],
    centre: [i16; 2],
    focal: i16,
    azimuth: i16,
    zenith: i16,
    clipped: i16,
    raster_cos: i16,
}

crate::state::record!(Camera {
    eye,
    centre,
    focal,
    azimuth,
    zenith,
    clipped,
    raster_cos
});

impl Camera {
    fn axes(&self) -> [Vector; 3] {
        let [s, c] = trig(i64::from(self.azimuth));
        let [pitch, level] = trig(i64::from(self.zenith));
        // Every component is a product, with 32767 standing in for one.
        [
            [mul(c, 32767), mul(s, 32767), 0],
            [mul(-s, level), mul(c, level), mul(-pitch, 32767)],
            [mul(-s, pitch), mul(c, pitch), mul(level, 32767)],
        ]
    }

    pub(super) fn configure(&mut self, params: [i16; 7]) -> [i64; 4] {
        let [x, y, z, distance, focal, azimuth, zenith] = params;
        self.focal = focal;
        self.azimuth = azimuth;
        self.zenith = zenith;
        let normal = self.axes()[2];
        self.eye = std::array::from_fn(|i| {
            (i64::from([x, y, z][i]) + mul(i64::from(distance), normal[i])) as i16
        });
        // Limit the ground ray to about 80 degrees from vertical to keep
        // its intersection finite; excess tilt moves the viewport instead.
        let height = Scale::integer(i64::from(self.eye[2]));
        // The usable cone narrows with height by 16/5 of an angle unit per
        // octave; two of the steps round up.
        let octaves = -height.exponent;
        let limit = 14516 + octaves * 16 / 5 + i64::from(matches!(octaves, 3 | 8));
        let limit = limit as i16;
        self.clipped = zenith.clamp(1 - limit, limit);
        let [s, c] = trig(i64::from(azimuth));
        let [pitch, level] = trig(i64::from(self.clipped));
        let ground = mul(height.divide(level).scaled(15), pitch);
        let cx = word(i64::from(self.eye[0]) + mul(ground, s));
        let cy = word(i64::from(self.eye[1]) - mul(ground, c));
        self.centre = [cx as i16, cy as i16];
        let (shift, stretch) = if self.clipped == zenith {
            (0, 0)
        } else {
            let excess =
                i64::from(zenith.max(-32767)) + i64::from(if zenith < 0 { limit } else { -limit });
            viewport(excess)
        };
        let shift = -mul(i64::from(focal), shift);
        self.raster_cos = (level + mul(level, stretch)) as i16;
        let mut horizon =
            Scale::integer(mul(i64::from(focal), i64::from(self.raster_cos))).divide(pitch);
        horizon.mantissa = -horizon.mantissa;
        [shift, horizon.scaled(15).max(-32767), cx, cy]
    }

    fn scale(&self, line: i64, unit: i64) -> [i64; 2] {
        let level = i64::from(self.raster_cos);
        let pitch = trig(i64::from(self.zenith))[0];
        let depth = word(mul(i64::from(self.focal), level) + mul(line, pitch));
        let scale = Scale::integer(i64::from(self.eye[2])).divide(depth);
        let vertical = if unit == 7 {
            trig(i64::from(self.clipped))[1]
        } else {
            level
        };
        [scale.scaled(unit), scale.divide(vertical).scaled(unit + 15)]
    }

    pub(super) fn raster(&self, line: i16) -> [i64; 4] {
        let [s, c] = trig(i64::from(self.azimuth));
        let [a, b] = self.scale(i64::from(line), 8);
        [mul(a, c), mul(b, -s), mul(a, s), mul(b, c)]
    }

    pub(super) fn target(&self, h: i64, v: i64) -> [i64; 2] {
        let [s, c] = trig(i64::from(self.azimuth));
        let [a, b] = self.scale(v, 7);
        let u = mul(a, word(h << 8));
        let w = mul(b, word(v << 8));
        [
            i64::from(self.centre[0]) + mul(u, c) + mul(w, -s),
            i64::from(self.centre[1]) - mul(u, s) + mul(w, c),
        ]
    }

    pub(super) fn project(&self, point: Vector) -> Vector {
        let [horizontal, vertical, normal] = self.axes();
        // Measure positions from the screen centre. Normalize the full
        // vector together, reserving a guard bit for the dot products.
        let focal = i64::from(self.focal);
        let relative: Vector = std::array::from_fn(|i| {
            let screen = word(i64::from(self.eye[i]) - mul(focal, normal[i]));
            point[i] - screen
        });
        let bits = 1 + relative.map(exponent).into_iter().max().unwrap_or(0);
        let direction = relative.map(|n| Scale::integer(n).aligned(bits));
        let dot = |axis: Vector| -> i64 { (0..3).map(|i| mul(direction[i], axis[i])).sum() };
        let depth = (focal & 65535) + rescale(word(-dot(normal)), bits);
        let scale = Scale::integer(focal).divide(depth);
        let project = |axis| {
            let component = mul(word(dot(axis)), scale.mantissa);
            match scale.exponent + 15 + bits {
                0 => component,
                bits => rescale(component, bits).clamp(-32767, 32767),
            }
        };
        [project(horizontal), project(vertical), scale.scaled(8)]
    }
}

/// Shift a dot product out of its guard bit. Underflow clears a small
/// negative result rather than sign-extending it to -1.
fn rescale(n: i64, bits: i64) -> i64 {
    if bits < 0 && shift(n, bits + 1) == -1 {
        0
    } else {
        shift(n, bits)
    }
}

/// Tangent and secant - 1 of the tilt past the clip limit, negated so the
/// viewport shift rounds away from it. Both are Taylor series in quarter
/// angle units, where one is pi/4: x + x^3/3 and x^2/2 + 5x^4/24.
fn viewport(excess: i64) -> (i64, i64) {
    let excess = if excess < 0 { excess } else { excess - 1 };
    let x = word(!(excess << 2));
    let square = mul(x, x);
    (
        mul(25736 + mul(mul(x, 5292), x), x),
        mul(10106 + mul(square, 2598), square),
    )
}
