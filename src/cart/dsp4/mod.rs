//! DSP-4 word protocol. Commands and continuation packets share one byte
//! port. A write while a reply is pending consumes a byte instead of adding
//! to the next packet. Raster replies wrap in a 512-byte buffer.
//!
//! Road and polygon commands stay active between projection depths. Sprite
//! commands alternate object headers and tile lists. Both streams use
//! $8000 to terminate; the host can pause even between bytes of that word.

mod geometry;
mod sprites;
#[cfg(test)]
mod tests;

use geometry::{Road, Windows};
use sprites::Sprites;

const END: i16 = i16::MIN;
const ROAD_FORK: i16 = 0x8001_u16 as i16;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Command,
    Arguments,
    Depth,
    Curve,
    Fork,
    Branch,
    Light,
    Edges,
    Object,
    Vehicle,
    VehicleTile,
    Scenery,
    Tile,
    Offset,
}
crate::state::tags!(Phase {
    Command=0, Arguments=1, Depth=2, Curve=3, Fork=4, Branch=5, Light=6, Edges=7,
    Object=8, Vehicle=9, VehicleTile=10, Scenery=11, Tile=12, Offset=13
});

#[derive(Clone)]
pub(crate) struct Dsp4 {
    phase: Phase,
    op: i16,
    used: u8,
    packet: [i16; 45],
    reply: Reply,
    road: Road,
    windows: Windows,
    sprites: Sprites,
}
crate::state::record!(Dsp4 {
    phase,
    op,
    used,
    packet,
    reply,
    road,
    windows,
    sprites
});

#[derive(Clone)]
struct Reply {
    bytes: [u8; 512],
    next: u32,
    end: u32,
}
crate::state::record!(Reply { bytes, next, end });

impl Reply {
    fn byte(&mut self, value: u8) {
        self.bytes[self.end as usize % self.bytes.len()] = value;
        self.end += 1;
    }

    fn word(&mut self, value: i16) {
        for byte in value.to_le_bytes() {
            self.byte(byte);
        }
    }
}

impl Default for Dsp4 {
    fn default() -> Self {
        Self {
            phase: Phase::Command,
            op: 0,
            used: 0,
            packet: [0; 45],
            reply: Reply {
                bytes: [0; 512],
                next: 0,
                end: 0,
            },
            road: Road::default(),
            windows: Windows::default(),
            sprites: Sprites::default(),
        }
    }
}

impl Dsp4 {
    fn words(&self) -> u8 {
        use Phase::*;
        match self.phase {
            Command | Depth | Tile => 1,
            Arguments => match self.op {
                0 => 2,
                1 => 22,
                7 => 17,
                8 => 45,
                9 => 7,
                10 | 11 => 3,
                13 => 21,
                15 => 23,
                16 => 18,
                17 => 4,
                _ => 0,
            },
            Curve | Fork => 3,
            Branch | Scenery => 5,
            Light | Object | VehicleTile | Offset => 2,
            Edges => 8,
            Vehicle => 7,
        }
    }

    pub(super) fn valid(&self) -> bool {
        use Phase::*;
        let compatible = match self.phase {
            Command | Arguments => true,
            Depth => matches!(self.op, 1 | 7 | 8 | 13 | 15 | 16),
            Curve => matches!(self.op, 1 | 13 | 15),
            Fork => matches!(self.op, 1 | 15),
            Branch => matches!(self.op, 7 | 16),
            Light => matches!(self.op, 15 | 16) && self.road.lighting(),
            Edges => self.op == 8,
            _ => self.op == 9,
        };
        compatible
            && self.used < 2 * self.words()
            && (self.used.is_multiple_of(2) || self.packet[usize::from(self.used/2)] as u16 <= 255)
            && self.reply.next <= self.reply.end
            // Two polygons, each with a count and four bytes per line.
            && self.reply.end <= 4 + 8 * i16::MAX as u32
            && self.reply.end.is_multiple_of(2)
            && (self.used == 0 || self.reply.next == self.reply.end)
            && self.sprites.valid()
    }

    pub(super) fn read(&mut self) -> u8 {
        let r = &mut self.reply;
        if r.next == r.end {
            return 0xff;
        }
        let value = r.bytes[r.next as usize % r.bytes.len()];
        r.next += 1;
        value
    }

    pub(super) fn write(&mut self, byte: u8) {
        if self.reply.next < self.reply.end {
            self.reply.next += 1;
            return;
        }
        let slot = &mut self.packet[usize::from(self.used / 2)];
        if self.used.is_multiple_of(2) {
            *slot = i16::from(byte);
        } else {
            *slot |= i16::from(byte) << 8;
        }
        self.used += 1;
        if self.used != self.words() * 2 {
            return;
        }
        self.used = 0;
        self.reply.next = 0;
        self.reply.end = 0;
        if self.phase == Phase::Command {
            self.op = self.packet[0];
            self.phase = Phase::Arguments;
            if self.words() != 0 {
                return;
            }
        }
        self.phase = self.execute();
    }

    fn execute(&mut self) -> Phase {
        use Phase::*;
        let p = &self.packet;
        let out = &mut self.reply;
        if self.phase == Depth {
            return match (self.op, p[0]) {
                (op, END) => {
                    if op == 8 {
                        out.word(0);
                    }
                    Command
                }
                (1 | 15, ROAD_FORK) => Fork,
                (8, scale) => {
                    self.windows.scale = scale;
                    Edges
                }
                (op, scale) => {
                    self.road.scale = scale;
                    if matches!(op, 7 | 16) { Branch } else { Curve }
                }
            };
        }
        match self.op {
            0 => {
                let product = (i32::from(p[0]) * i32::from(p[1])) << 1 >> 1;
                out.word(product as i16);
                out.word((product >> 16) as i16);
            }
            1 | 7 | 13 | 15 | 16 => return self.road.process(self.op, self.phase, p, out),
            3 | 5 | 6 | 9 | 11 | 14 => return self.sprites.process(self.op, self.phase, p, out),
            8 => {
                if self.phase == Arguments {
                    self.windows.start(p, out);
                } else {
                    self.windows.draw(p, out);
                }
                return Depth;
            }
            10 => {
                // Expand the high byte first, low nibble first within each byte.
                for shift in [8, 12, 0, 4] {
                    out.word(((p[1] >> shift) << 12 >> 12) * 48);
                }
            }
            17 => {
                let mut packed = 0;
                for (index, &x) in p[..4].iter().enumerate() {
                    let cell = ((i32::from(x) * 341) >> 14) & 15;
                    packed |= (cell as i16) << (4 * index);
                }
                out.word(packed);
            }
            _ => (),
        }
        Command
    }
}

fn project(value: i16, scale: i16) -> i16 {
    ((i32::from(value) * i32::from(scale)) >> 15) as i16
}
