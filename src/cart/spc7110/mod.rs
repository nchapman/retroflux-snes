//! SPC7110 HiROM board. The first MiB is the program chip; all directory,
//! compressed-stream and direct-read addresses are relative to the data chip.
//! [Port descriptions](https://problemkaputt.de/fullsnes.htm#snescartspc7110memoryandiomap)

mod decode;
mod rtc;
#[cfg(test)]
mod tests;

use decode::Decoder;
use rtc::Serial;

const MIB: usize = 1 << 20;

#[derive(Clone)]
pub(crate) struct Spc7110 {
    regs: [u8; 0x43],
    pointer_mask: u8,
    adjust_mask: u8,
    decoder: Decoder,
    serial: Serial,
    pub(super) rtc: Option<[u8; 20]>,
    expanded: bool,
}
crate::state::record!(Spc7110 {
    regs, pointer_mask, adjust_mask, decoder, serial
} skip { rtc, expanded });

impl Spc7110 {
    pub(super) fn new(clock: bool, expanded: bool) -> Self {
        let mut regs = [0; 0x43];
        regs[0x32] = 1;
        regs[0x33] = 2;
        Self {
            regs,
            pointer_mask: 0,
            adjust_mask: 0,
            decoder: Decoder::default(),
            serial: Serial::default(),
            rtc: clock.then(rtc::initial),
            expanded,
        }
    }

    pub(super) fn reset(&mut self) {
        let storage = self.rtc;
        let frames = self.serial.frames;
        *self = Self::new(storage.is_some(), self.expanded);
        self.rtc = storage;
        self.serial.frames = frames;
    }

    pub(super) fn valid(&self) -> bool {
        self.pointer_mask < 8
            && self.adjust_mask < 4
            && self.decoder.valid()
            && self.serial.valid()
            && [0x0c, 0x2f, 0x42]
                .iter()
                .all(|&i| matches!(self.regs[i], 0 | 0x80))
    }

    pub(super) fn map(&self, address: u32, size: usize) -> Option<usize> {
        let offset = address as usize & (MIB - 1);
        match address >> 20 {
            0 | 8 | 12 => Some(offset),
            4 if self.expanded => Some(6 * MIB + offset),
            group @ 13..=15 => {
                let page = usize::from(self.regs[0x31 + (group - 13) as usize] & 7);
                // Only the starting page is reduced to a data ROM address.
                // Unpopulated bytes of a short page read as zero.
                Some(MIB + (page * MIB) % (size - MIB) + offset)
            }
            _ => None,
        }
    }

    fn word(&self, port: usize) -> u16 {
        u16::from_le_bytes([self.regs[port], self.regs[port + 1]])
    }

    fn address(&self, port: usize) -> u32 {
        u32::from(self.word(port)) | u32::from(self.regs[port + 2]) << 16
    }

    pub(super) fn read(&mut self, port: u16, data: &[u8], open: u8) -> u8 {
        let i = usize::from(port & 255);
        match i {
            0 => {
                let remaining = self.word(9).wrapping_sub(1);
                self.regs[9..11].copy_from_slice(&remaining.to_le_bytes());
                self.decoder.next(data)
            }
            0x0c | 0x2f | 0x42 => std::mem::take(&mut self.regs[i]),
            0x10 | 0x1a => self.direct(data, i == 0x1a),
            0x41 => self.clock_read(),
            1..=11 | 0x11..=0x18 | 0x20..=0x2e | 0x30..=0x34 | 0x40 => self.regs[i],
            _ => open,
        }
    }

