//! Colour generation: palette scaling by master brightness, direct
//! colour, and the add/subtract colour math of `$2130`/`$2131`.
//!
//! Pixels are RGB565 with the low green bit (`bit 5`) mirroring the
//! green high bit, matching the reference's `BUILD_PIXEL`.

/// Low bit of each 5-bit channel in RGB565.
const RGB_LOW_BITS: u16 = 0x0800 | 0x0020 | 0x0001;
/// High bit of each 5-bit channel in RGB565, times two.
const RGB_HI_BITS_X2: i32 = 0x10820;

/// Colour operation selected by `$2131`/`$2130` for a layer that has
/// colour math enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MathOp {
    /// Full-strength add.
    Add,
    /// Full-strength add capped at the scaled maximum.
    AddBrightness,
    /// Add with the result halved against the fixed colour.
    AddF1_2,
    /// Add with the subscreen operand halved.
    AddS1_2,
    /// [`MathOp::AddS1_2`] capped at the scaled maximum.
    AddS1_2Brightness,
    /// Full-strength subtract.
    Sub,
    /// Subtract with the result halved.
    SubF1_2,
    /// Subtract with the subscreen operand halved.
    SubS1_2,
}

/// Colour math applied to a drawn pixel once the colour window has been
/// taken into account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Draw the pixel unchanged.
    None,
    /// Add the subscreen pixel, or the fixed colour.
    Add,
    /// [`Effect::Add`] capped at the scaled maximum.
    AddCap,
    /// Subtract the subscreen pixel, or the fixed colour.
    Sub,
    /// Add half of the fixed colour.
    AddHalfFixed,
    /// Subtract half of the fixed colour.
    SubHalfFixed,
    /// Add half of the subscreen pixel, or the whole fixed colour.
    AddHalfSub,
    /// [`Effect::AddHalfSub`] with the fixed-colour add capped.
    AddCapHalfSub,
    /// Subtract half of the subscreen pixel, or the whole fixed colour.
    SubHalfSub,
    /// Add the whole fixed colour.
    AddFixed,
    /// Subtract the whole fixed colour.
    SubFixed,
}

impl Effect {
    /// Resolve the per-frame operation against the colour window state
    /// of the region being drawn (`clip_colors` is true where the
    /// window forces colours to black).
    pub(crate) fn resolve(op: Option<MathOp>, clip_colors: bool) -> Self {
        match op {
            None => Self::None,
            Some(MathOp::Add) => Self::Add,
            Some(MathOp::AddBrightness) => Self::AddCap,
            Some(MathOp::Sub) => Self::Sub,
            Some(MathOp::AddF1_2) if clip_colors => Self::AddFixed,
            Some(MathOp::AddF1_2) => Self::AddHalfFixed,
            Some(MathOp::SubF1_2) if clip_colors => Self::SubFixed,
            Some(MathOp::SubF1_2) => Self::SubHalfFixed,
            Some(MathOp::AddS1_2) if clip_colors => Self::Add,
            Some(MathOp::AddS1_2) => Self::AddHalfSub,
            Some(MathOp::AddS1_2Brightness) if clip_colors => Self::AddCap,
            Some(MathOp::AddS1_2Brightness) => Self::AddCapHalfSub,
            Some(MathOp::SubS1_2) if clip_colors => Self::Sub,
            Some(MathOp::SubS1_2) => Self::SubHalfSub,
        }
    }
}

/// Brightness-scaled channel value: `c * b / 15`, rounded to nearest.
fn scaled(c: u32, b: u32) -> u8 {
    ((c * b + 7) / 15) as u8
}

/// Build an RGB565 pixel from 5-bit channels, copying the green high
/// bit into the spare low green bit.
pub(crate) fn build_pixel(r: u8, g: u8, b: u8) -> u16 {
    (u16::from(r) << 11) | (u16::from(g) << 6) | ((u16::from(g) & 0x10) << 1) | u16::from(b)
}

