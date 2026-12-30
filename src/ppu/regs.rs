//! PPU register writes (`$2100-$2133`, `$2180-$2183`) and reads.

use super::{MODEL_5C77, Ppu, VRAM_SIZE};

impl Ppu {
    /// Write a PPU register. `old` is the previous value written to it,
    /// `v` the current scanline and `screen_height` the height selected by
    /// `$2133`. Work RAM registers (`$2180-$2183`) are handled by the
    /// system.
    pub(crate) fn write_reg(&mut self, value: u8, reg: u16, old: u8, v: u32, screen_height: u32) {
        match reg {
            0x2100..=0x210c => self.write_display_reg(value, reg, old, v, screen_height),
            0x210d..=0x2119 => self.write_vram_reg(value, reg, v, screen_height),
            0x211a..=0x2120 => self.write_mode7_reg(value, reg, old),
            0x2121..=0x2133 => self.write_color_reg(value, reg, old),
            _ => {}
        }
    }

    /// `$2100-$210C`: blanking, brightness, objects, layer mode, mosaic
    /// and screen bases.
    fn write_display_reg(&mut self, value: u8, reg: u16, old: u8, v: u32, screen_height: u32) {
        match reg {
            0x2100 => self.write_inidisp(value, old, v, screen_height),
            0x2101 => {
                if value != old {
                    self.flush();
                    self.obj_name_base = u16::from(value & 3) << 14;
                    self.obj_name_select = u16::from(value >> 3 & 3) << 13;
                    self.obj_size_select = value >> 5 & 7;
                    self.obj_changed = true;
                }
            }
            0x2102 => self.write_oamaddl(value),
            0x2103 => self.write_oamaddh(value),
            0x2104 => self.write_oamdata(value),
            0x2105 => {
                if value != old {
                    self.flush();
                    for (i, bg) in self.bg.iter_mut().enumerate() {
                        bg.size = value >> (4 + i) & 1;
                    }
                    self.bg_mode = value & 7;
                    self.bg3_priority = value & 0x0f == 0x09;
                    self.interlace = if self.bg_mode >= 5 {
                        self.setini & 1 != 0
                    } else {
                        false
                    };
                }
            }
            0x2106 => {
                if value != old {
                    self.flush();
                    self.mosaic_start = if v > screen_height { 0 } else { v };
                    self.mosaic = (value >> 4) + 1;
                    for i in 0..4 {
                        self.bg_mosaic[i] = value >> i & 1 != 0;
                    }
                }
            }
            0x2107..=0x210a => {
                let bg = usize::from(reg - 0x2107);
                if value != old {
                    self.flush();
                    self.bg[bg].sc_size = value & 3;
                    self.bg[bg].sc_base = u16::from(value & 0x7c) << 8;
                }
            }
            0x210b => {
                if value != old {
                    self.flush();
                    self.bg[0].name_base = u16::from(value & 7) << 12;
                    self.bg[1].name_base = u16::from(value >> 4 & 7) << 12;
                }
            }
            0x210c if value != old => {
                self.flush();
                self.bg[2].name_base = u16::from(value & 7) << 12;
                self.bg[3].name_base = u16::from(value >> 4 & 7) << 12;
            }
            _ => {}
        }
    }

