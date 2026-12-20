//! SPC700 processor: registers, timers and a micro-programmed instruction set.
//!
//! Every instruction is a table of steps, each step a list of micro-ops. A
//! micro-op that touches the bus takes one cycle; the processor may only be
//! descheduled between steps. The step layout follows the reference (which
//! bundles the opcode fetch with a varying number of operand accesses), so the
//! processor runs ahead of its deadline by exactly as many cycles as the
//! reference does.

use super::boot;
use super::bus::SpcBus;

/// Status word bits.
const N: u8 = 0x80;
const V: u8 = 0x40;
const P: u8 = 0x20;
const B: u8 = 0x10;
const H: u8 = 0x08;
const I: u8 = 0x04;
const Z: u8 = 0x02;
const C: u8 = 0x01;

/// Destination of a fetched or read byte.
#[derive(Clone, Copy)]
enum Dest {
    Rd,
    /// rd |= byte << 8.
    RdH,
    /// rd += byte << 8, keeping a step's carry or borrow (INCW/DECW).
    RdAddH,
    Wr,
    Sp,
    Dp,
    /// dp = byte + X.
    DpX,
    AddrL,
    AddrH,
    A,
    X,
    Y,
    Psw,
    /// Dummy access.
    Discard,
}

/// Address of a bus access.
#[derive(Clone, Copy)]
enum Mode {
    Direct,
    DirectX,
    DirectY,
    Direct1,
    /// Direct page at the offset plus one; the offset is bumped afterwards
    /// (INCW/DECW).
    DirectPostInc,
    DirectSp,
    DirectSpX,
    DirectSpY,
    DirectSp1,
    AtX,
    /// Direct page at X; X is bumped after the access.
    AtXPostInc,
    AtY,
    Abs,
    AbsX,
    AbsY,
    Indirect,
    Indirect1,
}

/// Source of a written byte.
#[derive(Clone, Copy)]
enum Src {
    A,
    X,
    Y,
    Rd,
    Wr,
    RdH,
    PcH,
    PcL,
    Psw,
}

/// Base of an indirect pointer.
#[derive(Clone, Copy)]
enum PtrBase {
    /// Direct page at the current offset.
    Dp,
    /// Direct page at the temporary offset.
    Sp,
    /// Direct page at the temporary offset plus X.
    SpX,
    /// Absolute address plus X.
    AbsX,
}

#[derive(Clone, Copy)]
enum Alu {
    Or,
    And,
    Eor,
    Cmp,
    Adc,
    Sbc,
}

/// Register receiving an ALU result.
#[derive(Clone, Copy)]
enum Target {
    A,
    X,
    Y,
    Wr,
}

#[derive(Clone, Copy)]
enum Modify {
    Inc,
    Dec,
    Asl,
    Lsr,
    Rol,
    Ror,
}

#[derive(Clone, Copy)]
enum ModifyReg {
    IncA,
    DecA,
    IncX,
    DecX,
    IncY,
    DecY,
    AslA,
    LsrA,
    RolA,
    RorA,
}

#[derive(Clone, Copy)]
enum Bits {
    Set(u8),
    Clr(u8),
    /// C |= mem.bit
    Or1,
    /// C |= !mem.bit
    Or1Not,
    /// C &= mem.bit
    And1,
    /// C &= !mem.bit
    And1Not,
    /// C ^= mem.bit
    Eor1,
    Not1,
    /// C = mem.bit
    Mov1C,
    /// mem.bit = C
    Mov1Mem,
}

#[derive(Clone, Copy)]
enum Transfer {
    XA,
    AX,
    YA,
    AY,
    XSp,
    SpX,
}

#[derive(Clone, Copy)]
enum PswOp {
    ClrP,
    SetP,
    ClrC,
    SetC,
    ClrV,
    Ei,
    Di,
    NotC,
}

#[derive(Clone, Copy)]
enum YaOp {
    Addw,
    Subw,
    Cmpw,
    Mul,
    Div,
    Xcn,
    Daa,
    Das,
}

#[derive(Clone, Copy)]
enum Cond {
    Always,
    Negative,
    NotNegative,
    Zero,
    NotZero,
    Carry,
    NotCarry,
    Overflow,
    NotOverflow,
    BitSet(u8),
    BitClr(u8),
    ANeWr,
    WrNonZero,
    YNonZero,
}

#[derive(Clone, Copy)]
enum Jump {
    ToAddr,
    ToRd,
    Pcall,
    Brk,
    PcDec,
}

#[derive(Clone, Copy)]
enum Op {
    /// Idle cycles.
    Io(u8),
    /// Read at the program counter.
    Fetch(Dest),
    Read(Mode, Dest),
    Write(Mode, Src),
    Push(Src),
    Pop(Dest),
    /// ptr = base of an indirect address.
    Ptr(PtrBase),
    /// ptr = 0xffde - 2*n.
    Vect(u8),
    /// bit = addr >> 13; addr &= 0x1fff.
    SplitBit,
    AluWith(Alu, Target),
    Modify(Modify),
    ModifyReg(ModifyReg),
    BitUpdate(Bits),
    Move(Transfer),
    Flags(PswOp),
    Ya(YaOp),
    /// rd += -1 (INCW/DECW) or +1, without flags.
    RdStep(i8),
    /// wr -= 1, without flags (DBNZ).
    WrDec,
    /// N/Z from YA.
    Nz16,
    /// N/Z from rd (INCW/DECW).
    NzRd,
    /// Y -= 1, without flags (DBNZ Y).
    YDec,
    /// rd = rd | A (OR !aa,A).
    RdOrA,
    /// rd = rd & !A (TCLR1).
    RdAndNotA,
    Branch(Cond),
    Goto(Jump),
}

use Alu::*;
use Bits::*;
use Cond::*;
use Dest::*;
use Jump::*;
use Mode::*;
use Op::*;
use PswOp::*;
use Transfer::*;
use YaOp::*;

struct Program {
    run: fn(&mut Spc700, &mut SpcBus),
    step_count: u8,
    #[cfg(test)]
    steps: &'static [&'static [Op]],
}

// Expand each opcode into straight-line code so the compiler can fold
// execute's match and the addressing modes. Only suspend between steps;
// resume at the saved index without repeating any earlier bus accesses.
macro_rules! program {
    ($($step:tt),+ $(,)?) => {
        Program {
            run: |cpu, bus| {
                program!(@run cpu, bus, 0; $($step),+);
            },
            step_count: [$(stringify!($step)),+].len() as u8,
            #[cfg(test)]
            steps: &[$(&$step),+],
        }
    };
    (@run $cpu:ident, $bus:ident, $index:expr; [$($op:expr),+ $(,)?], $($rest:tt),+) => {
        if $cpu.step <= $index {
            $($cpu.execute($op, $bus);)+
            if $cpu.clock >= 0 {
                $cpu.step = $index + 1;
                return;
            }
        }
        program!(@run $cpu, $bus, $index + 1; $($rest),+);
    };
    (@run $cpu:ident, $bus:ident, $index:expr; [$($op:expr),+ $(,)?]) => {
        $($cpu.execute($op, $bus);)+
        $cpu.step = 0;
    };
}

