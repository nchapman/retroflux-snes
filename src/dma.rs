//! General-purpose DMA and horizontal-blank DMA (HDMA).
//!
//! The DMA engine owns the bus while it runs: its accesses are not charged
//! individually. Instead every transferred byte costs eight master clocks,
//! during which scheduler events (including HDMA on other channels) still
//! fire.

use crate::bus::SLOW;

use super::io::DMA_CPU_SYNC;
use crate::system::System;
use crate::system::Target;

/// Register offsets written per unit for each transfer mode.
const MODE_OFFSETS: [&[u8]; 8] = [
    &[0],
    &[0, 1],
    &[0, 0],
    &[0, 0, 1, 1],
    &[0, 1, 2, 3],
    &[0, 1, 0, 1],
    &[0, 0],
    &[0, 0, 1, 1],
];

/// Ports whose writes only store data, in `$2100-$21FF`.
#[cfg(not(any(feature = "trace", feature = "registers")))]
fn is_data_port(port: u8) -> bool {
    matches!(port, 0x04 | 0x18 | 0x19 | 0x22 | 0x80)
}

/// Longest run of bytes copied at once: more than one scanline.
#[cfg(not(any(feature = "trace", feature = "registers")))]
const BURST: usize = 256;

/// Either direction occupies WRAM on bus A, blocking the WRAM port on bus B.
/// Check each byte because a transfer can cross a low WRAM mirror boundary.
fn uses_wram(bank: u8, address: u16) -> bool {
    matches!(bank, 0x7e | 0x7f) || (bank & 0x40 == 0 && address < 0x2000)
}

/// One DMA channel's registers.
pub(crate) struct Channel {
    /// Transfer from the PPU to memory instead of the other way.
    pub reverse: bool,
    /// HDMA reads its data through an indirect table.
    pub indirect: bool,
    /// Bit 5 of `$43x0`, stored but unused.
    pub unused_bit: bool,
    /// Decrement the source address.
    pub decrement: bool,
    /// Keep the source address fixed.
    pub fixed: bool,
    pub mode: u8,
    /// `$43x1`: destination register low byte.
    pub b_address: u8,
    /// `$43x2/$43x3`: source address.
    pub a_address: u16,
    /// `$43x4`: source bank.
    pub a_bank: u8,
    /// `$43x5/$43x6`: transfer count, or the HDMA indirect address.
    pub count: u16,
    /// `$43x7`: bank of the indirect table.
    pub indirect_bank: u8,
    /// `$43x8/$43x9`: HDMA table pointer.
    pub address: u16,
    /// `$43xA`: remaining lines in the current run.
    pub line_count: u8,
    /// The current run repeats until the table ends.
    pub repeat: bool,
    /// `$43xB`: stored but unused.
    pub unknown: u8,
    /// Whether the current scanline transfers data.
    pub do_transfer: bool,
}

impl Channel {
    fn new() -> Self {
        Self {
            reverse: true,
            indirect: true,
            unused_bit: true,
            decrement: true,
            fixed: true,
            mode: 7,
            b_address: 0xff,
            a_address: 0xffff,
            a_bank: 0xff,
            count: 0xffff,
            indirect_bank: 0xff,
            address: 0xffff,
            line_count: 0x7f,
            repeat: false,
            unknown: 0xff,
            do_transfer: false,
        }
    }
}

/// DMA engine state.
pub(crate) struct Dma {
    /// Channels 0-7.
    pub channels: [Channel; 8],
    /// Channels still active for HDMA this frame (`$420C` masked by ended ones).
    pub hdma_channels: u8,
    /// Channels whose HDMA table has terminated this frame.
    pub hdma_ended: u8,
    /// Channels HDMA touched while a general-purpose DMA was running.
    hdma_ran_in_dma: u8,
    /// Channel currently performing a transfer, if any.
    pub current: i8,
}

crate::state::record!(Channel {
    reverse,
    indirect,
    unused_bit,
    decrement,
    fixed,
    mode,
    b_address,
    a_address,
    a_bank,
    count,
    indirect_bank,
    address,
    line_count,
    repeat,
    unknown,
    do_transfer,
});

crate::state::record!(Dma {
    channels,
    hdma_channels,
    hdma_ended,
    hdma_ran_in_dma,
    current,
});

