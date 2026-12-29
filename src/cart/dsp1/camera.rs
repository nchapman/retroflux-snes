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
        [
            [c, s, 0],
            [mul(-s, level), mul(c, level), -pitch],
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
        // For larger heights the usable cone narrows by roughly 0.018
        // degrees per octave. Approximate the boundary linearly.
        let limit = 14516 - (height.exponent * 16 / 5) as i16;
        self.clipped = zenith.clamp(1 - limit, limit);
        let [s, c] = trig(i64::from(azimuth));
        let [pitch, level] = trig(i64::from(self.clipped));
        let ground = mul(height.divide(level).scaled(15), pitch);
        let cx = word(i64::from(self.eye[0]) + mul(ground, s));
        let cy = word(i64::from(self.eye[1]) - mul(ground, c));
        self.centre = [cx as i16, cy as i16];
        // Small-angle tan and secant corrections for the clipped viewport.
        let tilt = (i64::from(zenith - self.clipped) * 205887) >> 16;
        let square = mul(tilt, tilt);
        let shift = -mul(i64::from(focal), -tilt - mul(tilt, square) / 3);
        self.raster_cos = (level + mul(level, square / 2)) as i16;
        let mut horizon =
            Scale::integer(mul(i64::from(focal), i64::from(self.raster_cos))).divide(pitch);
        horizon.mantissa = -horizon.mantissa;
        let horizon = horizon.scaled(15);
        [shift, horizon, cx, cy]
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
        let direction = relative.map(|n| shift(n, -bits));
        let dot = |axis: Vector| -> i64 { (0..3).map(|i| mul(direction[i], axis[i])).sum() };
        let depth = (focal & 65535) + shift(word(-dot(normal)), bits);
        let scale = Scale::integer(focal).divide(depth);
        let project = |axis| {
            let component = mul(word(dot(axis)), scale.mantissa);
            let shift_bits = scale.exponent + 15 + bits;
            // Guard-bit underflow clears the result rather than sign-extending -1.
            if shift_bits < 0 && shift(component, shift_bits + 1) == -1 {
                0
            } else {
                shift(component, shift_bits).clamp(-32767, 32767)
            }
        };
        [
            project(horizontal.map(|n| mul(n, 32767))),
            project(vertical),
            scale.scaled(8),
        ]
    }
}
