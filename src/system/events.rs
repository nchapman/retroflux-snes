//! Scheduler event processing: scanline rollover, frame boundary, HDMA
//! hooks, lazy line rendering and timer IRQ scheduling.

use crate::clock::{
    self, Event, H_MAX, H_MAX_SHORT, NO_IRQ, NO_NMI, WRAM_REFRESH, WRAM_REFRESH_ALT,
    WRAM_REFRESH_CYCLES,
};
use crate::io::IRQ_TRIGGER_CYCLES;

use super::System;

/// Power-on value of `$4210` for the 5A22 revision 2 at the frame start.
const VBLANK_FLAG: u8 = 0x82;
/// Value of `$4210` set when the frame counter rolls over.
const FRAME_ROLLOVER_FLAG: u8 = 0x02;
/// First scanline of vertical blank for the 224-line mode.
const VBLANK_LINE_224: u32 = 224 + 1;
/// First scanline of vertical blank for the 239-line mode.
const VBLANK_LINE_239: u32 = 239 + 1;

impl System {
    /// Height in scanlines the current `$2133` selects.
    pub(crate) fn screen_height(&self) -> u32 {
        if self.fill[0x2133] & 0x04 != 0 {
            239
        } else {
            224
        }
    }

    /// Frame parity: bit 7 of `$213F`, toggled every frame.
    pub(crate) fn odd_frame(&self) -> bool {
        self.fill[0x213f] & 0x80 != 0
    }

    /// Interlace mode: `$2133` bit 0 while a mode-5/6/7 screen is shown.
    pub(crate) fn interlaced(&self) -> bool {
        self.ppu.interlace
    }

    /// Scanline at which the frame ends (vertical blank begins).
    fn vblank_line(&self) -> u32 {
        if self.fill[0x2133] & 0x04 != 0 {
            VBLANK_LINE_239
        } else {
            VBLANK_LINE_224
        }
    }

