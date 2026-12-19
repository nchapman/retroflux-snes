//! Skip only whole, repeatable waits, leaving the instruction that reaches
//! a scheduler or interrupt boundary to the normal interpreter. Tracing
//! always executes every instruction and bus access.

use super::{Cpu, ops};
use crate::system::{PcWindow, System, Target};

impl Cpu {
    pub(super) fn skip_wait(&mut self, sys: &mut System, remaining: u64) {
        let available = Self::batch_budget(sys, remaining);
        if available < sys.cpu_mem_speed + 6 {
            return;
        }
        let Some(PcWindow::Rom(base)) = sys.cpu_pc_window else {
            return;
        };
        let Some(code) = sys.cart.rom().get((base + i64::from(self.pc)) as usize..) else {
            return;
        };
        if self.waiting_for_interrupt {
            // WAI backs up to its own opcode until the CPU wakes.
            if self.pc & 0xfff != 0xfff && code.first() == Some(&0xcb) {
                let period = sys.cpu_mem_speed + 6;
                #[cfg(feature = "profile")]
                crate::profile::cpu_opcode(0xcb, (available / period) as u64);
                sys.tick_unchecked(available / period * period);
            }
            return;
        }

        // A taken short branch has just refreshed the PC window. Verify
        // the complete loop in that window, including the back edge.
        let (address, length, branch, penalty) = match *code {
            [0xad | 0xcd, lo, hi, branch, 0xfb, ..] => (
                u32::from(self.db) << 16 | u32::from(u16::from_le_bytes([lo, hi])),
                5,
                branch,
                0,
            ),
            [0xa5 | 0xc5, d, branch, 0xfc, ..] => (
                u32::from(self.dp.wrapping_add(u16::from(d))),
                4,
                branch,
                if self.dp & 0xff == 0 { 0 } else { 6 },
            ),
            _ => return,
        };
        if self.pc & 0xfff >= 0x1000 - length || !matches!(branch, 0xd0 | 0xf0) {
            return;
        }
        // Only WRAM is sampled. Never speculate on a register read, or
        // let a wide access straddle a mapping boundary. HDMA may have
        // changed the value during the preceding branch, so sample anew.
        let Target::Wram(index) = sys.target(address) else {
            return;
        };
        let (value, bytes) = if self.m() {
            (u16::from(sys.wram[index]), 1)
        } else if address & 0xfff != 0xfff {
            (
                u16::from_le_bytes([sys.wram[index], sys.wram[index + 1]]),
                2,
            )
        } else {
            return;
        };
        let cross = self.e && self.pc & 0xff00 != (self.pc + length) & 0xff00;
        let period = i32::from(length) * sys.cpu_mem_speed
            + bytes * sys.speed(address)
            + penalty
            + 6
            + if cross { 6 } else { 0 };
        let compare = matches!(code[0], 0xcd | 0xc5);
        let accumulator = if self.m() { self.a & 0xff } else { self.a };
        let zero = if compare {
            accumulator == value
        } else {
            value == 0
        };
        if available < period || zero != (branch == 0xf0) {
            return;
        }
        #[cfg(feature = "profile")]
        {
            let loops = (available / period) as u64;
            crate::profile::cpu_opcode(code[0], loops);
            crate::profile::cpu_opcode(branch, loops);
            crate::profile::add(crate::profile::DataRead, loops * bytes as u64);
        }
        // LDA and CMP each produce the same flags and register state on
        // every iteration. Fast relative fetches leave the latch alone.
        if compare {
            ops::cmp_a(self, value);
        } else {
            ops::lda(self, value);
        }
        sys.open_bus = if bytes == 1 {
            value as u8
        } else {
            (value >> 8) as u8
        };
        sys.tick_unchecked(available / period * period);
    }
}
