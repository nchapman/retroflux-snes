//! GSU instruction pipeline and integer datapath.

use super::{ALT, CARRY, CBR, CFGR, GO, Gsu, IRQ, OVERFLOW, PBR, RAMBR, ROMBR, SIGN, WITH, ZERO};

/// Takes the source register as it was before the prefetch.
type Handler = fn(&mut Gsu, &[u8], &mut [u8], u16);

macro_rules! handlers {
    ($($high:literal)+) => {
        [$(handlers!(@row $high; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15)),+]
    };
    (@row $high:literal; $($low:literal)+) => {
        [$(Gsu::instruction_step::<{ $high * 16 + $low }> as Handler),+]
    };
}

/// One specialized body per opcode. A single `match` compiles to a chain of
/// range tests, which in-order hosts mispredict on most instructions.
static HANDLERS: [Handler; 256] = {
    let rows = handlers!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
    let mut table = [rows[0][0]; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = rows[i / 16][i % 16];
        i += 1;
    }
    table
};

impl Gsu {
    #[inline(always)]
    fn flag(&mut self, bit: u16, set: bool) {
        self.status = self.status & !bit | (u16::from(set) * bit);
    }

    #[inline(always)]
    fn nz(&mut self, value: u16) {
        self.status =
            self.status & !(SIGN | ZERO) | ((value >> 15) * SIGN) | (u16::from(value == 0) * ZERO);
    }

    fn branch(&self, op: u8) -> bool {
        let flag = |mask| self.status & mask != 0;
        match op {
            5 => true,
            6 | 7 => (flag(SIGN) ^ flag(OVERFLOW)) == (op == 7),
            8 | 9 => flag(ZERO) == (op == 9),
            10 | 11 => flag(SIGN) == (op == 11),
            12 | 13 => flag(CARRY) == (op == 13),
            _ => flag(OVERFLOW) == (op == 15),
        }
    }

    fn cache(&mut self, pc: u16) {
        if !self.cached || self.cache_offset(pc) >= 16 {
            self.cache_lines = 0;
        }
        self.cached = true;
        self.ports[CBR..CBR + 2].copy_from_slice(&(pc & 0xfff0).to_le_bytes());
    }

    #[inline(always)]
    fn advance(&mut self, rom: &[u8], ram: &[u8]) -> u8 {
        let pc = self.r[15];
        self.r[15] = pc.wrapping_add(1);
        let next = self.instruction(pc, rom, ram);
        std::mem::replace(&mut self.pipe, next)
    }

    fn transfer(&mut self, op: u8, alt: u8, reg_value: u16, rom: &[u8], ram: &mut [u8]) {
        let lo = self.advance(rom, ram);
        let operand = if op >= 0xf0 {
            u16::from_le_bytes([lo, self.advance(rom, ram)])
        } else if alt == 0 {
            lo as i8 as u16
        } else {
            u16::from(lo) * 2
        };
        let reg = op & 15;
        match alt {
            0 => self.store(reg, operand, rom, ram),
            2 => {
                self.memory(ram, operand, Some(reg_value), false);
            }
            _ => {
                let value = self.memory(ram, operand, None, false);
                self.store(reg, value, rom, ram);
            }
        }
    }

    #[inline(always)]
    pub(super) fn step(&mut self, rom: &[u8], ram: &mut [u8]) {
        let src = self.r[usize::from(self.source & 15)];
        // Prefetch here, not in the handlers. A fetch may have to fill the
        // cache, and one such call would make each of them save registers.
        let op = self.advance(rom, ram);
        HANDLERS[usize::from(op)](self, rom, ram, src);
    }