    /// Process the one event that is due.
    pub(crate) fn process_event(&mut self) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::Events, 1);
        crate::trace::event(self.clock.absolute, self.clock.event.name());
        match self.clock.event {
            Event::HBlankStart => self.clock.reschedule(),
            Event::HdmaStart => {
                self.clock.reschedule();
                if self.dma.hdma_channels != 0 && self.clock.v <= self.screen_height() {
                    self.dma_transfer_hdma();
                }
            }
            Event::HMax => self.end_scanline(),
            Event::HdmaInit => {
                self.clock.reschedule();
                if self.clock.v == 0 {
                    self.dma_start_hdma();
                }
            }
            Event::Render => {
                self.clock.reschedule();
                let height = self.screen_height();
                if self.clock.v >= clock::FIRST_VISIBLE_LINE && self.clock.v <= height {
                    let line = (self.clock.v - clock::FIRST_VISIBLE_LINE) as u8;
                    self.ppu.render_line(line);
                }
            }
            Event::WramRefresh => {
                self.tick(WRAM_REFRESH_CYCLES);
                self.clock.reschedule();
            }
        }
    }

    /// End of scanline: roll the counters over, run the sound processor up
    /// to date and apply the per-frame events.
    fn end_scanline(&mut self) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::Lines, 1);
        self.apu.end_scanline(self.clock.cycles);
        #[cfg(feature = "trace")]
        println!(
            "E v={v:03} cyc={cyc} spc={spc} samples={emitted}",
            v = self.clock.v,
            cyc = self.clock.cycles,
            spc = self.apu.bus.now,
            emitted = self.apu.bus.dsp.sample_count()
        );
        let h_max = self.clock.h_max;
        self.clock.cycles -= h_max;
        if self.clock.nmi_trigger_pos != NO_NMI {
            self.clock.nmi_trigger_pos -= h_max;
        }
        if self.clock.next_irq_timer != NO_IRQ {
            self.clock.next_irq_timer -= h_max;
        }
        self.apu.set_reference_time(self.clock.cycles);
        self.clock.v += 1;
        if self.clock.v >= self.clock.v_max {
            self.clock.v = 0;
            self.clock.v_max = if self.interlaced() && self.odd_frame() {
                clock::V_MAX + 1
            } else {
                clock::V_MAX
            };
            self.fill[0x213f] ^= 0x80;
            self.ppu.interlace_field = self.fill[0x213f] & 0x80 != 0;
            self.ppu.range_time_over = 0;
            self.fill[0x4210] = FRAME_ROLLOVER_FLAG;
            self.clock.frame = self.clock.frame.wrapping_add(1);
            self.ppu.hv_latched = false;
        }
        self.clock.h_max = if self.clock.v == 240 && !self.interlaced() && self.odd_frame() {
            H_MAX_SHORT
        } else {
            H_MAX
        };
        if self.clock.v != 240 || self.interlaced() || !self.odd_frame() {
            self.clock.wram_refresh_pos = if self.clock.wram_refresh_pos == WRAM_REFRESH_ALT {
                WRAM_REFRESH
            } else {
                WRAM_REFRESH_ALT
            };
        }
        let vblank = self.vblank_line();
        if self.clock.v == vblank {
            self.end_frame();
        }
        if self.clock.v == vblank + 2 && self.fill[0x4200] & 0x01 != 0 {
            self.auto_joypad();
        }
        if self.clock.v == clock::FIRST_VISIBLE_LINE {
            self.ppu.start_frame();
        }
        self.clock.reschedule();
    }

    /// Frame boundary: flush pending lines, retire HDMA and raise the
    /// vertical blank NMI.
    fn end_frame(&mut self) {
        if let Some(clock) = self.cart.device.clock_mut() {
            clock.frame(self.ppu.pal);
        }
        self.ppu.end_frame(self.screen_height());
        self.clock.frame_end = true;
        self.dma.hdma_channels = 0;
        self.ppu.max_brightness = self.ppu.brightness;
        self.ppu.forced_blanking = self.fill[0x2100] & 0x80 != 0;
        if !self.ppu.forced_blanking {
            self.ppu.oam_addr = self.ppu.saved_oam_addr;
            let first = if self.ppu.oam_priority_rotation {
                (self.ppu.oam_addr & 0xfe) >> 1
            } else {
                0
            };
            if self.ppu.oam_flip & 1 != 0 || u16::from(self.ppu.first_sprite) != first {
                self.ppu.first_sprite = first as u8;
                self.ppu.obj_changed = true;
            }
            self.ppu.oam_flip = 0;
        }
        self.fill[0x4210] = VBLANK_FLAG;
        if self.fill[0x4200] & 0x80 != 0 {
            self.clock.nmi_pending = true;
            self.clock.nmi_trigger_pos = 12;
        }
    }

    /// Compute the cycles until the next timer IRQ and store them in the
    /// scheduler.
    pub(crate) fn update_irq_positions(&mut self, initial: bool) {
        let (h_enabled, v_enabled) = (self.io.h_timer_enabled, self.io.v_timer_enabled);
        let (h_pos, v_pos) = (self.io.irq_h_pos, u32::from(self.io.irq_v_pos));
        let mut h_timer_position = i32::from(h_pos) * 4 + IRQ_TRIGGER_CYCLES;
        if h_pos == 0 {
            h_timer_position -= 4;
        }
        if h_pos > 322 {
            h_timer_position += 2;
        }
        if h_pos > 326 {
            h_timer_position += 2;
        }
        self.io.h_timer_position = h_timer_position;
        self.io.v_timer_position = v_pos;

        let interlace = self.interlaced();
        let odd = self.odd_frame();
        let v_max = self.clock.v_max + u32::from(interlace);
        let mut next = if v_enabled && v_pos >= v_max || !h_enabled && !v_enabled {
            NO_IRQ
        } else if h_enabled && !v_enabled {
            let mut line = self.clock.v;
            let mut value = h_timer_position;
            if self.clock.cycles > value - IRQ_TRIGGER_CYCLES {
                value += self.clock.h_max;
                line += 1;
            }
            if line == 240 && odd && !interlace {
                if h_pos <= 322 {
                    value -= 2;
                }
                if h_pos <= 326 {
                    value -= 2;
                }
            }
            value
        } else if !h_enabled && v_enabled {
            if self.clock.v == v_pos && initial {
                self.clock.cycles + IRQ_TRIGGER_CYCLES - 4
            } else {
                self.cycles_until_next(IRQ_TRIGGER_CYCLES - 4, v_pos)
            }
        } else {
            let mut value = self.cycles_until_next(h_timer_position, v_pos);
            let mut field = odd;
            if v_pos < self.clock.v || v_pos == self.clock.v && value > self.clock.h_max {
                field = !field;
            }
            if v_pos == 240 && field && !interlace {
                if h_pos <= 322 {
                    value -= 2;
                }
                if h_pos <= 326 {
                    value -= 2;
                }
            }
            value
        };
        if next == NO_IRQ {
            next = NO_IRQ;
        }
        self.clock.next_irq_timer = next;
    }

    /// Cycles from now until scanline `vc` plus `hc` clocks into it.
    fn cycles_until_next(&self, hc: i32, vc: u32) -> i32 {
        let vpos = self.clock.v;
        let mut total = 0;
        let odd = self.odd_frame();
        let interlace = self.interlaced();
        if vc > vpos {
            total += ((vc - vpos) * H_MAX as u32) as i32;
            if vpos <= 240 && vc > 240 && odd && !interlace {
                total -= 4;
            }
        } else {
            if vc == vpos && hc > self.clock.cycles {
                return hc;
            }
            total += ((self.clock.v_max - vpos) * H_MAX as u32) as i32;
            if vpos <= 240 && odd && !interlace {
                total -= 4;
            }
            total += (vc * H_MAX as u32) as i32;
            if vc > 240 && !odd && !interlace {
                total -= 4;
            }
        }
        total + hc
    }
}
