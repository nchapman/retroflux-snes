//! Controller ports: serial joypad reads, the latch line and the auto-poll.
//!
//! Button words follow the JoyBus order: bit 15 is B, then Y, Select,
//! Start, Up, Down, Left, Right, A, X, L and R.

use crate::system::System;

/// Number of serial bits a standard joypad shifts out.
const BITS: u8 = 16;

/// Left and Right in the JoyBus button word.
const LEFT_RIGHT: u16 = 0x0200 | 0x0100;
/// Up and Down in the JoyBus button word.
const UP_DOWN: u16 = 0x0800 | 0x0400;

/// Drop a pair of opposing directions pressed together, as the reference
/// does by default: the pad reports neither of the two buttons.
pub(crate) fn reject_opposing_directions(buttons: u16) -> u16 {
    let mut buttons = buttons;
    if buttons & LEFT_RIGHT == LEFT_RIGHT {
        buttons &= !LEFT_RIGHT;
    }
    if buttons & UP_DOWN == UP_DOWN {
        buttons &= !UP_DOWN;
    }
    buttons
}

/// Controller port state.
pub(crate) struct Joypad {
    /// Button words for ports 1 and 2.
    pub buttons: [u16; 2],
    /// Bits already shifted out on each port since the last latch.
    read_index: [u8; 2],
    /// `$4016` bit 0.
    latched: bool,
}

crate::state::record!(Joypad {
    buttons,
    read_index,
    latched,
});

impl Joypad {
    pub(crate) fn new() -> Self {
        Self {
            buttons: [0; 2],
            read_index: [0; 2],
            latched: false,
        }
    }

    /// Apply the latch line; a rising edge restarts both ports.
    fn latch(&mut self, latch: bool) {
        if latch && !self.latched {
            self.read_index = [0; 2];
        }
        self.latched = latch;
    }

    /// Shift one bit out of port `port` (0 or 1).
    fn read(&mut self, port: usize, buttons: u16, open_bus: u8) -> u8 {
        let bits = open_bus & !0x03 | if port == 1 { 0x1c } else { 0 };
        if self.latched {
            return bits | (buttons >> 15) as u8 & 1;
        }
        let index = self.read_index[port];
        if index >= BITS {
            self.read_index[port] = index.saturating_add(1);
            return bits | 1;
        }
        self.read_index[port] = index + 1;
        bits | (buttons >> (15 - index)) as u8 & 1
    }
}

impl System {
    /// Read `$4016`/`$4017`.
    pub(crate) fn joypad_read(&mut self, reg: u16) -> u8 {
        let port = usize::from(reg - 0x4016);
        let buttons = self.joypad.buttons[port];
        self.joypad.read(port, buttons, self.open_bus)
    }

    /// Write `$4016`: the latch line.
    pub(crate) fn joypad_latch(&mut self, value: u8) {
        self.joypad.latch(value & 1 != 0);
    }

    /// Auto-poll both ports at the start of vertical blank (`$4200` bit 0).
    pub(crate) fn auto_joypad(&mut self) {
        self.joypad.latch(true);
        self.joypad.latch(false);
        for port in 0..2 {
            self.joypad.read_index[port] = BITS;
            let buttons = self.joypad.buttons[port];
            self.fill[0x4218 + port * 2] = buttons as u8;
            self.fill[0x4219 + port * 2] = (buttons >> 8) as u8;
            self.fill[0x421c + port * 2] = 0;
            self.fill[0x421d + port * 2] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_shift_out_most_significant_first() {
        let mut joypad = Joypad::new();
        joypad.latch(true);
        assert_eq!(joypad.read(0, 0x8000, 0), 1);
        assert_eq!(joypad.read(0, 0x8000, 0), 1);
        joypad.latch(false);
        assert_eq!(joypad.read(0, 0x8000, 0), 1);
        for _ in 0..15 {
            assert_eq!(joypad.read(0, 0x8000, 0), 0);
        }
        assert_eq!(joypad.read(0, 0x8000, 0), 1);
        assert_eq!(joypad.read(0, 0x8000, 0), 1);
    }

    #[test]
    fn exhausted_pad_never_rewinds_while_polling() {
        let mut pad = Joypad::new();
        for _ in 0..16 {
            assert_eq!(pad.read(0, 0, 0), 0);
        }
        for _ in 0..512 {
            assert_eq!(pad.read(0, 0, 0), 1);
        }
        pad.latch(true);
        pad.latch(false);
        assert_eq!(pad.read(0, 0, 0), 0);
    }

    #[test]
    fn port_2_and_open_bus_bits_are_preserved() {
        let mut joypad = Joypad::new();
        joypad.latch(false);
        assert_eq!(joypad.read(1, 0, 0xff), 0xfc);
        assert_eq!(joypad.read(0, 0, 0xff), 0xfc);
    }

    const B: u16 = 0x8000;
    const UP: u16 = 0x0800;
    const DOWN: u16 = 0x0400;
    const LEFT: u16 = 0x0200;
    const RIGHT: u16 = 0x0100;

    #[test]
    fn opposing_directions_drop_to_neither_and_keep_the_other_buttons() {
        assert_eq!(reject_opposing_directions(LEFT | RIGHT | B), B);
        assert_eq!(reject_opposing_directions(UP | DOWN | B), B);
        assert_eq!(reject_opposing_directions(LEFT | RIGHT | UP | DOWN | B), B);
    }

    #[test]
    fn single_directions_are_kept() {
        assert_eq!(reject_opposing_directions(LEFT | DOWN), LEFT | DOWN);
        assert_eq!(reject_opposing_directions(RIGHT), RIGHT);
        assert_eq!(reject_opposing_directions(UP), UP);
        assert_eq!(reject_opposing_directions(0), 0);
    }
}