impl Dma {
    pub(crate) fn new() -> Self {
        Self {
            channels: std::array::from_fn(|_| Channel::new()),
            hdma_channels: 0,
            hdma_ended: 0,
            hdma_ran_in_dma: 0,
            current: -1,
        }
    }

    /// Read a DMA register (`$4300-$437F`).
    pub(crate) fn read_register(&self, reg: u16) -> u8 {
        let d = usize::from((reg >> 4) & 7);
        let c = &self.channels[d];
        match reg & 0x0f {
            0 => {
                u8::from(c.reverse) << 7
                    | u8::from(c.indirect) << 6
                    | u8::from(c.unused_bit) << 5
                    | u8::from(c.decrement) << 4
                    | u8::from(c.fixed) << 3
                    | (c.mode & 7)
            }
            1 => c.b_address,
            2 => c.a_address as u8,
            3 => (c.a_address >> 8) as u8,
            4 => c.a_bank,
            5 => c.count as u8,
            6 => (c.count >> 8) as u8,
            7 => c.indirect_bank,
            8 => c.address as u8,
            9 => (c.address >> 8) as u8,
            0xa => c.line_count ^ if c.repeat { 0x00 } else { 0x80 },
            0xb | 0xf => c.unknown,
            _ => 0,
        }
    }

    /// Write a DMA register (`$4300-$437F`).
    pub(crate) fn write_register(&mut self, value: u8, reg: u16) {
        let d = usize::from((reg >> 4) & 7);
        let c = &mut self.channels[d];
        match reg & 0x0f {
            0 => {
                c.reverse = value & 0x80 != 0;
                c.indirect = value & 0x40 != 0;
                c.unused_bit = value & 0x20 != 0;
                c.decrement = value & 0x10 != 0;
                c.fixed = value & 0x08 != 0;
                c.mode = value & 7;
            }
            1 => c.b_address = value,
            2 => c.a_address = (c.a_address & 0xff00) | u16::from(value),
            3 => c.a_address = (c.a_address & 0x00ff) | u16::from(value) << 8,
            4 => c.a_bank = value,
            5 => c.count = (c.count & 0xff00) | u16::from(value),
            6 => c.count = (c.count & 0x00ff) | u16::from(value) << 8,
            7 => c.indirect_bank = value,
            8 => c.address = (c.address & 0xff00) | u16::from(value),
            9 => c.address = (c.address & 0x00ff) | u16::from(value) << 8,
            0xa => {
                if value & 0x7f != 0 {
                    c.line_count = value & 0x7f;
                    c.repeat = value & 0x80 == 0;
                } else {
                    c.line_count = 128;
                    c.repeat = value & 0x80 != 0;
                }
            }
            0xb | 0xf => c.unknown = value,
            _ => {}
        }
    }
}

impl System {
    /// Bus A includes HDMA table and indirect-pointer reads. Observe only
    /// accesses the engine issues, not changes to channel state or cycles
    /// spent on skipped transfers (e.g. the WRAM-to-WRAM special case).
    fn dma_peek(&mut self, address: u32) -> u8 {
        let value = self.peek(address);
        #[cfg(feature = "registers")]
        if let Some(port) = crate::system::register_address(address) {
            crate::registers::read(port, value);
        }
        value
    }

    /// Write a byte as the DMA engine, without charging cycles.
    fn dma_poke(&mut self, value: u8, address: u32) {
        #[cfg(feature = "registers")]
        if let Some(port) = crate::system::register_address(address) {
            crate::registers::write(port, value);
        }
        self.poke(value, address)
    }

