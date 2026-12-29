//! Binary range decoder. See Martin Korth's Fullsnes, SPC7110 Decompression
//! Algorithm. A context learns the probability of an exception and which
//! symbol is exceptional. A symbol can be an XOR residual or a palette rank.

#[derive(Clone, Default, PartialEq)]
pub(super) struct Decoder {
    depth: u8,
    source_bit: u64,
    width: u16,
    code: u16,
    models: [u8; 32],
    inverted: u32,
    history: u64,
    palette: [u8; 16],
    tile: [u8; 32],
    cursor: u8,
}
crate::state::record!(Decoder {
    depth,
    source_bit,
    width,
    code,
    models,
    inverted,
    history,
    palette,
    tile,
    cursor
});

impl Decoder {
    pub(super) fn start(data: &[u8], mode: u8, start: u32, skip: u16) -> Self {
        if mode > 2 {
            return Self::default();
        }
        let mut d = Self {
            depth: 1 << mode,
            source_bit: (u64::from(start) + 1) * 8,
            width: 256,
            code: u16::from(data[start as usize % data.len()]),
            palette: std::array::from_fn(|i| i as u8),
            ..Self::default()
        };
        for _ in 0..(u32::from(skip) << mode) {
            d.next(data);
        }
        d
    }

    pub(super) fn valid(&self) -> bool {
        if self.depth == 0 {
            return *self == Self::default();
        }
        matches!(self.depth, 1 | 2 | 4)
            && (128..=256).contains(&self.width)
            && self.code < self.width
            && self.cursor < self.depth * 8
            && self.models.iter().all(|&m| m < 53)
            && self.palette.iter().all(|&c| c < 16)
            && self.palette.iter().fold(0u16, |bits, c| bits | 1 << c) == u16::MAX
    }

    pub(super) fn next(&mut self, data: &[u8]) -> u8 {
        if self.depth == 0 {
            return 0;
        }
        if self.cursor == 0 {
            if self.depth == 1 {
                self.text(data);
            } else {
                self.graphics(data);
            }
        }
        let byte = self.tile[usize::from(self.cursor)];
        self.cursor = (self.cursor + 1) % (8 * self.depth);
        byte
    }

    fn symbol(&mut self, data: &[u8], context: usize) -> usize {
        let model = &mut self.models[context];
        let rare = WEIGHTS[usize::from(*model)];
        let split = self.width - rare;
        let exception = self.code >= split;
        let bit = exception ^ (self.inverted & (1 << context) != 0);
        if exception {
            self.code -= split;
            self.width = rare;
            if rare > 80 {
                self.inverted ^= 1 << context;
            }
            *model = surprise(*model);
        } else {
            self.width = split;
            if split < 128 {
                *model = reinforce(*model);
            }
        }
        // Keep the interval half-open; a full interval has width 256.
        while self.width < 128 {
            let byte = data[(self.source_bit / 8) as usize % data.len()];
            let incoming = (byte >> (7 - self.source_bit % 8)) & 1;
            self.code = self.code * 2 + u16::from(incoming);
            self.width *= 2;
            self.source_bit = self.source_bit.wrapping_add(1);
        }
        usize::from(bit)
    }

    fn text(&mut self, data: &[u8]) {
        // Two independent four-decision trees. Their residual byte predicts
        // against the byte at the same position in the previous word.
        for i in 0..8 {
            let mut residual = 0;
            for base in [0, 15] {
                let mut node = 1;
                while node < 16 {
                    node = node * 2 + self.symbol(data, base + node - 1);
                }
                residual = residual << 4 | (node as u8 & 15);
            }
            self.tile[i] = residual ^ (self.history >> 8) as u8;
            self.history = self.history << 8 | u64::from(self.tile[i]);
        }
    }