    pub(super) fn write(&mut self, port: u16, value: u8, data: &[u8]) {
        let i = usize::from(port & 255);
        // On the pinned core $4830 latches but both SRAM windows remain
        // writable even with bit 7 clear (separate read and write maps).
        match i {
            0x18 if self.pointer_mask != 7 => return,
            1..=11 | 0x11..=0x18 | 0x20..=0x27 | 0x2e | 0x30..=0x34 | 0x40..=0x41 => {
                self.regs[i] = value
            }
            _ => return,
        }
        match i {
            6 => {
                let entry = self.address(1) as usize + 4 * usize::from(self.regs[4]);
                let [mode, b, h, l] = std::array::from_fn(|n| data[(entry + n) % data.len()]);
                self.decoder =
                    Decoder::start(data, mode, u32::from_be_bytes([0, b, h, l]), self.word(5));
                self.regs[12] = 128;
            }
            0x11..=0x13 => self.pointer_mask |= 1 << (i - 0x11),
            0x14..=0x15 => self.adjust_write(i),
            0x18 => self.adjust_mask = 0,
            0x25 | 0x27 => self.calculate(i == 0x27),
            0x2e => self.regs[0x20..0x2e].fill(0),
            0x40 => self.select_clock(value),
            0x41 => self.clock_write(value),
            _ => (),
        }
    }

    fn calculate(&mut self, divide: bool) {
        let signed = self.regs[0x2e] & 1 != 0;
        let operand = |i| extend(self.word(i), signed);
        let result = if divide {
            let raw = self.address(0x20) | (u32::from(self.regs[0x23]) << 24);
            let dividend = if signed {
                i64::from(raw as i32)
            } else {
                i64::from(raw)
            };
            let divisor = i64::from(operand(0x26));
            let rem = dividend.checked_rem(divisor).unwrap_or(dividend) as u16;
            self.regs[0x2c..0x2e].copy_from_slice(&rem.to_le_bytes());
            dividend.checked_div(divisor).unwrap_or(0) as u32
        } else {
            operand(0x20).wrapping_mul(operand(0x24)) as u32
        };
        self.regs[0x28..0x2c].copy_from_slice(&result.to_le_bytes());
        self.regs[0x2f] = 128;
    }

    fn advance(&mut self, delta: i32, adjust: bool) {
        if adjust {
            let next = self.word(0x14).wrapping_add(delta as u16);
            self.regs[0x14..0x16].copy_from_slice(&next.to_le_bytes());
        } else {
            let next = self.address(0x11).wrapping_add_signed(delta);
            self.regs[0x11..0x14].copy_from_slice(&next.to_le_bytes()[..3]);
        }
    }

    fn adjust_write(&mut self, i: usize) {
        self.adjust_mask |= 1 << (i - 0x14);
        let mode = self.regs[0x18];
        if self.adjust_mask != 3 || mode & 0x12 != 2 {
            return;
        }
        let signed = mode & 8 != 0;
        let delta = match mode & 0x60 {
            0x20 if signed => i32::from(self.regs[0x14] as i8),
            0x20 => i32::from(self.regs[0x14]),
            0x40 => extend(self.word(0x14), signed),
            _ => return,
        };
        self.advance(delta, false);
    }

    fn direct(&mut self, data: &[u8], secondary: bool) -> u8 {
        if self.pointer_mask != 7 {
            return 0;
        }
        let mode = self.regs[0x18];
        let base = self.address(0x11);
        let adjust = extend(self.word(0x14), mode & 8 != 0);
        let indexed = secondary || mode & 2 != 0;
        let addr = if indexed {
            base.wrapping_add_signed(adjust)
        } else {
            base
        };
        let update_adjust = mode & 16 != 0;
        if secondary {
            if mode & 0x60 == 0x60 {
                self.advance(adjust, update_adjust);
            }
        } else if indexed {
            self.advance(1, true);
        } else {
            let step = if mode & 1 != 0 {
                extend(self.word(0x16), mode & 4 != 0)
            } else {
                1
            };
            self.advance(step, update_adjust);
        }
        data[addr as usize % data.len()]
    }
}

fn extend(word: u16, signed: bool) -> i32 {
    if signed {
        i32::from(word as i16)
    } else {
        i32::from(word)
    }
}
