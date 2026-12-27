//! SNES snapshot v2: magic, little-endian version, exact image digest,
//! live input option, CPU, system, volatile board data and BLAKE3 digest.
//! Only complete host-step boundaries are observable. Host battery storage,
//! presentation geometry, ROM bytes and already delivered AV are not state.

mod codec;
#[cfg(test)]
mod tests;

pub(crate) use codec::{Field, record, tags};
use retroflux_state::{Error, Kind, Reader, Result, Writer};

use crate::{Cpu, Machine, System, bus, io::Io, sa1::Sa1, system::PcWindow};

const MAGIC: &[u8; 8] = b"RFLXSNES";
const VERSION: u16 = 2;
const DIGEST: usize = blake3::OUT_LEN;
const HEADER: usize = MAGIC.len() + 2 + DIGEST + 1;
const FIXED: usize = HEADER + Cpu::SIZE + System::SIZE + DIGEST;
// Header parsing caps SRAM at 2^9 KiB. No length in the snapshot controls
// the layout; the loaded cartridge alone determines the variable suffix.
const _: () = assert!(FIXED + (512 << 10) + 32768 <= 64 << 20);

impl<const EXACT_WIDTH: bool> Machine<EXACT_WIDTH> {
    pub(crate) fn snapshot_size(&self) -> usize {
        FIXED
            + self.system.cart.volatile_bytes()
            + self.system.cart.device.state_size()
            + if self.system.sa1.is_some() {
                Sa1::SIZE
            } else {
                0
            }
    }

    pub(crate) fn save_snapshot(&self, bytes: &mut [u8]) -> Result<()> {
        require(bytes.len() == self.snapshot_size(), 0, "wrong size")?;
        let (payload, checksum) = bytes.split_at_mut(bytes.len() - DIGEST);
        let mut out = Writer::new(payload);
        out.bytes(MAGIC)?;
        out.version(VERSION)?;
        out.bytes(&self.system.cart.image_hash)?;
        out.write(&self.opposing_directions)?;
        self.cpu.save(&mut out)?;
        self.system.save(&mut out)?;
        let cart = &self.system.cart;
        let start = cart.battery_bytes();
        out.bytes(&cart.sram()[start..start + cart.volatile_bytes()])?;
        cart.device.save(&mut out)?;
        if let Some(chip) = &self.system.sa1 {
            chip.save(&mut out)?;
        }
        out.finish()?;
        checksum.copy_from_slice(blake3::hash(payload).as_bytes());
        Ok(())
    }

    pub(crate) fn restore_snapshot(&mut self, bytes: &[u8]) -> Result<()> {
        require(bytes.len() == self.snapshot_size(), 0, "wrong size")?;
        let (payload, checksum) = bytes.split_at(bytes.len() - DIGEST);
        let mut input = Reader::new(payload);
        require(input.bytes(MAGIC.len())? == MAGIC, 0, "wrong format")?;
        input.version(VERSION)?;
        let cart = &self.system.cart;
        require(
            input.bytes(DIGEST)? == cart.image_hash,
            MAGIC.len() + 2,
            "wrong cartridge",
        )?;
        require(
            input.read::<bool>()? == self.opposing_directions,
            HEADER - 1,
            "opposing_directions mismatch",
        )?;
        require(
            blake3::hash(payload).as_bytes() == checksum,
            payload.len(),
            "checksum mismatch",
        )?;

        // The checksum detects corruption, not malicious edits. Decode and
        // validate a separate candidate before changing any live field.
        let mut cpu = Cpu::new();
        cpu.load(&mut input)?;
        let mut system = System::new(cart.clone());
        system.load(&mut input)?;
        let len = cart.volatile_bytes();
        let start = cart.battery_bytes();
        system.cart.sram_mut()[start..start + len].copy_from_slice(input.bytes(len)?);
        system.cart.device.load(&mut input)?;
        if let Some(chip) = &mut system.sa1 {
            chip.load(&mut input)?;
            require(
                chip.last_clock <= system.clock.absolute
                    && system.clock.absolute - chip.last_clock <= 1 << 22
                    // Holding reset can accumulate a deficit across many frames.
                    && chip.cycles <= 1 << 26
                    && u64::from(chip.cycles.saturating_neg().max(0) as u32)
                        <= chip.last_clock.saturating_mul(3)
                    && chip.pc_base >> 16 == u32::from(chip.cpu.pb)
                    && matches!(chip.mem_speed, 6 | 12)
                    && chip.irq_changing <= 7
                    && chip.board.stream_cycles == 0
                    && (!chip.cpu.e || chip.cpu.m() && chip.cpu.ix())
                    && !matches!(chip.window, Some(PcWindow::Wram(_))),
                input.position(),
                "invalid SA-1 context",
            )?;
        }
        input.finish()?;
        require(!cpu.e || cpu.m() && cpu.ix(), HEADER, "invalid CPU status")?;
        system.validate_snapshot(cpu.pb)?;
        system.ppu.rebuild_renderer();

        // Keep the current battery mirror, too. The very next frame imports
        // the authoritative SDK bytes before the first CPU bus transaction.
        if start != 0 {
            system.cart.sram_mut()[..start].copy_from_slice(&cart.sram()[..start]);
        }
        self.cpu = cpu;
        self.system = system;
        Ok(())
    }
}

