//! SA-1 cartridge ports. Both processors see the same register file, but
//! have different memory windows and independent interrupt acknowledgments.

mod dma;
mod memory;
#[cfg(test)]
mod tests;

use crate::{cart::Cartridge, system::Target};

#[derive(Clone)]
pub(crate) struct Board {
    pub regs: [u8; 512],
    pub iram: [u8; 2048],
    pub reset_pending: bool,
    pub irq: bool,
    /// Extra SA-1 bus clocks from variable-length reads. The scheduler
    /// drains this after port accesses, even if the S-CPU initiated them.
    pub stream_cycles: i32,
    // The reference maps a full 4 KiB page at $3000, not a 2 KiB mirror.
    upper_page: [u8; 2048],
    extra_regs: [u8; 0xc00],
    // Only host linear accesses mirror the save size. The other windows
    // reach volatile storage above it, including the last 4bpp page's
    // 2 KiB overhang. Never snapshot the cartridge's battery bytes here.
    bw_extension: Box<[u8; 0x40800]>,
    mapped: u8,
    operands: [u16; 2],
    bit_position: u8,
    character_block: u8,
    pixels: [u8; 128],
    horizontal: i16,
    vertical: u16,
    timer_match: bool,
}

crate::state::record!(Board {
    regs,
    iram,
    reset_pending,
    irq,
    stream_cycles,
    upper_page,
    extra_regs,
    bw_extension,
    mapped,
    operands,
    bit_position,
    character_block,
    pixels,
    horizontal,
    vertical,
    timer_match
});

impl Default for Board {
    fn default() -> Self {
        let mut regs = [0; 512];
        regs[0] = 0x20;
        regs[0x20..0x24].copy_from_slice(&[0, 1, 2, 3]);
        regs[0x28] = 15;
        Self {
            regs,
            iram: std::array::from_fn(|i| 0x30 + (i >> 8) as u8),
            reset_pending: false,
            irq: false,
            stream_cycles: 0,
            upper_page: std::array::from_fn(|i| 0x38 + (i >> 8) as u8),
            extra_regs: std::array::from_fn(|i| 0x24 + (i >> 8) as u8),
            bw_extension: crate::util::boxed_array(crate::system::SRAM_FILL),
            mapped: 0,
            operands: [0; 2],
            bit_position: 0,
            character_block: 0,
            pixels: [0; 128],
            horizontal: 0,
            vertical: 0,
            timer_match: false,
        }
    }
}

impl Board {
    /// Whether host reads of BW-RAM go through the character converter.
    pub(crate) fn converting(&self) -> bool {
        self.character_block != 0
    }

    fn word(&self, index: usize) -> u16 {
        u16::from_le_bytes([self.regs[index], self.regs[index + 1]])
    }

    fn address(&self, index: usize) -> usize {
        usize::from(self.word(index)) | usize::from(self.regs[index + 2]) << 16
    }

    /// `$2300` and `$2301`: the other processor's message and the requests.
    #[inline]
    fn message_flags(&self, index: usize) -> u8 {
        if index == 0x100 {
            (self.regs[9] & 0x5f) | (self.regs[0x100] & 0xa0)
        } else {
            (self.regs[0] & 15) | (self.regs[0x101] & 0xf0)
        }
    }

    fn read_port(&mut self, index: usize, cart: &Cartridge, internal: bool) -> u8 {
        match index {
            0x100 | 0x101 => self.message_flags(index),
            0x102 => {
                // Reading H low latches both axes into the compare registers.
                self.regs[0x102..0x104].copy_from_slice(&(self.horizontal / 4).to_le_bytes());
                self.regs[0x104..0x106].copy_from_slice(&self.vertical.to_le_bytes());
                self.regs[0x102]
            }
            0x10d if !internal && self.regs[0x58] & 0x80 != 0 => {
                let result = self.regs[index];
                self.load_bits(cart, true);
                result
            }
            0x10e => 0x23,
            _ => self.regs[index],
        }
    }