    /// `$210D-$2119`: layer scroll offsets, the VRAM address and data port.
    fn write_vram_reg(&mut self, value: u8, reg: u16, v: u32, screen_height: u32) {
        match reg {
            0x210d => {
                self.bg[0].h_offset = u16::from(value) << 8
                    | (u16::from(self.bgnx_ofs_byte) & !7)
                    | (self.bg[0].h_offset >> 8 & 7);
                self.mode7.h_offset = u16::from(value) << 8 | u16::from(self.mode7.last_byte);
                self.bgnx_ofs_byte = value;
                self.mode7.last_byte = value;
            }
            0x210e => {
                self.bg[0].v_offset = u16::from(value) << 8 | u16::from(self.bgnx_ofs_byte);
                self.mode7.v_offset = u16::from(value) << 8 | u16::from(self.mode7.last_byte);
                self.bgnx_ofs_byte = value;
                self.mode7.last_byte = value;
            }
            // The horizontal offsets sit on the odd addresses.
            0x210f..=0x2114 => {
                let bg = usize::from((reg - 0x210f) / 2) + 1;
                if reg & 1 == 1 {
                    self.bg[bg].h_offset = u16::from(value) << 8
                        | (u16::from(self.bgnx_ofs_byte) & !7)
                        | (self.bg[bg].h_offset >> 8 & 7);
                } else {
                    self.bg[bg].v_offset = u16::from(value) << 8 | u16::from(self.bgnx_ofs_byte);
                }
                self.bgnx_ofs_byte = value;
            }
            0x2115 => {
                self.vma.high = value & 0x80 != 0;
                self.vma.increment = match value & 3 {
                    0 => 1,
                    1 => 32,
                    _ => 128,
                };
                if value & 0x0c != 0 {
                    const SHIFT: [u16; 4] = [0, 5, 6, 7];
                    const INC_COUNT: [u16; 4] = [0, 32, 64, 128];
                    let i = usize::from(value >> 2 & 3);
                    self.vma.full_graphic_count = INC_COUNT[i];
                    self.vma.mask1 = INC_COUNT[i] * 8 - 1;
                    self.vma.shift = SHIFT[i];
                } else {
                    self.vma.full_graphic_count = 0;
                }
            }
            0x2116 => {
                self.vma.address = self.vma.address & 0xff00 | u16::from(value);
                self.update_vram_read_buffer();
            }
            0x2117 => {
                self.vma.address = self.vma.address & 0x00ff | u16::from(value) << 8;
                self.update_vram_read_buffer();
            }
            0x2118 => self.write_vram(value, false, v, screen_height),
            0x2119 => self.write_vram(value, true, v, screen_height),
            _ => {}
        }
    }

    /// `$211A-$2120`: mode-7 flips and the transform matrix.
    fn write_mode7_reg(&mut self, value: u8, reg: u16, old: u8) {
        match reg {
            0x211a => {
                if value != old {
                    self.flush();
                    let repeat = value >> 6;
                    self.mode7.repeat = if repeat == 1 { 0 } else { repeat };
                    self.mode7.vflip = value & 2 != 0;
                    self.mode7.hflip = value & 1 != 0;
                }
            }
            0x211b => {
                self.mode7.matrix[0] = u16::from(self.mode7.last_byte) | u16::from(value) << 8;
                self.mode7.need_multiply = true;
                self.mode7.last_byte = value;
            }
            0x211c => {
                self.mode7.matrix[1] = u16::from(self.mode7.last_byte) | u16::from(value) << 8;
                self.mode7.need_multiply = true;
                self.mode7.last_byte = value;
            }
            0x211d => self.write_mode7_param(value, 2),
            0x211e => self.write_mode7_param(value, 3),
            0x211f => self.write_mode7_param(value, 4),
            0x2120 => self.write_mode7_param(value, 5),

            _ => {}
        }
    }