/// Palette and colour-math lookup tables.
pub(crate) struct Colors {
    /// Palette in RGB565 for the current brightness.
    pub screen: Box<[u16; 256]>,
    /// Brightness the palette was built for.
    brightness: Option<u8>,
    /// Direct colour pixels for each palette-number-in-tile value.
    pub direct: [[u16; 256]; 8],
    /// True once the brightness changed since the direct maps were built.
    direct_dirty: bool,
    /// Half of the difference of two pixels, indexed by the folded
    /// subtraction `(c1 | hi bits * 2) - (c2 & !low bits) >> 1`.
    pub zero: Box<[u16; 0x1_0000]>,
    /// Channel sums clamped to the scaled maximum.
    pub cap: [u8; 64],
    /// Channel values scaled by the current brightness.
    pub xb: [u8; 32],
    /// Brightness the cap and scale tables were built for.
    cap_brightness: Option<u8>,
}

impl Colors {
    /// Build the brightness-independent tables.
    pub(crate) fn new() -> Self {
        let mut zero = crate::util::boxed_words(0);
        for r in 0..=31u32 {
            let r2 = if r & 0x10 != 0 { r & !0x10 } else { 0 };
            for g in 0..=63u32 {
                let g2 = if g & 0x20 != 0 { g & !0x20 } else { 0 };
                for b in 0..=31u32 {
                    let b2 = if b & 0x10 != 0 { b & !0x10 } else { 0 };
                    let index = (r << 11 | g << 5 | b) as usize;
                    zero[index] = ((r2 << 11) | (g2 << 5) | b2) as u16;
                }
            }
        }
        Self {
            screen: crate::util::boxed_words(0),
            brightness: None,
            direct: [[0; 256]; 8],
            direct_dirty: true,
            zero,
            cap: [0; 64],
            xb: [0; 32],
            cap_brightness: None,
        }
    }

    /// Rebuild the brightness-scaled channel table and the channel sum
    /// caps if the brightness changed.
    pub(crate) fn set_brightness(&mut self, brightness: u8) {
        if self.cap_brightness == Some(brightness) {
            return;
        }
        for (c, out) in self.xb.iter_mut().enumerate() {
            *out = scaled(c as u32, u32::from(brightness));
        }
        for (i, out) in self.cap.iter_mut().enumerate() {
            *out = if i > usize::from(self.xb[0x1f]) {
                self.xb[0x1f]
            } else {
                i as u8
            };
        }
        self.cap_brightness = Some(brightness);
    }

    /// Update the palette pixels from CGRAM.
    pub(crate) fn update_palette(&mut self, cgdata: &[u16; 256], brightness: u8) {
        let scaled_before = self.cap_brightness;
        self.set_brightness(brightness);
        if scaled_before != Some(brightness) {
            self.direct_dirty = true;
        }
        if brightness == 15 {
            // At full brightness CGRAM needs only a BGR555 -> RGB565
            // shuffle. Duplicate the high green bit as in build_pixel.
            for (pixel, &colour) in self.screen.iter_mut().zip(cgdata) {
                *pixel = (colour << 11)
                    | ((colour & 0x3e0) << 1)
                    | ((colour & 0x200) >> 4)
                    | ((colour >> 10) & 31);
            }
        } else {
            for (pixel, &colour) in self.screen.iter_mut().zip(cgdata) {
                *pixel = build_pixel(
                    self.xb[usize::from(colour & 0x1f)],
                    self.xb[usize::from(colour >> 5 & 0x1f)],
                    self.xb[usize::from(colour >> 10 & 0x1f)],
                );
            }
        }
        self.brightness = Some(brightness);
    }

    /// Rebuild the direct colour maps when needed. Only worthwhile
    /// before a pass that will sample them.
    pub(crate) fn prepare_direct(&mut self) {
        if !self.direct_dirty {
            return;
        }
        for (p, map) in self.direct.iter_mut().enumerate() {
            for (c, out) in map.iter_mut().enumerate() {
                let (c, p) = (c as u32, p as u32);
                let r = (c & 7) << 2 | (p & 1) << 1;
                let g = (c & 0x38) >> 1 | p & 2;
                let b = (c & 0xc0) >> 3 | p & 4;
                *out = build_pixel(
                    self.xb[r as usize],
                    self.xb[g as usize],
                    self.xb[b as usize],
                );
            }
        }
        self.direct_dirty = false;
    }
}

/// Keep the channels in 16-bit lanes so spans can blend eight pixels at once.
pub(crate) fn color_add(c1: u16, c2: u16) -> u16 {
    let r = ((c1 >> 11) + (c2 >> 11)).min(31);
    let g = ((c1 >> 6 & 31) + (c2 >> 6 & 31)).min(31);
    let b = ((c1 & 31) + (c2 & 31)).min(31);
    r << 11 | g << 6 | (g & 16) << 1 | b
}

