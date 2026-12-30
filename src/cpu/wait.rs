//! Skip only whole, repeatable waits, leaving the instruction that reaches
//! a scheduler or interrupt boundary to the normal interpreter. Tracing
//! always executes every instruction and bus access.

use super::{CARRY, Cpu, IRQ_DISABLE, MEMORY, NEGATIVE, ZERO, ops};
use crate::system::{PcWindow, System, Target};

/// A loop that samples one memory operand until a flag changes.
struct Poll {
    load: u8,
    address: u32,
    /// Opcode and operand applied to the loaded value.
    immediate: Option<(u8, u16)>,
    branch: u8,
    /// Bytes in the loop, all fetched on every iteration.
    length: u16,
    /// Internal cycles besides the taken branch.
    penalty: i32,
    #[cfg(feature = "profile")]
    narrows: bool,
}

impl Cpu {
    pub(super) fn skip_wait(&mut self, sys: &mut System, remaining: u64) {
        if self.waiting_for_interrupt && (sys.clock.irq_line || sys.cart.device.irq()) {
            return self.skip_masked_wait(sys, remaining);
        }
        let available = self.batch_budget(sys, remaining);
        if available < sys.cpu_mem_speed + 6 {
            return;
        }
        let code = match sys.cpu_pc_window {
            Some(PcWindow::Rom(base)) => {
                let start = (base + i64::from(self.pc)) as usize;
                sys.cart.rom().get(start..)
            }
            Some(PcWindow::Wram(base)) => sys.wram.get(base + usize::from(self.pc)..),
            _ => None,
        };
        let Some(code) = code else {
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

        let Some(poll) = self.memory_poll(code) else {
            return;
        };
        if self.pc & 0xfff >= 0x1000 - poll.length {
            return;
        }
        let bytes = if self.m() { 1 } else { 2 };
        if bytes == 2 && poll.address & 0xfff == 0xfff {
            return;
        }
        // Never speculate on a read with effects, or let a wide access
        // straddle a mapping boundary. HDMA may have changed the value
        // during the preceding branch, so sample anew.
        let sample = match sys.target(poll.address) {
            Target::Wram(index) => [sys.wram[index], *sys.wram.get(index + 1).unwrap_or(&0)],
            // The graphics processor runs only from scheduler events and
            // S-CPU writes. Reading its high status byte acknowledges an
            // interrupt, so leave a pending one to the interpreter.
            #[cfg(not(feature = "registers"))]
            Target::Device(port @ 0x3030) if sys.cart.is_gsu() && !sys.cart.device.irq() => [
                sys.cart.device_read(port, 0),
                sys.cart.device_read(port + 1, 0),
            ],
            _ => return,
        };
        let value = if bytes == 1 {
            u16::from(sample[0])
        } else {
            u16::from_le_bytes(sample)
        };
        let cross = self.e && self.pc & 0xff00 != (self.pc + poll.length) & 0xff00;
        let period = i32::from(poll.length) * sys.cpu_mem_speed
            + bytes * sys.speed(poll.address)
            + poll.penalty
            + 6
            + if cross { 6 } else { 0 };
        if available < period {
            return;
        }

        // Every iteration loads the same value and leaves the same
        // registers. Fast relative fetches leave the latch alone.
        let before = (self.a, self.p);
        match poll.load {
            0xc5 | 0xcd => ops::cmp_a(self, value),
            0x24 | 0x2c => ops::bit(self, value),
            _ => ops::lda(self, value),
        }
        let mut latch = value;
        if let Some((opcode, operand)) = poll.immediate {
            match opcode {
                0xc9 => ops::cmp_a(self, operand),
                0x29 => ops::and(self, operand),
                _ => ops::bit_immediate(self, operand),
            }
            latch = operand;
        }
        let (flag, set) = match poll.branch {
            0x10 => (NEGATIVE, false),
            0x30 => (NEGATIVE, true),
            0x90 => (CARRY, false),
            0xb0 => (CARRY, true),
            0xd0 => (ZERO, false),
            _ => (ZERO, true),
        };
        if (self.p & flag != 0) != set {
            (self.a, self.p) = before;
            return;
        }
        #[cfg(feature = "profile")]
        profile_wait(&poll, bytes, available / period);
        sys.open_bus = if bytes == 1 {
            latch as u8
        } else {
            (latch >> 8) as u8
        };
        sys.tick_unchecked(available / period * period);
    }

    /// `WAI; BRA` back to it, with an IRQ asserted but masked. The line ends
    /// each WAI at once, so the loop spins until something else happens.
    #[cold]
    #[inline(never)]
    fn skip_masked_wait(&self, sys: &mut System, remaining: u64) {
        #[cfg(test)]
        if tests::EXECUTE_MASKED_WAIT.get() {
            return;
        }
        if self.p & IRQ_DISABLE == 0
            || self.e
            || self.pc & 0xfff >= 0xffc
            || sys.cpu_irq_changing != 0
            || sys.slow_fetch
            || sys.clock.frame_end
            || sys.dma_active()
            // Only ROM fetches keep their operands here.
            || sys.rom_operands != Some(0xfd80)
        {
            return;
        }
        // Waking, the branch and the next WAI.
        let period = (12 + 2) + (2 * sys.cpu_mem_speed + 6) + (sys.cpu_mem_speed + 6);
        let count = Self::before_deadline(sys, remaining) / period;
        #[cfg(feature = "profile")]
        for opcode in [0x80, 0xcb] {
            crate::profile::cpu_opcode(opcode, count as u64);
        }
        sys.tick_unchecked(count * period);
    }

    /// Decode `[SEP #M]; LDA/CMP/BIT memory; [CMP/AND/BIT #n]; Bcc` whose
    /// branch returns to the current instruction. A taken short branch has
    /// just refreshed the PC window, but the complete loop is verified
    /// there, including the back edge.
    fn memory_poll(&self, code: &[u8]) -> Option<Poll> {
        let mut code = code.get(..9)?;
        let (mut length, mut penalty) = (0, 0);
        // After the first iteration M is already set. Repeating SEP costs
        // one internal cycle but changes no state, and the load overwrites
        // its operand latch.
        let narrows = code[..2] == [0xe2, MEMORY];
        if narrows {
            if !self.m() {
                return None;
            }
            (code, length, penalty) = (&code[2..], 2, 6);
        }
        let load = code[0];
        let address = match load {
            0xa5 | 0xc5 | 0x24 => {
                if self.dp & 0xff != 0 {
                    penalty += 6;
                }
                length += 2;
                let address = u32::from(self.dp.wrapping_add(u16::from(code[1])));
                code = &code[2..];
                address
            }
            0xad | 0xcd | 0x2c => {
                length += 3;
                let offset = u16::from_le_bytes([code[1], code[2]]);
                code = &code[3..];
                u32::from(self.db) << 16 | u32::from(offset)
            }
            _ => return None,
        };
        // Only a load makes the immediate operation repeatable.
        let mut immediate = None;
        if matches!(load, 0xa5 | 0xad) && matches!(code[0], 0xc9 | 0x29 | 0x89) {
            let (operand, size) = if self.m() {
                (u16::from(code[1]), 2)
            } else {
                (u16::from_le_bytes([code[1], code[2]]), 3)
            };
            immediate = Some((code[0], operand));
            length += size as u16;
            code = &code[size..];
        }
        let branch = code[0];
        length += 2;
        let returns = i16::from(*code.get(1)? as i8) == -(length as i16);
        (returns && matches!(branch, 0x10 | 0x30 | 0x90 | 0xb0 | 0xd0 | 0xf0)).then_some(Poll {
            load,
            address,
            immediate,
            branch,
            length,
            penalty,
            #[cfg(feature = "profile")]
            narrows,
        })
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
fn profile_wait(poll: &Poll, bytes: i32, iterations: i32) {
    use crate::profile::{self, CpuCompare, CpuFolded, CpuLoad, CpuThreshold, CpuWram, DataRead};

    let loops = iterations as u64;
    let pattern = if let Some((opcode, _)) = poll.immediate {
        profile::cpu_opcode(opcode, loops);
        CpuThreshold
    } else if matches!(poll.load, 0xcd | 0xc5) {
        CpuCompare
    } else {
        CpuLoad
    };
    profile::add(pattern, loops);
    profile::add(CpuWram, loops);
    profile::add(CpuFolded, loops);
    if poll.narrows {
        profile::cpu_opcode(0xe2, loops);
    }
    profile::cpu_opcode(poll.load, loops);
    profile::cpu_opcode(poll.branch, loops);
    profile::add(DataRead, loops * bytes as u64);
}

#[cfg(test)]
pub(super) mod tests {
    thread_local! {
        /// Execute every instruction of a masked wait, for comparison.
        pub(in crate::cpu) static EXECUTE_MASKED_WAIT: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }
}
