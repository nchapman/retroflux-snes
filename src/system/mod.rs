//! The SNES system bus: memory decode and master-clock accounting.
//!
//! Timing follows the reference model. Every real bus access performs the
//! access (with its side effects at the current cycle count), then charges
//! the access time and processes any scheduler events that have come due.
//! A windowed opcode fetch defers event handling to the next charged
//! cycle. Operand fetches and internal cycles check the scheduler.

mod events;
mod frame;
#[cfg(all(test, feature = "registers"))]
mod register_tests;
#[cfg(test)]
mod scheduler_tests;

use crate::apu::Apu;
use crate::bus::{self, Wrap};
use crate::cart::Cartridge;
use crate::clock::Clock;
use crate::dma::Dma;
use crate::io::Io;
use crate::joypad::Joypad;
use crate::ppu::Ppu;
use crate::util::boxed_array;

/// I-RAM offset of an SA-1 access. No register moves either of its 2 KiB
/// windows, so skip the decoder.
#[inline(always)]
fn internal_ram(address: u32) -> Option<usize> {
    matches!(address & 0x40_f800, 0 | 0x3000).then_some(address as usize & 0x7ff)
}

/// Whether a main CPU access through the SA-1 board reaches I-RAM or
/// BW-RAM rather than the `$2200-$2FFF` register space. Memory words are
/// charged in one step, like work RAM; register words go byte by byte.
pub(crate) fn sa1_memory(address: u32) -> bool {
    address & 0x40_f000 != 0x2000
}

/// Count bus attempts, including open-bus reads and ignored writes. Only
/// bank mirrors collapse; aliases within the register space stay distinct.
#[cfg(feature = "registers")]
pub(crate) fn register_address(address: u32) -> Option<u32> {
    let port = address & 0xffff;
    (address & 0x40_0000 == 0
        && matches!(port, 0x2100..=0x21ff | 0x4016..=0x4017 | 0x4200..=0x421f | 0x4300..=0x437f))
    .then_some(port)
}

/// Size of the CPU work RAM.
const WRAM_SIZE: usize = 0x2_0000;
/// Size of the register backing store, indexed by register address.
const FILL_SIZE: usize = 0x1_0000;
/// Value WRAM holds at power-on in the reference model.
const WRAM_FILL: u8 = 0x55;
/// Value battery RAM holds at power-on.
pub(crate) const SRAM_FILL: u8 = 0x60;

/// Where a bus address lands once decoded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    /// Work RAM offset.
    Wram(usize),
    /// Unmapped ROM position (may exceed the image; mirroring applies).
    Rom(usize),
    /// Battery RAM offset before masking.
    Sram(usize),
    /// Video register (`$2000-$3FFF`).
    Ppu(u16),
    /// CPU register (`$4000-$5FFF`).
    Io(u16),
    /// Byte-wide cartridge device.
    Device(u16),
    /// SA-1 register, shared IRAM or banked BW-RAM.
    Sa1(u32),
    /// Nothing drives the bus.
    Open,
}

/// The machine state shared by the CPU, PPU, APU and DMA engine.
pub(crate) struct System {
    /// Master-clock scheduler.
    pub clock: Clock,
    /// Last value driven on the CPU data bus.
    pub open_bus: u8,
    /// 128 KiB work RAM.
    pub wram: Box<[u8; WRAM_SIZE]>,
    /// Register backing store, indexed by register address.
    pub fill: Box<[u8; FILL_SIZE]>,
    /// Cartridge ROM and battery RAM.
    pub cart: Cartridge,
    pub sa1: Option<Box<crate::sa1::Sa1>>,
    pub secondary: bool,
    /// Access time of fast ROM banks (6 or 8 clocks).
    pub fast_rom: i32,
    /// Video processor registers and frame buffer.
    pub ppu: Ppu,
    /// CPU registers `$4200-$421F` and timer state.
    pub io: Io,
    /// DMA and HDMA channels.
    pub dma: Dma,
    /// Controller ports.
    pub joypad: Joypad,
    /// Sound processor.
    pub apu: Apu,
    /// True while the DMA engine owns the bus; its accesses are not
    /// charged to the CPU (the transfer time is charged as a whole).
    pub in_dma: bool,
    /// True while a scheduler event handler runs; the handlers charge
    /// cycles without re-entering the scheduler.
    pub in_event: bool,
    /// True while an HDMA transfer is in progress.
    pub in_hdma: bool,
    /// True while a work-RAM DMA or HDMA is in progress.
    pub in_wram_dma: bool,
    /// True while the active DMA channel transfers from the PPU.
    pub dma_reverse: bool,
    /// Speed of opcode and operand fetches at the current program counter.
    pub cpu_mem_speed: i32,
    /// Shadow of the program counter bank and offset.
    pub cpu_pc_base: u32,
    /// Fetch window anchored at the last program-counter base lookup.
    pub cpu_pc_window: Option<PcWindow>,
    /// True while the current instruction fetches operands as ordinary
    /// bus accesses (slow path).
    pub slow_fetch: bool,
    /// The first two operand bytes from an immutable ROM instruction.
    /// None for mutable memory, unmapped bytes or window boundaries.
    pub rom_operands: Option<u16>,
    /// Deferred interrupt-flag updates raised by the CPU or the `$4200` write.
    pub cpu_irq_changing: u8,
}

