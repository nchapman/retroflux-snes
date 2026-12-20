//! Line composition entry: snapshots the registers the pending lines
//! depend on and draws them.

use super::Ppu;
use super::render::{Frame, WindowRegs};

impl Ppu {
    /// Draw every line captured since the previous flush.
    #[cfg(test)]
    pub(crate) fn render_pending(&mut self) {
        self.render_pending_for(
            #[cfg(feature = "profile")]
            crate::profile::FlushCauseOther,
        );
    }

    pub(super) fn render_pending_for(
        &mut self,
        #[cfg(feature = "profile")] cause: crate::profile::Counter,
    ) {
        let start_y = usize::from(self.previous_line);
        let height = if self.setini & 0x04 != 0 { 239 } else { 224 };
        let end_y = (usize::from(self.current_line).saturating_sub(1)).min(height - 1);
        if start_y <= end_y {
            #[cfg(feature = "profile")]
            crate::profile::flush(end_y + 1 - start_y, cause);
            #[cfg(feature = "trace")]
            crate::trace::update_screen(start_y, end_y);
            let obj_changed = self.obj_changed;
            self.obj_changed = false;
            let frame = Frame {
                vram: &self.vram[..],
                oam: &self.oam[..],
                cgdata: &self.cgdata,
                lines: &self.line_data,
                ..self.regs()
            };
            self.render
                .update_screen(&frame, start_y, end_y, obj_changed, &mut self.screen[..]);
            self.range_time_over |= self.render.range_time_over;
            // A blank flush fills black without rebuilding the clip regions.
            if !self.forced_blanking {
                self.recompute_clip_windows = false;
            }
        }
        self.previous_line = self.current_line;
    }

    /// Register state the renderer reads, without the memory it
    /// references.
    fn regs(&self) -> Frame<'static> {
        const EMPTY_PALETTE: [u16; 256] = [0; 256];
        Frame {
            vram: &[],
            oam: &[],
            cgdata: &EMPTY_PALETTE,
            lines: &[],
            brightness: self.brightness,
            forced_blanking: self.forced_blanking,
            bg_mode: self.bg_mode,
            bg3_priority: self.bg3_priority,
            bg: self.bg,
            mosaic: self.mosaic,
            mosaic_start: self.mosaic_start as i32,
            bg_mosaic: self.bg_mosaic,
            obj_name_base: self.obj_name_base,
            obj_name_select: self.obj_name_select,
            obj_size_select: self.obj_size_select,
            first_sprite: self.first_sprite,
            interlace_obj: self.interlace_obj,
            interlace_field: self.interlace_field,
            rotation_case: self.oam_priority_rotation
                && u16::from(self.oam_flip) & self.oam_addr & 1 != 0,
            tm: self.tm,
            ts: self.ts,
            window: WindowRegs {
                w1_enable: self.clip_window1_enable,
                w2_enable: self.clip_window2_enable,
                w1_inside: self.clip_window1_inside,
                w2_inside: self.clip_window2_inside,
                logic: self.clip_window_overlap_logic,
                w1_left: self.window1_left,
                w1_right: self.window1_right,
                w2_left: self.window2_left,
                w2_right: self.window2_right,
                tmw: self.tmw,
                tsw: self.tsw,
                cgwsel: self.cgwsel,
            },
            cgwsel: self.cgwsel,
            cgadsub: self.cgadsub,
            fixed_colour: self.fixed_colour,
            setini: self.setini,
            mode7_repeat: self.mode7.repeat,
            mode7_hflip: self.mode7.hflip,
            mode7_vflip: self.mode7.vflip,
            pseudo_hires: self.pseudo_hires,
            recompute_clip_windows: self.recompute_clip_windows,
        }
    }

    pub(crate) fn rebuild_renderer(&mut self) {
        let frame = Frame {
            oam: self.oam.as_slice(),
            ..self.regs()
        };
        self.render.rebuild(frame, self.obj_changed);
    }

    /// Start of a frame: reset the line bookkeeping.
    pub(crate) fn start_frame(&mut self) {
        self.mosaic_start = 0;
        self.previous_line = 0;
        self.current_line = 0;
        self.render
            .start_frame(self.pseudo_hires || matches!(self.bg_mode, 5 | 6));
        self.recompute_clip_windows = true;
    }
}
