//! CPU registers `$4200-$421F`: interrupt enable, timer positions, the
//! multiplication and division units, counter latches and DMA triggers.

use crate::clock::NO_IRQ;
use crate::cpu::IRQ_TRIGGER_NMI;

use crate::system::System;

/// Cycles after which a timer IRQ is recognised (reference `IRQTriggerCycles`).
pub(crate) const IRQ_TRIGGER_CYCLES: i32 = 14;
/// H-count at which horizontal blank ends.
const HBLANK_END: i32 = 4;
/// Cycles charged before a general-purpose DMA starts (`DMACPUSync`).
pub(crate) const DMA_CPU_SYNC: i32 = 18;
/// Cycles an NMI is delayed by after a DMA completes.
pub(crate) const NMI_DMA_DELAY: i32 = 24;

/// Timer and latch state behind `$4200-$421F`.
pub(crate) struct Io {
    /// `$4207/$4208`: horizontal timer position.
    pub irq_h_pos: u16,
    /// `$4209/$420A`: vertical timer position.
    pub irq_v_pos: u16,
    /// `$4200` bit 4.
    pub h_timer_enabled: bool,
    /// `$4200` bit 5.
    pub v_timer_enabled: bool,
    /// Horizontal timer position in master clocks.
    pub h_timer_position: i32,
    /// Vertical timer position as a scanline.
    pub v_timer_position: u32,
}

impl Io {
    pub(crate) fn new() -> Self {
        Self {
            // Partial writes preserve the unprogrammed bits of each compare.
            irq_h_pos: 0x1ff,
            irq_v_pos: 0x1ff,
            h_timer_enabled: false,
            v_timer_enabled: false,
            h_timer_position: IRQ_TRIGGER_CYCLES - 4,
            v_timer_position: 0,
        }
    }
}

impl System {
    /// Write a CPU register in `$4200-$421F`.
    pub(crate) fn write_cpu_register(&mut self, value: u8, reg: u16) {
        // $420E–F are unused and $4210–1F are read-only status latches.
        if !(0x4200..=0x420d).contains(&reg) {
            return;
        }
        match reg {
            0x4200 => self.write_nmitimen(value),
            0x4201 => {
                if value & 0x80 == 0 && self.fill[0x4213] & 0x80 != 0 {
                    self.latch_counters();
                }
                self.fill[0x4213] = value;
            }
            0x4202 | 0x4204 | 0x4205 => {}
            0x4203 => {
                let product = u16::from(self.fill[0x4202]) * u16::from(value);
                self.fill[0x4216] = product as u8;
                self.fill[0x4217] = (product >> 8) as u8;
            }
            0x4206 => {
                let dividend = u16::from(self.fill[0x4204]) | u16::from(self.fill[0x4205]) << 8;
                let (quotient, remainder) = if value == 0 {
                    (0xffff, dividend)
                } else {
                    (dividend / u16::from(value), dividend % u16::from(value))
                };
                self.fill[0x4214] = quotient as u8;
                self.fill[0x4215] = (quotient >> 8) as u8;
                self.fill[0x4216] = remainder as u8;
                self.fill[0x4217] = (remainder >> 8) as u8;
            }
            0x4207 => {
                let previous = self.io.irq_h_pos;
                self.io.irq_h_pos = (previous & 0xff00) | u16::from(value);
                if self.io.irq_h_pos != previous {
                    self.update_irq_positions(false);
                }
            }
            0x4208 => {
                let previous = self.io.irq_h_pos;
                self.io.irq_h_pos = (previous & 0x00ff) | (u16::from(value) & 1) << 8;
                if self.io.irq_h_pos != previous {
                    self.update_irq_positions(false);
                }
            }
            0x4209 => {
                let previous = self.io.irq_v_pos;
                self.io.irq_v_pos = (previous & 0xff00) | u16::from(value);
                if self.io.irq_v_pos != previous {
                    self.update_irq_positions(true);
                }
            }
            0x420a => {
                let previous = self.io.irq_v_pos;
                self.io.irq_v_pos = (previous & 0x00ff) | (u16::from(value) & 1) << 8;
                if self.io.irq_v_pos != previous {
                    self.update_irq_positions(true);
                }
            }
            0x420b if !self.in_dma => {
                if value != 0 {
                    self.tick_unchecked(DMA_CPU_SYNC);
                }
                for channel in 0..8 {
                    if value & (1 << channel) != 0 {
                        self.dma_transfer(channel);
                    }
                }
            }
            0x420c if !self.in_dma => {
                self.dma.hdma_channels = value & !self.dma.hdma_ended;
            }
            0x420d if value & 1 != self.fill[0x420d] & 1 => {
                self.fast_rom = if value & 1 != 0 {
                    crate::bus::FAST
                } else {
                    crate::bus::SLOW
                };
                self.cpu_mem_speed = self.speed(self.cpu_pc_base);
                self.cpu_pc_window = self.pc_window(self.cpu_pc_base);
            }
            _ => {}
        }
        self.fill[usize::from(reg)] = value;
    }