    fn graphics(&mut self, data: &[u8]) {
        self.tile.fill(0);
        // Most significant color bit first, in two-plane groups.
        for row in 0..8 {
            for _ in 0..8 {
                let pixel = self.pixel(data);
                for plane in 0..usize::from(self.depth) {
                    let slot = 2 * row + plane % 2 + 16 * (plane / 2);
                    self.tile[slot] = self.tile[slot] << 1
                        | ((pixel >> (usize::from(self.depth) - 1 - plane)) & 1);
                }
            }
        }
    }

    fn pixel(&mut self, data: &[u8]) -> u8 {
        let depth = self.depth;
        let back = |distance| ((self.history >> (distance * depth)) as u8) & ((1 << depth) - 1);
        // 2bpp predicts from two columns back, 4bpp from the previous
        // pixel. The other neighbours are above and diagonally above-left.
        let a = back(if depth == 2 { 1 } else { 0 });
        let b = back(7);
        let c = back(8);
        let shape = match (a == b, b == c, a == c) {
            (true, true, _) => 0,
            (true, _, _) => 1,
            (_, true, _) => 2,
            (_, _, true) => 3,
            _ => 4,
        };
        let rank = if depth == 2 {
            let high = self.symbol(data, shape);
            high * 2 + self.symbol(data, 5 + 2 * shape + high)
        } else {
            let high = self.symbol(data, 0);
            let pair = 2 * high + self.symbol(data, 1 + high);
            // Exceptional prefixes share contexts across neighbour shapes.
            let (third, last) = match pair {
                0 => (3 + shape, 15 + 2 * shape),
                1 => (8 + shape, 25),
                _ => (11 + pair, 23 + 2 * pair),
            };
            let low = self.symbol(data, third);
            pair * 4 + low * 2 + self.symbol(data, last + low)
        };
        // Global recency follows a. For this pixel, distinct neighbours
        // precede the rest of the palette in prediction order.
        promote(&mut self.palette, a);
        let mut local = self.palette;
        for color in [c, b, a] {
            promote(&mut local, color);
        }
        let pixel = local[rank];
        self.history = (self.history << depth) | u64::from(pixel);
        pixel
    }
}

fn promote(palette: &mut [u8; 16], color: u8) {
    if let Some(pos) = palette.iter().position(|&n| n == color) {
        palette[..=pos].rotate_right(1);
    }
}

// The documented probability levels form five decay runs. Generate their
// quantized widths with integer recurrences fitted to the Fullsnes levels;
// the slow middle run has repeated bins at small widths. No chip ROM needed.
const WEIGHTS: [u16; 53] = {
    let mut weights = [0; 53];
    let mut n = 0;
    let mut p = 0u16;
    while n < 53 {
        p = match n {
            0 | 6 | 19 => 90,
            1 => 37,
            2..=5 => (5 * p + 3) / 11,
            7 | 8 => 7 * p / 10,
            9..=18 => (5 * p + 4) / 7,
            23 | 26 => (27 * p + 29) / 34 + 1,
            20..=32 => (27 * p + 29) / 34,
            35 => p,
            33..=38 => (2 * p).div_ceil(3),
            39 => 88,
            40..=46 => (6 * p + 13) / 7,
            47 => 86,
            49 => 71,
            _ => (9 * p + 16) / 10,
        };
        weights[n] = p;
        n += 1;
    }
    weights
};

fn reinforce(level: u8) -> u8 {
    match level {
        5 | 18 | 38 => 5,
        46 => 24,
        52 => 43,
        _ => level + 1,
    }
}

fn surprise(level: u8) -> u8 {
    match level {
        0 | 6 | 19 => level + 1,
        1..=4 => 2 * level + 4,
        5 => 15,
        7..=18 => (3 * level).div_ceil(2) + 8 + u8::from(level == 8),
        20 | 21 => level + 19,
        22 => 42,
        23..=25 => level + 21,
        26 | 27 | 34 => level - 1,
        28..=38 => level - 2,
        39 | 47 => level,
        40..=44 => level + 7,
        _ => level - 1,
    }
}
