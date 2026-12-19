//! Window regions for every layer on both screens (`$2123-$212F`).
//!
//! The screen is split into up to five column regions by the edges of
//! window 1 and window 2. Each region carries a drawing mode per layer
//! and screen: whether colours show and whether colour math applies.

/// Region shows colours (otherwise forced to black).
pub(crate) const DRAW_COLORS: u8 = 1;
/// Region allows colour math.
pub(crate) const DO_MATH: u8 = 2;

/// Column regions of one layer on one screen, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClipData {
    pub left: [u16; 6],
    pub right: [u16; 6],
    pub draw_mode: [u8; 6],
    pub count: usize,
}

impl ClipData {
    pub(crate) const EMPTY: Self = Self {
        left: [0; 6],
        right: [0; 6],
        draw_mode: [0; 6],
        count: 0,
    };
}

/// Window registers as written through `$2123-$2130`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowRegs {
    pub w1_enable: [bool; 6],
    pub w2_enable: [bool; 6],
    pub w1_inside: [bool; 6],
    pub w2_inside: [bool; 6],
    pub logic: [u8; 6],
    pub w1_left: u8,
    pub w1_right: u8,
    pub w2_left: u8,
    pub w2_right: u8,
    /// `$212E`: main screen window layer mask.
    pub tmw: u8,
    /// `$212F`: sub screen window layer mask.
    pub tsw: u8,
    /// `$2130`: colour math control.
    pub cgwsel: u8,
}

/// Bits of the regions from `i` up to but excluding `j`.
fn region_map(i: usize, j: usize) -> u8 {
    ((1u32 << j) - (1u32 << i)) as u8
}

/// Mask of regions inside the window for target `target`.
fn window_mask(regs: &WindowRegs, target: usize, w1: u8, w2: u8) -> u8 {
    let (w1_on, w2_on) = (regs.w1_enable[target], regs.w2_enable[target]);
    let (w1, w2) = (w1, w2);
    match (w1_on, w2_on) {
        (false, false) => 0,
        (false, true) => {
            if regs.w2_inside[target] {
                w2
            } else {
                !w2
            }
        }
        (true, false) => {
            if regs.w1_inside[target] {
                w1
            } else {
                !w1
            }
        }
        (true, true) => {
            let w1 = if regs.w1_inside[target] { w1 } else { !w1 };
            let w2 = if regs.w2_inside[target] { w2 } else { !w2 };
            match regs.logic[target] {
                0 => w1 | w2,
                1 => w1 & w2,
                2 => w1 ^ w2,
                _ => !(w1 ^ w2),
            }
        }
    }
}

/// Store the regions selected by `mask` for one layer. `sub` marks the
/// sub screen, whose regions always show colours. `store_mode0` keeps
/// regions nothing may draw in (used by the backdrop).
fn store_regions(
    mask: u8,
    clip: &mut ClipData,
    regions: usize,
    windows: &[i16; 6],
    drawing_modes: &[u8; 5],
    sub: bool,
    store_mode0: bool,
) {
    *clip = ClipData::EMPTY;
    let mut count = 0;
    for j in 0..regions {
        let mut draw_mode = drawing_modes[j];
        if sub {
            draw_mode |= DRAW_COLORS;
        }
        if mask & (1 << j) != 0 {
            draw_mode = 0;
        }
        if !store_mode0 && draw_mode == 0 {
            continue;
        }
        if count > 0
            && i32::from(clip.right[count - 1]) == i32::from(windows[j])
            && clip.draw_mode[count - 1] == draw_mode
        {
            clip.right[count - 1] = windows[j + 1] as u16;
        } else {
            clip.left[count] = windows[j] as u16;
            clip.right[count] = windows[j + 1] as u16;
            clip.draw_mode[count] = draw_mode;
            count += 1;
        }
    }
    clip.count = count;
}

/// Split the screen into regions and derive the per-layer windows.
pub(crate) fn compute_clip_windows(regs: &WindowRegs) -> [[ClipData; 6]; 2] {
    let mut windows: [i16; 6] = [0, 256, 256, 256, 256, 256];
    let mut drawing_modes = [0u8; 5];
    let mut regions = 1usize;

    if regs.w1_left <= regs.w1_right {
        if regs.w1_left > 0 {
            windows[2] = 256;
            windows[1] = i16::from(regs.w1_left);
            regions = 2;
        }
        if regs.w1_right < 255 {
            windows[regions + 1] = 256;
            windows[regions] = i16::from(regs.w1_right) + 1;
            regions += 1;
        }
    }

    if regs.w2_left <= regs.w2_right {
        let left = i16::from(regs.w2_left);
        let right = i16::from(regs.w2_right) + 1;
        let mut i = 0;
        while i <= regions {
            if left == windows[i] {
                break;
            }
            if left < windows[i] {
                for j in (i..=regions).rev() {
                    windows[j + 1] = windows[j];
                }
                windows[i] = left;
                regions += 1;
                break;
            }
            i += 1;
        }
        while i <= regions {
            if right == windows[i] {
                break;
            }
            if right < windows[i] {
                for j in (i..=regions).rev() {
                    windows[j + 1] = windows[j];
                }
                windows[i] = right;
                regions += 1;
                break;
            }
            i += 1;
        }
    }

    let w1 = window_extent(&windows, regs.w1_left, regs.w1_right);
    let w2 = window_extent(&windows, regs.w2_left, regs.w2_right);

    let colour_window = window_mask(regs, 5, w1, w2);
    let cw_color = match regs.cgwsel >> 6 {
        0 => 0,
        1 => !colour_window,
        2 => colour_window,
        _ => 0xff,
    };
    let cw_math = match regs.cgwsel >> 4 & 3 {
        0 => 0,
        1 => !colour_window,
        2 => colour_window,
        _ => 0xff,
    };
    for (i, mode) in drawing_modes.iter_mut().enumerate().take(regions) {
        if cw_color & (1 << i) == 0 {
            *mode |= DRAW_COLORS;
        }
        if cw_math & (1 << i) == 0 {
            *mode |= DO_MATH;
        }
    }

    let mut clip = [[ClipData::EMPTY; 6]; 2];
    for (sub, screen) in clip.iter_mut().enumerate() {
        store_regions(
            0,
            &mut screen[5],
            regions,
            &windows,
            &drawing_modes,
            sub == 1,
            true,
        );
    }

    for target in 0..5 {
        let mask = window_mask(regs, target, w1, w2);
        for (sub, screen) in clip.iter_mut().enumerate() {
            let window_mask = if sub == 0 { regs.tmw } else { regs.tsw };
            let enabled = window_mask & (1 << target) != 0;
            store_regions(
                if enabled { mask } else { 0 },
                &mut screen[target],
                regions,
                &windows,
                &drawing_modes,
                sub == 1,
                false,
            );
        }
    }
    clip
}

/// Region bits covered by a window from `left` to `right`, or zero
/// when the window is empty (`left > right`).
fn window_extent(windows: &[i16; 6], left: u8, right: u8) -> u8 {
    if left > right {
        return 0;
    }
    let left = i16::from(left);
    let right = i16::from(right) + 1;
    let i = windows.iter().position(|&w| w == left).unwrap_or(0);
    let j = windows[i..].iter().position(|&w| w == right).unwrap_or(0) + i;
    region_map(i, j)
}