/// ALU on A with a direct page operand (2 bytes, 3 cycles).
macro_rules! alu_dp {
    ($alu:expr) => {
        program![[Fetch(Dp), Read(Direct, Rd), AluWith($alu, Target::A)]]
    };
}
/// ALU on A with an absolute operand (3 bytes, 4 cycles).
macro_rules! alu_addr {
    ($alu:expr) => {
        program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            AluWith($alu, Target::A),
        ]]
    };
}
/// ALU on A with an indirect (X) operand (2 cycles).
macro_rules! alu_x {
    ($alu:expr) => {
        program![[Io(1), Read(AtX, Rd), AluWith($alu, Target::A)]]
    };
}
/// ALU on A with a [dd+X] indirect operand (6 cycles).
macro_rules! alu_idx {
    ($alu:expr) => {
        program![[
            Fetch(DpX),
            Io(1),
            Ptr(PtrBase::Dp),
            Read(Indirect, AddrL),
            Read(Indirect1, AddrH),
            Read(Abs, Rd),
            AluWith($alu, Target::A),
        ]]
    };
}
/// ALU on A with an immediate operand (2 cycles).
macro_rules! alu_imm {
    ($alu:expr) => {
        program![[Fetch(Rd), AluWith($alu, Target::A)]]
    };
}
/// ALU between two direct page operands (3 bytes, 6 cycles); CMP discards.
macro_rules! alu_dp_dp {
    ($alu:expr) => {
        program![[
            Fetch(Sp),
            Read(DirectSp, Rd),
            Fetch(Dp),
            Read(Direct, Wr),
            AluWith($alu, Target::Wr),
            Write(Direct, Src::Wr),
        ]]
    };
}
/// ALU on A with a dd+X operand (4 cycles).
macro_rules! alu_dp_x {
    ($alu:expr) => {
        program![[
            Fetch(Dp),
            Io(1),
            Read(DirectX, Rd),
            AluWith($alu, Target::A),
        ]]
    };
}
/// ALU on A with an !aa+X or !aa+Y operand (5 cycles).
macro_rules! alu_addr_index {
    ($alu:expr, $mode:ident) => {
        program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Io(1),
            Read($mode, Rd),
            AluWith($alu, Target::A),
        ]]
    };
}
/// ALU on A with a [dd]+Y indirect operand (6 cycles).
macro_rules! alu_ind_y {
    ($alu:expr) => {
        program![[
            Fetch(Dp),
            Io(1),
            Ptr(PtrBase::Dp),
            Read(Indirect, AddrL),
            Read(Indirect1, AddrH),
            Read(AbsY, Rd),
            AluWith($alu, Target::A),
        ]]
    };
}
/// ALU between a direct page operand and an immediate (3 bytes, 5 cycles).
macro_rules! alu_dp_imm {
    ($alu:expr) => {
        program![[
            Fetch(Rd),
            Fetch(Dp),
            Read(Direct, Wr),
            AluWith($alu, Target::Wr),
            Write(Direct, Src::Wr),
        ]]
    };
}
/// ALU between (X) and (Y) (5 cycles); CMP discards.
macro_rules! alu_xy {
    ($alu:expr) => {
        program![[
            Io(1),
            Read(AtY, Rd),
            Read(AtX, Wr),
            AluWith($alu, Target::Wr),
            Write(AtX, Src::Wr),
        ]]
    };
}
/// Read-modify-write of a direct page byte (4 cycles).
macro_rules! rmw_dp {
    ($modify:expr) => {
        program![[
            Fetch(Dp),
            Read(Direct, Rd),
            Modify($modify),
            Write(Direct, Src::Rd),
        ]]
    };
}
/// Read-modify-write of an absolute byte (6 cycles).
macro_rules! rmw_addr {
    ($modify:expr) => {
        program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            Modify($modify),
            Write(Abs, Src::Rd),
        ]]
    };
}
/// Read-modify-write of a dd+X byte (5 cycles).
macro_rules! rmw_dp_x {
    ($modify:expr) => {
        program![[
            Fetch(Dp),
            Io(1),
            Read(DirectX, Rd),
            Modify($modify),
            Write(DirectX, Src::Rd),
        ]]
    };
}
/// Store into a direct page byte after a dummy read (4 cycles).
macro_rules! store_dp {
    ($src:expr) => {
        program![[Fetch(Dp)], [Read(Direct, Discard)], [Write(Direct, $src)],]
    };
}
/// Store into an absolute byte after a dummy read (6 cycles).
macro_rules! store_addr {
    ($src:expr) => {
        program![
            [Fetch(AddrL)],
            [Fetch(AddrH)],
            [Read(Abs, Discard)],
            [Write(Abs, $src)],
        ]
    };
}
/// Store into a dd+X or dd+Y byte after a dummy read (5 cycles).
macro_rules! store_dp_index {
    ($src:expr, $mode:ident) => {
        program![
            [Fetch(Dp), Io(1)],
            [Read($mode, Discard)],
            [Write($mode, $src)],
        ]
    };
}
/// Store into an !aa+X or !aa+Y byte after a dummy read (7 cycles).
macro_rules! store_addr_index {
    ($src:expr, $mode:ident) => {
        program![
            [Fetch(AddrL), Fetch(AddrH), Io(1)],
            [Read($mode, Discard)],
            [Write($mode, $src)],
        ]
    };
}
/// Load A, X or Y from a direct page byte (3 cycles).
macro_rules! load_dp {
    ($dest:ident) => {
        program![[Fetch(Dp)], [Read(Direct, $dest)]]
    };
}
/// Load A, X or Y from an absolute byte (4 cycles).
macro_rules! load_addr {
    ($dest:ident) => {
        program![[Fetch(AddrL)], [Fetch(AddrH)], [Read(Abs, $dest)]]
    };
}
/// Load from a dd+X or dd+Y byte (4 cycles).
macro_rules! load_dp_index {
    ($dest:ident, $mode:ident) => {
        program![[Fetch(Sp), Io(1)], [Read($mode, $dest)]]
    };
}
/// Load from an !aa+X or !aa+Y byte (5 cycles).
macro_rules! load_addr_index {
    ($dest:ident, $mode:ident) => {
        program![[Fetch(AddrL), Fetch(AddrH), Io(1)], [Read($mode, $dest)]]
    };
}
/// Bit operation on an absolute bit address (with the cycle pattern of the
/// reference for that operation).
macro_rules! bit_op {
    ($bits:expr) => {
        program![[
            Fetch(AddrL),
            Fetch(AddrH),
            SplitBit,
            Read(Abs, Rd),
            BitUpdate($bits),
        ]]
    };
}
macro_rules! bit_op_io {
    ($bits:expr) => {
        program![[
            Fetch(AddrL),
            Fetch(AddrH),
            SplitBit,
            Read(Abs, Rd),
            Io(1),
            BitUpdate($bits),
        ]]
    };
}
/// SET1 or CLR1 of a direct page bit (4 cycles).
macro_rules! set_bit {
    ($bits:expr) => {
        program![[
            Fetch(Dp),
            Read(Direct, Rd),
            BitUpdate($bits),
            Write(Direct, Src::Rd),
        ]]
    };
}
/// Register-only operation with one idle cycle.
macro_rules! unary {
    ($op:expr) => {
        program![[Io(1), $op]]
    };
}
/// Two-cycle flag operation.
macro_rules! psw_op {
    ($op:expr) => {
        program![[Io(1), Flags($op)]]
    };
}
/// Three-cycle flag operation.
macro_rules! psw_op_3 {
    ($op:expr) => {
        program![[Io(2), Flags($op)]]
    };
}
/// PUSH (4 cycles) or POP (4 cycles).
macro_rules! push {
    ($src:expr) => {
        program![[Io(2), Push($src)]]
    };
}
macro_rules! pop {
    ($dest:expr) => {
        program![[Io(2), Pop($dest)]]
    };
}
/// Table call through vector `n` (8 cycles).
macro_rules! tcall {
    ($n:expr) => {
        program![[
            Vect($n),
            Read(Indirect, AddrL),
            Read(Indirect1, AddrH),
            Io(3),
            Push(Src::PcH),
            Push(Src::PcL),
            Goto(ToAddr),
        ]]
    };
}
/// Branch on a status flag (2 or 4 cycles).
macro_rules! branch {
    ($cond:expr) => {
        program![[Fetch(Rd), Branch($cond)]]
    };
}
/// Branch on a direct page bit (5 or 7 cycles).
macro_rules! branch_bit {
    ($cond:expr) => {
        program![[Fetch(Dp), Read(Direct, Wr), Fetch(Rd), Io(1), Branch($cond)]]
    };
}

/// 16-bit timer: prescaler, 8-bit counter and 4-bit output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Timer {
    pub enable: bool,
    pub target: u8,
    stage1: u8,
    stage2: u8,
    stage3: u8,
}

impl Timer {
    pub(super) fn valid(&self, rate: u8) -> bool {
        self.stage1 < rate && self.stage3 < 16
    }

    pub(crate) const fn new() -> Self {
        Self {
            enable: false,
            target: 0,
            stage1: 0,
            stage2: 0,
            stage3: 0,
        }
    }

