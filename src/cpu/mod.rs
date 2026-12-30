//! 65C816 register file, status flags and execution stepping.

pub(crate) mod addr;
pub(crate) mod ops;
pub(crate) mod ops_implied;
pub(crate) mod sa1;
pub(crate) mod table;

#[cfg(test)]
mod tests;
#[cfg(not(feature = "trace"))]
mod wait;

use self::ops_implied::Interrupt;
use crate::bus::Wrap;
use crate::system::System;

/// Status register bits.
pub(crate) const CARRY: u8 = 0x01;
pub(crate) const ZERO: u8 = 0x02;
pub(crate) const IRQ_DISABLE: u8 = 0x04;
pub(crate) const DECIMAL: u8 = 0x08;
pub(crate) const OVERFLOW: u8 = 0x40;
pub(crate) const NEGATIVE: u8 = 0x80;
/// Memory/accumulator width select (status bit 5).
pub(crate) const MEMORY: u8 = 0x20;
/// Index register width select (status bit 4).
const INDEX: u8 = 0x10;

/// Purpose of an effective address, which decides dummy cycles.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// Fetch operands only.
    None,
    /// The operand will be read.
    Read,
    /// The operand will be written.
    Write,
    /// The operand will be read, modified and written back.
    Modify,
    /// Control transfer.
    Jump,
    /// Control transfer that must save the return address first.
    JumpSub,
}

impl Access {
    /// Whether an operand fetch for this access leaves its value on the
    /// data bus (reads, read-modify-writes and jumps do; stores do not).
    pub(crate) fn updates_bus(self) -> bool {
        matches!(self, Access::Read | Access::Modify | Access::Jump)
    }

    /// Whether indexed addressing always spends the extra cycle for this
    /// access (stores and read-modify-writes do; reads only on page cross).
    pub(crate) fn is_write(self) -> bool {
        matches!(self, Access::Write | Access::Modify)
    }
}

/// Deferred interrupt-flag update: clear the I flag at the next boundary.
pub(crate) const IRQ_CLEAR: u8 = 1;
/// Deferred interrupt-flag update: set the I flag at the next boundary.
pub(crate) const IRQ_SET: u8 = 2;
/// Deferred interrupt-flag update: raise the NMI line.
pub(crate) const IRQ_TRIGGER_NMI: u8 = 4;

/// 65C816 state. Cycle accounting is performed by the [`System`] the CPU
/// runs against; the CPU only decides how many cycles each step consumes.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Cpu {
    pub a: u16,
    pub x: u16,
    pub y: u16,
    pub sp: u16,
    pub pc: u16,
    pub pb: u8,
    pub db: u8,
    pub dp: u16,
    pub p: u8,
    pub e: bool,
    pub waiting_for_interrupt: bool,
    pub halted: bool,
}

