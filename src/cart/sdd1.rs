//! S-DD1 adaptive bit prediction and interleaved Golomb runs. Each DMA starts
//! with fresh contexts. Only the eight board registers survive a transfer.

#[cfg(test)]
mod tests;

pub(super) const RESET: [u8; 8] = [0, 0, 0, 0, 0, 1, 2, 3];

/// A context learns quickly until the first prediction error, then tracks
/// confidence in smaller steps. The run order is shared by many contexts.
#[derive(Clone, Copy, Default)]
enum Confidence {
    #[default]
    Initial,
    Learning(u8),
    Tracking(u8),
}

impl Confidence {
    fn order(self) -> u8 {
        match self {
            Self::Initial => 0,
            Self::Learning(order) => order,
            Self::Tracking(level @ 1..=16) => (level - 1) / 4,
            Self::Tracking(level) => 4 + (level - 17) / 2,
        }
    }

    fn advance(self, miss: bool) -> Self {
        match self {
            Self::Initial => Self::Learning(0),
            Self::Learning(order) if miss => Self::Tracking(match order {
                0..=2 => 1 << order,
                3..=5 => 4 * (order - 1),
                6 => 18,
                _ => 22,
            }),
            Self::Learning(7) => Self::Tracking(24),
            Self::Learning(order) => Self::Learning(order + 1),
            Self::Tracking(level) if miss => Self::Tracking((level - 1).max(1)),
            Self::Tracking(level) => Self::Tracking((level + 1).min(24)),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Context {
    confidence: Confidence,
    prediction: u8,
}

#[derive(Clone, Copy, Default)]
struct Run {
    remaining: u8,
    ends_in_miss: bool,
}

struct Input {
    bit: usize,
}

impl Input {
    fn take(&mut self, rom: &[u8]) -> u8 {
        let byte = rom.get(self.bit / 8).copied().unwrap_or(0);
        let shift = 7 - self.bit % 8;
        self.bit += 1;
        (byte >> shift) & 1
    }

    fn run(&mut self, rom: &[u8], order: u8) -> Run {
        // A zero prefix denotes a full run of predictions. A one prefix
        // shortens it by a little-endian suffix and ends it with a miss.
        let ends_in_miss = self.take(rom) != 0;
        let mut remaining = 1 << order;
        if ends_in_miss {
            for bit in 0..order {
                remaining -= self.take(rom) << bit;
            }
        }
        Run {
            remaining,
            ends_in_miss,
        }
    }
}

pub(crate) struct Decoder {
    input: Input,
    runs: [Run; 8],
    contexts: [Context; 32],
    history: [u16; 8],
    history_mask: u16,
    layout: u8,
    second: u8,
}

impl Decoder {
    pub(super) fn new(rom: &[u8], start: usize) -> Self {
        let header = rom.get(start).copied().unwrap_or(0);
        Self {
            input: Input { bit: start * 8 + 4 },
            runs: [Run::default(); 8],
            contexts: [Context::default(); 32],
            history: [0; 8],
            history_mask: match (header >> 4) & 3 {
                0 => 0x1c1,
                1 => 0x181,
                2 => 0xc1,
                _ => 0x183,
            },
            layout: header >> 6,
            second: 0,
        }
    }

    fn pixel(&mut self, rom: &[u8], plane: usize) -> u8 {
        // The index combines plane parity with nearby bits on this row
        // and the preceding one. History is independent for each plane.
        let history = &mut self.history[plane];
        let taps = *history & self.history_mask;
        let index = ((plane & 1) << 4) | usize::from((taps >> 5) | (taps & 3));
        let context = &mut self.contexts[index];
        let order = context.confidence.order();
        let run = &mut self.runs[usize::from(order)];
        if run.remaining == 0 {
            *run = self.input.run(rom, order);
        }
        run.remaining -= 1;
        let miss = run.remaining == 0 && run.ends_in_miss;
        let bit = context.prediction ^ u8::from(miss);
        if run.remaining == 0 {
            if miss
                && matches!(
                    context.confidence,
                    Confidence::Initial | Confidence::Tracking(1)
                )
            {
                context.prediction ^= 1;
            }
            context.confidence = context.confidence.advance(miss);
        }
        *history = (*history << 1) | u16::from(bit);
        bit
    }

    pub(crate) fn byte(&mut self, rom: &[u8], index: usize) -> u8 {
        if self.layout == 3 {
            // Packed output: one bit from each plane, least significant first.
            return (0..8).fold(0, |byte, p| byte | (self.pixel(rom, p) << p));
        }
        if index & 1 != 0 {
            return self.second;
        }
        // Tile data is coded in pixel order but stored as pairs of rows.
        let plane = match self.layout {
            1 => (index / 16 % 4) * 2,
            2 => (index / 16 % 2) * 2,
            _ => 0,
        };
        let mut first = 0;
        for _ in 0..8 {
            first = (first << 1) | self.pixel(rom, plane);
            self.second = (self.second << 1) | self.pixel(rom, plane + 1);
        }
        first
    }
}