fn require(ok: bool, offset: usize, reason: &'static str) -> Result<()> {
    if !ok {
        return Err(Error::new(offset, Kind::Invariant(reason)));
    }
    Ok(())
}

record!(Cpu {
    a,
    x,
    y,
    sp,
    pc,
    pb,
    db,
    dp,
    p,
    e,
    waiting_for_interrupt,
    halted
});
record!(Io {
    irq_h_pos,
    irq_v_pos,
    h_timer_enabled,
    v_timer_enabled,
    h_timer_position,
    v_timer_position
});

// DMA and event handlers retire before the CPU yields. Operand prefetch and
// slow_fetch are overwritten at the next opcode fetch, unlike the window,
// which may have advanced ahead of the PC at a mapping boundary.
record!(System {
    clock, open_bus, wram, fill, fast_rom, ppu, io, dma, joypad, apu,
    cpu_mem_speed, cpu_pc_base, cpu_pc_window, cpu_irq_changing,
} skip {
    cart, sa1, secondary, in_dma, in_event, in_hdma, in_wram_dma, dma_reverse, slow_fetch, rom_operands,
});

impl System {
    // Even with a stale window the base must be generated by this mapper
    // in the program bank. 2 KiB is the smallest writable SRAM page.
    fn valid_window(&self, bank: u8) -> bool {
        let base = u32::from(bank) << 16;
        self.cpu_pc_base & !0xffff == base
            && (0..0x10000)
                .step_by(0x800)
                .any(|offset| self.pc_window(base | offset) == self.cpu_pc_window)
    }

    fn validate_snapshot(&self, bank: u8) -> Result<()> {
        const OFFSET: usize = HEADER + Cpu::SIZE;
        require(
            self.ppu.pal == self.cart.pal() && self.clock.valid(self.cart.pal()),
            OFFSET,
            "invalid scheduler",
        )?;
        require(
            matches!(self.fast_rom, bus::FAST | bus::SLOW)
                && matches!(self.cpu_mem_speed, bus::FAST | bus::SLOW | bus::TWO)
                && self.valid_window(bank)
                && (self.fast_rom == bus::FAST) == (self.fill[0x420d] & 1 != 0)
                && self.io.h_timer_enabled == (self.fill[0x4200] & 0x10 != 0)
                && self.io.v_timer_enabled == (self.fill[0x4200] & 0x20 != 0)
                && self.cpu_irq_changing <= 7
                && self.io.irq_h_pos <= 511
                && self.io.irq_v_pos <= 511
                && self.io.v_timer_position <= 511
                && (0..=2062).contains(&self.io.h_timer_position),
            OFFSET,
            "invalid bus or timer",
        )?;
        require(
            self.dma.channels.iter().all(|c| c.mode < 8) && self.dma.current == -1,
            OFFSET,
            "invalid DMA channel",
        )?;
        require(
            self.joypad.buttons.iter().all(|b| b & 15 == 0),
            OFFSET,
            "invalid controller",
        )?;
        require(self.ppu.valid(), OFFSET, "invalid video state")?;
        require(
            self.apu.valid(self.clock.cycles),
            OFFSET,
            "invalid audio state",
        )
    }
}

impl Field for Option<PcWindow> {
    const SIZE: usize = 5;

    fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        let (tag, base): (u8, i32) = match *self {
            None => (0, 0),
            Some(PcWindow::Rom(base)) => (1, base as i32),
            Some(PcWindow::Wram(base)) => (2, base as i32),
            Some(PcWindow::Sram(base)) => (3, base as i32),
        };
        out.write(&tag)?;
        out.write(&base)
    }

    fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        let at = input.position();
        let tag = input.read::<u8>()?;
        let base = input.read::<i32>()?;
        *self = match (tag, base) {
            (0, 0) => None,
            (1, _) => Some(PcWindow::Rom(i64::from(base))),
            (2, 0 | 0x10000) => Some(PcWindow::Wram(base as usize)),
            (3, _) => Some(PcWindow::Sram(i64::from(base))),
            _ => return Err(Error::new(at, Kind::Invariant("invalid fetch window"))),
        };
        Ok(())
    }
}