    fn write_port(&mut self, index: usize, value: u8, cart: &mut Cartridge) {
        if index >= 0x100 {
            return;
        }
        let old = self.regs[index];
        self.regs[index] = value;
        match index {
            0 => {
                if old & 0x20 != 0 && value & 0x80 == 0 {
                    self.reset_pending = true;
                }
                self.request_secondary(value & 0x90);
            }
            1 => self.request_main(self.regs[0x100] & value & !old),
            2 => {
                self.regs[0x100] &= !(value & 0xa0);
                if self.regs[0x100] & 0xa0 == 0 {
                    self.irq = false;
                }
            }
            9 => self.request_main(value & 0x80),
            0xa => self.request_secondary(self.regs[0x101] & value & !old),
            0xb => self.regs[0x101] &= !(value & 0xf0),
            0x11 => {
                self.horizontal = 0;
                self.vertical = 0;
            }
            0x12..=0x15 => {
                let pair = index & !1;
                self.regs.copy_within(pair..pair + 2, pair + 0xf0);
            }
            0x20..=0x23 => self.mapped |= 1 << (index - 0x20),
            0x31 if value & 0x80 != 0 => self.character_block = 0,
            0x36 | 0x37 | 0x4f => self.dma_trigger(index, cart),
            0x50 if value & 2 != 0 => self.regs[0x106..0x10b].fill(0),
            0x51..=0x54 => {
                let operand = &mut self.operands[(index - 0x51) / 2];
                let mut bytes = operand.to_le_bytes();
                bytes[(index - 0x51) % 2] = value;
                *operand = u16::from_le_bytes(bytes);
                if index == 0x54 {
                    self.calculate();
                }
            }
            0x58..=0x5b => self.load_bits(cart, index == 0x58),
            _ => {}
        }
    }

    fn request_main(&mut self, flags: u8) {
        self.regs[0x100] |= flags;
        let active = flags & self.regs[1];
        self.regs[2] &= !active;
        self.irq |= active != 0;
    }

    fn request_secondary(&mut self, flags: u8) {
        self.regs[0x101] |= flags;
        self.regs[0xb] &= !(flags & self.regs[0xa]);
    }

    fn calculate(&mut self) {
        let a = i64::from(self.operands[0] as i16);
        let b = std::mem::take(&mut self.operands[1]);
        let product = a * i64::from(b as i16);
        let result = match self.regs[0x50] & 3 {
            0 => i64::from(product as u32),
            1 => {
                self.operands[0] = 0;
                let divisor = i64::from(b);
                if divisor == 0 {
                    0
                } else {
                    (a.rem_euclid(divisor) << 16) | (a.div_euclid(divisor) & 0xffff)
                }
            }
            _ => {
                let mut bytes = [0; 8];
                bytes[..5].copy_from_slice(&self.regs[0x106..0x10b]);
                let sum = i64::from_le_bytes(bytes) + product;
                self.regs[0x10b] = if (0..1 << 40).contains(&sum) { 0 } else { 0x80 };
                sum
            }
        };
        self.regs[0x106..0x10b].copy_from_slice(&result.to_le_bytes()[..5]);
    }

    fn load_bits(&mut self, cart: &Cartridge, shift: bool) {
        let mut address = self.address(0x59) as u32;
        let count = self.regs[0x58] & 15;
        let bits = if shift {
            (self.bit_position & 15) + if count == 0 { 16 } else { count }
        } else {
            0
        };
        if bits >= 16 {
            address = (address + 2) & 0xff_ffff;
            self.regs[0x59..0x5c].copy_from_slice(&address.to_le_bytes()[..3]);
        }
        self.bit_position = bits & 15;
        // Internal fetches may point back at the stream port itself. Sample
        // its current latch without recursively requesting another shift.
        let data = u32::from_le_bytes(std::array::from_fn(|i| {
            self.fetch((address + i as u32) & 0xff_ffff, true, cart, 0, true)
        }));
        let result = (data >> self.bit_position) as u16;
        self.regs[0x10c..0x10e].copy_from_slice(&result.to_le_bytes());
    }

    pub fn advance(&mut self, cycles: i32, pal: bool) {
        let mode = self.regs[0x10];
        let (width, height) = if mode & 0x80 != 0 {
            (2048, 512)
        } else {
            (1364, if pal { 312 } else { 262 })
        };
        // Snes9x af870e0 S9xSA1UpdateTimer samples signed 16-bit counters
        // once per slice. Carry excess clocks to later slices instead of
        // jumping over intermediate vertical compares on wakeup.
        let mut start = self.horizontal;
        self.horizontal = start.wrapping_add(cycles as i16);
        if self.horizontal >= width {
            start = start.wrapping_sub(width);
            self.horizontal -= width;
            self.vertical = self.vertical.wrapping_add(1);
            if self.vertical >= height {
                self.vertical = 0;
            }
        }
        // The pin scales both comparisons by four, even on the V axis.
        let h = 4 * i32::from(self.word(0x102));
        let v = 4 * i32::from(self.word(0x104));
        let matched = mode & 3 != 0
            && (mode & 1 == 0 || (i32::from(start) < h && i32::from(self.horizontal) >= h))
            && (mode & 2 == 0 || i32::from(self.vertical) == v);
        if matched && !self.timer_match {
            self.request_secondary(0x40);
        }
        self.timer_match = matched;
    }
}
