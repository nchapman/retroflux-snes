//! Skip only whole, repeatable waits, leaving the instruction that reaches
//! a scheduler or interrupt boundary to the normal interpreter. Tracing
//! always executes every instruction and bus access.

use super::{Cpu, MEMORY, ops};
use crate::system::{PcWindow, System, Target};

impl Cpu {
    pub(super) fn skip_wait(&mut self, sys: &mut System, remaining: u64) {
        let available = self.batch_budget(sys, remaining);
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

        // Require the fast ROM fetch of the actual back edge. Register
        // coverage builds observe individual reads through the interpreter.
        #[cfg(not(feature = "registers"))]
        match (sys.rom_operands.map(|v| v as u8), code) {
            (Some(0xfb), [0xad, 0x12, 0x42, branch @ (0x10 | 0x30), 0xfb, ..]) => {
                return self.skip_display_wait(sys, available, self.db, *branch, 5);
            }
            (Some(0xfa), [0xaf, 0x12, 0x42, bank, branch @ (0x10 | 0x30), 0xfa, ..]) => {
                return self.skip_display_wait(sys, available, *bank, *branch, 6);
            }
            (
                Some(0xfb),
                [
                    op @ (0xcd | 0xec | 0xcc),
                    lo @ 0x40..=0x7f,
                    0x21,
                    0xd0,
                    0xfb,
                    ..,
                ],
            ) if self.db & 0x40 == 0 && self.pc & 0xfff < 0xffb => {
                return self.run_port_wait(sys, available, *lo, *op);
            }
            _ => {}
        }

        let Some((address, length, branch, penalty, threshold)) = self.wram_loop(code) else {
            return;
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
            (None, 0x10) if code[0] == 0xe2 => value < 0x80,
            (None, 0x30) if code[0] == 0xe2 => value >= 0x80,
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

    fn wram_loop(&self, code: &[u8]) -> Option<(u32, u16, u8, i32, Option<u16>)> {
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
            // SEP #M; LDA abs; BPL/BMI. After the first iteration M is
            // already set. Repeating SEP costs one internal cycle but
            // changes no state, and LDA overwrites its operand latch.
            [0xe2, MEMORY, 0xad, lo, hi, branch @ (0x10 | 0x30), 0xf9, ..] if self.m() => (
                u32::from(self.db) << 16 | u32::from(u16::from_le_bytes([lo, hi])),
                7,
                branch,
                6,
            ),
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
            _ => return None,
        };
        Some((address, length, branch, penalty, threshold))
    }

    // LDA $4212 (absolute or long); BPL/BMI. Only VBlank controls
    // the branch. It cannot change before the next scheduler event,
    // but HBlank can, so read the final value at its exact bus cycle.
    #[cfg(not(feature = "registers"))]
    fn skip_display_wait(
        &mut self,
        sys: &mut System,
        available: i32,
        bank: u8,
        branch: u8,
        length: u16,
    ) {
        if !self.m() {
            return;
        }

        if bank & 0x40 != 0 || self.pc & 0xfff >= 0x1000 - length {
            return;
        }
        let vblank = sys.clock.v >= sys.screen_height() + crate::clock::FIRST_VISIBLE_LINE;
        if vblank != (branch == 0x30) {
            return;
        }
        let cross = self.e && (self.pc ^ (self.pc + length)) & 0xff00 != 0;
        let tail = crate::bus::FAST + 2 * sys.cpu_mem_speed + if cross { 12 } else { 6 };
        let period = i32::from(length - 2) * sys.cpu_mem_speed + tail;
        let loops = available / period;
        if loops == 0 {
            return;
        }
        sys.tick_unchecked(loops * period - tail);
        sys.open_bus = if length == 5 { 0x42 } else { bank };
        let value = sys.read_status(0x4212);
        sys.open_bus = value;
        ops::lda(self, u16::from(value));
        sys.tick_unchecked(tail);
        #[cfg(feature = "profile")]
        {
            use crate::profile::*;
            let n = loops as u64;
            cpu_opcode(if length == 5 { 0xad } else { 0xaf }, n);
            cpu_opcode(branch, n);
            for counter in [DataRead, CpuLoad, CpuStatus, CpuFolded] {
                add(counter, n);
            }
        }
    }

    // CMP/CPX/CPY absolute; BNE. The SPC can reply between any two
    // reads, even within a word. Keep every access and its bus timing.
    #[cfg(not(feature = "registers"))]
    fn run_port_wait(&mut self, sys: &mut System, available: i32, lo: u8, opcode: u8) {
        let (register, narrow) = match opcode {
            0xec => (self.x, self.ix()),
            0xcc => (self.y, self.ix()),
            _ => (self.a, self.m()),
        };
        if !narrow && lo == 0x7f {
            return;
        }
        let expected = if narrow { register & 0xff } else { register };
        let cross = self.e && (self.pc ^ (self.pc + 5)) & 0xff00 != 0;
        let extra = if cross { 12 } else { 6 };
        let bytes = if narrow { 1 } else { 2 };
        let period = 5 * sys.cpu_mem_speed + extra + bytes * crate::bus::FAST;
        if available < period {
            return;
        }
        let mut elapsed = 0;
        let mut value;
        // Only the APU observes intermediate clocks. Advance the main
        // clock once, committing just the last comparison and data latch.
        loop {
            let at = sys.clock.cycles + elapsed + 3 * sys.cpu_mem_speed;
            sys.apu.execute(at);
            value = u16::from(sys.apu.bus.cpu_read_port(lo));
            if !narrow {
                sys.apu.execute(at + crate::bus::FAST);
                value |= u16::from(sys.apu.bus.cpu_read_port(lo + 1)) << 8;
            }
            elapsed += period;
            if value == expected || elapsed + period > available {
                break;
            }
        }
        #[cfg(feature = "profile")]
        {
            use crate::profile::*;
            let n = (elapsed / period) as u64;
            cpu_opcode(opcode, n);
            cpu_opcode(0xd0, n);
            add(DataRead, n * bytes as u64);
            for counter in [CpuCompare, CpuApu, CpuFolded] {
                add(counter, n - u64::from(value == expected));
            }
        }
        sys.open_bus = if narrow {
            value as u8
        } else {
            (value >> 8) as u8
        };
        ops::compare(self, register, value, narrow);
        if value == expected {
            // Fallthrough leaves the fetch base at the displacement.
            self.pc += 5;
            sys.cpu_pc_base += 4;
            elapsed -= extra;
        }
        sys.tick_unchecked(elapsed);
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
    if opcode == 0xe2 {
        profile::cpu_opcode(0xad, loops);
    }
    profile::cpu_opcode(opcode, loops);
    profile::cpu_opcode(branch, loops);
    profile::add(DataRead, loops * bytes as u64);
}