/// A 64 KiB window the CPU fetches opcodes and immediates through
/// without decoding each address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PcWindow {
    /// ROM image offset, which may be negative for LoROM banks.
    Rom(i64),
    /// Work RAM offset.
    Wram(usize),
    /// Battery RAM offset, which may be negative.
    Sram(i64),
}

impl System {
    /// Power-on state for a cartridge.
    pub(crate) fn new(cart: Cartridge) -> Self {
        let pal = cart.pal();
        let mut system = Self {
            clock: Clock::new(pal, cart.render_start()),
            open_bus: 0,
            wram: boxed_array(WRAM_FILL),
            fill: boxed_array(0),
            sa1: cart.sa1.then(Box::default),
            secondary: false,
            cart,
            fast_rom: bus::SLOW,
            ppu: Ppu::new(pal),
            io: Io::new(),
            dma: Dma::new(),
            joypad: Joypad::new(),
            apu: Apu::new(pal),
            in_dma: false,
            in_event: false,
            in_hdma: false,
            in_wram_dma: false,
            dma_reverse: false,
            cpu_mem_speed: bus::SLOW,
            cpu_pc_base: 0,
            cpu_pc_window: None,
            slow_fetch: false,
            rom_operands: None,
            cpu_irq_changing: 0,
        };
        system.cart.clear_sram();
        system
    }

    /// Access time for one byte at `address`.
    pub(crate) fn speed(&self, address: u32) -> i32 {
        if self.secondary {
            return if address & 0xc0_0000 == 0x40_0000 || address & 0x40_e000 == 0x6000 {
                12
            } else {
                6
            };
        }
        bus::speed(address, self.fast_rom)
    }

    pub(crate) fn cartridge_irq(&self) -> bool {
        self.sa1.as_ref().is_some_and(|sa| sa.board.irq)
    }

    /// True while a DMA or HDMA transfer owns the bus.
    pub(crate) fn dma_active(&self) -> bool {
        self.in_dma || self.in_hdma
    }

