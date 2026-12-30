//! Super FX board. The S-CPU and graphics processor see the same RAM;
//! register writes can start a slice before the next horizontal boundary.

mod execute;
mod pixel;

// Byte offsets relative to $3000.
const PBR: usize = 0x34;
const ROMBR: usize = 0x36;
const CFGR: usize = 0x37;
const SCBR: usize = 0x38;
const CLSR: usize = 0x39;
const SCMR: usize = 0x3a;
const RAMBR: usize = 0x3c;
const CBR: usize = 0x3e;

const ZERO: u16 = 2;
const CARRY: u16 = 4;
const SIGN: u16 = 8;
const OVERFLOW: u16 = 16;
const GO: u16 = 32;
const ALT: u16 = 0x300;
const WITH: u16 = 0x1000;
const IRQ: u16 = 0x8000;

#[derive(Clone)]
pub(crate) struct Gsu {
    r: [u16; 16],
    status: u16,
    // Miscellaneous control ports, unused register bytes and cache window.
    ports: [u8; 0x300],
    source: u8,
    dest: u8,
    pipe: u8,
    rom_byte: u8,
    last_ram: u16,
    color: u8,
    plot_mode: u8,
    cached: bool,
    cache_lines: u32,
    ran_line: bool,
}

crate::state::record!(Gsu {
    r,
    status,
    ports,
    source,
    dest,
    pipe,
    rom_byte,
    last_ram,
    color,
    plot_mode,
    cached,
    cache_lines,
    ran_line
});

impl Default for Gsu {
    fn default() -> Self {
        Self {
            r: [0; 16],
            status: 0,
            ports: [0; 0x300],
            source: 0,
            dest: 0,
            pipe: 1,
            rom_byte: 0,
            last_ram: 0,
            color: 0,
            plot_mode: 0,
            cached: false,
            cache_lines: 0,
            ran_line: false,
        }
    }
}

/// Weighted clocks by fast multiplier, ALT prefix and opcode.
static COSTS: [[[u8; 256]; 4]; 2] = {
    let mut table = [[[2; 256]; 4]; 2];
    let mut i = 0;
    while i < 2048 {
        let (fast, alt, op) = (i >> 10, i >> 8 & 3, i & 255);
        let slow = match op {
            0x30..=0x3b | 0x40..=0x4c | 0x9f | 0xef => true,
            0x80..=0x8f => fast == 0,
            0x90 | 0xdf => alt == 0,
            0xa0..=0xaf | 0xf0..=0xff => alt == 1 || alt == 2,
            _ => false,
        };
        if slow {
            table[fast][alt][op] = 3;
        }
        i += 1;
    }
    table
};

impl Gsu {
    pub(super) fn valid(&self) -> bool {
        self.source < 16 && self.dest < 16 && self.ports[PBR] < 128 && self.ports[ROMBR] < 128
    }

    pub(super) fn irq(&self) -> bool {
        self.status & IRQ != 0
    }

    pub(super) fn read(&mut self, offset: u16) -> u8 {
        let index = usize::from(offset - 0x3000);
        match index {
            0..=31 => self.r[index / 2].to_le_bytes()[index & 1],
            0x30 => self.status as u8,
            0x31 => {
                let high = (self.status >> 8) as u8;
                self.status &= !IRQ;
                high
            }
            _ => self.ports[index],
        }
    }

    pub(super) fn write(&mut self, offset: u16, value: u8, rom: &[u8], ram: &mut [u8]) {
        let index = usize::from(offset - 0x3000);
        let running = self.status & GO != 0;
        match index {
            0..=31 => {
                let mut bytes = self.r[index / 2].to_le_bytes();
                bytes[index & 1] = value;
                self.r[index / 2] = u16::from_le_bytes(bytes);
                if index == 31 {
                    self.status |= GO;
                }
            }
            0x30 => {
                self.status = self.status & 0xff00 | u16::from(value);
                if running && self.status & GO == 0 {
                    self.cached = false;
                    self.cache_lines = 0;
                    self.ports[CBR..CBR + 2].fill(0);
                }
            }
            0x31 => self.status = self.status & 0xff | u16::from(value) << 8,
            PBR | ROMBR => {
                if index == PBR {
                    self.cache_lines = 0;
                }
                self.ports[index] = value & 127;
            }
            0x100..=0x2ff => {
                self.ports[index] = value;
                if index & 15 == 15 {
                    self.cache_lines |= 1 << ((index - 0x100) / 16);
                }
            }
            _ => self.ports[index] = value,
        }
        if (index == 31 || (!running && self.status & GO != 0)) && !self.ran_line {
            self.ran_line = true;
            self.slice(rom, ram);
        }
    }

