//! S-DD1 adaptive bit prediction and interleaved Golomb runs. Each DMA starts
//! with fresh contexts. Only the eight board registers survive a transfer.

#[cfg(test)]
mod tests;

pub(super) const RESET: [u8; 8] = [0, 0, 0, 0, 0, 1, 2, 3];

/// A context learns quickly until the first prediction error, then tracks
/// confidence in smaller steps. The run order is shared by many contexts.
#[derive(Clone, Copy)]
enum Confidence {
    Initial,
    Learning(u8),
    Tracking(u8),
}

impl Confidence {
    const COUNT: usize = 33;

    const fn index(self) -> u8 {
        match self {
            Self::Initial => 0,
            Self::Learning(order) => 1 + order,
            Self::Tracking(level) => 8 + level,
        }
    }

    const fn from_index(index: u8) -> Self {
        match index {
            0 => Self::Initial,
            1..=8 => Self::Learning(index - 1),
            _ => Self::Tracking(index - 8),
        }
    }

    const fn order(self) -> u8 {
        match self {
            Self::Initial => 0,
            Self::Learning(order) => order,
            Self::Tracking(level @ 1..=16) => (level - 1) / 4,
            Self::Tracking(level) => 4 + (level - 17) / 2,
        }
    }

    const fn advance(self, miss: bool) -> Self {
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
            Self::Tracking(1) if miss => self,
            Self::Tracking(level) if miss => Self::Tracking(level - 1),
            Self::Tracking(24) => self,
            Self::Tracking(level) => Self::Tracking(level + 1),
        }
    }
}

/// `Confidence` by index, resolved once for the per-pixel loop.
#[derive(Clone, Copy)]
struct State {
    order: u8,
    hit: u8,
    miss: u8,
    /// Whether a miss also flips the prediction.
    flips: bool,
}

static STATES: [State; Confidence::COUNT] = {
    let mut states = [State {
        order: 0,
        hit: 0,
        miss: 0,
        flips: false,
    }; Confidence::COUNT];
    let mut i = 0;
    while i < states.len() {
        let state = Confidence::from_index(i as u8);
        states[i] = State {
            order: state.order(),
            hit: state.advance(false).index(),
            miss: state.advance(true).index(),
            flips: matches!(state, Confidence::Initial | Confidence::Tracking(1)),
        };
        i += 1;
    }
    states
};

#[derive(Clone, Copy, Default)]
struct Context {
    /// Index into `STATES`.
    state: u8,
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
    fn run(&mut self, rom: &[u8], order: u8) -> Run {
        // A zero prefix denotes a full run of predictions. A one prefix
        // shortens it by a little-endian suffix and ends it with a miss.
        let at = self.bit / 8;
        let bytes = [at, at + 1].map(|at| rom.get(at).copied().unwrap_or(0));
        let code = u16::from_be_bytes(bytes) << (self.bit % 8);
        let ends_in_miss = code & 0x8000 != 0;
        let mut remaining = 1 << order;
        self.bit += 1;
        if ends_in_miss {
            // The first suffix bit is the least significant.
            let suffix = ((code >> 7) as u8).reverse_bits();
            remaining -= suffix & (remaining - 1);
            self.bit += usize::from(order);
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

    #[inline(always)]
    fn pixel(&mut self, rom: &[u8], plane: usize) -> u8 {
        // The index combines plane parity with nearby bits on this row
        // and the preceding one. History is independent for each plane.
        let history = &mut self.history[plane];
        let taps = *history & self.history_mask;
        let index = ((plane & 1) << 4) | usize::from((taps >> 5) | (taps & 3));
        let context = &mut self.contexts[index];
        let state = STATES[usize::from(context.state)];
        let run = &mut self.runs[usize::from(state.order)];
        if run.remaining == 0 {
            *run = self.input.run(rom, state.order);
        }
        run.remaining -= 1;
        let mut bit = context.prediction;
        if run.remaining == 0 {
            if run.ends_in_miss {
                bit ^= 1;
                context.prediction ^= u8::from(state.flips);
                context.state = state.miss;
            } else {
                context.state = state.hit;
            }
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
