//! Capcom C4 command-level device. Commands and cartridge DMA complete on
//! the initiating write. The shared workspace includes the register file;
//! no hidden cursor, battery, firmware or command queue is needed.

mod graphics;
mod math;
#[cfg(test)]
mod tests;
mod wire;

use super::mirror;

#[derive(Clone)]
pub(crate) struct C4 {
    pub(super) ram: Box<[u8; 8192]>,
}

// The cartridge-side reader increments a linear ROM address, not a CPU
// address: crossing $ffff continues at the next 32 KiB piece of the image.
struct Source<'a> {
    rom: &'a [u8],
    base: usize,
}

impl<'a> Source<'a> {
    fn new(rom: &'a [u8], address: u32) -> Self {
        let base = ((address >> 16 & 127) << 15) | (address & 0x7fff);
        Self {
            rom,
            base: base as usize,
        }
    }

    fn byte(&self, index: usize) -> u8 {
        self.rom[mirror(self.rom.len(), self.base + index)]
    }

    fn big_endian(&self, index: usize) -> u16 {
        u16::from_be_bytes([self.byte(index), self.byte(index + 1)])
    }
}

impl C4 {
    pub(super) fn new() -> Self {
        Self {
            ram: crate::util::boxed_array(0),
        }
    }

    pub(super) fn read(&self, offset: u16) -> u8 {
        if offset == 0x7f5e {
            0
        } else {
            self.ram[usize::from(offset & 0x1fff)]
        }
    }

    pub(super) fn write(&mut self, offset: u16, value: u8, rom: &[u8]) {
        self.ram[usize::from(offset & 0x1fff)] = value;
        match offset {
            0x7f47 => self.transfer(rom),
            0x7f4f => self.execute(value, rom),
            _ => (),
        }
    }

    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.ram[at], self.ram[at + 1]])
    }

    fn signed(&self, at: usize) -> i64 {
        i64::from(self.word(at) as i16)
    }

    fn long(&self, at: usize) -> u32 {
        u32::from(self.word(at)) | (u32::from(self.ram[at + 2]) << 16)
    }

    fn put(&mut self, at: usize, value: i64) {
        self.ram[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
    }

    fn put_long(&mut self, at: usize, value: i64) {
        self.ram[at..at + 3].copy_from_slice(&value.to_le_bytes()[..3]);
    }

    fn transfer(&mut self, rom: &[u8]) {
        let src = Source::new(rom, self.long(0x1f40));
        let length = usize::from(self.word(0x1f43));
        let dest = usize::from(self.word(0x1f45) & 0x1fff);
        // Never allow a malformed transfer to spill outside the aperture.
        for (i, slot) in self.ram[dest..].iter_mut().take(length).enumerate() {
            *slot = src.byte(i);
        }
    }

    fn execute(&mut self, command: u8, rom: &[u8]) {
        let mode = self.ram[0x1f4d];
        if mode == 14 && command & 0xc3 == 0 {
            self.ram[0x1f80] = command / 4;
            return;
        }
        match (command, mode) {
            (0, 0) => self.objects(rom),
            (0, 3 | 7) => self.rotate_tiles(mode == 7),
            (0, 5) => self.project_lines(),
            (0, 8) | (1, _) => {
                if command == 1 {
                    self.ram[0x300..0xc00].fill(0);
                }
                self.wireframe(rom);
            }
            (0, 11) => self.scatter(),
            (0, 12) => self.wave(),
            (0x2d, _) => self.transform_point(),
            (0x40, _) => self.put(
                0x1f80,
                self.ram[..0x800].iter().copied().map(i64::from).sum(),
            ),
            (0x5c, _) => self.immediate_masks(),
            (0x89, _) => self.put_long(0x1f80, 0x054336),
            _ => self.math(command),
        }
    }

    // Diagnostic exposes byte masks and signed limits in 24-bit registers.
    fn immediate_masks(&mut self) {
        self.put_long(0, 0);
        self.put_long(3, -1);
        for (i, width) in [8, 16].into_iter().enumerate() {
            let mask = (1 << width) - 1;
            self.put_long(6 + 6 * i, mask << (16 - width));
            self.put_long(9 + 6 * i, mask << (24 - width));
        }
        for (i, width) in [24, 16].into_iter().enumerate() {
            let sign = 1 << (width - 1);
            let carry = 1 << (width - 8);
            self.put_long(18 + 6 * i, sign);
            self.put_long(21 + 6 * i, sign - 1);
            self.put_long(30 + 3 * i, !(sign >> 8));
            self.put_long(36 + 6 * i, carry);
            self.put_long(39 + 6 * i, ((1 << width) - 1) ^ carry);
        }
    }
}
