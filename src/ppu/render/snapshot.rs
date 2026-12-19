//! When a whole raster is drawn at once its RGB pixels survive in the
//! screen buffer until the next flush. Reuse them only on exact input
//! equality. This doesn't replace line capture, sprite evaluation, or any
//! register side effects.

use super::{Frame, LineData};

#[derive(Default)]
pub(super) struct Snapshot {
    regs: Option<Frame<'static>>,
    vram: Vec<u8>,
    oam: Vec<u8>,
    palette: Vec<u16>,
    lines: Vec<LineData>,
    evaluated: bool,
}

impl Snapshot {
    pub(super) fn invalidate(&mut self) {
        self.regs = None;
    }

    /// Called only for a full, non-interlaced low-resolution raster. The
    /// parity bit doesn't enter composition without interlaced sprites.
    pub(super) fn unchanged(&mut self, frame: &Frame<'_>, height: usize, evaluated: bool) -> bool {
        let regs = Frame {
            vram: &[],
            oam: &[],
            cgdata: &[0; 256],
            lines: &[],
            interlace_field: false,
            ..*frame
        };
        let lines = &frame.lines[..height];
        // If sprites were re-evaluated, the cached drawing must have used
        // lists built from these inputs too, not earlier latched lists.
        if (!evaluated || self.evaluated)
            && self.regs.as_ref() == Some(&regs)
            && self.palette == frame.cgdata[..]
            && self.oam == frame.oam
            && self.lines == lines
            && self.vram == frame.vram
        {
            return true;
        }
        self.regs = Some(regs);
        self.evaluated = evaluated;
        frame.cgdata[..].clone_into(&mut self.palette);
        frame.vram.clone_into(&mut self.vram);
        frame.oam.clone_into(&mut self.oam);
        lines.clone_into(&mut self.lines);
        false
    }
}