impl Cpu {
    /// Power-on state in emulation mode.
    pub(crate) fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0,
            pc: 0,
            pb: 0,
            db: 0,
            dp: 0,
            p: IRQ_DISABLE | MEMORY | INDEX,
            e: true,
            waiting_for_interrupt: false,
            halted: false,
        }
    }

    /// Restart from the reset vector as the front panel reset does:
    /// preserve A and the low index bytes, drop S by three in page one
    /// and enter emulation mode.
    pub(crate) fn soft_reset(&mut self, sys: &mut System) {
        self.waiting_for_interrupt = false;
        self.halted = false;
        sys.clock.irq_line = false;
        sys.clock.nmi_pending = false;
        sys.cpu_irq_changing = 0;
        sys.cpu_mem_speed = crate::bus::SLOW;

        self.pb = 0;
        self.dp = 0;
        self.db = 0;
        self.sp = self.sp.wrapping_sub(3);
        self.p = IRQ_DISABLE;
        self.set_emulation(true);
        let pc = sys.read_word(0x00fffc, Wrap::None);
        sys.open_bus = (pc >> 8) as u8;
        self.set_pc_base(sys, u32::from(pc));
    }

    /// Power-on register state, then the reset vector.
    pub(crate) fn power_on(&mut self, sys: &mut System) {
        self.a = 0;
        self.x = 0;
        self.y = 0;
        self.soft_reset(sys);
        self.sp = 0x01ff;
    }

    /// True while accumulator and memory operands are 8-bit (M set).
    pub(crate) fn m(&self) -> bool {
        self.p & MEMORY != 0
    }

    /// True while the index registers are 8-bit (X set).
    pub(crate) fn ix(&self) -> bool {
        self.p & INDEX != 0
    }

    pub(crate) fn carry(&self) -> bool {
        self.p & CARRY != 0
    }

    pub(crate) fn set_carry(&mut self, on: bool) {
        if on {
            self.p |= CARRY;
        } else {
            self.p &= !CARRY;
        }
    }

    pub(crate) fn set_overflow(&mut self, on: bool) {
        if on {
            self.p |= OVERFLOW;
        } else {
            self.p &= !OVERFLOW;
        }
    }

    pub(crate) fn set_zn8(&mut self, v: u8) {
        self.p = (self.p & !(ZERO | NEGATIVE)) | (v & 0x80) | if v == 0 { ZERO } else { 0 };
    }

    pub(crate) fn set_zn16(&mut self, v: u16) {
        self.p =
            (self.p & !(ZERO | NEGATIVE)) | ((v >> 8) as u8 & 0x80) | if v == 0 { ZERO } else { 0 };
    }

    /// Point the program counter at `address` and refresh the fetch speed.
    pub(crate) fn set_pc_base(&mut self, sys: &mut System, address: u32) {
        self.pb = (address >> 16) as u8;
        self.pc = address as u16;
        sys.cpu_mem_speed = sys.speed(address);
        sys.cpu_pc_base = address & 0x00ff_ffff;
        sys.cpu_pc_window = sys.pc_window(address);
    }

    /// Reset and XCE can change E. Loading P alone cannot change S.
    fn set_emulation(&mut self, enabled: bool) {
        self.e = enabled;
        if enabled {
            self.sp = 0x0100 | (self.sp & 0xff);
        }
        self.after_status_load();
    }

    /// E forces both widths narrow. X discards the high index bytes,
    /// whereas M only hides the high accumulator byte.
    fn after_status_load(&mut self) {
        if self.e {
            self.p |= MEMORY | INDEX;
        }
        if self.ix() {
            self.x &= 0xff;
            self.y &= 0xff;
        }
    }

    /// Point the program counter at `pb:pc` after a jump within the bank.
    #[inline(always)]
    pub(crate) fn jump_in_bank(&mut self, sys: &mut System, pc: u16) {
        let address = u32::from(self.pb) << 16 | u32::from(pc);
        if sys.rom_operands.is_some() && (sys.cpu_pc_base ^ address) & 0xff_f000 == 0 {
            // A relative branch within the same ROM mapping can keep the
            // instruction window. Refresh the speed even on a window hit.
            self.pc = pc;
            sys.cpu_pc_base = address;
            sys.cpu_mem_speed = sys.speed(address);
        } else {
            self.set_pc_base(sys, address);
        }
    }

    pub(crate) fn push_byte(&mut self, sys: &mut System, value: u8) {
        let address = u32::from(self.sp);
        sys.write(value, address);
        self.sp = self.sp.wrapping_sub(1);
    }

    pub(crate) fn push_byte_emu(&mut self, sys: &mut System, value: u8) {
        sys.write(value, u32::from(self.sp));
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_sub(1) & 0xff;
    }

    /// Word push: the low byte goes to `S-1` and the high byte to `S`,
    /// then the pointer drops by two.
    pub(crate) fn push_word(&mut self, sys: &mut System, value: u16) {
        let address = u32::from(self.sp.wrapping_sub(1));
        sys.write_word(value, address, Wrap::Bank);
        self.sp = self.sp.wrapping_sub(2);
    }

    /// 6502-style word push: the low byte is popped to `S-1` (page
    /// wrapped), the high byte lands at `S`, and the pointer drops by two.
    pub(crate) fn push_word_emu(&mut self, sys: &mut System, value: u16) {
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_sub(1) & 0xff;
        sys.write_word(value, u32::from(self.sp), Wrap::Page);
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_sub(1) & 0xff;
    }

    pub(crate) fn pull_byte(&mut self, sys: &mut System) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        sys.read(u32::from(self.sp))
    }

    pub(crate) fn pull_byte_emu(&mut self, sys: &mut System) -> u8 {
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_add(1) & 0xff;
        sys.read(u32::from(self.sp))
    }

    pub(crate) fn pull_word(&mut self, sys: &mut System) -> u16 {
        let value = sys.read_word(u32::from(self.sp.wrapping_add(1)), Wrap::Bank);
        self.sp = self.sp.wrapping_add(2);
        value
    }

    pub(crate) fn pull_word_emu(&mut self, sys: &mut System) -> u16 {
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_add(1) & 0xff;
        let value = sys.read_word(u32::from(self.sp), Wrap::Page);
        self.sp = (self.sp & 0xff00) | self.sp.wrapping_add(1) & 0xff;
        value
    }

    fn check_irq_change(&mut self, sys: &mut System) {
        let changing = sys.cpu_irq_changing;
        if changing == 0 {
            return;
        }
        if changing & IRQ_TRIGGER_NMI != 0 {
            sys.clock.nmi_pending = true;
            sys.clock.nmi_trigger_pos = sys.clock.cycles + 6;
        }
        if changing & IRQ_CLEAR != 0 {
            self.p &= !IRQ_DISABLE;
        } else if changing & IRQ_SET != 0 {
            self.p |= IRQ_DISABLE;
        }
        sys.cpu_irq_changing = 0;
    }

    /// Execute instructions until the scheduler ends the frame, the CPU
    /// halts, or `budget` master clocks have been consumed. An interrupt
    /// whose trigger position has been reached is entered before the frame
    /// boundary is honoured, so its stack pushes belong to the ending frame.
    #[inline]
    pub(crate) fn run(&mut self, sys: &mut System, budget: u64) {
        if sys.sa1.is_some() {
            self.run_board::<true>(sys, budget);
        } else {
            self.run_board::<false>(sys, budget);
        }
    }

    fn run_board<const SA1: bool>(&mut self, sys: &mut System, budget: u64) {
        let start = sys.clock.absolute;
        // STP permits no further interrupt entry before reset. WAI, in
        // contrast, still polls at every (possibly batched) boundary.
        while !self.halted {
            if sys.clock.irq_line
                || (SA1 && sys.cartridge_irq())
                || sys.cart.device.irq()
                || sys.clock.cycles >= sys.clock.next_irq_timer
                || sys.clock.nmi_pending
                || sys.cpu_irq_changing != 0
            {
                self.poll_interrupts(sys);
            }
            if sys.clock.frame_end || sys.clock.absolute - start >= budget {
                break;
            }
            #[cfg(any(not(feature = "trace"), feature = "profile"))]
            let pc = self.pc;
            #[cfg(feature = "profile")]
            {
                use crate::profile::*;
                // One sample per dispatch, even when tracing prevents folding.
                // Before fetch, slow_fetch still describes the previous opcode.
                let remaining = budget - (sys.clock.absolute - start);
                let bucket = match self.scheduler_budget(sys, remaining) {
                    0 => CpuRoomBlocked,
                    1..=47 => CpuRoomShort,
                    48..=95 => CpuRoomOne,
                    96..=255 => CpuRoomFew,
                    _ => CpuRoomLong,
                };
                add(bucket, 1);
            }
            let opcode = self.fetch_opcode(sys);
            #[cfg(feature = "profile")]
            crate::profile::cpu_opcode(opcode, 1);
            // The high byte of the prefetch is two bytes ahead. Only
            // inspect a potential index update if that's ADC immediate.
            #[cfg(not(feature = "trace"))]
            if !SA1
                && matches!(sys.rom_operands, Some(0x6900..=0x69ff))
                && self.try_index_add(
                    sys,
                    opcode,
                    budget.saturating_sub(sys.clock.absolute - start),
                )
            {
                continue;
            }
            #[cfg(feature = "trace")]
            if sys.cycles_log() {
                println!(
                    "F {opcode:02x} cyc={}",
                    sys.clock.cycles - sys.cpu_mem_speed
                );
            }
            self.pc = self.pc.wrapping_add(1);
            sys.cpu_pc_base = sys.cpu_pc_base & 0xffff_0000 | u32::from(self.pc);
            crate::trace::opcode(
                self,
                (sys.clock.absolute, sys.clock.v, sys.clock.cycles),
                opcode,
            );
            table::execute(self, sys, opcode);
            // As in Snes9x af870e0 cpuexec.cpp, interleave the two cores
            // at individual S-CPU instruction boundaries, even during WAI.
            if SA1 {
                sa1::run(sys);
                #[cfg(not(feature = "trace"))]
                if (opcode & 0x1f == 0x10 || matches!(opcode, 0x80 | 0xcb))
                    && pc.wrapping_sub(self.pc) < 24
                {
                    let remaining = budget.saturating_sub(sys.clock.absolute - start);
                    let available = self.batch_budget(sys, remaining);
                    sa1::host_wait::replay(self, sys, available);
                }
                continue;
            }
            #[cfg(feature = "profile")]
            if opcode & 0x1f == 0x10 && (1..=126).contains(&pc.wrapping_sub(self.pc)) {
                self.profile_backedge(sys, pc);
            }
            #[cfg(not(feature = "trace"))]
            if opcode == 0xcb
                || (!self.waiting_for_interrupt
                    && matches!(opcode, 0x10 | 0x30 | 0x90 | 0xb0 | 0xd0 | 0xf0)
                    && matches!(pc.wrapping_sub(self.pc), 2..=6))
            {
                self.skip_wait(sys, budget.saturating_sub(sys.clock.absolute - start));
            }
        }
    }

    // Classify the next loop body through the refreshed fetch window. Never
    // probe the bus: even a read can acknowledge an interrupt or advance audio.
    #[cfg(feature = "profile")]
    fn profile_backedge(&self, sys: &System, branch: u16) {
        use crate::profile::*;
        use crate::system::Target;

        add(CpuExecuted, 1);
        let len = usize::from(branch.wrapping_sub(self.pc));
        let mut bytes = [0; 6];
        let body = if let Some(window) = sys.cpu_pc_window
            && self.pc >> 12 == branch >> 12
            && len <= bytes.len()
        {
            for (i, byte) in bytes[..len].iter_mut().enumerate() {
                *byte = sys.window_read(window, self.pc + i as u16);
            }
            &bytes[..len]
        } else {
            &[][..]
        };
        let immediate = if self.m() { 1 } else { 2 };
        let direct = |d: u8| u32::from(self.dp.wrapping_add(u16::from(d)));
        let absolute = |lo, hi| u32::from(self.db) << 16 | u32::from(u16::from_le_bytes([lo, hi]));
        let long = |lo, hi, bank| u32::from_le_bytes([lo, hi, bank, 0]);
        let (pattern, address) = match *body {
            [0xa4..=0xa6, d] => (CpuLoad, direct(d)),
            [0xac..=0xae, lo, hi] | [0xe2, MEMORY, 0xad, lo, hi] => (CpuLoad, absolute(lo, hi)),
            [0xaf, lo, hi, bank] => (CpuLoad, long(lo, hi, bank)),
            [0xc5 | 0xe4 | 0xc4, d] => (CpuCompare, direct(d)),
            [0xcd | 0xec | 0xcc, lo, hi] => (CpuCompare, absolute(lo, hi)),
            [0xcf, lo, hi, bank] => (CpuCompare, long(lo, hi, bank)),
            [0xa5, d, 0xc9, ref imm @ ..] if imm.len() == immediate => (CpuThreshold, direct(d)),
            [0xad, lo, hi, 0xc9, ref imm @ ..] if imm.len() == immediate => {
                (CpuThreshold, absolute(lo, hi))
            }
            _ => {
                add(CpuOtherPattern, 1);
                add(CpuOtherTarget, 1);
                return;
            }
        };
        add(pattern, 1);
        add(
            match sys.target(address) {
                Target::Wram(_) => CpuWram,
                Target::Ppu(0x2140..=0x217f) => CpuApu,
                Target::Io(0x4212) => CpuStatus,
                _ => CpuOtherTarget,
            },
            1,
        );
    }

    #[cfg(not(feature = "trace"))]
    fn batch_budget(&self, sys: &System, remaining: u64) -> i32 {
        if sys.slow_fetch {
            return 0;
        }
        self.scheduler_budget(sys, remaining)
    }

    /// Clocks available strictly before the first scheduler or interrupt
    /// deadline, independent of opcode and fetch eligibility.
    #[cfg(any(not(feature = "trace"), feature = "profile"))]
    #[inline]
    fn scheduler_budget(&self, sys: &System, remaining: u64) -> i32 {
        let clock = &sys.clock;
        if clock.frame_end
            // WAI wakes even on a masked IRQ. Otherwise a stable masked
            // line has no effect until a deadline or a status change.
            || ((clock.irq_line || sys.cart.device.irq()) && (self.waiting_for_interrupt || self.p & IRQ_DISABLE == 0))
            || sys.cpu_irq_changing != 0
            || sys.dma_active()
        {
            return 0;
        }
        Self::before_deadline(sys, remaining)
    }

    /// Clocks strictly before the next scheduler event, timer IRQ or NMI.
    fn before_deadline(sys: &System, remaining: u64) -> i32 {
        let clock = &sys.clock;
        let mut deadline = clock.next_event.min(clock.next_irq_timer);
        if clock.nmi_pending {
            deadline = deadline.min(clock.nmi_trigger_pos);
        }
        let before_event = (deadline - clock.cycles - 1).max(0) as u64;
        remaining.min(before_event) as i32
    }

    /// Fold CLC; TXA/TYA; ADC #stride; TAX/TAY (or CLC after the
    /// transfer). The first opcode fetch has already been charged. Only
    /// register operations and immutable ROM fetches can be combined.
    #[cfg(not(feature = "trace"))]
    fn try_index_add(&mut self, sys: &mut System, opcode: u8, remaining: u64) -> bool {
        let Some([second, 0x69]) = sys.rom_operands.map(u16::to_le_bytes) else {
            return false;
        };
        let x = match (opcode, second) {
            (0x18, 0x8a) | (0x8a, 0x18) => true,
            (0x18, 0x98) | (0x98, 0x18) => false,
            _ => return false,
        };
        let length = if self.m() { 5 } else { 6 };
        // Require even the last opcode's four-byte prefetch to be fast.
        if (self.pc & 0xfff) + length > 0xffc {
            return false;
        }
        let Some(crate::system::PcWindow::Rom(base)) = sys.cpu_pc_window else {
            return false;
        };
        let start = (base + i64::from(self.pc)) as usize;
        let Some(code) = sys.cart.rom().get(start..start + usize::from(length) + 3) else {
            return false;
        };
        let last = usize::from(length - 1);
        let transfer = if x { 0xaa } else { 0xa8 };
        if code[last] != transfer {
            return false;
        }
        // Three implied internal cycles plus all remaining fetches.
        let clocks = 3 * 6 + i32::from(length - 1) * sys.cpu_mem_speed;
        if self.batch_budget(sys, remaining) < clocks {
            return false;
        }
        #[cfg(feature = "profile")]
        {
            crate::profile::cpu_opcode(second, 1);
            crate::profile::cpu_opcode(0x69, 1);
            crate::profile::cpu_opcode(transfer, 1);
        }
        let stride = if self.m() {
            u16::from(code[3])
        } else {
            u16::from_le_bytes([code[3], code[4]])
        };
        self.set_carry(false);
        ops::lda(self, if x { self.x } else { self.y });
        ops::adc(self, stride);
        if x {
            ops::ldx(self, self.a);
        } else {
            ops::ldy(self, self.a);
        }
        self.pc += length;
        sys.cpu_pc_base = u32::from(self.pb) << 16 | u32::from(self.pc);
        sys.open_bus = code[last - 1];
        sys.rom_operands = Some(u16::from_le_bytes([code[last + 1], code[last + 2]]));
        sys.tick_unchecked(clocks);
        true
    }

    /// Fetch the next opcode and choose the fast or slow operand path
    /// for the instruction. A windowed opcode fetch defers events. Near
    /// a 4 KiB boundary, check whether the operands need bus accesses.
    #[inline]
    fn fetch_opcode(&mut self, sys: &mut System) -> u8 {
        if self.pc & 0xfff < 0xffc
            && let Some(crate::system::PcWindow::Rom(base)) = sys.cpu_pc_window
            && let Some(bytes) = sys
                .cart
                .rom()
                .get((base + i64::from(self.pc)) as usize..)
                .and_then(|rom| rom.first_chunk::<4>())
        {
            let word = u32::from_le_bytes(*bytes);
            sys.rom_operands = Some((word >> 8) as u16);
            sys.tick_unchecked(sys.cpu_mem_speed);
            sys.slow_fetch = false;
            return word as u8;
        }
        sys.rom_operands = None;
        self.fetch_uncached(sys)
    }

    #[inline(never)]
    fn fetch_uncached(&mut self, sys: &mut System) -> u8 {
        let address = u32::from(self.pb) << 16 | u32::from(self.pc);
        let Some(old_window) = sys.cpu_pc_window else {
            let opcode = sys.read_instruction(address);
            sys.open_bus = opcode;
            sys.slow_fetch = true;
            return opcode;
        };
        sys.tick_unchecked(sys.cpu_mem_speed);
        let opcode = sys.window_read(old_window, self.pc);
        sys.slow_fetch = false;
        // Only the last four bytes can reach the next mapping block.
        let offset = self.pc & 0x0fff;
        if offset >= 0xffc {
            let length = table::op_length(opcode, self);
            if offset + u16::from(length) < 0x1000 {
                return opcode;
            }
            let ahead = u32::from(self.pb) << 16 | u32::from(self.pc.wrapping_add(4));
            let new_window = sys.pc_window(ahead);
            sys.cpu_pc_window = new_window;
            if new_window != Some(old_window) || self.pc & 0xf000 == 0xf000 {
                sys.slow_fetch = true;
            }
        }
        opcode
    }

    #[cold]
    fn poll_interrupts(&mut self, sys: &mut System) {
        if sys.clock.nmi_pending && sys.clock.nmi_trigger_pos <= sys.clock.cycles {
            sys.clock.nmi_pending = false;
            sys.clock.nmi_trigger_pos = crate::clock::NO_NMI;
            self.wake(sys);
            self.check_irq_change(sys);
            ops_implied::interrupt(self, sys, Interrupt::Nmi);
        }
        if sys.clock.cycles >= sys.clock.next_irq_timer {
            sys.update_irq_positions(false);
            sys.clock.irq_line = true;
        }
        if sys.clock.irq_line || sys.cartridge_irq() || sys.cart.device.irq() {
            self.wake(sys);
            // Sample the old I bit, but stack the value after CLI/SEI.
            if self.p & IRQ_DISABLE == 0 {
                self.check_irq_change(sys);
                ops_implied::interrupt(self, sys, Interrupt::Irq);
            }
        }
        self.check_irq_change(sys);
    }

    /// A repeating instruction must fetch its opcode again, even if
    /// fetch_uncached already installed the fallthrough mapping.
    fn repeat_instruction(&mut self, sys: &mut System, length: u16) {
        let next = self.pc;
        self.pc = next.wrapping_sub(length);
        if (next ^ self.pc) & 0xf000 != 0 {
            self.set_pc_base(sys, u32::from(self.pb) << 16 | u32::from(self.pc));
        }
    }

    /// Leave WAI: the program counter is restored and the wake-up cycles
    /// are charged before the interrupt entry.
    fn wake(&mut self, sys: &mut System) {
        if !self.waiting_for_interrupt {
            return;
        }
        self.waiting_for_interrupt = false;
        self.pc = self.pc.wrapping_add(1);
        if self.pc & 0xfff == 0 {
            self.set_pc_base(sys, u32::from(self.pb) << 16 | u32::from(self.pc));
        }
        sys.tick(12 + 2);
    }
}