    /// `$4200`: interrupt enables and the auto-joypad flag.
    fn write_nmitimen(&mut self, value: u8) {
        if value == self.fill[0x4200] {
            return;
        }
        self.io.v_timer_enabled = value & 0x20 != 0;
        self.io.h_timer_enabled = value & 0x10 != 0;
        if value & 0x30 == 0 {
            self.clock.irq_line = false;
        }
        if value & 0x30 != self.fill[0x4200] & 0x30 {
            let initial = value & 0x30 == 0 || self.fill[0x4200] & 0x30 == 0;
            self.update_irq_positions(initial);
        }
        if value & 0x80 != 0
            && self.fill[0x4200] & 0x80 == 0
            && self.clock.v >= self.screen_height() + crate::clock::FIRST_VISIBLE_LINE
            && self.fill[0x4210] & 0x80 != 0
        {
            self.cpu_irq_changing |= IRQ_TRIGGER_NMI;
        }
    }

    /// Read a status register in `$4210-$421F`. The value is built from
    /// the register store; the caller supplies the open-bus bits.
    pub(crate) fn read_status(&mut self, reg: u16) -> u8 {
        match reg {
            0x4210 => {
                let byte = self.fill[0x4210];
                self.fill[0x4210] = 0x02;
                byte & 0x80 | self.open_bus & 0x70 | 0x02
            }
            0x4211 => {
                if !self.clock.irq_line
                    && self.clock.next_irq_timer != NO_IRQ
                    && self.clock.cycles >= self.clock.next_irq_timer
                {
                    self.update_irq_positions(false);
                    self.clock.irq_line = true;
                }
                let mut byte = 0;
                if self.clock.irq_line {
                    byte = 0x80;
                    self.clock.irq_line = false;
                }
                byte | self.open_bus & 0x7f
            }
            0x4212 => self.beam_status(self.clock.cycles) | self.open_bus & 0x3e,
            0x4213..=0x421f => self.fill[usize::from(reg)],
            _ => self.open_bus,
        }
    }

    /// The bits that `$4212` drives when read `cycles` into this line.
    pub(crate) fn beam_status(&self, cycles: i32) -> u8 {
        let vblank_line = self.screen_height() + crate::clock::FIRST_VISIBLE_LINE;
        let mut byte = 0;
        if self.clock.v >= vblank_line && self.clock.v < vblank_line + 3 {
            byte = 1;
        }
        if !(HBLANK_END..crate::clock::HBLANK_START).contains(&cycles) {
            byte |= 0x40;
        }
        if self.clock.v >= vblank_line {
            byte |= 0x80;
        }
        byte
    }

    /// `$2137`: latch the beam counters when `$4213` bit 7 is set.
    pub(crate) fn latch_counters(&mut self) {
        if self.fill[0x4213] & 0x80 == 0 {
            return;
        }
        self.ppu.hv_latched = true;
        self.ppu.v_beam_latched = self.clock.v as u16;
        let mut hc = self.clock.cycles;
        if self.clock.h_max == crate::clock::H_MAX {
            if hc >= 1292 {
                hc -= 2;
            }
            if hc >= 1308 {
                hc -= 2;
            }
        }
        self.ppu.h_beam_latched = (hc / 4) as u16;
        self.fill[0x213f] |= 0x40;
    }
}

#[cfg(test)]
mod tests;