    /// `$2121-$2133`: palette, windows, layer enables, colour math and
    /// display settings.
    fn write_color_reg(&mut self, value: u8, reg: u16, old: u8) {
        match reg {
            0x2121 => {
                self.cgflip = false;
                self.cgflip_read = false;
                self.cgadd = value;
            }
            0x2122 => self.write_cgdata(value),
            0x2123 => self.write_window_select(value, old, 0),
            0x2124 => self.write_window_select(value, old, 2),
            0x2125 => self.write_window_select(value, old, 4),
            0x2126 => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    self.window1_left = value;
                    self.recompute_clip_windows = true;
                }
            }
            0x2127 => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    self.window1_right = value;
                    self.recompute_clip_windows = true;
                }
            }
            0x2128 => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    self.window2_left = value;
                    self.recompute_clip_windows = true;
                }
            }
            0x2129 => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    self.window2_right = value;
                    self.recompute_clip_windows = true;
                }
            }
            0x212a => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    for i in 0..4 {
                        self.clip_window_overlap_logic[i] = value >> (i * 2) & 3;
                    }
                    self.recompute_clip_windows = true;
                }
            }
            0x212b => {
                if value != old {
                    flush!(self, FlushCauseWindow);
                    for i in 0..2 {
                        self.clip_window_overlap_logic[4 + i] = value >> (i * 2) & 3;
                    }
                    self.recompute_clip_windows = true;
                }
            }
            0x212c => self.write_layer_enable(value, old, 0),
            0x212d => self.write_layer_enable(value, old, 1),
            0x212e => self.write_layer_enable(value, old, 2),
            0x212f => self.write_layer_enable(value, old, 3),
            0x2130 => {
                if value != old {
                    flush!(self, FlushCauseColor);
                    self.recompute_clip_windows = true;
                }
                self.cgwsel = value;
            }
            0x2131 => {
                if value != old {
                    flush!(self, FlushCauseColor);
                }
                self.cgadsub = value;
            }
            0x2132 => {
                if value != old {
                    flush!(self, FlushCauseColor);
                    if value & 0x80 != 0 {
                        self.fixed_colour[2] = value & 0x1f;
                    }
                    if value & 0x40 != 0 {
                        self.fixed_colour[1] = value & 0x1f;
                    }
                    if value & 0x20 != 0 {
                        self.fixed_colour[0] = value & 0x1f;
                    }
                }
            }
            0x2133 => self.write_setini(value, old),
            _ => {}
        }
    }

    /// `$2100`: forced blanking, brightness and the vertical blank OAM
    /// address restore.
    fn write_inidisp(&mut self, value: u8, old: u8, v: u32, screen_height: u32) {
        if value != old {
            self.flush();
            self.brightness = value & 0xf;
            if self.brightness > self.max_brightness {
                self.max_brightness = self.brightness;
            }
            if old & 0x80 != value & 0x80 {
                self.forced_blanking = value >> 7 & 1 != 0;
            }
        }
        if old & 0x80 != 0 && v == screen_height + 1 {
            self.oam_addr = self.saved_oam_addr;
            let first = if self.oam_priority_rotation {
                (self.oam_addr & 0xfe) >> 1
            } else {
                0
            };
            if self.oam_flip & 1 != 0 || u16::from(self.first_sprite) != first {
                self.first_sprite = first as u8;
                self.obj_changed = true;
            }
            self.oam_flip = 0;
        }
    }

    /// `$2102`: OAM address low byte.
    fn write_oamaddl(&mut self, value: u8) {
        self.fill_oamadd[0] = value;
        self.oam_addr = u16::from(self.fill_oamadd[1] & 1) << 8 | u16::from(value);
        self.oam_flip = 0;
        self.oam_read_flip = 0;
        self.saved_oam_addr = self.oam_addr;
        self.set_first_sprite();
    }

    /// `$2103`: OAM address bit 8 and priority rotation.
    fn write_oamaddh(&mut self, value: u8) {
        self.fill_oamadd[1] = value;
        self.oam_addr = u16::from(value & 1) << 8 | u16::from(self.fill_oamadd[0]);
        self.oam_priority_rotation = value & 0x80 != 0;
        self.set_first_sprite();
    }

    /// Make the first sprite drawn follow OAM priority rotation.
    fn set_first_sprite(&mut self) {
        let first = if self.oam_priority_rotation {
            (self.oam_addr & 0xfe) >> 1
        } else {
            0
        };
        if u16::from(self.first_sprite) != first {
            self.first_sprite = first as u8;
            self.obj_changed = true;
        }
    }

    /// `$2104`: OAM data write, one byte at a time.
    fn write_oamdata(&mut self, value: u8) {
        if self.oam_flip & 1 == 0 {
            self.oam_write_register = self.oam_write_register & 0xff00 | u16::from(value);
        }
        if self.oam_addr & 0x100 != 0 {
            let addr = ((self.oam_addr & 0x10f) << 1) as usize + usize::from(self.oam_flip & 1);
            if value != self.oam[addr] {
                self.flush();
                self.oam[addr] = value;
                self.obj_changed = true;
            }
        } else if self.oam_flip & 1 != 0 {
            let low = self.oam_write_register as u8;
            self.oam_write_register = low as u16 | u16::from(value) << 8;
            let addr = (self.oam_addr << 1) as usize;
            if low != self.oam[addr] || value != self.oam[addr + 1] {
                self.flush();
                self.oam[addr] = low;
                self.oam[addr + 1] = value;
                self.obj_changed = true;
            }
        }
        self.oam_flip ^= 1;
        if self.oam_flip & 1 == 0 {
            self.oam_addr = self.oam_addr.wrapping_add(1) & 0x1ff;
            if self.oam_priority_rotation
                && usize::from(self.first_sprite) != usize::from(self.oam_addr >> 1)
            {
                self.first_sprite = ((self.oam_addr & 0xfe) >> 1) as u8;
                self.obj_changed = true;
            }
        } else if self.oam_priority_rotation && self.oam_addr & 1 != 0 {
            self.obj_changed = true;
        }
    }

    /// `$2118`/`$2119`: VRAM data writes. Outside blanking the write is
    /// dropped but, like the reference, the address advances as if the
    /// write had landed.
    #[inline]
    pub(crate) fn write_vram(&mut self, value: u8, high: bool, v: u32, screen_height: u32) {
        if self.block_invalid_vram && !self.forced_blanking && v < screen_height + 1 {
            self.step_vram_address(high);
            return;
        }
        let address = self.vram_address(high) as usize;
        #[cfg(feature = "profile")]
        {
            let index = address & (VRAM_SIZE - 1);
            crate::profile::vram_write(index, self.vram[index] != value);
        }
        self.vram[address & (VRAM_SIZE - 1)] = value;
        #[cfg(feature = "trace")]
        crate::trace::vram(v, address as u16, value);
        self.step_vram_address(high);
    }

    /// Advance the VRAM address after a write to the `high` half, in
    /// the half selected by `$2115` bit 7.
    fn step_vram_address(&mut self, high: bool) {
        if self.vma.high == high {
            self.vma.address = self.vma.address.wrapping_add(self.vma.increment);
        }
    }

    /// Byte address in VRAM for the current VMADDR and the half being
    /// accessed (`high` selects the odd byte).
    fn vram_address(&self, high: bool) -> u16 {
        let half = u16::from(high);
        if self.vma.full_graphic_count != 0 {
            let rem = self.vma.address & self.vma.mask1;
            let base = self.vma.address & !self.vma.mask1;
            let tiled =
                base + (rem >> self.vma.shift) + ((rem & (self.vma.full_graphic_count - 1)) << 3);
            (tiled << 1).wrapping_add(half)
        } else {
            (self.vma.address << 1).wrapping_add(half)
        }
    }

    /// `$211D-$2120`: the remaining mode-7 registers share one shift
    /// latch. Index 2-3 are matrix C and D, 4-5 the centre and offsets.
    fn write_mode7_param(&mut self, value: u8, index: usize) {
        let word = u16::from(self.mode7.last_byte) | u16::from(value) << 8;
        match index {
            2 | 3 => self.mode7.matrix[index] = word,
            4 => self.mode7.centre_x = word,
            _ => self.mode7.centre_y = word,
        }
        self.mode7.last_byte = value;
    }

    /// `$2122`: palette data, low byte first.
    fn write_cgdata(&mut self, value: u8) {
        if self.cgflip {
            let index = usize::from(self.cgadd);
            if u16::from(value & 0x7f) != self.cgdata[index] >> 8
                || self.cg_saved_byte != self.cgdata[index] as u8
            {
                flush!(self, FlushCauseCgram);
                self.cgdata[index] = (u16::from(value & 0x7f) << 8) | u16::from(self.cg_saved_byte);
            }
            self.cgadd = self.cgadd.wrapping_add(1);
        } else {
            self.cg_saved_byte = value;
        }
        self.cgflip ^= true;
    }

    /// `$2123-$2125`: window selection for two targets.
    fn write_window_select(&mut self, value: u8, old: u8, first: usize) {
        if value == old {
            return;
        }
        flush!(self, FlushCauseWindow);
        for (i, bit) in [(first, 1u8), (first + 1, 0x10)] {
            self.clip_window1_enable[i] = value & bit << 1 != 0;
            self.clip_window1_inside[i] = value & bit == 0;
            self.clip_window2_enable[i] = value & bit << 3 != 0;
            self.clip_window2_inside[i] = value & bit << 2 == 0;
        }
        self.recompute_clip_windows = true;
    }

    /// `$212C-$212F`: layer enable for main, sub, main window and sub
    /// window screens. The values are read by the renderer.
    fn write_layer_enable(&mut self, value: u8, old: u8, index: usize) {
        if value != old {
            self.flush();
            self.recompute_clip_windows = true;
        }
        match index {
            0 => self.tm = value,
            1 => self.ts = value,
            2 => self.tmw = value,
            _ => self.tsw = value,
        }
    }

    /// `$2133`: interlace, pseudo hi-res and the extended height flag.
    fn write_setini(&mut self, value: u8, old: u8) {
        if value == old {
            return;
        }
        if old ^ value & 8 != 0 {
            self.flush();
            self.pseudo_hires = value & 8 != 0;
        }
        if old ^ value & 3 != 0 {
            self.flush();
            if old ^ value & 2 != 0 {
                self.obj_changed = true;
            }
            self.interlace = value & 1 != 0;
            self.interlace_obj = value & 2 != 0;
        }
        self.setini = value;
    }

    /// Read a PPU register. The caller handles `$2137`, `$213F` and `$2180`.
    pub(crate) fn read_reg(&mut self, reg: u16) -> u8 {
        match reg {
            0x2104
            | 0x2105
            | 0x2106
            | 0x2108..=0x210a
            | 0x2114..=0x2116
            | 0x2118
            | 0x2119
            | 0x211a
            | 0x2124..=0x2126
            | 0x2128..=0x212a => self.open_bus1,
            0x2134..=0x2136 => {
                if self.mode7.need_multiply {
                    // Like the reference, the multiplier is the signed
                    // parameter shifted arithmetically.
                    let r = i32::from(self.mode7.matrix[0] as i16)
                        * i32::from((self.mode7.matrix[1] as i16) >> 8);
                    self.multiply_result = r;
                    self.mode7.need_multiply = false;
                }
                self.open_bus1 = (self.multiply_result >> ((usize::from(reg - 0x2134)) * 8)) as u8;
                self.open_bus1
            }
            0x2138 => self.read_oamdata(),
            0x2139 => {
                let byte = self.vram_read_buffer as u8;
                if !self.vma.high {
                    self.update_vram_read_buffer();
                    self.vma.address = self.vma.address.wrapping_add(self.vma.increment);
                }
                self.open_bus1 = byte;
                byte
            }
            0x213a => {
                let byte = (self.vram_read_buffer >> 8) as u8;
                if self.vma.high {
                    self.update_vram_read_buffer();
                    self.vma.address = self.vma.address.wrapping_add(self.vma.increment);
                }
                self.open_bus1 = byte;
                byte
            }
            0x213b => {
                let byte = if self.cgflip_read {
                    let high = (self.cgdata[usize::from(self.cgadd)] >> 8) as u8 & 0x7f;
                    self.cgadd = self.cgadd.wrapping_add(1);
                    self.open_bus2 & 0x80 | high
                } else {
                    self.cgdata[usize::from(self.cgadd)] as u8
                };
                self.cgflip_read ^= true;
                self.open_bus2 = byte;
                byte
            }
            0x213c => {
                let byte = if self.h_beam_flip {
                    self.open_bus2 & 0xfe | (self.h_beam_latched >> 8) as u8 & 1
                } else {
                    self.h_beam_latched as u8
                };
                self.h_beam_flip ^= true;
                self.open_bus2 = byte;
                byte
            }
            0x213d => {
                let byte = if self.v_beam_flip {
                    self.open_bus2 & 0xfe | (self.v_beam_latched >> 8) as u8 & 1
                } else {
                    self.v_beam_latched as u8
                };
                self.v_beam_flip ^= true;
                self.open_bus2 = byte;
                byte
            }
            0x213e => {
                self.flush();
                self.open_bus1 = self.open_bus1 & 0x10 | self.range_time_over | MODEL_5C77;
                self.open_bus1
            }
            _ => self.open_bus1,
        }
    }

    /// `$2138`: OAM data read.
    fn read_oamdata(&mut self) -> u8 {
        let high_table = self.oam_addr & 0x100 != 0;
        let base = if high_table {
            self.oam_addr & 0x10f
        } else {
            self.oam_addr
        } << 1;
        let flip = self.oam_flip & 1;
        let byte = self.oam[base as usize + usize::from(flip)];
        if flip != 0 {
            self.oam_addr = self.oam_addr.wrapping_add(1) & 0x1ff;
            if self.oam_priority_rotation
                && usize::from(self.first_sprite) != usize::from(self.oam_addr >> 1)
            {
                self.first_sprite = ((self.oam_addr & 0xfe) >> 1) as u8;
                self.obj_changed = true;
            }
        }
        self.oam_flip ^= 1;
        self.open_bus1 = byte;
        byte
    }

    /// Refresh the VRAM read buffer from the current VMADDR.
    fn update_vram_read_buffer(&mut self) {
        let address = self.vram_address(false) as usize & (VRAM_SIZE - 2);
        self.vram_read_buffer =
            u16::from(self.vram[address]) | u16::from(self.vram[address + 1]) << 8;
    }
}

#[cfg(test)]
mod tests;
