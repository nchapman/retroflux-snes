use super::{Board, Cartridge, Target};

#[derive(Clone, Copy)]
enum Window {
    MainBus,
    Open,
    Rom(usize),
    Port(usize),
    Extra(usize),
    Internal(usize),
    Linear(usize),
    Bitmap { byte: usize, shift: usize, mask: u8 },
}

fn bw_size(cart: &Cartridge) -> usize {
    if cart.has_sram() {
        cart.sram().len()
    } else {
        0
    }
}

fn rom_slot(bank: u8) -> usize {
    if bank >= 0xc0 {
        usize::from((bank - 0xc0) >> 4)
    } else {
        usize::from((bank >> 6) | ((bank >> 5) & 1))
    }
}

fn host_linear(address: u32, secondary: bool) -> bool {
    !secondary && address & 0x40_0000 != 0
}

impl Board {
    #[inline]
    pub fn target(&self, address: u32, secondary: bool) -> Option<Target> {
        match self.window(address, secondary) {
            Window::MainBus => None,
            Window::Open => Some(Target::Open),
            Window::Rom(index) => Some(Target::Rom(index)),
            Window::Linear(index)
                if host_linear(address, secondary)
                    && self.writable(index)
                    && self.character_block == 0 =>
            {
                Some(Target::Sram(index))
            }
            _ => Some(Target::Sa1(address)),
        }
    }

    /// Whether the SA-1 can read `address` repeatedly without side effects.
    pub(crate) fn is_memory(&self, address: u32) -> bool {
        matches!(
            self.window(address, true),
            Window::Rom(_) | Window::Internal(_) | Window::Linear(_) | Window::Bitmap { .. }
        )
    }

    /// Whether the S-CPU can read the word at `address` repeatedly without
    /// side effects, given that it stays within a 4 KiB block. Of the ports
    /// only the message flags at `$2300-$2301` qualify.
    #[cfg(not(feature = "trace"))]
    pub(crate) fn host_can_poll(&self, address: u32) -> bool {
        !self.converting()
            && matches!(
                self.window(address, false),
                Window::Port(0x100) | Window::Internal(_) | Window::Linear(_)
            )
    }

    /// The word an S-CPU loop reads from an `address` it can poll.
    #[cfg(not(feature = "trace"))]
    #[inline]
    pub(crate) fn host_poll(&mut self, address: u32, cart: &Cartridge) -> [u8; 2] {
        match address & 0x40_ffff {
            0x2300 => [0x100, 0x101].map(|index| self.message_flags(index)),
            offset @ 0x3000..=0x37fe => {
                let index = offset as usize & 0x7ff;
                [self.iram[index], self.iram[index + 1]]
            }
            _ => [address, address + 1].map(|address| self.read(address, false, cart, 0)),
        }
    }

    #[inline(always)]
    fn window(&self, address: u32, secondary: bool) -> Window {
        let bank = (address >> 16) as u8;
        let offset = address as usize & 0xffff;
        let unmapped = if secondary {
            Window::Open
        } else {
            Window::MainBus
        };
        match bank {
            0xc0..=0xff => {
                let slot = rom_slot(bank);
                let page = usize::from(self.regs[0x20 + slot] & 7);
                Window::Rom(page * 0x10_0000 + (address as usize & 0xf_ffff))
            }
            0x40..=0x4e => Window::Linear(address as usize & 0x3_ffff),
            0x4f if secondary => Window::Linear(address as usize & 0x3_ffff),
            0x60..=0x6f if secondary => self.bitmap(0, address as usize & 0xf_ffff),
            0x7e..=0x7f => unmapped,
            0x4f..=0x7d => Window::Open,
            _ => match offset {
                0..=0xfff if secondary => Window::Internal(offset),
                0x2200..=0x23ff => Window::Port(offset - 0x2200),
                0x2400..=0x2fff => Window::Extra(offset - 0x2400),
                0x3000..=0x3fff => Window::Internal(offset - 0x3000),
                0x6000..=0x7fff => {
                    let page = usize::from(self.regs[0x24 + usize::from(secondary)]);
                    let local = offset - 0x6000;
                    if secondary && page & 0x80 != 0 {
                        self.bitmap((page & 127) * 0x800, local)
                    } else {
                        Window::Linear((page & 31) * 0x2000 + local)
                    }
                }
                0x8000.. => {
                    // Before the first MMC write, $80-$BF mirror $00-$3F.
                    // Programming a slot installs its own default LoROM page
                    // unless bit 7 selects the programmable HiROM page.
                    let slot = rom_slot(bank);
                    let select = self.regs[0x20 + slot];
                    let page = if select & 0x80 != 0 {
                        usize::from(select & 7)
                    } else if self.mapped & (1 << slot) == 0 {
                        slot & 1
                    } else {
                        slot
                    };
                    let block = page * 32 + usize::from(bank & 31);
                    Window::Rom(block * 0x8000 + offset - 0x8000)
                }
                _ => unmapped,
            },
        }
    }