    /// Charge `n` master clocks, then run the scheduler events that have
    /// come due. DMA transfers and the scheduler's own handlers charge
    /// cycles only.
    #[inline]
    pub(crate) fn tick(&mut self, n: i32) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::MasterClocks, n as u64);
        self.clock.cycles += n;
        self.clock.absolute += n as u64;
        #[cfg(feature = "trace")]
        if cycles_log() && !self.in_dma && !self.in_hdma {
            println!("C +{n} cyc={}", self.clock.cycles);
        }
        if self.clock.event_due() && !self.dma_active() {
            self.process_due_events();
        }
    }

    /// Whether every charged cycle group is reported (trace feature).
    #[cfg(feature = "trace")]
    pub(crate) fn cycles_log(&self) -> bool {
        cycles_log()
    }

    /// Charge cycles without checking for due events. The reference
    /// does this for the opcode fetch through its base pointer and the
    /// CPU/DMA synchronisation before a transfer: events that fall due
    /// wait for the next charged cycle.
    pub(crate) fn tick_unchecked(&mut self, n: i32) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::MasterClocks, n as u64);
        self.clock.cycles += n;
        self.clock.absolute += n as u64;
    }

    /// Run scheduler events until the next one lies in the future.
    #[inline(never)]
    pub(crate) fn process_due_events(&mut self) {
        if self.in_event {
            return;
        }
        self.in_event = true;
        while self.clock.event_due() {
            self.process_event();
        }
        self.in_event = false;
    }

    /// Charge `count` accesses at `address` and process due events.
    fn charge(&mut self, address: u32, count: i32) {
        if self.in_dma {
            return;
        }
        let speed = if self.secondary && matches!(self.target(address), Target::Rom(_)) {
            self.cpu_mem_speed
        } else {
            self.speed(address)
        };
        self.tick(speed * count);
    }

    /// Decode a 24-bit address.
    #[inline]
    pub(crate) fn target(&self, address: u32) -> Target {
        let bank = (address >> 16) as u8;
        let offset = (address & 0xffff) as u16;
        if let Some(chip) = &self.sa1
            && let Some(target) = chip.board.target(address, self.secondary)
        {
            return match target {
                Target::Rom(index) => Target::Rom(chip.board.rom_index(address, index, &self.cart)),
                _ => target,
            };
        }
        if self.cart.broadcast
            && let Some(index) = self.cart.sram_index(address)
        {
            return Target::Sram(index);
        }
        if let Some(port) = self.cart.device.port(bank, offset) {
            return Target::Device(port);
        }
        if bank & 0x40 == 0 {
            match offset {
                0x0000..=0x1fff => return Target::Wram(usize::from(offset)),
                0x2000..=0x3fff => return Target::Ppu(offset),
                0x4000..=0x5fff => return Target::Io(offset),
                0x6000..=0x7fff => {
                    return self
                        .cart
                        .sram_index(address)
                        .map_or(Target::Open, Target::Sram);
                }
                _ => (),
            }
        } else if matches!(bank, 0x7e | 0x7f) {
            return Target::Wram(address as usize & 0x1ffff);
        } else if (bank & 0x70 == 0x70 || self.cart.is_adx())
            && let Some(index) = self.cart.sram_index(address)
        {
            return Target::Sram(index);
        } else if !self.cart.rom_connected(bank, offset) || (self.cart.is_gsu() && bank & 0x20 != 0)
        {
            return Target::Open;
        }
        self.cart
            .mapped_rom(address)
            .map_or(Target::Open, Target::Rom)
    }

    /// Read a byte without charging cycles or side-effect-free guarantees.
    pub(crate) fn peek(&mut self, address: u32) -> u8 {
        match self.target(address) {
            Target::Wram(index) => {
                #[cfg(feature = "trace")]
                watch(address, b'r', self.wram[index], self.clock.absolute);
                self.wram[index]
            }
            Target::Rom(index) if self.sa1.is_some() => {
                self.cart.rom().get(index).copied().unwrap_or(0)
            }
            Target::Rom(index) => self.cart.read(index),
            Target::Sram(index) => self.cart.sram_read(index),
            Target::Ppu(reg) => {
                let value = self.peek_ppu(reg);
                crate::trace::register(self.clock.absolute, address, value, false);
                value
            }
            Target::Io(reg) => {
                let value = self.peek_io(reg);
                crate::trace::register(self.clock.absolute, address, value, false);
                value
            }
            Target::Sa1(addr) => self.sa1_port(addr, None),
            Target::Device(offset) => self.cart.device_read(offset, self.open_bus),
            Target::Open => self.open_bus,
        }
    }

    /// Write a byte without charging cycles.
    pub(crate) fn poke(&mut self, value: u8, address: u32) {
        match self.target(address) {
            Target::Wram(index) => {
                #[cfg(feature = "trace")]
                if address < 0x200 {
                    crate::trace::variable(self.clock.absolute, address, value);
                }
                #[cfg(feature = "trace")]
                watch(address, b'w', value, self.clock.absolute);
                self.wram[index] = value
            }
            Target::Rom(_) => {}
            Target::Sram(index) => {
                self.cancel_sa1_idle();
                self.cart.sram_write(index, value);
            }
            Target::Ppu(reg) => {
                crate::trace::register(self.clock.absolute, address, value, true);
                self.poke_ppu(value, reg);
            }
            Target::Io(reg) => {
                crate::trace::register(self.clock.absolute, address, value, true);
                self.poke_io(value, reg);
            }
            Target::Sa1(addr) => {
                self.sa1_port(addr, Some(value));
            }
            Target::Device(offset) => self.write_device(offset, value),
            Target::Open => {}
        }
    }

    fn sa1_port(&mut self, address: u32, write: Option<u8>) -> u8 {
        let chip = self.sa1.as_mut().unwrap();
        // Converting a tile for the host also writes I-RAM.
        if !self.secondary && (write.is_some() || chip.board.converting()) {
            chip.watch.cancel();
        }
        let value = if let Some(value) = write {
            chip.board
                .write(address, value, self.secondary, &mut self.cart);
            value
        } else {
            chip.board
                .read(address, self.secondary, &self.cart, self.open_bus)
        };
        // Reading the variable-length data port fetches through the SA-1
        // bus even when the host initiated the access.
        let elapsed = std::mem::take(&mut chip.board.stream_cycles);
        if self.secondary {
            self.clock.cycles += elapsed;
        } else {
            chip.cycles = chip.cycles.saturating_add(elapsed);
        }
        value
    }

    /// The SA-1 may be polling battery RAM that the host is changing.
    pub(crate) fn cancel_sa1_idle(&mut self) {
        if let Some(chip) = &mut self.sa1 {
            chip.watch.cancel();
        }
    }

    fn write_device(&mut self, offset: u16, value: u8) {
        if self.cart.write_device(offset, value) {
            // A page change can affect the next opcode without a jump.
            self.cpu_pc_window = self.pc_window(self.cpu_pc_base);
        }
        // End this step at the instruction boundary on an unsupported
        // diagnostic. Never let the CPU consume invented ROM bytes.
        if self.cart.device.needs_data_rom() {
            self.clock.frame_end = true;
        }
    }

    /// The 64 KiB window a fast fetch reads from, anchored at the last
    /// program-counter base lookup.
    pub(crate) fn pc_window(&self, address: u32) -> Option<PcWindow> {
        match self.target(address) {
            Target::Wram(index) => Some(PcWindow::Wram(index & !0xffff)),
            // rom_index already includes the mirrored block base. Remove
            // the CPU offset to anchor the window (negative for low LoROM).
            Target::Rom(index) => Some(PcWindow::Rom(index as i64 - i64::from(address as u16))),
            Target::Sram(index) => {
                if !self.cart.direct_ram() {
                    return None;
                }
                let base = (index & self.cart.sram_mask()) as i64 - i64::from(address as u16);
                Some(PcWindow::Sram(base))
            }
            _ => None,
        }
    }

    /// Read one byte through a fetch window.
    pub(crate) fn window_read(&self, window: PcWindow, offset: u16) -> u8 {
        self.window_read_at(window, usize::from(offset))
    }

    fn window_read_at(&self, window: PcWindow, index: usize) -> u8 {
        match window {
            PcWindow::Rom(base) => {
                let index = base + index as i64;
                if index < 0 {
                    0
                } else {
                    self.cart.rom().get(index as usize).copied().unwrap_or(0)
                }
            }
            PcWindow::Wram(base) => *self.wram.get(base + index).unwrap_or(&0),
            PcWindow::Sram(base) => {
                let index = base + index as i64;
                if index < 0 {
                    0
                } else {
                    self.cart.sram().get(index as usize).copied().unwrap_or(0)
                }
            }
        }
    }

    /// Read two consecutive bytes through a fetch window; the second may
    /// run past the 64 KiB window into the next bank of the backing array.
    fn window_read_word(&self, window: PcWindow, offset: u16) -> u16 {
        let index = usize::from(offset);
        let low = self.window_read_at(window, index);
        let high = self.window_read_at(window, index + 1);
        u16::from(low) | u16::from(high) << 8
    }

    /// Opcode or operand fetch: through the fetch window when the current
    /// instruction runs on the fast path (one cycle group), as
    /// ordinary bus reads otherwise.
    #[inline]
    pub(crate) fn fetch_byte(&mut self, address: u32) -> u8 {
        if let Some(bytes) = self.rom_operands {
            self.tick(self.cpu_mem_speed);
            return bytes as u8;
        }
        self.fetch_byte_uncached(address)
    }

    #[inline(never)]
    fn fetch_byte_uncached(&mut self, address: u32) -> u8 {
        if self.slow_fetch {
            return self.read_instruction(address);
        }
        self.tick(self.cpu_mem_speed);
        match self.cpu_pc_window {
            Some(window) => self.window_read(window, address as u16),
            None => self.peek(address),
        }
    }

    /// Three consecutive operand bytes through the fetch window, charged
    /// as one group: the offset and the bank.
    pub(crate) fn fetch_long(&mut self, address: u32) -> (u16, u8) {
        self.tick(self.cpu_mem_speed * 3);
        let mid = address.wrapping_add(1) & 0x00ff_ffff;
        let end = address.wrapping_add(2) & 0x00ff_ffff;
        match self.cpu_pc_window {
            Some(window) => (
                self.window_read_word(window, address as u16),
                self.window_read(window, end as u16),
            ),
            None => {
                let low = self.peek(address);
                let high = self.peek(mid);
                (u16::from(low) | u16::from(high) << 8, self.peek(end))
            }
        }
    }

    /// Two consecutive operand bytes through the fetch window.
    #[inline]
    pub(crate) fn fetch_word(&mut self, address: u32) -> u16 {
        if let Some(bytes) = self.rom_operands {
            self.tick(self.cpu_mem_speed * 2);
            return bytes;
        }
        self.fetch_word_uncached(address)
    }

    #[inline(never)]
    fn fetch_word_uncached(&mut self, address: u32) -> u16 {
        if self.slow_fetch {
            return self.read_instruction_word(address, Wrap::Bank);
        }
        self.tick(self.cpu_mem_speed * 2);
        match self.cpu_pc_window {
            Some(window) => self.window_read_word(window, address as u16),
            None => {
                u16::from(self.peek(address))
                    | u16::from(self.peek(address.wrapping_add(1) & 0x00ff_ffff)) << 8
            }
        }
    }

    /// Work RAM offset for an S-CPU access. No board can claim banks
    /// `$7E-$7F` or the low 8 KiB of the system banks, so skip the decoder.
    /// The secondary processor sees cartridge I-RAM in the latter.
    #[cfg(not(feature = "trace"))]
    #[inline(always)]
    fn work_ram(&self, address: u32) -> Option<usize> {
        if self.secondary || self.in_dma {
            None
        } else if address & 0x40_e000 == 0 {
            Some(address as usize & 0x1fff)
        } else if address & 0xfe_0000 == 0x7e_0000 {
            Some(address as usize & 0x1_ffff)
        } else {
            None
        }
    }

    /// Read a byte from the bus.
    pub(crate) fn read(&mut self, address: u32) -> u8 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DataRead, 1);
        self.read_bus::<true>(address)
    }

    /// Slow instruction fetches have the same timing and side effects as
    /// data reads, but are not register data observations.
    pub(crate) fn read_instruction(&mut self, address: u32) -> u8 {
        self.read_bus::<false>(address)
    }

    fn read_bus<const DATA: bool>(&mut self, address: u32) -> u8 {
        #[cfg(not(feature = "trace"))]
        if let Some(index) = self.work_ram(address) {
            let value = self.wram[index];
            self.tick(bus::SLOW);
            return value;
        }
        let value = if self.secondary {
            self.read_secondary(address)
        } else {
            self.peek(address)
        };
        #[cfg(feature = "registers")]
        if DATA && let Some(port) = register_address(address) {
            crate::registers::read(port, value);
        }
        if !self.secondary {
            self.charge(address, 1);
        }
        value
    }

    /// Write a byte to the bus.
    pub(crate) fn write(&mut self, value: u8, address: u32) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DataWrite, 1);
        #[cfg(feature = "registers")]
        if let Some(port) = register_address(address) {
            crate::registers::write(port, value);
        }
        #[cfg(not(feature = "trace"))]
        if let Some(index) = self.work_ram(address) {
            self.wram[index] = value;
            self.tick(bus::SLOW);
            return;
        }
        if self.secondary {
            // Snes9x af870e0 S9xSA1SetByte, unlike S9xSA1GetByte, does
            // not add bus cycles for stores on the secondary processor.
            let board = &mut self.sa1.as_mut().unwrap().board;
            if let Some(index) = internal_ram(address) {
                board.iram[index] = value;
                return;
            }
            board.write(address, value, true, &mut self.cart);
            self.clock.cycles += std::mem::take(&mut board.stream_cycles);
            return;
        }
        self.poke(value, address);
        self.charge(address, 1);
    }

    /// SA-1 data read, including its cycles.
    #[inline]
    fn read_secondary(&mut self, address: u32) -> u8 {
        let board = &mut self.sa1.as_mut().unwrap().board;
        if let Some(index) = internal_ram(address) {
            let value = board.iram[index];
            self.tick(bus::FAST);
            return value;
        }
        let (value, rom) = board.read_secondary(address, &self.cart, self.open_bus);
        self.clock.cycles += std::mem::take(&mut board.stream_cycles);
        self.tick(if rom {
            self.cpu_mem_speed
        } else {
            self.speed(address)
        });
        value
    }

    /// Read a word; the second byte follows `wrap`.
    pub(crate) fn read_word(&mut self, address: u32, wrap: Wrap) -> u16 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DataRead, 2);
        self.read_bus_word::<true>(address, wrap)
    }

    pub(crate) fn read_instruction_word(&mut self, address: u32, wrap: Wrap) -> u16 {
        self.read_bus_word::<false>(address, wrap)
    }

    fn read_bus_word<const DATA: bool>(&mut self, address: u32, wrap: Wrap) -> u16 {
        let mask = 0x0fff
            & match wrap {
                Wrap::Page => 0xff,
                Wrap::Bank => 0xffff,
                Wrap::None => 0xff_ffff,
            };
        if self.secondary || address & mask == mask {
            // Any wrap falls on the last byte of a 256-byte page.
            if self.secondary
                && address & 0xff != 0xff
                && let Some(index) = internal_ram(address)
            {
                let iram = &self.sa1.as_ref().unwrap().board.iram;
                let bytes = [iram[index], iram[(index + 1) % iram.len()]];
                self.open_bus = bytes[0];
                self.tick(bus::FAST * 2);
                return u16::from_le_bytes(bytes);
            }
            let low = self.read_bus::<DATA>(address);
            self.open_bus = low;
            let high = self.read_bus::<DATA>(bus::next_byte_address(address, wrap));
            return u16::from(low) | u16::from(high) << 8;
        }
        #[cfg(not(feature = "trace"))]
        if let Some(index) = self.work_ram(address) {
            // The page check above keeps the second byte in range.
            let value = u16::from_le_bytes([self.wram[index], self.wram[(index + 1) % WRAM_SIZE]]);
            self.tick(bus::SLOW * 2);
            return value;
        }
        let next = address.wrapping_add(1) & 0x00ff_ffff;
        match self.target(address) {
            Target::Wram(index) => {
                let low = self.wram[index];
                let high = *self.wram.get(index + 1).unwrap_or(&0);
                self.charge(address, 2);
                u16::from(low) | u16::from(high) << 8
            }
            Target::Rom(index) => {
                let value = self.cart.rom_read_word(index);
                self.charge(address, 2);
                value
            }
            Target::Sram(index) => {
                let value = self.cart.sram_read_word(index);
                self.charge(address, 2);
                value
            }
            Target::Sa1(addr) if sa1_memory(addr) => {
                let low = self.sa1_port(addr, None);
                let high = self.sa1_port(next, None);
                self.charge(address, 2);
                u16::from(low) | u16::from(high) << 8
            }
            Target::Ppu(_) if self.dma_active() => {
                let low = self.read_bus::<DATA>(address);
                self.open_bus = low;
                let high = self.read_bus::<DATA>(next);
                u16::from(low) | u16::from(high) << 8
            }
            Target::Ppu(_) | Target::Io(_) | Target::Device(_) | Target::Sa1(_) => {
                let low = self.read_bus::<DATA>(address);
                let high = self.read_register_next::<DATA>(next);
                u16::from(low) | u16::from(high) << 8
            }
            Target::Open => {
                self.charge(address, 2);
                let low = self.open_bus;
                u16::from(low) | u16::from(low) << 8
            }
        }
    }

    /// Second byte of a register word access: the register number wraps
    /// within the 16-bit offset and stays in its own register space.
    fn read_register_next<const DATA: bool>(&mut self, next: u32) -> u8 {
        let value = match self.target(next) {
            Target::Ppu(_) => self.peek_ppu(next as u16),
            Target::Sa1(addr) => self.sa1_port(addr, None),
            Target::Device(offset) => self.cart.device_read(offset, self.open_bus),
            _ => self.peek_io(next as u16),
        };
        #[cfg(feature = "registers")]
        if DATA && let Some(port) = register_address(next) {
            crate::registers::read(port, value);
        }
        self.charge(next, 1);
        value
    }

    /// Write a word low byte first.
    pub(crate) fn write_word(&mut self, value: u16, address: u32, wrap: Wrap) {
        self.write_word_ordered(value, address, wrap, false);
    }

    /// Write a word high byte first.
    pub(crate) fn write_word_high_first(&mut self, value: u16, address: u32, wrap: Wrap) {
        self.write_word_ordered(value, address, wrap, true);
    }

    fn write_word_ordered(&mut self, value: u16, address: u32, wrap: Wrap, high_first: bool) {
        let mask = 0x0fff
            & match wrap {
                Wrap::Page => 0xff,
                Wrap::Bank => 0xffff,
                Wrap::None => 0xff_ffff,
            };
        if self.secondary || address & mask == mask {
            let next = bus::next_byte_address(address, wrap);
            if !high_first {
                self.write(value as u8, address);
            }
            self.write((value >> 8) as u8, next);
            if high_first {
                self.write(value as u8, address);
            }
            return;
        }
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DataWrite, 2);
        let next = address.wrapping_add(1) & 0x00ff_ffff;
        let (low, high) = (value as u8, (value >> 8) as u8);
        #[cfg(not(feature = "trace"))]
        if let Some(index) = self.work_ram(address) {
            self.wram[index] = low;
            self.wram[(index + 1) % WRAM_SIZE] = high;
            self.tick(bus::SLOW * 2);
            return;
        }
        match self.target(address) {
            Target::Wram(index) => {
                #[cfg(feature = "trace")]
                {
                    if address < 0x200 {
                        crate::trace::variable(self.clock.absolute, address, low);
                        crate::trace::variable(self.clock.absolute, next, high);
                    }
                    watch(address, b'w', low, self.clock.absolute);
                    watch(next, b'w', high, self.clock.absolute);
                }
                self.wram[index] = low;
                if let Some(byte) = self.wram.get_mut(index + 1) {
                    *byte = high;
                }
                self.charge(address, 2);
            }
            Target::Sram(index) => {
                self.cancel_sa1_idle();
                self.cart.sram_write(index, low);
                self.cart.sram_write(index + 1, high);
                self.charge(address, 2);
            }
            Target::Sa1(addr) if sa1_memory(addr) => {
                self.sa1_port(addr, Some(low));
                self.sa1_port(next, Some(high));
                self.charge(address, 2);
            }
            Target::Ppu(reg) if self.dma_active() => {
                if address & 0xff00 != 0x2100 {
                    self.poke_ppu(low, reg);
                }
                if next & 0xff00 != 0x2100 {
                    self.poke_ppu(high, next as u16);
                }
            }
            Target::Ppu(_) | Target::Io(_) | Target::Device(_) | Target::Sa1(_) => {
                let (first, second) = if high_first {
                    (next, address)
                } else {
                    (address, next)
                };
                let (first_value, second_value) =
                    if high_first { (high, low) } else { (low, high) };
                self.write_register(first_value, first);
                self.write_register(second_value, second);
            }
            Target::Rom(_) | Target::Open => self.charge(address, 2),
        }
    }

    /// Write one byte of a register word access at `address` (already
    /// advanced), charging the access.
    fn write_register(&mut self, value: u8, address: u32) {
        #[cfg(feature = "registers")]
        if let Some(port) = register_address(address) {
            crate::registers::write(port, value);
        }
        crate::trace::register(self.clock.absolute, address, value, true);
        match self.target(address) {
            Target::Ppu(reg) => self.poke_ppu(value, reg),
            Target::Sa1(addr) => {
                self.sa1_port(addr, Some(value));
            }
            Target::Device(offset) => self.write_device(offset, value),
            _ => self.poke_io(value, address as u16),
        }
        self.charge(address, 1);
    }

    /// Read the PPU register space (`$2000-$3FFF`). The DMA engine can
    /// only reach bus B for reverse transfers.
    pub(crate) fn peek_ppu(&mut self, mut reg: u16) -> u8 {
        if self.dma_active() && !self.dma_reverse {
            // Bus B is not reachable by forward transfers.
            return self.open_bus;
        }
        if reg & 0xffc0 == 0x2140 {
            return self.apu_read_port((reg & 3) as u8);
        }
        if self.dma_active() && reg > 0x21ff {
            reg = 0x2100 | reg & 0xff;
        }
        if reg == 0x2800
            && let Some(clock) = self.cart.device.clock_mut()
        {
            return clock.read();
        }
        // $2181-$2183 are write-only and return CPU open bus, even for DMA.
        if (0x2100..=0x2180).contains(&reg) {
            return self.read_ppu_reg(reg);
        }
        self.open_bus
    }

    /// Read a PPU register, applying the side effects that need the whole
    /// machine (counter latches, work RAM).
    fn read_ppu_reg(&mut self, reg: u16) -> u8 {
        match reg {
            0x2137 => {
                self.latch_counters();
                self.ppu.open_bus1
            }
            0x213f => {
                self.ppu.v_beam_flip = false;
                self.ppu.h_beam_flip = false;
                let byte = self.ppu.open_bus2 & 0x20
                    | self.fill[0x213f] & 0xc0
                    | if self.ppu.pal { 0x10 } else { 0 }
                    | crate::ppu::MODEL_5C78;
                self.fill[0x213f] &= !0x40;
                self.ppu.open_bus2 = byte;
                byte
            }
            0x2180 if self.in_wram_dma => self.open_bus,
            0x2180 => {
                let value = self.wram[self.ppu.wram as usize & 0x1_ffff];
                self.ppu.wram = self.ppu.wram.wrapping_add(1) & 0x1_ffff;
                value
            }
            _ => self.ppu.read_reg(reg),
        }
    }

    /// Write the PPU register space. The DMA engine addresses bus B by the
    /// low byte of the register.
    pub(crate) fn poke_ppu(&mut self, value: u8, mut reg: u16) {
        if reg & 0xffc0 == 0x2140 {
            self.apu_write_port(value, (reg & 3) as u8);
            return;
        }
        if self.dma_active() {
            if self.dma_reverse {
                return;
            }
            if reg > 0x21ff {
                reg = 0x2100 | reg & 0xff;
            }
        }
        if reg == 0x2801
            && let Some(clock) = self.cart.device.clock_mut()
        {
            clock.write(value);
            return;
        }
        if reg <= 0x2183 {
            match reg {
                0x2180 => {
                    if !self.in_wram_dma {
                        let index = self.ppu.wram as usize & 0x1_ffff;
                        #[cfg(feature = "trace")]
                        watch(index as u32, b'W', value, self.clock.cycles as u64);
                        self.wram[index] = value;
                        self.ppu.wram = self.ppu.wram.wrapping_add(1) & 0x1_ffff;
                    }
                }
                0x2181..=0x2183 => {
                    if !self.in_wram_dma {
                        let word = u32::from(value);
                        self.ppu.wram = match reg {
                            0x2181 => self.ppu.wram & 0x1ff00 | word,
                            0x2182 => self.ppu.wram & 0x100ff | word << 8,
                            _ => self.ppu.wram & 0x0ffff | word << 16,
                        } & 0x1_ffff;
                    }
                }
                // Read-only result and status registers: the write is
                // dropped and does not replace the latched value (`$213f`
                // bit 7 is the frame parity the short scanline follows).
                0x2134..=0x213f => {}
                #[cfg(feature = "trace")]
                0x2122 if crate::trace::cgram_log() => {
                    let cgadd = self.ppu.cgadd;
                    let high = self.ppu.cgflip;
                    self.ppu.write_reg(
                        value,
                        reg,
                        self.fill[usize::from(reg)],
                        self.clock.v,
                        self.screen_height(),
                    );
                    if high {
                        crate::trace::cgram(
                            self.clock.v,
                            self.clock.cycles,
                            self.dma_active(),
                            u16::from(cgadd),
                            self.ppu.cgdata[usize::from(cgadd)],
                        );
                    }
                }
                _ => {
                    let v = self.clock.v;
                    #[cfg(feature = "trace")]
                    {
                        if reg == 0x2104 {
                            crate::trace::oam_write(
                                v,
                                self.clock.cycles,
                                self.dma_active(),
                                self.ppu.oam_flip,
                                self.ppu.oam_addr,
                                value,
                            );
                        }
                        crate::trace::ppu_reg(v, self.clock.cycles, reg, value);
                        if reg == 0x2118 || reg == 0x2119 {
                            crate::trace::vram_write(
                                v,
                                self.clock.cycles,
                                reg,
                                self.ppu.vma.address,
                                value,
                            );
                        }
                    }
                    self.ppu.write_reg(
                        value,
                        reg,
                        self.fill[usize::from(reg)],
                        v,
                        self.screen_height(),
                    );
                }
            }
            if !(0x2134..=0x213f).contains(&reg) {
                self.fill[usize::from(reg)] = value;
            }
        }
    }

    /// Read the CPU register space (`$4000-$5FFF`).
    fn peek_io(&mut self, reg: u16) -> u8 {
        match reg {
            0x4016 | 0x4017 => self.joypad_read(reg),
            0x4210..=0x421f => self.read_status(reg),
            0x4300..=0x437f if !self.dma_active() => self.dma.read_register(reg),
            _ => self.open_bus,
        }
    }

    /// Write the CPU register space.
    fn poke_io(&mut self, value: u8, reg: u16) {
        match reg {
            0x4016 => self.joypad_latch(value),
            0x4017 => {}
            0x4200..=0x421f => self.write_cpu_register(value, reg),
            0x4300..=0x437f if !self.dma_active() => self.dma.write_register(value, reg),
            _ => self.fill[usize::from(reg)] = value,
        }
    }
}

