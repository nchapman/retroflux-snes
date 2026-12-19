//! Address decode, access speeds and bus-side helpers shared by the CPU,
//! DMA engine and the system memory map.

/// Slow access: non-fast ROM, WRAM and most I/O take 8 master clocks.
pub(crate) const SLOW: i32 = 8;
/// Fast access: 6 master clocks.
pub(crate) const FAST: i32 = 6;
/// Double-speed access: 12 master clocks.
pub(crate) const TWO: i32 = 12;

/// How the second byte of a word access is located when the first byte is
/// the last of a page or bank.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Wrap {
    /// The address simply increments into the next page or bank.
    None,
    /// The low byte wraps within the 256-byte page, keeping the high byte.
    Page,
    /// The offset wraps within the 64 KiB bank, keeping the bank.
    Bank,
}

/// Locate the byte that follows `address` in a word access under `wrap`.
pub(crate) fn next_byte_address(address: u32, wrap: Wrap) -> u32 {
    match wrap {
        Wrap::None => address.wrapping_add(1) & 0x00ff_ffff,
        Wrap::Page => address & 0xffff_ff00 | (address + 1) & 0xff,
        Wrap::Bank => address & 0x00ff_0000 | (address + 1) & 0xffff,
    }
}

/// Master clocks for one bus access at `address` when fast ROM runs at
/// `fast_rom` clocks.
///
/// Regions above `$7F:0000` and the upper half of every bank follow the
/// fast ROM setting when the bank has bit 7 set, otherwise they are slow.
/// Within the low half of a bank, WRAM and SRAM are slow, `$2000-$3FFF`
/// and `$4200-$5FFF` are fast and `$4000-$41FF` takes two cycles.
pub(crate) fn speed(address: u32, fast_rom: i32) -> i32 {
    let address = address & 0x00ff_ffff;
    if address & 0x40_8000 != 0 {
        if address & 0x80_0000 != 0 {
            return fast_rom;
        }
        return SLOW;
    }
    if (address + 0x6000) & 0x4000 != 0 {
        return SLOW;
    }
    if (address.wrapping_sub(0x4000)) & 0x7e00 != 0 {
        return FAST;
    }
    TWO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_rom_and_fast_rom_banks() {
        assert_eq!(speed(0x00_8000, SLOW), SLOW);
        assert_eq!(speed(0x40_8000, FAST), SLOW);
        assert_eq!(speed(0x80_8000, SLOW), SLOW);
        assert_eq!(speed(0x80_8000, FAST), FAST);
        assert_eq!(speed(0xc0_0000, FAST), FAST);
    }

    #[test]
    fn low_half_of_bank() {
        assert_eq!(speed(0x7e_0000, FAST), SLOW);
        assert_eq!(speed(0x00_0000, FAST), SLOW);
        assert_eq!(speed(0x00_2000, FAST), FAST);
        assert_eq!(speed(0x00_3fff, FAST), FAST);
        assert_eq!(speed(0x00_4000, FAST), TWO);
        assert_eq!(speed(0x00_41ff, FAST), TWO);
        assert_eq!(speed(0x00_4200, FAST), FAST);
        assert_eq!(speed(0x00_420b, FAST), FAST);
        assert_eq!(speed(0x00_5fff, FAST), FAST);
        assert_eq!(speed(0x00_6000, FAST), SLOW);
        assert_eq!(speed(0x00_7fff, FAST), SLOW);
    }

    #[test]
    fn word_wrap_rules() {
        assert_eq!(next_byte_address(0x00_80ff, Wrap::None), 0x00_8100);
        assert_eq!(next_byte_address(0x00_80ff, Wrap::Page), 0x00_8000);
        assert_eq!(next_byte_address(0x01_ffff, Wrap::Bank), 0x01_0000);
        assert_eq!(next_byte_address(0x00_ffff, Wrap::None), 0x01_0000);
    }
}
