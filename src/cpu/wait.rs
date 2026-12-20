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
        let direct_penalty = if self.dp & 0xff == 0 { 0 } else { 6 };
        // LDA dp; CMP #limit; branch back on the unsigned result. The
        // accumulator width determines both load and immediate length.
        let mut threshold = None;
        let (address, length, branch, penalty) = match *code {
            [0xa5, d, 0xc9, lo, branch, 0xfa, ..] if self.m() => {
                threshold = Some(u16::from(lo));
                (
                    u32::from(self.dp.wrapping_add(u16::from(d))),
                    6,
                    branch,
                    direct_penalty,
                )
            }
            [0xa5, d, 0xc9, lo, hi, branch, 0xf9, ..] if !self.m() => {
                threshold = Some(u16::from_le_bytes([lo, hi]));
                (
                    u32::from(self.dp.wrapping_add(u16::from(d))),
                    7,
                    branch,
                    direct_penalty,
                )
            }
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
                direct_penalty,
            ),
            _ => return,
        };
        if self.pc & 0xfff >= 0x1000 - length {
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
        let taken = match (threshold, branch) {
            (Some(limit), 0x90) => value < limit,
            (Some(limit), 0xb0) => value >= limit,
            (Some(limit), 0xf0) => value == limit,
            (Some(limit), 0xd0) => value != limit,
            (None, 0xf0) => zero,
            (None, 0xd0) => !zero,
            _ => false,
        };
        if available < period || !taken {
            return;
        }
        #[cfg(feature = "profile")]
        profile_wait(
            code[0],
            threshold.is_some(),
            branch,
            bytes,
            available / period,
        );
        // LDA and CMP each produce the same flags and register state on
        // every iteration. Fast relative fetches leave the latch alone.
        if compare {
            ops::cmp_a(self, value);
        } else {
            ops::lda(self, value);
        }
        if let Some(limit) = threshold {
            ops::cmp_a(self, limit);
        }
        let latch = threshold.unwrap_or(value);
        sys.open_bus = if bytes == 1 {
            latch as u8
        } else {
            (latch >> 8) as u8
        };
        sys.tick_unchecked(available / period * period);
    }
}

#[cfg(feature = "profile")]
fn profile_wait(opcode: u8, threshold: bool, branch: u8, bytes: i32, iterations: i32) {
    use crate::profile::{self, CpuCompare, CpuFolded, CpuLoad, CpuThreshold, CpuWram, DataRead};

    let loops = iterations as u64;
    let pattern = if threshold {
        profile::cpu_opcode(0xc9, loops);
        CpuThreshold
    } else if matches!(opcode, 0xcd | 0xc5) {
        CpuCompare
    } else {
        CpuLoad
    };
    profile::add(pattern, loops);
    profile::add(CpuWram, loops);
    profile::add(CpuFolded, loops);
    profile::cpu_opcode(opcode, loops);
    profile::cpu_opcode(branch, loops);
    profile::add(DataRead, loops * bytes as u64);
}