    // A target write doesn't reset stage 2. If the target has already
    // passed, the next match waits for an 8-bit wrap.
    fn pulses_to_match(&self) -> u32 {
        u32::from(self.target.wrapping_sub(self.stage2).wrapping_sub(1)) + 1
    }

    #[inline]
    pub(crate) fn advance(&mut self, cycles: u32, frequency: u8) {
        let elapsed = u64::from(self.stage1) + u64::from(cycles);
        self.stage1 = (elapsed % u64::from(frequency)) as u8;
        if !self.enable || elapsed < u64::from(frequency) {
            return;
        }
        let pulses = (elapsed / u64::from(frequency)) as u32;
        let first = self.pulses_to_match();
        if pulses < first {
            self.stage2 = self.stage2.wrapping_add(pulses as u8);
            return;
        }
        let period = u32::from(self.target.wrapping_sub(1)) + 1;
        let remaining = pulses - first;
        self.stage2 = (remaining % period) as u8;
        self.stage3 = (u32::from(self.stage3) + 1 + remaining / period) as u8 & 15;
    }

    /// Output counter; reading clears it.
    pub(crate) fn read_output(&mut self) -> u8 {
        let value = self.stage3 & 15;
        self.stage3 = 0;
        value
    }

    /// Enable or disable; enabling clears the counter stages.
    pub(crate) fn set_enable(&mut self, enable: bool) {
        if !self.enable && enable {
            self.stage2 = 0;
            self.stage3 = 0;
        }
        self.enable = enable;
    }
}

/// SPC700 registers and the micro-program state.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) struct Spc700 {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    /// Status word.
    pub psw: u8,
    /// Cycles left before the processor is due: `run` executes steps while
    /// this is negative and leaves it non-negative (the overshoot of the last
    /// step).
    pub clock: i64,
    /// Micro-program temporaries.
    opcode: u8,
    pub(super) step: u8,
    dp: u8,
    sp_temp: u8,
    pub(super) addr: u16,
    ptr: u16,
    bit: u8,
    rd: u16,
    wr: u8,
}

crate::state::record!(Timer {
    enable,
    target,
    stage1,
    stage2,
    stage3,
});

crate::state::record!(Spc700 {
    a,
    x,
    y,
    sp,
    pc,
    psw,
    clock,
    opcode,
    step,
    dp,
    sp_temp,
    addr,
    ptr,
    bit,
    rd,
    wr,
});

impl Spc700 {
    pub(super) fn valid(&self) -> bool {
        (0..12).contains(&self.clock)
            && self.bit < 8
            && (self.step < PROGRAMS[usize::from(self.opcode)].step_count || self.boot_valid())
    }