    /// Execute `OP`, which just left the latch. R15 points two bytes ahead
    /// of it. A PC write redirects future fetches, not the byte we just
    /// latched.
    fn instruction_step<const OP: u8>(&mut self, rom: &[u8], ram: &mut [u8], src: u16) {
        let op = OP;
        let pc = self.r[15].wrapping_sub(1);
        let reg = op & 15;
        let rn = if reg == 15 {
            pc
        } else {
            self.r[usize::from(reg)]
        };
        let alt = ((self.status & ALT) >> 8) as u8;
        let alt1 = alt & 1 != 0;
        let mut result = None;
        match op {
            0 => {
                self.status &= !GO;
                self.flag(IRQ, self.ports[CFGR] & 128 == 0);
                self.pipe = 1;
                self.plot_mode = 0;
            }
            1 => (),
            2 => self.cache(pc),
            5..=15 => {
                let displacement = self.advance(rom, ram) as i8;
                if self.branch(op) {
                    self.r[15] = pc
                        .wrapping_add(1)
                        .wrapping_add_signed(i16::from(displacement));
                }
                return;
            }
            0x10..=0x1f if self.status & WITH == 0 => {
                self.dest = reg;
                return;
            }
            0x10..=0x1f => self.store(reg, src, rom, ram),
            0x20..=0x2f => {
                self.status |= WITH;
                self.source = reg;
                self.dest = reg;
                return;
            }
            0x30..=0x3b => {
                self.memory(ram, rn, Some(src), alt1);
            }
            0x3c => {
                self.r[12] = self.r[12].wrapping_sub(1);
                self.nz(self.r[12]);
                if self.r[12] != 0 {
                    self.r[15] = self.r[13];
                }
            }
            0x3d..=0x3f => {
                self.status = (self.status & !WITH) | (u16::from(op & 3) << 8);
                return;
            }
            0x40..=0x4b => result = Some(self.memory(ram, rn, None, alt1)),
            0x4c => {
                let pixel = self.pixel(ram, alt1);
                if alt1 {
                    self.nz(pixel);
                    result = Some(pixel);
                }
            }
            0x4e if alt1 => self.plot_mode = src as u8,
            0x4e => self.set_color(src as u8),
            0x90 => {
                self.memory(ram, self.last_ram, Some(src), false);
            }
            0x91..=0x94 => self.r[11] = pc.wrapping_add(u16::from(reg)),
            0x98..=0x9d => {
                self.r[15] = if alt1 {
                    self.ports[PBR] = rn as u8 & 127;
                    self.cache_lines = 0;
                    self.cache(src);
                    src
                } else {
                    rn
                };
            }
            0xa0..=0xaf | 0xf0..=0xff => self.transfer(op, alt, rn, rom, ram),
            0xb0..=0xbf if self.status & WITH == 0 => {
                self.source = reg;
                return;
            }
            0xb0..=0xbf => {
                self.nz(rn);
                self.flag(OVERFLOW, rn & 128 != 0);
                result = Some(rn);
            }
            0xd0..=0xde | 0xe0..=0xee => {
                let value = if op < 0xe0 {
                    rn.wrapping_add(1)
                } else {
                    rn.wrapping_sub(1)
                };
                self.nz(value);
                self.store(reg, value, rom, ram);
            }
            0xdf => match alt {
                2 => self.ports[RAMBR] = src as u8 & 3,
                3 => self.ports[ROMBR] = src as u8 & 127,
                _ => self.set_color(self.rom_byte),
            },
            0xef => {
                let byte = u16::from(self.rom_byte);
                result = Some(match alt {
                    0 => byte,
                    1 => src & 255 | byte << 8,
                    2 => src & 0xff00 | byte,
                    _ => self.rom_byte as i8 as u16,
                });
            }
            _ => result = self.alu(op, alt, src, rn),
        }
        let dest = self.dest;
        self.source = 0;
        self.dest = 0;
        self.status &= !(ALT | WITH);
        if let Some(value) = result {
            self.store(dest, value, rom, ram);
        }
    }

    #[inline(always)]
    fn alu(&mut self, op: u8, alt: u8, a: u16, rn: u16) -> Option<u16> {
        let alt1 = alt & 1 != 0;
        let carry = u16::from(self.status & CARRY != 0);
        let b = if alt >= 2 { u16::from(op & 15) } else { rn };
        let value = match op {
            3 | 0x96 | 0x97 => {
                self.flag(CARRY, a & 1 != 0);
                match op {
                    3 => a >> 1,
                    0x97 => a >> 1 | carry << 15,
                    _ if alt1 && a == 0xffff => 0,
                    _ => ((a as i16) >> 1) as u16,
                }
            }
            4 => {
                self.flag(CARRY, a & 0x8000 != 0);
                a << 1 | carry
            }
            0x4d => a.swap_bytes(),
            0x4f => !a,
            0x50..=0x5f => {
                let sum = u32::from(a) + u32::from(b) + u32::from(alt1) * u32::from(carry);
                self.flag(CARRY, sum > 65535);
                self.flag(OVERFLOW, (!(a ^ b) & (a ^ sum as u16) & 0x8000) != 0);
                sum as u16
            }
            0x60..=0x6f => {
                let operand = if alt == 3 { rn } else { b };
                let diff = i32::from(a) - i32::from(operand) - i32::from(alt == 1 && carry == 0);
                self.flag(CARRY, diff >= 0);
                self.flag(OVERFLOW, ((a ^ operand) & (a ^ diff as u16) & 0x8000) != 0);
                if alt == 3 {
                    self.nz(diff as u16);
                    return None;
                }
                diff as u16
            }
            0x70 => {
                let word = self.r[7] & 0xff00 | self.r[8] >> 8;
                self.flag(SIGN, word & 0x8080 != 0);
                self.flag(OVERFLOW, word & 0xc0c0 != 0);
                self.flag(CARRY, word & 0xe0e0 != 0);
                self.flag(ZERO, word & 0xf0f0 != 0);
                return Some(word);
            }
            0x71..=0x7f => a & if alt1 { !b } else { b },
            0x80..=0x8f if alt1 => (a & 255) * (b & 255),
            0x80..=0x8f => (i16::from(a as i8) * i16::from(b as i8)) as u16,
            0x95 => a as i8 as u16,
            0x9e => a & 255,
            0x9f => {
                let product = i32::from(a as i16) * i32::from(self.r[6] as i16);
                if alt1 {
                    self.r[4] = product as u16;
                }
                self.flag(CARRY, product & 0x8000 != 0);
                (product >> 16) as u16
            }
            0xc0 => a >> 8,
            0xc1..=0xcf if alt1 => a ^ b,
            0xc1..=0xcf => a | b,
            _ => unreachable!("non-ALU opcode"),
        };
        self.nz(if matches!(op, 0x9e | 0xc0) {
            value << 8
        } else {
            value
        });
        Some(value)
    }
}