    pub(super) fn end_scanline(&mut self, rom: &[u8], ram: &mut [u8]) {
        if !self.ran_line {
            self.slice(rom, ram);
        }
        self.ran_line = false;
    }

    fn slice(&mut self, rom: &[u8], ram: &mut [u8]) {
        let grants = self.ports[SCMR] & 0x18;
        if self.status & GO == 0 || grants == 0 {
            return;
        }
        let in_cache = self.cached && self.cache_offset(self.r[15]) < 512;
        if !in_cache && grants & 8 == 0 && self.ports[PBR] > 0x5f {
            self.status &= !GO;
            return;
        }
        self.status &= !IRQ;
        // Compatibility timing: quantize throughput per scanline first,
        // then convert to weighted instruction clocks (2.4 per operation).
        // Auto-detected PAL adds lines, but the pin uses the same GSU
        // rate per line as NTSC unless the region is explicitly forced.
        let rate = 6_255_000u64 * 1364 / 21_477_272;
        let mut budget = ((rate << (self.ports[CLSR] & 1)) * 12 / 5) as i32;
        // The program cannot reach CFGR, so the multiplier speed is fixed.
        let costs = &COSTS[usize::from(self.ports[CFGR] >> 5 & 1)];
        while budget > 0 && self.status & GO != 0 {
            let row = usize::from((self.status & ALT) >> 8);
            budget -= i32::from(costs[row][usize::from(self.pipe)]);
            self.step(rom, ram);
        }
    }

    #[inline(always)]
    fn cache_offset(&self, pc: u16) -> usize {
        let base = u16::from_le_bytes([self.ports[CBR], self.ports[CBR + 1]]);
        usize::from(pc.wrapping_sub(base))
    }

    #[inline(always)]
    fn instruction(&mut self, pc: u16, rom: &[u8], ram: &[u8]) -> u8 {
        let offset = self.cache_offset(pc);
        if self.cached && offset < 512 && self.cache_lines & (1 << (offset / 16)) != 0 {
            return self.ports[0x100 + offset];
        }
        self.instruction_uncached(pc, rom, ram)
    }

    #[inline(never)]
    fn instruction_uncached(&mut self, pc: u16, rom: &[u8], ram: &[u8]) -> u8 {
        let bank = self.ports[PBR];
        let offset = self.cache_offset(pc);
        if !self.cached || offset >= 512 {
            return Self::fetch(bank, pc, rom, ram);
        }
        // 32 independently valid lines. Fetches may wrap across $FFFF,
        // but a cache fill never spills into the next program bank.
        let line = offset / 16;
        if self.cache_lines & (1 << line) == 0 {
            let base = pc.wrapping_sub((offset & 15) as u16);
            for i in 0..16 {
                self.ports[0x100 + 16 * line + i] =
                    Self::fetch(bank, base.wrapping_add(i as u16), rom, ram);
            }
            self.cache_lines |= 1 << line;
        }
        self.ports[0x100 + offset]
    }

    fn fetch(bank: u8, addr: u16, rom: &[u8], ram: &[u8]) -> u8 {
        let offset = usize::from(addr);
        let index = match bank {
            0x70..=0x73 => return ram[(usize::from(bank & 1) << 16) | offset],
            0..=0x3f => (usize::from(bank) << 15) | (offset & 0x7fff),
            _ => (usize::from(bank & 31) << 16) | offset,
        };
        rom[super::mirror(rom.len(), index)]
    }

    #[inline(always)]
    fn store(&mut self, reg: u8, value: u16, rom: &[u8], ram: &[u8]) {
        self.r[usize::from(reg & 15)] = value;
        if reg == 14 {
            self.buffer_rom(rom, ram);
        }
    }

    /// Writing R14 reads the ROM byte it points to.
    #[inline(never)]
    fn buffer_rom(&mut self, rom: &[u8], ram: &[u8]) {
        self.rom_byte = Self::fetch(self.ports[ROMBR], self.r[14], rom, ram);
    }

    fn memory(&mut self, ram: &mut [u8], addr: u16, write: Option<u16>, byte: bool) -> u16 {
        self.last_ram = addr;
        let i = (usize::from(self.ports[RAMBR] & 1) << 16) | usize::from(addr);
        // A word transfer toggles A0 rather than advancing the address.
        if let Some(value) = write {
            ram[i] = value as u8;
            if !byte {
                ram[i ^ 1] = (value >> 8) as u8;
            }
        }
        u16::from_le_bytes([ram[i], if byte { 0 } else { ram[i ^ 1] }])
    }
}

#[cfg(test)]
mod tests;