/// Address range whose reads and writes the `trace` feature reports,
/// from the `RETROFLUX_WATCH_LO` and `RETROFLUX_WATCH_HI` environment
/// variables (inclusive; the upper bound defaults to the lower one). A
/// range inside `$0000-$ffff` matches that offset in every bank.
/// Print a read or write of a watched address.
#[cfg(feature = "trace")]
fn watch(address: u32, direction: u8, value: u8, cycles: u64) {
    if watch_address(address) {
        println!(
            "{cycles:08x}   WATCH {} {address:06x}={value:02x}",
            char::from(direction)
        );
    }
}

#[cfg(feature = "trace")]
fn watch_address(address: u32) -> bool {
    static WATCH: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    let watch = *WATCH.get_or_init(|| {
        std::env::var_os("RETROFLUX_WATCH")?;
        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|text| u32::from_str_radix(text.trim_start_matches("0x"), 16).ok())
        };
        let lo = env("RETROFLUX_WATCH_LO")?;
        let hi = match std::env::var_os("RETROFLUX_WATCH_HI") {
            Some(_) => env("RETROFLUX_WATCH_HI")?,
            None => lo,
        };
        Some((lo, hi))
    });
    watch.is_some_and(|(lo, hi)| {
        let probed = if hi <= 0xffff {
            address & 0xffff
        } else {
            address
        };
        (lo..=hi).contains(&probed)
    })
}