/// [`color_add`] with each channel clamped to the scaled maximum.
pub(crate) fn color_add_cap(c1: u16, c2: u16, cap: &[u8; 64]) -> u16 {
    let r = u32::from(cap[usize::from(c1 >> 11) + usize::from(c2 >> 11)]) << 11;
    let g = usize::from(c1 >> 6 & 0x1f) + usize::from(c2 >> 6 & 0x1f);
    let g = u32::from(cap[g]);
    let b = u32::from(cap[usize::from(c1 & 0x1f) + usize::from(c2 & 0x1f)]);
    (r | g << 6 | (g & 0x10) << 1 | b) as u16
}

/// Average of two pixels: the channels are cleared of their low bits,
/// summed and halved, then a low bit shared by both pixels is added
/// back. The addition carries into the channel when the halved sum is
/// odd.
pub(crate) fn color_add_half(c1: u16, c2: u16) -> u16 {
    let halved = (u32::from(c1 & !RGB_LOW_BITS) + u32::from(c2 & !RGB_LOW_BITS)) >> 1;
    (halved as u16).wrapping_add(c1 & c2 & RGB_LOW_BITS)
}

/// Subtraction includes the mirrored low green bit before restoring the mirror.
pub(crate) fn color_sub(c1: u16, c2: u16) -> u16 {
    let r = (c1 & 0xf800).saturating_sub(c2 & 0xf800);
    let g = (c1 & 0x07e0).saturating_sub(c2 & 0x07e0) & 0x07c0;
    let b = (c1 & 31).saturating_sub(c2 & 31);
    r | g | (g & 0x0400) >> 5 | b
}

/// Half of `c1 - c2`, saturating at zero per channel.
pub(crate) fn color_sub_half(c1: u16, c2: u16, zero: &[u16; 0x1_0000]) -> u16 {
    let index =
        ((i32::from(c1) | RGB_HI_BITS_X2) - (i32::from(c2) & !i32::from(RGB_LOW_BITS))) >> 1;
    zero[index as usize]
}

#[cfg(test)]
mod tests {
    use super::{build_pixel, color_add, color_add_half, color_sub};

    #[test]
    fn full_strength_math_clamps_channels_and_rebuilds_the_green_mirror() {
        for a in 0..=31u8 {
            for b in 0..=31u8 {
                let main = build_pixel(31 - a, a, b);
                let other = build_pixel(31 - b, b, a);
                let sum = (a + b).min(31);
                assert_eq!(
                    color_add(main, other),
                    build_pixel((62 - a - b).min(31), sum, sum)
                );
                let ab = a.saturating_sub(b);
                let ba = b.saturating_sub(a);
                assert_eq!(color_sub(main, other), build_pixel(ba, ab, ba), "{a} - {b}");
            }
        }
    }

    #[test]
    fn full_brightness_matches_scalar_conversion_for_every_cgram_colour() {
        let mut colors = super::Colors::new();
        for high in 0..128u16 {
            let palette = std::array::from_fn(|low| high << 8 | low as u16);
            colors.update_palette(&palette, 15);
            for (&source, &actual) in palette.iter().zip(colors.screen.iter()) {
                assert_eq!(
                    actual,
                    super::build_pixel(
                        (source & 31) as u8,
                        (source >> 5 & 31) as u8,
                        (source >> 10) as u8,
                    )
                );
            }
        }
    }

    #[test]
    fn half_add_averages_each_channel_rounding_down() {
        // Red 5 + 31, green 10 + 49, blue 5 + 30 -> 18, 29, 17.
        assert_eq!(color_add_half(0x2945, 0xfe3e), 0x93b1);
    }

    #[test]
    fn half_add_keeps_a_low_bit_only_when_both_pixels_have_it() {
        // Blue 1 + 1 -> 1; blue 1 + 2 -> 1 (1 + 1 + carry 0).
        assert_eq!(color_add_half(0x0001, 0x0001), 0x0001);
        assert_eq!(color_add_half(0x0001, 0x0002), 0x0001);
        // Red 3 + 1 -> 2: the halved sum 2 is even, the shared low bit adds 1.
        assert_eq!(color_add_half(0x1800, 0x0800), 0x1000);
    }
}