    fn bitmap(&self, base: usize, pixel: usize) -> Window {
        let depth = if self.regs[0x3f] & 0x80 == 0 { 4 } else { 2 };
        let bit = pixel * depth;
        Window::Bitmap {
            byte: base + ((bit / 8) & 0x3_ffff),
            shift: bit % 8,
            mask: (1 << depth) - 1,
        }
    }

    pub(crate) fn rom_index(&self, address: u32, index: usize, cart: &Cartridge) -> usize {
        let bank = (address >> 16) as u8;
        if self.mapped & (1 << rom_slot(bank)) != 0 {
            return index;
        }
        // Reset installs mirrored banks. Programming the MMC replaces a
        // bank with an absolute page, even if the selector did not change.
        let mask = if bank >= 0xc0 { 0xffff } else { 0x7fff };
        crate::cart::mirror(cart.rom().len(), index & !mask) + (index & mask)
    }

    pub(super) fn mapped_dma(&self, src: usize, length: usize, cart: &Cartridge) -> Vec<u8> {
        let base = match self.window(src as u32, true) {
            Window::Internal(index) => {
                return self
                    .iram
                    .iter()
                    .chain(&self.upper_page)
                    .copied()
                    .chain(std::iter::repeat(0))
                    .skip(index)
                    .take(length)
                    .collect();
            }
            Window::Rom(offset) => self.rom_index(src as u32, offset, cart),
            _ => src & 0xffff,
        };
        (base..base + length)
            .map(|i| cart.rom().get(i).copied().unwrap_or(0))
            .collect()
    }

    fn writable(&self, index: usize) -> bool {
        (self.regs[0x26] | self.regs[0x27]) & 0x80 != 0 || index >= 0x100 << (self.regs[0x28] & 15)
    }

    pub(super) fn bw_read(&self, index: usize, cart: &Cartridge) -> u8 {
        if index < bw_size(cart) {
            cart.sram_read(index)
        } else {
            self.bw_extension[index - bw_size(cart)]
        }
    }

    pub(super) fn bw_write(&mut self, index: usize, value: u8, cart: &mut Cartridge) {
        if index < bw_size(cart) {
            cart.sram_write(index, value);
        } else {
            self.bw_extension[index - bw_size(cart)] = value;
        }
    }

    pub fn read(&mut self, address: u32, secondary: bool, cart: &Cartridge, open: u8) -> u8 {
        self.fetch(address, secondary, cart, open, false)
    }

    /// SA-1 data read. Also reports whether ROM answered, which decides
    /// the access time, so the address is decoded only once.
    #[inline]
    pub(crate) fn read_secondary(
        &mut self,
        address: u32,
        cart: &Cartridge,
        open: u8,
    ) -> (u8, bool) {
        match self.window(address, true) {
            Window::Rom(index) => {
                let index = self.rom_index(address, index, cart);
                (cart.rom().get(index).copied().unwrap_or(0), true)
            }
            Window::Linear(index) => (self.bw_read(index, cart), false),
            _ => (self.fetch(address, true, cart, open, false), false),
        }
    }

    pub(super) fn fetch(
        &mut self,
        address: u32,
        secondary: bool,
        cart: &Cartridge,
        open: u8,
        internal: bool,
    ) -> u8 {
        let window = self.window(address, secondary);
        if internal {
            let cost = match window {
                Window::Linear(_) | Window::Bitmap { .. } => 12,
                _ => 6,
            };
            self.stream_cycles = self.stream_cycles.saturating_add(cost);
        }
        match window {
            Window::MainBus | Window::Open => open,
            Window::Rom(index) => cart
                .rom()
                .get(self.rom_index(address, index, cart))
                .copied()
                .unwrap_or(0),
            Window::Port(index) => self.read_port(index, cart, internal),
            Window::Extra(index) => self.extra_regs[index],
            Window::Internal(index) if index < 0x800 => self.iram[index],
            Window::Internal(index) => self.upper_page[index - 0x800],
            Window::Linear(index) if host_linear(address, secondary) => {
                let offset = index & cart.sram_mask();
                if self.character_block != 0 {
                    self.character_read(offset, cart)
                } else {
                    self.bw_read(offset, cart)
                }
            }
            Window::Linear(index) => self.bw_read(index, cart),
            Window::Bitmap { byte, shift, mask } => (self.bw_read(byte, cart) >> shift) & mask,
        }
    }

    pub fn write(&mut self, address: u32, value: u8, secondary: bool, cart: &mut Cartridge) {
        match self.window(address, secondary) {
            Window::Port(index) => self.write_port(index, value, cart),
            Window::Extra(index) if !secondary => self.extra_regs[index] = value,
            Window::Internal(index) if index < 0x800 => self.iram[index] = value,
            Window::Internal(index) => self.upper_page[index - 0x800] = value,
            Window::Linear(index) if self.writable(index) => {
                let offset = if host_linear(address, secondary) {
                    index & cart.sram_mask()
                } else {
                    index
                };
                self.bw_write(offset, value, cart);
            }
            Window::Bitmap { byte, shift, mask } => {
                let other = self.bw_read(byte, cart) & !(mask << shift);
                self.bw_write(byte, other | ((value & mask) << shift), cart);
            }
            _ => {}
        }
    }
}