/// Whether the `trace` feature reports every charged cycle group
/// (`RETROFLUX_CYCLES`), for comparing event boundaries with the
/// reference.
#[cfg(feature = "trace")]
fn cycles_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RETROFLUX_CYCLES").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_banks_and_fetch_windows_follow_cartridge_mirroring() {
        use crate::cart::{Layout, mirror};
        // Include partial and non-power-of-two blocks and both LoROM
        // mappings of the high half of the battery RAM banks.
        for (layout, size, sram) in [
            (Layout::LoRom, 0x18_0000, 0),
            (Layout::LoRom, 0x12_2000, 3),
            (Layout::LoRom, 0x20_0000, 6),
            (Layout::HiRom, 0x18_2000, 3),
        ] {
            let mut rom = vec![0; size];
            let header = if layout == Layout::LoRom {
                0x7fc0
            } else {
                0xffc0
            };
            rom[header + 0x15] = if layout == Layout::LoRom { 0x20 } else { 0x21 };
            rom[header + 0x18] = sram;
            rom[header + 0x1c..header + 0x20].copy_from_slice(&[0x11, 0x22, 0xee, 0xdd]);
            rom[header + 0x3d] = 0xc0;
            let sys = System::new(Cartridge::load(&rom).unwrap());
            assert_eq!(sys.cart.layout(), layout);
            for bank in 0..=255u32 {
                for offset in [
                    0, 0x1fff, 0x2000, 0x3fff, 0x4000, 0x5fff, 0x6000, 0x7fff, 0x8000, 0xffff,
                ] {
                    let address = bank << 16 | offset;
                    let target = match (bank, offset) {
                        (0x7e | 0x7f, _) => Target::Wram(address as usize & 0x1ffff),
                        (0..=0x3f | 0x80..=0xbf, 0..=0x1fff) => Target::Wram(offset as usize),
                        (0..=0x3f | 0x80..=0xbf, 0x2000..=0x3fff) => Target::Ppu(offset as u16),
                        (0..=0x3f | 0x80..=0xbf, 0x4000..=0x5fff) => Target::Io(offset as u16),
                        _ if let Some(index) = sys.cart.sram_index(address) => Target::Sram(index),
                        (0..=0x3f | 0x80..=0xbf, 0x6000..=0x7fff) => Target::Open,
                        _ => {
                            let (block, mask) = match layout {
                                Layout::LoRom => ((bank & 0x7f) * 0x8000, 0x7fff),
                                Layout::HiRom => (bank * 0x10000, 0xffff),
                            };
                            let base = mirror(size, block as usize);
                            let index = base + (offset & mask) as usize;
                            let window = match layout {
                                Layout::LoRom => base as i64 - i64::from(offset & 0x8000),
                                Layout::HiRom => mirror(size, index & !0xffff) as i64,
                            };
                            assert_eq!(sys.pc_window(address), Some(PcWindow::Rom(window)));
                            Target::Rom(index)
                        }
                    };
                    assert_eq!(sys.target(address), target, "{address:06x}");
                }
            }
        }
    }

    /// `$2134-$213f` are read-only result and status registers. A game
    /// that stores to the whole `$2100-$213f` range while the frame
    /// parity bit is set (Lion King does) must not reset the field the
    /// short scanline of each odd frame follows.
    #[test]
    fn writes_to_read_only_status_registers_keep_the_frame_parity() {
        let cart = crate::cart::Cartridge::load(&[0u8; 0x8000]).unwrap();
        let mut sys = System::new(cart);
        sys.power_on();
        sys.tick(crate::clock::H_MAX * 263);
        let field = sys.peek(0x0000_213f) & 0x80;
        assert_ne!(field, 0, "one frame later the odd field is current");

        sys.poke(0x00, 0x0000_213f);

        assert_eq!(sys.peek(0x0000_213f) & 0x80, field);
        assert_eq!(sys.fill[0x213f] & 0x80, field);
    }
}