    /// Charge the eight clocks of one transferred byte and process the
    /// events that fall due. Returns false when HDMA used the same channel
    /// meanwhile, which aborts the transfer.
    fn dma_charge_byte(&mut self, channel: usize) -> bool {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DmaBytes, 1);
        self.tick(SLOW);
        self.process_due_events();
        if self.dma.hdma_ran_in_dma & (1 << channel) != 0 {
            self.dma.hdma_ran_in_dma = 0;
            return false;
        }
        self.dma.hdma_ran_in_dma = 0;
        true
    }

    /// Perform a general-purpose DMA on `channel` (`$420B`).
    pub(crate) fn dma_transfer(&mut self, channel: usize) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DmaTransfers, 1);
        self.in_dma = true;
        self.dma.current = channel as i8;
        let (reverse, b_address, a_bank, a_address) = {
            let c = &self.dma.channels[channel];
            (c.reverse, c.b_address, c.a_bank, c.a_address)
        };
        self.dma_reverse = reverse;
        let count = {
            let c = &self.dma.channels[channel];
            let n = c.count;
            if n == 0 { 0x1_0000 } else { u32::from(n) }
        };
        #[cfg(feature = "trace")]
        if std::env::var_os("RETROFLUX_DMATRACE").is_some() {
            let c = &self.dma.channels[channel];
            println!(
                "DMAS ch={channel} b={b_address:02x} bytes={count} a={a_bank:02x}:{:04x} mode={} rev={} v={:03} cyc={} nmi={} pos={}",
                c.a_address,
                c.mode,
                u8::from(reverse),
                self.clock.v,
                self.clock.cycles,
                u8::from(self.clock.nmi_pending),
                self.clock.nmi_trigger_pos
            );
        }
        let wram_to_wram = (a_bank == 0x7e || a_bank == 0x7f) && b_address == 0x80 && !reverse;
        if wram_to_wram {
            return self.dma_wram_to_wram(channel, count);
        }
        if !reverse && (b_address == 0x18 || b_address == 0x19) {
            crate::ppu::flush!(self.ppu, FlushCauseVramDma);
        }
        let (fixed, decrement, mode) = {
            let c = &self.dma.channels[channel];
            (c.fixed, c.decrement, c.mode)
        };
        // The decompressor advances internally; the DMA address stays put.
        let stream = !reverse && (a_bank == 0x50 || a_address == 0x4800) && self.cart.is_spc7110();
        let source = if fixed
            && !reverse
            && let Target::Rom(index) = self.target(u32::from(a_bank) << 16 | u32::from(a_address))
        {
            Some(index)
        } else {
            None
        };
        let mut decoder = self.cart.start_sdd1_dma(source);
        let inc: i32 = if stream || (fixed && decoder.is_none()) {
            0
        } else if decrement {
            -1
        } else {
            1
        };
        let offsets = MODE_OFFSETS[usize::from(mode)];
        let mut address = a_address;
        self.tick(SLOW);
        crate::trace::dma(
            self.clock.absolute,
            channel,
            count,
            u32::from(a_bank) << 16 | u32::from(a_address),
            b_address,
        );
        #[cfg(not(any(feature = "trace", feature = "registers")))]
        let to_data_port = !reverse
            && !stream
            && inc >= 0
            && decoder.is_none()
            && offsets
                .iter()
                .all(|&o| is_data_port(b_address.wrapping_add(o)));
        let mut index = 0;
        while index < count as usize {
            #[cfg(not(any(feature = "trace", feature = "registers")))]
            if to_data_port {
                let ports = offsets.iter().map(|&o| b_address + o);
                let ports = ports.cycle().skip(index % offsets.len());
                let moved = self.dma_burst(channel, inc, count as usize - index, ports);
                if moved != 0 {
                    address = address.wrapping_add(moved as u16 * inc as u16);
                    index += moved;
                    continue;
                }
            }
            let offset = offsets[index % offsets.len()];
            index += 1;
            self.in_wram_dma = decoder.is_none() && uses_wram(a_bank, address);
            let a_bus = u32::from(a_bank) << 16 | u32::from(address);
            let b_bus = 0x2100 + u16::from(b_address) + u16::from(offset);
            if reverse {
                let value = self.dma_read_ppu(b_bus);
                self.dma_poke(value, a_bus);
            } else {
                let value = match &mut decoder {
                    Some(stream) => stream.byte(self.cart.rom(), index - 1),
                    None => self.dma_peek(if stream { 0x4800 } else { a_bus }),
                };
                self.dma_write_ppu(value, b_bus);
            }
            self.in_wram_dma = false;
            let c = &mut self.dma.channels[channel];
            c.count = c.count.wrapping_sub(1);
            c.a_address = c.a_address.wrapping_add(inc as u16);
            address = address.wrapping_add(inc as u16);
            if !self.dma_charge_byte(channel) {
                self.dma_finish();
                return;
            }
        }
        self.dma_finish();
    }

    /// WRAM cannot supply its own data port. Only the time passes.
    fn dma_wram_to_wram(&mut self, channel: usize, count: u32) {
        self.tick(SLOW);
        for _ in 0..count {
            let c = &mut self.dma.channels[channel];
            c.count = c.count.wrapping_sub(1);
            c.a_address = c.a_address.wrapping_add(1);
            if !self.dma_charge_byte(channel) {
                break;
            }
        }
        self.dma_finish();
    }

    /// Copy plain memory to the OAM, VRAM, palette or WRAM data ports up to
    /// the next scheduler event, where the byte loop takes over. Nothing can
    /// observe or interrupt these bytes, and none of the ports can move the
    /// event. Returns the number of bytes moved, possibly none.
    #[cfg(not(any(feature = "trace", feature = "registers")))]
    fn dma_burst(
        &mut self,
        channel: usize,
        inc: i32,
        remaining: usize,
        ports: impl Iterator<Item = u8>,
    ) -> usize {
        #[cfg(test)]
        if tests::BYTE_LOOP.get() {
            return 0;
        }
        let c = &self.dma.channels[channel];
        let a_bus = u32::from(c.a_bank) << 16 | u32::from(c.a_address);
        let room =
            (i64::from(self.clock.next_event) - i64::from(self.clock.cycles) - 1) / i64::from(SLOW);
        // Every board maps memory in units of at least 4 KiB.
        let page = 0x1000 - (a_bus as usize & 0xfff);
        let n = remaining.min(BURST).min(room.max(0) as usize);
        let n = if inc == 0 { n } else { n.min(page) };
        if n < 2 || self.dma.hdma_ran_in_dma != 0 {
            return 0;
        }
        let mut bytes = [0; BURST];
        let read = if inc == 0 { 1 } else { n };
        if !self.dma_source(a_bus, &mut bytes[..read]) {
            return 0;
        }
        if inc == 0 {
            let value = bytes[0];
            bytes[..n].fill(value);
        }
        let (v, height) = (self.clock.v, self.screen_height());
        self.in_wram_dma = uses_wram((a_bus >> 16) as u8, a_bus as u16);
        for (&value, port) in bytes[..n].iter().zip(ports) {
            if matches!(port, 0x18 | 0x19) {
                self.fill[0x2100 + usize::from(port)] = value;
                self.ppu.write_vram(value, port == 0x19, v, height);
            } else {
                self.poke_ppu(value, 0x2100 | u16::from(port));
            }
        }
        self.in_wram_dma = false;
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::DmaBytes, n as u64);
        self.tick_unchecked(n as i32 * SLOW);
        let c = &mut self.dma.channels[channel];
        c.count = c.count.wrapping_sub(n as u16);
        c.a_address = c.a_address.wrapping_add(n as u16 * inc as u16);
        n
    }

    /// Read consecutive bytes from one block of memory. Returns false for
    /// anything whose reads have effects or depend on the open bus.
    #[cfg(not(any(feature = "trace", feature = "registers")))]
    fn dma_source(&mut self, address: u32, out: &mut [u8]) -> bool {
        let n = out.len();
        let source = match self.target(address) {
            Target::Wram(i) => self.wram.get(i..i + n),
            Target::Sram(i) => {
                let start = i & self.cart.sram_mask();
                (start + n - 1 <= self.cart.sram_mask())
                    .then(|| self.cart.sram().get(start..start + n))
                    .flatten()
            }
            Target::Rom(i) if i + n <= self.cart.size() => self.cart.rom().get(i..i + n),
            // The SA-1 doesn't run during a transfer.
            Target::Sa1(_) if crate::system::sa1_memory(address) => {
                let board = &mut self.sa1.as_mut().unwrap().board;
                if !board.host_can_poll(address) {
                    return false;
                }
                for (byte, address) in out.iter_mut().zip(address..) {
                    *byte = board.read(address, false, &self.cart, 0);
                }
                return true;
            }
            _ => None,
        };
        let Some(source) = source else {
            return false;
        };
        out.copy_from_slice(source);
        true
    }

    fn dma_finish(&mut self) {
        #[cfg(feature = "trace")]
        if std::env::var_os("RETROFLUX_DMATRACE").is_some() {
            println!(
                "DMAE cyc={} nmi={} pos={}",
                self.clock.cycles,
                u8::from(self.clock.nmi_pending),
                self.clock.nmi_trigger_pos
            );
        }
        if self.clock.nmi_pending {
            self.clock.nmi_trigger_pos = self.clock.cycles + super::io::NMI_DMA_DELAY;
        }
        self.in_dma = false;
        self.in_wram_dma = false;
        self.dma_reverse = false;
        self.dma.current = -1;
    }

    /// Start HDMA for the frame (V=0).
    pub(crate) fn dma_start_hdma(&mut self) {
        self.dma.hdma_channels = self.fill[0x420c];
        self.dma.hdma_ended = 0;
        #[cfg(feature = "trace")]
        if std::env::var_os("RETROFLUX_HDMATRACE").is_some() {
            println!(
                "HINIT v={:03} cyc={} hdma={:02x}",
                self.clock.v, self.clock.cycles, self.dma.hdma_channels
            );
        }
        let saved = (self.dma.current, self.dma_reverse);
        self.in_hdma = true;
        if self.dma.hdma_channels != 0 {
            self.tick_unchecked(DMA_CPU_SYNC);
        }
        for d in 0..8 {
            if self.dma.hdma_channels & (1 << d) != 0 {
                self.dma.current = d as i8;
                self.dma_reverse = self.dma.channels[d].reverse;
                self.dma.channels[d].address = self.dma.channels[d].a_address;
                if !self.hdma_read_line_count(d) {
                    self.dma.hdma_channels &= !(1 << d);
                    self.dma.hdma_ended |= 1 << d;
                }
            } else {
                self.dma.channels[d].do_transfer = false;
            }
        }
        self.in_hdma = false;
        self.dma.hdma_ran_in_dma = if self.in_dma {
            self.dma.hdma_channels
        } else {
            0
        };
        self.dma.current = saved.0;
        self.dma_reverse = saved.1;
    }

    /// Read the next line-count byte of channel `d`'s table. Returns false
    /// when the table has ended.
    fn hdma_read_line_count(&mut self, d: usize) -> bool {
        let (bank, address, indirect) = {
            let c = &self.dma.channels[d];
            (c.a_bank, c.address, c.indirect)
        };
        let line = self.dma_peek(u32::from(bank) << 16 | u32::from(address));
        self.tick(SLOW);
        if line == 0 {
            let ended = if indirect {
                if self.dma.hdma_channels & (0xfe << d) != 0 {
                    let address = address.wrapping_add(1);
                    self.tick(SLOW * 2);
                    let count = self.dma_peek_word(u32::from(bank) << 16 | u32::from(address));
                    (address.wrapping_add(1), Some(count))
                } else {
                    self.tick(SLOW);
                    (address.wrapping_add(1), None)
                }
            } else {
                (address, None)
            };
            let c = &mut self.dma.channels[d];
            c.repeat = false;
            c.line_count = 128;
            if let Some(count) = ended.1 {
                c.count = count;
            }
            c.address = ended.0.wrapping_add(1);
            return false;
        }
        let (repeat, line_count) = if line == 0x80 {
            (true, 128)
        } else {
            (line & 0x80 == 0, line & 0x7f)
        };
        let address = address.wrapping_add(1);
        {
            let c = &mut self.dma.channels[d];
            c.repeat = repeat;
            c.line_count = line_count;
            c.address = address;
            c.do_transfer = true;
        }
        if indirect {
            self.tick(SLOW * 2);
            let count = self.dma_peek_word(u32::from(bank) << 16 | u32::from(address));
            let c = &mut self.dma.channels[d];
            c.count = count;
            c.address = address.wrapping_add(2);
        }
        true
    }

    /// Read two bytes as the DMA engine, the second within the bank.
    fn dma_peek_word(&mut self, address: u32) -> u16 {
        let low = self.dma_peek(address);
        let high = self.dma_peek(address & 0x00ff_0000 | (address + 1) & 0xffff);
        u16::from(low) | u16::from(high) << 8
    }

    /// Whether a DMA read at `address` comes straight from a RAM or ROM
    /// block (the reference fast path). This affects HDMA's open-bus latch
    /// but not whether the transfer occupies WRAM.
    fn dma_fast_source(&self, address: u32, first: u16, bytes: u16) -> bool {
        if usize::from(first & 0x0fff) + usize::from(bytes) >= 0x1000 {
            return false;
        }
        match self.target(address) {
            Target::Wram(_) | Target::Rom(_) => true,
            Target::Sram(_) => self.cart.direct_ram(),
            _ => false,
        }
    }

    /// Run the per-line HDMA transfers.
    pub(crate) fn dma_transfer_hdma(&mut self) {
        let channels = self.dma.hdma_channels;
        #[cfg(feature = "trace")]
        if std::env::var_os("RETROFLUX_HDMATRACE").is_some() {
            self.trace_hdma("HDMA", channels);
        }
        self.in_hdma = true;
        self.dma.hdma_ran_in_dma = if self.in_dma { channels } else { 0 };
        let saved_wram = self.in_wram_dma;
        let saved_current = (self.dma.current, self.dma_reverse);
        self.tick_unchecked(DMA_CPU_SYNC);
        for d in 0..8 {
            if channels & (1 << d) == 0 {
                continue;
            }
            self.in_wram_dma = false;
            self.dma.current = d as i8;
            let c = &self.dma.channels[d];
            self.dma_reverse = c.reverse;
            let (iaddr, ibank) = if c.indirect {
                (c.count, c.indirect_bank)
            } else {
                (c.address, c.a_bank)
            };
            let (mode, b_address, do_transfer) = (c.mode, c.b_address, c.do_transfer);
            let offsets = MODE_OFFSETS[usize::from(mode)];
            let fast = self.dma_fast_source(
                u32::from(ibank) << 16 | u32::from(iaddr),
                iaddr,
                offsets.len() as u16,
            );
            if do_transfer {
                #[cfg(feature = "profile")]
                {
                    crate::profile::add(crate::profile::HdmaTransfers, 1);
                    crate::profile::add(crate::profile::HdmaBytes, offsets.len() as u64);
                }
                for (n, &offset) in offsets.iter().enumerate() {
                    // Data bytes come from consecutive addresses; the
                    // register offset only selects the destination.
                    let word = iaddr.wrapping_add(n as u16);
                    let source = u32::from(ibank) << 16 | u32::from(word);
                    let reg = 0x2100 + u16::from(b_address) + u16::from(offset);
                    self.in_wram_dma = uses_wram(ibank, word);
                    if self.dma_reverse {
                        let value = self.dma_read_ppu(reg);
                        self.dma_poke(value, source);
                    } else {
                        let value = self.dma_peek(source);
                        self.dma_write_ppu(value, reg);
                        // The fast path leaves the second byte of the last
                        // pair on the CPU data bus.
                        if fast && ((mode == 1 && n == 1) || (mode == 5 && n == 3)) {
                            self.open_bus = value;
                        }
                    }
                    self.tick(SLOW);
                }
                self.in_wram_dma = false;
            }
        }
        // The line-count access of every channel follows all the data
        // transfers, so later channels write their bytes before the
        // earlier ones pay for the next line count.
        for d in 0..8 {
            if channels & (1 << d) == 0 {
                continue;
            }
            let c = &mut self.dma.channels[d];
            if c.do_transfer {
                let bytes = MODE_OFFSETS[usize::from(c.mode)].len() as u16;
                if c.indirect {
                    c.count = c.count.wrapping_add(bytes);
                } else {
                    c.address = c.address.wrapping_add(bytes);
                }
            }
            c.do_transfer = !c.repeat;
            c.line_count = c.line_count.wrapping_sub(1);
            if c.line_count == 0 {
                if !self.hdma_read_line_count(d) {
                    self.dma.hdma_channels &= !(1 << d);
                    self.dma.hdma_ended |= 1 << d;
                    self.dma.channels[d].do_transfer = false;
                }
            } else {
                self.tick(SLOW);
            }
        }
        self.in_hdma = false;
        self.in_wram_dma = saved_wram;
        self.dma.current = saved_current.0;
        self.dma_reverse = saved_current.1;
        #[cfg(feature = "trace")]
        if std::env::var_os("RETROFLUX_HDMATRACE").is_some() {
            self.trace_hdma("HDMAE", self.dma.hdma_channels);
        }
    }

    /// Print the active HDMA channels and their per-line state.
    #[cfg(feature = "trace")]
    fn trace_hdma(&self, tag: &str, channels: u8) {
        print!(
            "{tag} v={:03} cyc={} byte={channels:02x}",
            self.clock.v, self.clock.cycles
        );
        for d in 0..8 {
            if channels & (1 << d) != 0 {
                let c = &self.dma.channels[d];
                print!(
                    " ch{d}:do={} rep={} lc={} ind={} mode={} b={:02x} a={:02x}:{:04x}",
                    u8::from(c.do_transfer),
                    u8::from(c.repeat),
                    c.line_count,
                    u8::from(c.indirect),
                    c.mode,
                    c.b_address,
                    c.a_bank,
                    c.address
                );
            }
        }
        println!();
    }

    /// Write a PPU register as the DMA engine (destination `$2100-$21FF`).
    fn dma_write_ppu(&mut self, value: u8, reg: u16) {
        // Transfer-mode offsets wrap within the eight-bit B-bus port.
        #[cfg(feature = "registers")]
        crate::registers::write(0x2100 | u32::from(reg & 0xff), value);
        self.poke_ppu(value, reg);
    }

    /// Read a PPU register as the DMA engine (reverse transfers).
    fn dma_read_ppu(&mut self, reg: u16) -> u8 {
        let value = self.peek_ppu(reg);
        #[cfg(feature = "registers")]
        crate::registers::read(0x2100 | u32::from(reg & 0xff), value);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Move every byte through the general loop.
        pub(super) static BYTE_LOOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Transfers that cross pages, lines and HDMA must not depend on how
    /// many bytes move at a time.
    #[test]
    fn bursts_match_the_byte_loop() {
        let run = |byte_loop, sa1: bool, mode: u8, port: u8, source: u32, count: u16| {
            BYTE_LOOP.set(byte_loop);
            let mut rom: Vec<u8> = (0..0x1_0000u32).map(|i| (i * 7 + (i >> 8)) as u8).collect();
            rom[0x7fc0..0x7fe0].fill(0);
            if sa1 {
                rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 6, 5]);
            }
            let mut sys = System::new(crate::cart::Cartridge::load(&rom).unwrap());
            sys.power_on();
            for (i, byte) in sys.wram.iter_mut().enumerate() {
                *byte = (i * 5 + (i >> 8)) as u8;
            }
            if let Some(chip) = &mut sys.sa1 {
                for (i, byte) in chip.board.iram.iter_mut().enumerate() {
                    *byte = (i * 3) as u8;
                }
            }
            sys.poke(0x80, 0x2100);
            sys.poke(if port == 0x18 { 0x80 } else { 0x84 }, 0x2115);
            let [low, high, bank, _] = source.to_le_bytes();
            let [count_low, count_high] = count.to_le_bytes();
            for (reg, value) in [
                (0x4300, mode),
                (0x4301, port),
                (0x4302, low),
                (0x4303, high),
                (0x4304, bank),
                (0x4305, count_low),
                (0x4306, count_high),
                // Channel 1 HDMA interrupts the transfer on every line.
                (0x4310, 0),
                (0x4311, 0x21),
                (0x4312, 0),
                (0x4313, 0x10),
                (0x4314, 0x7e),
            ] {
                sys.dma.write_register(value, reg);
            }
            sys.poke(2, 0x420c);
            sys.write(1, 0x420b);
            BYTE_LOOP.set(false);
            let c = &sys.dma.channels[0];
            let registers = (c.count, c.a_address, sys.clock.cycles, sys.clock.absolute);
            (
                registers,
                sys.clock.v,
                sys.ppu.vram.to_vec(),
                sys.fill.to_vec(),
                (
                    sys.wram.to_vec(),
                    sys.ppu.wram,
                    sys.ppu.oam.to_vec(),
                    sys.ppu.cgdata.to_vec(),
                ),
            )
        };
        for (mode, port, source, count) in [
            (1, 0x18, 0x7e_2ff1, 0x3003),
            (1, 0x18, 0x00_1ff0, 0x0040), // leaves low WRAM for registers
            (0, 0x19, 0x7f_fff0, 0x0100), // wraps within the bank
            (2, 0x18, 0x00_8123, 0x0801),
            (5, 0x18, 0x01_fff0, 0x0100),
            (2, 0x04, 0x00_8100, 0x0220),
            (2, 0x22, 0x7e_2f81, 0x0200),
            (0, 0x80, 0x00_8f00, 0x2300),
            (0, 0x80, 0x00_1f00, 0x0200), // WRAM cannot fill itself
            (9, 0x18, 0x7e_2fff, 0x3001), // fixed source
            (8, 0x80, 0x00_8f03, 0x2300),
            (8, 0x80, 0x00_1f00, 0x0200),
            (8, 0x04, 0x00_2134, 0x0100), // fixed register
        ] {
            assert!(
                run(false, false, mode, port, source, count)
                    == run(true, false, mode, port, source, count),
                "mode {mode} port {port:02x} source {source:06x}"
            );
        }
        for (source, count) in [
            (0x00_37c0, 0x0200), // I-RAM, across its 2 KiB block
            (0x00_6f80, 0x0220), // BW-RAM window
            (0x40_0ff0, 0x0100),
            (0x00_22c0, 0x0100), // ports with read effects
        ] {
            for mode in [0, 8] {
                assert!(
                    run(false, true, mode, 0x04, source, count)
                        == run(true, true, mode, 0x04, source, count),
                    "SA-1 mode {mode} source {source:06x}"
                );
            }
        }
        // Guard against comparing two empty transfers.
        assert!(
            run(false, false, 1, 0x18, 0x7e_2ff1, 0x3003).2[..0x2000]
                .iter()
                .any(|&b| b != 0)
        );
    }

    /// Start HDMA on channel 0 in `mode`, reading `table` from Work RAM
    /// at `$7E:1000` into `$2118`, then run one line's transfer with the
    /// VRAM address at zero and stepping only on high-byte writes. Returns
    /// the machine and the transfer cost.
    fn one_line(mode: u8, table: &[u8]) -> (System, i32) {
        let cart = crate::cart::Cartridge::load(&[0u8; 0x8000]).unwrap();
        let mut sys = System::new(cart);
        sys.power_on();
        sys.wram[0x1000..0x1000 + table.len()].copy_from_slice(table);
        for (reg, value) in [
            (0x4300, mode),
            (0x4301, 0x18),
            (0x4302, 0x00),
            (0x4303, 0x10),
            (0x4304, 0x7e),
        ] {
            sys.dma.write_register(value, reg);
        }
        sys.poke(0x80, 0x0000_2115);
        sys.poke(0x01, 0x0000_420c);
        sys.dma_start_hdma();
        let before = sys.clock.cycles;
        sys.dma_transfer_hdma();
        let cost = sys.clock.cycles - before;
        (sys, cost)
    }

    /// Modes 2 and 6 write two bytes to the same register per line: both
    /// reach the PPU and both are charged, plus the CPU sync and the
    /// line-count overhead.
    #[test]
    fn hdma_two_register_mode_writes_both_bytes_per_line() {
        for mode in [2, 6] {
            let (sys, cost) = one_line(mode, &[2, 0x5a, 0xa5, 0x11, 0x22, 0]);
            assert_eq!(
                sys.ppu.vram[0], 0xa5,
                "mode {mode}: second byte reaches the register"
            );
            assert_eq!(sys.ppu.vram[1], 0, "mode {mode}: the address does not step");
            assert_eq!(
                cost,
                DMA_CPU_SYNC + 3 * SLOW,
                "mode {mode}: sync, two bytes, line count"
            );
            assert_eq!(sys.dma.channels[0].address, 0x1003);
        }
    }

    /// One-register, one-byte modes transfer a single byte per line.
    #[test]
    fn hdma_single_byte_modes_charge_one_byte_per_line() {
        let (sys, cost) = one_line(0, &[2, 0x5a, 0xa5, 0]);
        assert_eq!(sys.ppu.vram[0], 0x5a);
        assert_eq!(cost, DMA_CPU_SYNC + 2 * SLOW);
        assert_eq!(sys.dma.channels[0].address, 0x1002);
    }
}