    /// Power-on registers.
    pub(crate) fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xef,
            pc: boot::ENTRY,
            psw: Z,
            clock: 0,
            opcode: 0,
            step: 0,
            dp: 0,
            sp_temp: 0,
            addr: 0,
            ptr: 0,
            bit: 0,
            rd: 0,
            wr: 0,
        }
    }

    /// Execute steps until the clock catches up with its deadline.
    pub(crate) fn run(&mut self, cycles: i64, bus: &mut SpcBus) {
        self.clock -= cycles;
        if self.clock >= 0 {
            return;
        }
        while self.clock < 0 {
            self.step(bus);
        }
        bus.sync_timers();
    }

    fn set_nz(&mut self, value: u8) {
        self.psw = (self.psw & !(N | Z)) | (value & N) | (u8::from(value == 0) * Z);
    }

    fn set_nz16(&mut self, value: u16) {
        self.psw = (self.psw & !(N | Z))
            | if value & 0x8000 != 0 { N } else { 0 }
            | if value == 0 { Z } else { 0 };
    }

    fn set_c(&mut self, condition: bool) {
        self.psw = (self.psw & !C) | u8::from(condition);
    }

    fn ya(&self) -> u16 {
        u16::from(self.y) << 8 | u16::from(self.a)
    }

    /// Fetch or resume an opcode and execute through its next deadline.
    fn step(&mut self, bus: &mut SpcBus) {
        if self.step >= boot::READY || (self.step == 0 && self.pc == boot::ENTRY && bus.ipl_enable)
        {
            self.boot_step(bus);
            return;
        }
        if self.step == 0 {
            let pc = self.pc;
            self.pc = pc.wrapping_add(1);
            self.tick(bus, 1);
            self.opcode = bus.read(pc);
            #[cfg(feature = "profile")]
            crate::profile::spc_opcode(self.opcode, 1);
            #[cfg(feature = "trace")]
            crate::trace::spc_instruction(
                pc,
                self.opcode,
                [self.a, self.x, self.y, self.sp, self.psw],
                bus.now,
            );
        }
        // Keep common polling instructions on direct calls to the same
        // generated handlers, including their normal suspension points.
        match self.opcode {
            0xe4 => (PROGRAMS[0xe4].run)(self, bus),
            0xf0 => {
                (PROGRAMS[0xf0].run)(self, bus);
                #[cfg(not(feature = "trace"))]
                if self.clock <= -7 && self.psw & Z != 0 && matches!(self.rd, 0xfb | 0xfc) {
                    self.poll_timer(bus);
                }
            }
            0xd0 => (PROGRAMS[0xd0].run)(self, bus),
            opcode => (PROGRAMS[usize::from(opcode)].run)(self, bus),
        }
    }

    // Skip whole MOV / BEQ iterations whose timer reads must return zero.
    // Restrict instruction fetches to ordinary RAM, away from I/O, IPL
    // entry and reset vectors. DSP writes cannot interleave before sync.
    #[cfg(not(feature = "trace"))]
    fn poll_timer(&mut self, bus: &mut SpcBus) {
        if !(0x100..=boot::ENTRY - 5).contains(&self.pc) {
            return;
        }
        let code = &bus.ram[usize::from(self.pc)..];
        let (opcode, address, period) = match code[..5] {
            [0xe4, d @ 0xfd..=0xff, 0xf0, 0xfc, _] if self.psw & P == 0 => (0xe4, d, 7),
            [0xec, d @ 0xfd..=0xff, 0, 0xf0, 0xfb] => (0xec, d, 8),
            _ => return,
        };
        bus.sync_timers();
        let timer = &bus.timers[usize::from(address - 0xfd)];
        if timer.stage3 != 0 {
            return;
        }
        // Keep the next output increment and partial instruction on
        // the regular path. One batch must fit in a single tick.
        let mut available = (-self.clock).min(i64::from(u8::MAX));
        if timer.enable {
            let frequency = if address == 0xff { 16 } else { 128 };
            let pulses = i64::from(timer.pulses_to_match());
            available = available.min(pulses * frequency - i64::from(timer.stage1) - 1);
        }
        let iterations = available / period;
        if iterations == 0 {
            return;
        }
        // The final BEQ restores PC, opcode and step. Preserve the
        // MOV operand and the branch displacement in the scratch latches.
        if opcode == 0xe4 {
            self.dp = address;
            self.a = 0;
            self.rd = 0xfc;
        } else {
            self.addr = u16::from(address);
            self.y = 0;
            self.rd = 0xfb;
        }
        self.set_nz(0);
        #[cfg(feature = "profile")]
        {
            use crate::profile::{self, SpcFolded, SpcMovAbs, SpcMovDp, SpcRead, SpcTimer};
            let loops = iterations as u64;
            profile::add(if opcode == 0xe4 { SpcMovDp } else { SpcMovAbs }, loops);
            profile::add(SpcTimer, loops);
            profile::add(SpcFolded, loops);
            profile::spc_opcode(opcode, loops);
            profile::spc_opcode(0xf0, loops);
            profile::add(SpcRead, (iterations * (period - 2)) as u64);
        }
        self.tick(bus, (iterations * period) as u8);
    }

    pub(super) fn tick(&mut self, bus: &mut SpcBus, cycles: u8) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::SpcCycles, u64::from(cycles));
        self.clock += i64::from(cycles);
        bus.dsp_clock += u32::from(cycles);
        #[cfg(any(test, feature = "trace"))]
        {
            bus.now += u64::from(cycles);
        }
    }

    fn direct(&self, offset: u8) -> u16 {
        u16::from(self.psw & P) << 3 | u16::from(offset)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn address(&self, mode: Mode) -> u16 {
        match mode {
            Direct => self.direct(self.dp),
            DirectX => self.direct(self.dp.wrapping_add(self.x)),
            DirectY => self.direct(self.dp.wrapping_add(self.y)),
            Direct1 => self.direct(self.dp.wrapping_add(1)),
            DirectPostInc => self.direct(self.dp),
            DirectSp => self.direct(self.sp_temp),
            DirectSpX => self.direct(self.sp_temp.wrapping_add(self.x)),
            DirectSpY => self.direct(self.sp_temp.wrapping_add(self.y)),
            DirectSp1 => self.direct(self.sp_temp.wrapping_add(1)),
            AtX | AtXPostInc => self.direct(self.x),
            AtY => self.direct(self.y),
            Abs => self.addr,
            AbsX => self.addr.wrapping_add(u16::from(self.x)),
            AbsY => self.addr.wrapping_add(u16::from(self.y)),
            Indirect => self.ptr,
            Indirect1 => self.ptr.wrapping_add(1),
        }
    }

    /// Post-access effects of a mode.
    fn after(&mut self, mode: Mode) {
        match mode {
            AtXPostInc => self.x = self.x.wrapping_add(1),
            DirectPostInc => self.dp = self.dp.wrapping_add(1),
            _ => {}
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn store(&mut self, dest: Dest, value: u8) {
        match dest {
            Rd => self.rd = u16::from(value),
            RdH => self.rd = self.rd & 0x00ff | u16::from(value) << 8,
            RdAddH => self.rd = self.rd.wrapping_add(u16::from(value) << 8),
            Wr => self.wr = value,
            Sp => self.sp_temp = value,
            Dp => self.dp = value,
            DpX => self.dp = value.wrapping_add(self.x),
            AddrL => self.addr = u16::from(value),
            AddrH => self.addr = self.addr & 0x00ff | u16::from(value) << 8,
            A => {
                self.a = value;
                self.set_nz(value);
            }
            X => {
                self.x = value;
                self.set_nz(value);
            }
            Y => {
                self.y = value;
                self.set_nz(value);
            }
            Psw => self.psw = value,
            Discard => {}
        }
    }

    fn value(&self, src: Src) -> u8 {
        match src {
            Src::A => self.a,
            Src::X => self.x,
            Src::Y => self.y,
            Src::Rd => self.rd as u8,
            Src::Wr => self.wr,
            Src::RdH => (self.rd >> 8) as u8,
            Src::PcH => (self.pc >> 8) as u8,
            Src::PcL => self.pc as u8,
            Src::Psw => self.psw,
        }
    }

    /// Read a byte through the bus: one cycle, then the access.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn read(&mut self, bus: &mut SpcBus, mode: Mode, dest: Dest) {
        let address = self.address(mode);
        self.tick(bus, 1);
        #[cfg(feature = "trace")]
        {
            bus.trace_pc = self.pc;
        }
        let value = bus.read(address);
        self.after(mode);
        self.store(dest, value);
    }

    /// Write a byte through the bus: one cycle, then the access.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn write(&mut self, bus: &mut SpcBus, mode: Mode, src: Src) {
        let address = self.address(mode);
        let value = self.value(src);
        self.tick(bus, 1);
        #[cfg(feature = "trace")]
        {
            bus.trace_pc = self.pc;
        }
        bus.write(address, value);
        self.after(mode);
    }

    fn push(&mut self, bus: &mut SpcBus, src: Src) {
        let value = self.value(src);
        self.tick(bus, 1);
        #[cfg(feature = "trace")]
        {
            bus.trace_pc = self.pc;
        }
        bus.stack_write(self.sp, value);
        self.sp = self.sp.wrapping_sub(1);
    }

    /// Pull a byte. The reference leaves N and Z alone for every POP,
    /// unlike the documented behaviour of POP X and POP Y.
    fn pop(&mut self, bus: &mut SpcBus, dest: Dest) {
        self.tick(bus, 1);
        self.sp = self.sp.wrapping_add(1);
        let value = bus.stack_read(self.sp);
        match dest {
            A => self.a = value,
            X => self.x = value,
            Y => self.y = value,
            other => self.store(other, value),
        }
    }

    fn adc(&mut self, left: u8, right: u8) -> u8 {
        let sum = u16::from(left) + u16::from(right) + u16::from(self.psw & C);
        let bits = sum as u8;
        let half = if (left ^ right ^ bits) & 0x10 != 0 {
            H
        } else {
            0
        };
        let overflow = (!(left ^ right) & (left ^ bits)) & 0x80 != 0;
        self.psw = (self.psw & !(N | V | H | Z | C))
            | (bits & N)
            | (u8::from(bits == 0) * Z)
            | (u8::from(overflow) * V)
            | half
            | (u8::from(sum > 0xff) * C);
        bits
    }

    fn sbc(&mut self, left: u8, right: u8) -> u8 {
        let difference = i16::from(left) - i16::from(right) - i16::from(self.psw & C ^ 1);
        let bits = difference as u8;
        let half = if (left ^ right ^ bits) & 0x10 == 0 {
            H
        } else {
            0
        };
        let overflow = ((left ^ right) & (left ^ bits)) & 0x80 != 0;
        self.psw = (self.psw & !(N | V | H | Z | C))
            | (bits & N)
            | (u8::from(bits == 0) * Z)
            | (u8::from(overflow) * V)
            | half
            | (u8::from(difference >= 0) * C);
        bits
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn alu(&mut self, op: Alu, target: Target) {
        let left = match target {
            Target::A => self.a,
            Target::X => self.x,
            Target::Y => self.y,
            Target::Wr => self.wr,
        };
        let right = self.rd as u8;
        let result = match op {
            Or | And | Eor => {
                let value = match op {
                    Or => left | right,
                    And => left & right,
                    _ => left ^ right,
                };
                self.set_nz(value);
                value
            }
            Cmp => {
                let difference = i16::from(left) - i16::from(right);
                self.set_nz(difference as u8);
                self.set_c(difference >= 0);
                left
            }
            Adc => self.adc(left, right),
            Sbc => self.sbc(left, right),
        };
        match target {
            Target::A => self.a = result,
            Target::X => self.x = result,
            Target::Y => self.y = result,
            Target::Wr => self.wr = result,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn modify(&mut self, op: Modify, value: u8) -> u8 {
        match op {
            Modify::Inc => {
                let next = value.wrapping_add(1);
                self.set_nz(next);
                next
            }
            Modify::Dec => {
                let next = value.wrapping_sub(1);
                self.set_nz(next);
                next
            }
            Modify::Asl => {
                self.set_c(value & N != 0);
                let next = value << 1;
                self.set_nz(next);
                next
            }
            Modify::Lsr => {
                self.set_c(value & 1 != 0);
                let next = value >> 1;
                self.set_nz(next);
                next
            }
            Modify::Rol => {
                let carry = self.psw & C;
                self.set_c(value & N != 0);
                let next = value << 1 | carry;
                self.set_nz(next);
                next
            }
            Modify::Ror => {
                let carry = (self.psw & C) << 7;
                self.set_c(value & 1 != 0);
                let next = carry | value >> 1;
                self.set_nz(next);
                next
            }
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn modify_reg(&mut self, op: ModifyReg) {
        let (register, modify) = match op {
            ModifyReg::IncA => (Dest::A, Modify::Inc),
            ModifyReg::DecA => (Dest::A, Modify::Dec),
            ModifyReg::IncX => (Dest::X, Modify::Inc),
            ModifyReg::DecX => (Dest::X, Modify::Dec),
            ModifyReg::IncY => (Dest::Y, Modify::Inc),
            ModifyReg::DecY => (Dest::Y, Modify::Dec),
            ModifyReg::AslA => (Dest::A, Modify::Asl),
            ModifyReg::LsrA => (Dest::A, Modify::Lsr),
            ModifyReg::RolA => (Dest::A, Modify::Rol),
            ModifyReg::RorA => (Dest::A, Modify::Ror),
        };
        let value = match register {
            Dest::A => self.a,
            Dest::X => self.x,
            _ => self.y,
        };
        let result = self.modify(modify, value);
        self.store(register, result);
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn bits(&mut self, op: Bits) {
        let mask = 1u8 << self.bit;
        let set = self.rd as u8 & mask != 0;
        match op {
            Set(bit) => self.rd |= 1 << bit,
            Clr(bit) => self.rd &= !(1 << bit),
            Or1 => self.psw |= u8::from(set),
            Or1Not => self.psw |= u8::from(!set),
            And1 => self.psw &= !C | u8::from(set),
            And1Not => self.psw &= !C | u8::from(!set),
            Eor1 => self.psw ^= u8::from(set),
            Not1 => self.rd = u16::from((self.rd as u8) ^ mask),
            Mov1C => self.set_c(set),
            Mov1Mem => {
                let mut value = self.rd as u8;
                if self.psw & C != 0 {
                    value |= mask;
                } else {
                    value &= !mask;
                }
                self.rd = u16::from(value);
            }
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn transfer(&mut self, op: Transfer) {
        match op {
            XA => {
                self.x = self.a;
                self.set_nz(self.x);
            }
            AX => {
                self.a = self.x;
                self.set_nz(self.a);
            }
            YA => {
                self.y = self.a;
                self.set_nz(self.y);
            }
            AY => {
                self.a = self.y;
                self.set_nz(self.a);
            }
            XSp => {
                self.x = self.sp;
                self.set_nz(self.x);
            }
            SpX => self.sp = self.x,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn psw_op(&mut self, op: PswOp) {
        match op {
            ClrP => self.psw &= !P,
            SetP => self.psw |= P,
            ClrC => self.psw &= !C,
            SetC => self.psw |= C,
            ClrV => self.psw &= !(V | H),
            Ei => self.psw |= I,
            Di => self.psw &= !I,
            NotC => self.psw ^= C,
        }
    }

    fn ya_op(&mut self, op: YaOp) {
        match op {
            Addw => {
                self.psw &= !C;
                let low = self.adc(self.a, self.rd as u8);
                let high = self.adc(self.y, (self.rd >> 8) as u8);
                let result = u16::from(high) << 8 | u16::from(low);
                self.set_nz16(result);
                self.a = low;
                self.y = high;
            }
            Subw => {
                self.psw |= C;
                let low = self.sbc(self.a, self.rd as u8);
                let high = self.sbc(self.y, (self.rd >> 8) as u8);
                let result = u16::from(high) << 8 | u16::from(low);
                self.set_nz16(result);
                self.a = low;
                self.y = high;
            }
            Cmpw => {
                let difference = i32::from(self.ya()) - i32::from(self.rd);
                self.psw = (self.psw & !(N | Z | C))
                    | (if difference & 0x8000 != 0 { N } else { 0 })
                    | (u16::from(difference as u16 == 0) as u8 * Z)
                    | (u8::from(difference >= 0) * C);
            }
            Mul => {
                let product = u16::from(self.y) * u16::from(self.a);
                self.a = product as u8;
                self.y = (product >> 8) as u8;
                self.set_nz(self.y);
            }
            Div => {
                let dividend = u32::from(self.ya());
                let divisor = u32::from(self.x);
                // The quotient never overflows when the divisor is zero, so
                // both divisions below have a non-zero divisor.
                let overflow = self.y >= self.x;
                let half_borrow = self.y & 15 >= self.x & 15;
                self.psw =
                    (self.psw & !(V | H)) | (u8::from(overflow) * V) | (u8::from(half_borrow) * H);
                if u32::from(self.y) < divisor << 1 {
                    self.a = (dividend / divisor) as u8;
                    self.y = (dividend % divisor) as u8;
                } else {
                    let remainder = dividend - (divisor << 9);
                    self.a = (255 - remainder / (256 - divisor)) as u8;
                    self.y = (u32::from(self.x) + remainder % (256 - divisor)) as u8;
                }
                self.set_nz(self.a);
            }
            Xcn => {
                self.a = self.a.rotate_left(4);
                self.set_nz(self.a);
            }
            Daa => {
                let mut value = self.a;
                if self.psw & C != 0 || value > 0x99 {
                    value = value.wrapping_add(0x60);
                    self.psw |= C;
                }
                if self.psw & H != 0 || value & 15 > 0x09 {
                    value = value.wrapping_add(0x06);
                }
                self.a = value;
                self.set_nz(value);
            }
            Das => {
                let mut value = self.a;
                if self.psw & C == 0 || value > 0x99 {
                    value = value.wrapping_sub(0x60);
                    self.psw &= !C;
                }
                if self.psw & H == 0 || value & 15 > 0x09 {
                    value = value.wrapping_sub(0x06);
                }
                self.a = value;
                self.set_nz(value);
            }
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn branch(&mut self, bus: &mut SpcBus, cond: Cond) {
        let taken = match cond {
            Always => true,
            Negative => self.psw & N != 0,
            NotNegative => self.psw & N == 0,
            Zero => self.psw & Z != 0,
            NotZero => self.psw & Z == 0,
            Carry => self.psw & C != 0,
            NotCarry => self.psw & C == 0,
            Overflow => self.psw & V != 0,
            NotOverflow => self.psw & V == 0,
            BitSet(bit) => self.wr & (1 << bit) != 0,
            BitClr(bit) => self.wr & (1 << bit) == 0,
            ANeWr => self.a != self.wr,
            WrNonZero => self.wr != 0,
            YNonZero => self.y != 0,
        };
        if taken {
            self.tick(bus, 2);
            let offset = self.rd as u8 as i8 as i32 as u16;
            self.pc = self.pc.wrapping_add(offset);
            #[cfg(feature = "profile")]
            if !matches!(cond, Always) {
                self.profile_backedge(bus, offset);
            }
        }
    }

    #[cfg(feature = "profile")]
    fn profile_backedge(&self, bus: &SpcBus, offset: u16) {
        use crate::profile::*;

        let flags = self.opcode & 0x1f == 0x10;
        let length = if flags || self.opcode == 0xfe { 2 } else { 3 };
        let distance = -i32::from(offset as i16);
        if distance <= length {
            return;
        }
        add(SpcExecuted, 1);
        // Only inspect ordinary RAM, never timer/port registers or vectors.
        let start = usize::from(self.pc);
        let end = start + distance as usize;
        let body = if flags && (end <= 0xf0 || start >= 0x100) && end <= 0xfffe {
            &bus.ram[start..end - 2]
        } else {
            &[][..]
        };
        let (pattern, address) = match *body {
            [0xe4 | 0xf8 | 0xeb, d] => (SpcMovDp, self.direct(d)),
            [0xe5 | 0xe9 | 0xec, lo, hi] => (SpcMovAbs, u16::from_le_bytes([lo, hi])),
            [0x64 | 0x3e | 0x7e, d] => (SpcCompare, self.direct(d)),
            [0x65 | 0x1e | 0x5e, lo, hi] => (SpcCompare, u16::from_le_bytes([lo, hi])),
            _ => {
                add(SpcOtherPattern, 1);
                add(SpcOtherTarget, 1);
                return;
            }
        };
        add(pattern, 1);
        add(
            match address {
                0xfd..=0xff => SpcTimer,
                0xf4..=0xf7 => SpcPort,
                _ => SpcOtherTarget,
            },
            1,
        );
    }

    fn jump(&mut self, op: Jump) {
        match op {
            ToAddr => self.pc = self.addr,
            ToRd => self.pc = self.rd,
            Pcall => self.pc = 0xff00 | self.rd & 0x00ff,
            Brk => {
                self.pc = self.addr;
                self.psw |= B;
                self.psw &= !I;
            }
            PcDec => self.pc = self.pc.wrapping_sub(1),
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn execute(&mut self, op: Op, bus: &mut SpcBus) {
        match op {
            Io(n) => self.tick(bus, n),
            Fetch(dest) => {
                let pc = self.pc;
                self.pc = pc.wrapping_add(1);
                self.tick(bus, 1);
                let value = bus.read(pc);
                self.store(dest, value);
            }
            Read(mode, dest) => self.read(bus, mode, dest),
            Write(mode, src) => self.write(bus, mode, src),
            Push(src) => self.push(bus, src),
            Pop(dest) => self.pop(bus, dest),
            Ptr(base) => {
                self.ptr = match base {
                    PtrBase::Dp => self.direct(self.dp),
                    PtrBase::Sp => self.direct(self.sp_temp),
                    PtrBase::SpX => self.direct(self.sp_temp.wrapping_add(self.x)),
                    PtrBase::AbsX => self.addr.wrapping_add(u16::from(self.x)),
                };
            }
            Vect(n) => self.ptr = 0xffde - u16::from(n) * 2,
            SplitBit => {
                self.bit = (self.addr >> 13) as u8;
                self.addr &= 0x1fff;
            }
            AluWith(op, target) => self.alu(op, target),
            Modify(op) => {
                let value = self.modify(op, self.rd as u8);
                self.rd = u16::from(value);
            }
            ModifyReg(op) => self.modify_reg(op),
            BitUpdate(op) => self.bits(op),
            Move(op) => self.transfer(op),
            Flags(op) => self.psw_op(op),
            Ya(op) => self.ya_op(op),
            RdStep(delta) => self.rd = self.rd.wrapping_add(delta as i16 as u16),
            WrDec => self.wr = self.wr.wrapping_sub(1),
            Nz16 => self.set_nz16(self.ya()),
            NzRd => self.set_nz16(self.rd),
            YDec => self.y = self.y.wrapping_sub(1),
            RdOrA => self.rd |= u16::from(self.a),
            RdAndNotA => self.rd &= u16::from(!self.a),
            Branch(cond) => self.branch(bus, cond),
            Goto(op) => self.jump(op),
        }
    }
}

/// Micro-programs of all 256 opcodes; the opcode fetch precedes step 0.
/// Each entry lists the steps, each step its bus cycles.
static PROGRAMS: [Program; 256] = [
    program![[Io(1)]],      // 00 NOP
    tcall!(0),              // 01 TCALL 0
    set_bit!(Set(0)),       // 02 SET1 dd:0
    branch_bit!(BitSet(0)), // 03 BBS0 dd,rr
    alu_dp!(Or),            // 04 OR A,dd
    alu_addr!(Or),          // 05 OR A,!aa
    alu_x!(Or),             // 06 OR A,(X)
    alu_idx!(Or),           // 07 OR A,[dd+X]
    alu_imm!(Or),           // 08 OR A,#ii
    alu_dp_dp!(Or),         // 09 OR dd,dd
    bit_op_io!(Or1),        // 0A OR1 C,!aa.b
    rmw_dp!(Modify::Asl),   // 0B ASL dd
    rmw_addr!(Modify::Asl), // 0C ASL !aa
    push!(Src::Psw),        // 0D PUSH PSW
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Read(Abs, Rd),
        Read(Abs, Discard),
        RdOrA,
        Write(Abs, Src::Rd),
    ]], // 0E OR !aa,A
    program![[
        Vect(0),
        Read(Indirect, AddrL),
        Read(Indirect1, AddrH),
        Io(2),
        Push(Src::PcH),
        Push(Src::PcL),
        Push(Src::Psw),
        Goto(Brk),
    ]], // 0F BRK
    branch!(NotNegative),   // 10 BPL
    tcall!(1),              // 11 TCALL 1
    set_bit!(Clr(0)),       // 12 CLR1 dd:0
    branch_bit!(BitClr(0)), // 13 BBC0 dd,rr
    alu_dp_x!(Or),          // 14 OR A,dd+X
    alu_addr_index!(Or, AbsX), // 15 OR A,!aa+X
    alu_addr_index!(Or, AbsY), // 16 OR A,!aa+Y
    alu_ind_y!(Or),         // 17 OR A,[dd]+Y
    alu_dp_imm!(Or),        // 18 OR dd,#ii
    alu_xy!(Or),            // 19 OR (X),(Y)
    program![[
        Fetch(Dp),
        Read(Direct, Rd),
        RdStep(-1),
        Write(DirectPostInc, Src::Rd),
        Read(Direct, RdAddH),
        NzRd,
        Write(Direct, Src::RdH),
    ]], // 1A DECW dd
    rmw_dp_x!(Modify::Asl), // 1B ASL dd+X
    unary!(ModifyReg(ModifyReg::AslA)), // 1C ASL A
    unary!(ModifyReg(ModifyReg::DecX)), // 1D DEC X
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Read(Abs, Rd),
        AluWith(Cmp, Target::X),
    ]], // 1E CMP X,!aa
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Io(1),
        Ptr(PtrBase::AbsX),
        Read(Indirect, AddrL),
        Read(Indirect1, AddrH),
        Goto(ToAddr),
    ]], // 1F JMP [!aa+X]
    psw_op!(ClrP),          // 20 CLRP
    tcall!(2),              // 21 TCALL 2
    set_bit!(Set(1)),       // 22 SET1 dd:1
    branch_bit!(BitSet(1)), // 23 BBS1 dd,rr
    alu_dp!(And),           // 24 AND A,dd
    alu_addr!(And),         // 25 AND A,!aa
    alu_x!(And),            // 26 AND A,(X)
    alu_idx!(And),          // 27 AND A,[dd+X]
    alu_imm!(And),          // 28 AND A,#ii
    alu_dp_dp!(And),        // 29 AND dd,dd
    bit_op_io!(Or1Not),     // 2A OR1 C,!aa.b
    rmw_dp!(Modify::Rol),   // 2B ROL dd
    rmw_addr!(Modify::Rol), // 2C ROL !aa
    push!(Src::A),          // 2D PUSH A
    branch_bit!(ANeWr),     // 2E CBNE dd,rr
    branch!(Always),        // 2F BRA
    branch!(Negative),      // 30 BN
    tcall!(3),              // 31 TCALL 3
    set_bit!(Clr(1)),       // 32 CLR1 dd:1
    branch_bit!(BitClr(1)), // 33 BBC1 dd,rr
    alu_dp_x!(And),         // 34 AND A,dd+X
    alu_addr_index!(And, AbsX), // 35 AND A,!aa+X
    alu_addr_index!(And, AbsY), // 36 AND A,!aa+Y
    alu_ind_y!(And),        // 37 AND A,[dd]+Y
    alu_dp_imm!(And),       // 38 AND dd,#ii
    alu_xy!(And),           // 39 AND (X),(Y)
    program![[
        Fetch(Dp),
        Read(Direct, Rd),
        RdStep(1),
        Write(DirectPostInc, Src::Rd),
        Read(Direct, RdAddH),
        NzRd,
        Write(Direct, Src::RdH),
    ]], // 3A INCW dd
    rmw_dp_x!(Modify::Rol), // 3B ROL dd+X
    unary!(ModifyReg(ModifyReg::RolA)), // 3C ROL A
    unary!(ModifyReg(ModifyReg::IncX)), // 3D INC X
    program![[Fetch(Dp), Read(Direct, Rd), AluWith(Cmp, Target::X)]], // 3E CMP X,dd
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Io(3),
        Push(Src::PcH),
        Push(Src::PcL),
        Goto(ToAddr),
    ]], // 3F CALL !aa
    psw_op!(SetP),          // 40 SETP
    tcall!(4),              // 41 TCALL 4
    set_bit!(Set(2)),       // 42 SET1 dd:2
    branch_bit!(BitSet(2)), // 43 BBS2 dd,rr
    alu_dp!(Eor),           // 44 EOR A,dd
    alu_addr!(Eor),         // 45 EOR A,!aa
    alu_x!(Eor),            // 46 EOR A,(X)
    alu_idx!(Eor),          // 47 EOR A,[dd+X]
    alu_imm!(Eor),          // 48 EOR A,#ii
    alu_dp_dp!(Eor),        // 49 EOR dd,dd
    bit_op!(And1),          // 4A AND1 C,!aa.b
    rmw_dp!(Modify::Lsr),   // 4B LSR dd
    rmw_addr!(Modify::Lsr), // 4C LSR !aa
    push!(Src::X),          // 4D PUSH X
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Read(Abs, Rd),
        Read(Abs, Discard),
        RdAndNotA,
        Write(Abs, Src::Rd),
    ]], // 4E TCLR1 !aa
    program![[
        Fetch(Rd),
        Io(2),
        Push(Src::PcH),
        Push(Src::PcL),
        Goto(Pcall),
    ]], // 4F PCALL
    branch!(NotOverflow),   // 50 BVC
    tcall!(5),              // 51 TCALL 5
    set_bit!(Clr(2)),       // 52 CLR1 dd:2
    branch_bit!(BitClr(2)), // 53 BBC2 dd,rr
    alu_dp_x!(Eor),         // 54 EOR A,dd+X
    alu_addr_index!(Eor, AbsX), // 55 EOR A,!aa+X
    alu_addr_index!(Eor, AbsY), // 56 EOR A,!aa+Y
    alu_ind_y!(Eor),        // 57 EOR A,[dd]+Y
    alu_dp_imm!(Eor),       // 58 EOR dd,#ii
    alu_xy!(Eor),           // 59 EOR (X),(Y)
    program![[Fetch(Dp), Read(Direct, Rd), Read(Direct1, RdH), Ya(Cmpw)]], // 5A CMPW YA,!aa
    rmw_dp_x!(Modify::Lsr), // 5B LSR dd+X
    unary!(ModifyReg(ModifyReg::LsrA)), // 5C LSR A
    unary!(Move(XA)),       // 5D MOV X,A
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        Read(Abs, Rd),
        AluWith(Cmp, Target::Y),
    ]], // 5E CMP Y,!aa
    program![[Fetch(AddrL), Fetch(AddrH), Goto(ToAddr)]], // 5F JMP !aa
    psw_op!(ClrC),          // 60 CLRC
    tcall!(6),              // 61 TCALL 6
    set_bit!(Set(3)),       // 62 SET1 dd:3
    branch_bit!(BitSet(3)), // 63 BBS3 dd,rr
    alu_dp!(Cmp),           // 64 CMP A,dd
    alu_addr!(Cmp),         // 65 CMP A,!aa
    alu_x!(Cmp),            // 66 CMP A,(X)
    alu_idx!(Cmp),          // 67 CMP A,[dd+X]
    alu_imm!(Cmp),          // 68 CMP A,#ii
    program![[
        Fetch(Sp),
        Read(DirectSp, Rd),
        Fetch(Dp),
        Read(Direct, Wr),
        AluWith(Cmp, Target::Wr),
        Io(1),
    ]], // 69 CMP dd,dd
    bit_op!(And1Not),       // 6A AND1 C,!aa.b
    rmw_dp!(Modify::Ror),   // 6B ROR dd
    rmw_addr!(Modify::Ror), // 6C ROR !aa
    push!(Src::Y),          // 6D PUSH Y
    program![[
        Fetch(Dp),
        Read(Direct, Wr),
        WrDec,
        Write(Direct, Src::Wr),
        Fetch(Rd),
        Branch(WrNonZero),
    ]], // 6E DBNZ dd,rr
    program![[Pop(Rd), Pop(RdH), Io(2), Goto(ToRd)]], // 6F RTS
    branch!(Overflow),      // 70 BVS
    tcall!(7),              // 71 TCALL 7
    set_bit!(Clr(3)),       // 72 CLR1 dd:3
    branch_bit!(BitClr(3)), // 73 BBC3 dd,rr
    alu_dp_x!(Cmp),         // 74 CMP A,dd+X
    alu_addr_index!(Cmp, AbsX), // 75 CMP A,!aa+X
    alu_addr_index!(Cmp, AbsY), // 76 CMP A,!aa+Y
    alu_ind_y!(Cmp),        // 77 CMP A,[dd]+Y
    program![[
        Fetch(Rd),
        Fetch(Dp),
        Read(Direct, Wr),
        AluWith(Cmp, Target::Wr),
        Io(1),
    ]], // 78 CMP dd,#ii
    program![[
        Io(1),
        Read(AtY, Rd),
        Read(AtX, Wr),
        AluWith(Cmp, Target::Wr),
        Io(1),
    ]], // 79 CMP (X),(Y)
    program![[
        Fetch(Dp),
        Read(Direct, Rd),
        Io(1),
        Read(Direct1, RdH),
        Ya(Addw),
    ]], // 7A ADDW YA,!aa
    rmw_dp_x!(Modify::Ror), // 7B ROR dd+X
    unary!(ModifyReg(ModifyReg::RorA)), // 7C ROR A
    unary!(Move(AX)),       // 7D MOV A,X
    program![[Fetch(Dp)], [Read(Direct, Rd), AluWith(Cmp, Target::Y)]], // 7E CMP Y,dd
    program![[Pop(Psw), Pop(Rd), Pop(RdH), Io(2), Goto(ToRd)]], // 7F RTI
    psw_op!(SetC),          // 80 SETC
    tcall!(8),              // 81 TCALL 8
    set_bit!(Set(4)),       // 82 SET1 dd:4
    branch_bit!(BitSet(4)), // 83 BBS4 dd,rr
    alu_dp!(Adc),           // 84 ADC A,dd
    alu_addr!(Adc),         // 85 ADC A,!aa
    alu_x!(Adc),            // 86 ADC A,(X)
    alu_idx!(Adc),          // 87 ADC A,[dd+X]
    alu_imm!(Adc),          // 88 ADC A,#ii
    alu_dp_dp!(Adc),        // 89 ADC dd,dd
    bit_op_io!(Eor1),       // 8A EOR1 C,!aa.b
    rmw_dp!(Modify::Dec),   // 8B DEC dd
    rmw_addr!(Modify::Dec), // 8C DEC !aa
    program![[Fetch(Y)]],   // 8D MOV Y,#ii
    pop!(Psw),              // 8E POP PSW
    program![
        [Fetch(Rd), Fetch(Dp)],
        [Read(Direct, Discard)],
        [Write(Direct, Src::Rd)],
    ], // 8F MOV dd,#ii
    branch!(NotCarry),      // 90 BCC
    tcall!(9),              // 91 TCALL 9
    set_bit!(Clr(4)),       // 92 CLR1 dd:4
    branch_bit!(BitClr(4)), // 93 BBC4 dd,rr
    alu_dp_x!(Adc),         // 94 ADC A,dd+X
    alu_addr_index!(Adc, AbsX), // 95 ADC A,!aa+X
    alu_addr_index!(Adc, AbsY), // 96 ADC A,!aa+Y
    alu_ind_y!(Adc),        // 97 ADC A,[dd]+Y
    alu_dp_imm!(Adc),       // 98 ADC dd,#ii
    alu_xy!(Adc),           // 99 ADC (X),(Y)
    program![[
        Fetch(Dp),
        Read(Direct, Rd),
        Io(1),
        Read(Direct1, RdH),
        Ya(Subw),
    ]], // 9A SUBW YA,!aa
    rmw_dp_x!(Modify::Dec), // 9B DEC dd+X
    unary!(ModifyReg(ModifyReg::DecA)), // 9C DEC A
    unary!(Move(XSp)),      // 9D MOV X,SP
    program![[Io(11), Ya(Div)]], // 9E DIV YA,X
    program![[Io(4), Ya(Xcn)]], // 9F XCN A
    psw_op_3!(Ei),          // A0 EI
    tcall!(10),             // A1 TCALL 10
    set_bit!(Set(5)),       // A2 SET1 dd:5
    branch_bit!(BitSet(5)), // A3 BBS5 dd,rr
    alu_dp!(Sbc),           // A4 SBC A,dd
    alu_addr!(Sbc),         // A5 SBC A,!aa
    alu_x!(Sbc),            // A6 SBC A,(X)
    alu_idx!(Sbc),          // A7 SBC A,[dd+X]
    alu_imm!(Sbc),          // A8 SBC A,#ii
    alu_dp_dp!(Sbc),        // A9 SBC dd,dd
    program![
        [Fetch(AddrL), Fetch(AddrH)],
        [SplitBit, Read(Abs, Rd), BitUpdate(Mov1C)],
    ], // AA MOV1 C,!aa.b
    rmw_dp!(Modify::Inc),   // AB INC dd
    rmw_addr!(Modify::Inc), // AC INC !aa
    program![[Fetch(Rd), AluWith(Cmp, Target::Y)]], // AD CMP Y,#ii
    pop!(A),                // AE POP A
    program![[Io(2)], [Write(AtXPostInc, Src::A)]], // AF MOV (X)+,A
    branch!(Carry),         // B0 BCS
    tcall!(11),             // B1 TCALL 11
    set_bit!(Clr(5)),       // B2 CLR1 dd:5
    branch_bit!(BitClr(5)), // B3 BBC5 dd,rr
    alu_dp_x!(Sbc),         // B4 SBC A,dd+X
    alu_addr_index!(Sbc, AbsX), // B5 SBC A,!aa+X
    alu_addr_index!(Sbc, AbsY), // B6 SBC A,!aa+Y
    alu_ind_y!(Sbc),        // B7 SBC A,[dd]+Y
    alu_dp_imm!(Sbc),       // B8 SBC dd,#ii
    alu_xy!(Sbc),           // B9 SBC (X),(Y)
    program![
        [Fetch(Sp)],
        [Read(DirectSp, A), Io(1)],
        [Read(DirectSp1, Y), Nz16],
    ], // BA MOV YA,!aa
    rmw_dp_x!(Modify::Inc), // BB INC dd+X
    unary!(ModifyReg(ModifyReg::IncA)), // BC INC A
    unary!(Move(SpX)),      // BD MOV SP,X
    program![[Io(2), Ya(Das)]], // BE DAS A
    program![[Io(1)], [Read(AtXPostInc, A), Io(1)]], // BF MOV A,(X)+
    psw_op_3!(Di),          // C0 DI
    tcall!(12),             // C1 TCALL 12
    set_bit!(Set(6)),       // C2 SET1 dd:6
    branch_bit!(BitSet(6)), // C3 BBS6 dd,rr
    store_dp!(Src::A),      // C4 MOV dd,A
    store_addr!(Src::A),    // C5 MOV !aa,A
    program![[Io(1)], [Read(AtX, Discard)], [Write(AtX, Src::A)]], // C6 MOV (X),A
    program![
        [Fetch(Sp), Io(1)],
        [Ptr(PtrBase::SpX), Read(Indirect, AddrL)],
        [Read(Indirect1, AddrH)],
        [Read(Abs, Discard)],
        [Write(Abs, Src::A)],
    ], // C7 MOV [dd+X]+Y,A
    program![[Fetch(Rd), AluWith(Cmp, Target::X)]], // C8 CMP X,#ii
    store_addr!(Src::X),    // C9 MOV !aa,X
    program![
        [Fetch(AddrL), Fetch(AddrH)],
        [SplitBit, Read(Abs, Rd), BitUpdate(Mov1Mem), Io(1)],
        [Write(Abs, Src::Rd)],
    ], // CA MOV1 !aa.b,C
    store_dp!(Src::Y),      // CB MOV dd,Y
    store_addr!(Src::Y),    // CC MOV !aa,Y
    program![[Fetch(X)]],   // CD MOV X,#ii
    pop!(X),                // CE POP X
    program![[Io(8), Ya(Mul)]], // CF MUL YA
    branch!(NotZero),       // D0 BNE
    tcall!(13),             // D1 TCALL 13
    set_bit!(Clr(6)),       // D2 CLR1 dd:6
    branch_bit!(BitClr(6)), // D3 BBC6 dd,rr
    store_dp_index!(Src::A, DirectX), // D4 MOV dd+X,A
    store_addr_index!(Src::A, AbsX), // D5 MOV !aa+X,A
    store_addr_index!(Src::A, AbsY), // D6 MOV !aa+Y,A
    program![
        [Fetch(Sp)],
        [Ptr(PtrBase::Sp), Read(Indirect, AddrL)],
        [Read(Indirect1, AddrH), Io(1)],
        [Read(AbsY, Discard)],
        [Write(AbsY, Src::A)],
    ], // D7 MOV [dd]+Y,A
    store_dp!(Src::X),      // D8 MOV dd,X
    store_dp_index!(Src::X, DirectY), // D9 MOV dd+Y,X
    program![
        [Fetch(Dp)],
        [Read(Direct, Discard)],
        [Write(Direct, Src::A)],
        [Write(Direct1, Src::Y)],
    ], // DA MOV !aa,YA
    store_dp_index!(Src::Y, DirectX), // DB MOV dd+X,Y
    unary!(ModifyReg(ModifyReg::DecY)), // DC DEC Y
    unary!(Move(AY)),       // DD MOV A,Y
    program![[
        Fetch(Dp),
        Io(1),
        Read(DirectX, Wr),
        Fetch(Rd),
        Io(1),
        Branch(ANeWr),
    ]], // DE CBNE dd+X,rr
    program![[Io(2), Ya(Daa)]], // DF DAA A
    psw_op!(ClrV),          // E0 CLRV
    tcall!(14),             // E1 TCALL 14
    set_bit!(Set(7)),       // E2 SET1 dd:7
    branch_bit!(BitSet(7)), // E3 BBS7 dd,rr
    load_dp!(A),            // E4 MOV A,dd
    load_addr!(A),          // E5 MOV A,!aa
    program![[Io(1)], [Read(AtX, A)]], // E6 MOV A,(X)
    program![
        [Fetch(DpX), Io(1)],
        [Ptr(PtrBase::Dp), Read(Indirect, AddrL)],
        [Read(Indirect1, AddrH)],
        [Read(Abs, A)],
    ], // E7 MOV A,[dd+X]
    program![[Fetch(A)]],   // E8 MOV A,#ii
    program![[Fetch(AddrL), Fetch(AddrH)], [Read(Abs, X)]], // E9 MOV X,!aa
    program![[
        Fetch(AddrL),
        Fetch(AddrH),
        SplitBit,
        Read(Abs, Rd),
        BitUpdate(Not1),
        Write(Abs, Src::Rd),
    ]], // EA NOT1 !aa.b
    program![[Fetch(Sp)], [Read(DirectSp, Y)]], // EB MOV Y,dd
    program![[Fetch(AddrL), Fetch(AddrH)], [Read(Abs, Y)]], // EC MOV Y,!aa
    psw_op_3!(NotC),        // ED NOTC
    pop!(Y),                // EE POP Y
    program![[Io(2), Goto(PcDec)]], // EF SLEEP
    branch!(Zero),          // F0 BEQ
    tcall!(15),             // F1 TCALL 15
    set_bit!(Clr(7)),       // F2 CLR1 dd:7
    branch_bit!(BitClr(7)), // F3 BBC7 dd,rr
    load_dp_index!(A, DirectSpX), // F4 MOV A,dd+X
    load_addr_index!(A, AbsX), // F5 MOV A,!aa+X
    load_addr_index!(A, AbsY), // F6 MOV A,!aa+Y
    program![
        [Fetch(Dp), Io(1)],
        [Ptr(PtrBase::Dp), Read(Indirect, AddrL)],
        [Read(Indirect1, AddrH)],
        [Read(AbsY, A)],
    ], // F7 MOV A,[dd]+Y
    program![[Fetch(Sp)], [Read(DirectSp, X)]], // F8 MOV X,dd
    load_dp_index!(X, DirectSpY), // F9 MOV X,dd+Y
    program![
        [Fetch(Sp)],
        [Read(DirectSp, Rd)],
        [Fetch(Dp)],
        [Write(Direct, Src::Rd)],
    ], // FA MOV dd,!aa
    load_dp_index!(Y, DirectSpX), // FB MOV Y,dd+X
    unary!(ModifyReg(ModifyReg::IncY)), // FC INC Y
    unary!(Move(YA)),       // FD MOV Y,A
    program![[Fetch(Rd), Io(1), YDec, Io(1), Branch(YNonZero)]], // FE DBNZ Y,rr
    program![[Io(2), Goto(PcDec)]], // FF STOP
];

/// Cycles executed per step call for an opcode: the fetch call carries the
/// first step (tests).
#[cfg(test)]
pub(crate) fn opcode_steps(opcode: u8) -> Vec<usize> {
    let mut steps: Vec<usize> = PROGRAMS[usize::from(opcode)]
        .steps
        .iter()
        .map(|step| {
            step.iter()
                .map(|op| match op {
                    Io(n) => usize::from(*n),
                    Fetch(_) | Read(_, _) | Write(_, _) | Push(_) | Pop(_) => 1,
                    _ => 0,
                })
                .sum::<usize>()
        })
        .collect();
    steps[0] += 1;
    steps
}

#[cfg(test)]
#[path = "smp_tests.rs"]
mod tests;
