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

#[derive(Clone, Copy)]
struct Program {
    run: fn(&mut Spc700, &mut SpcBus),
    step_count: u8,
    #[cfg(test)]
    cycles: &'static [usize],
}

#[cfg(test)]
const fn base_cycles(op: Op) -> usize {
    match op {
        Io(n) => n as usize,
        Fetch(_) | Read(_, _) | Write(_, _) | Push(_) | Pop(_) => 1,
        _ => 0,
    }
}

// Expand each opcode into straight-line code so the compiler can fold
// execute's match and the addressing modes. Only suspend between steps;
// resume at the saved index without repeating any earlier bus accesses.
macro_rules! program {
    ($([$($op:expr),+ $(,)?]),+ $(,)?) => {
        Program {
            run: |cpu, bus| {
                program!(@run cpu, bus, 0; $([$($op),+]),+);
            },
            step_count: [$(stringify!($($op),+)),+].len() as u8,
            #[cfg(test)]
            cycles: const { &[$(0 $(+ base_cycles($op))+),+] },
        }
    };
    (@run $cpu:ident, $bus:ident, $index:expr; [$($op:expr),+ $(,)?], $($rest:tt),+) => {
        if $cpu.step <= $index {
            $($cpu.execute(const { $op }, $bus);)+
            if $cpu.clock >= 0 {
                $cpu.step = $index + 1;
                return;
            }
        }
        program!(@run $cpu, $bus, $index + 1; $($rest),+);
    };
    (@run $cpu:ident, $bus:ident, $index:expr; [$($op:expr),+ $(,)?]) => {
        $($cpu.execute(const { $op }, $bus);)+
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
/// ALU on A with an indirect (X) operand (3 cycles).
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
// Memory-to-memory CMP idles in place of the write, after both reads.
const fn write_result(alu: Alu, mode: Mode) -> Op {
    match alu {
        Cmp => Io(1),
        _ => Write(mode, Src::Wr),
    }
}

/// ALU between two direct page operands (3 bytes, 6 cycles).
macro_rules! alu_dp_dp {
    ($alu:expr) => {
        program![[
            Fetch(Sp),
            Read(DirectSp, Rd),
            Fetch(Dp),
            Read(Direct, Wr),
            AluWith($alu, Target::Wr),
            write_result($alu, Direct),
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
            write_result($alu, Direct),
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
            write_result($alu, AtX),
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
/// Read-modify-write of an absolute byte (5 cycles).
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
/// Store into an absolute byte after a dummy read (5 cycles).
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
/// Store into an !aa+X or !aa+Y byte after a dummy read (6 cycles).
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

// Field selection happens during const evaluation. Each entry is a distinct
// non-capturing handler, so addressing modes and micro-ops stay constant.
macro_rules! alu_memory {
    ($alu:ident, $row:ident, $mode:ident) => {
        [
            [alu_dp!($alu), alu_addr!($alu), alu_x!($alu), alu_idx!($alu)],
            [
                alu_dp_x!($alu),
                alu_addr_index!($alu, AbsX),
                alu_addr_index!($alu, AbsY),
                alu_ind_y!($alu),
            ],
        ][$row][$mode]
    };
}

macro_rules! alu_pair {
    ($alu:ident, $row:ident, $mode:ident) => {
        [
            [alu_imm!($alu), alu_dp_dp!($alu)],
            [alu_dp_imm!($alu), alu_xy!($alu)],
        ][$row][$mode]
    };
}

macro_rules! bit_family {
    ($bit:ident, $handler:ident, $kind:ident) => {
        [
            $handler!($kind(0)),
            $handler!($kind(1)),
            $handler!($kind(2)),
            $handler!($kind(3)),
            $handler!($kind(4)),
            $handler!($kind(5)),
            $handler!($kind(6)),
            $handler!($kind(7)),
        ][$bit]
    };
}

// Evaluate all 256 encodings at build time: an uncovered byte fails the build.
static PROGRAMS: [Program; 256] = {
    let mut programs = [decode(0); 256];
    let mut i = 1;
    while i < programs.len() {
        programs[i] = decode(i as u8);
        i += 1;
    }
    programs
};

/// The opcode fetch precedes step 0. Keep the isolated encodings in byte order.
#[retroflux_cpu::decoder(8)]
#[expect(
    clippy::too_many_lines,
    reason = "keep the complete checked instruction map together"
)]
const fn decode(opcode: u8) -> Program {
    match opcode {
        Tcall("vector:r4 0001") => [
            tcall!(0),
            tcall!(1),
            tcall!(2),
            tcall!(3),
            tcall!(4),
            tcall!(5),
            tcall!(6),
            tcall!(7),
            tcall!(8),
            tcall!(9),
            tcall!(10),
            tcall!(11),
            tcall!(12),
            tcall!(13),
            tcall!(14),
            tcall!(15),
        ][vector],
        Set1("bit:r3 0 0010") => bit_family!(bit, set_bit, Set),
        Clr1("bit:r3 1 0010") => bit_family!(bit, set_bit, Clr),
        Bbs("bit:r3 0 0011") => bit_family!(bit, branch_bit, BitSet),
        Bbc("bit:r3 1 0011") => bit_family!(bit, branch_bit, BitClr),

        OrMemory("000 row:r1 01 mode:r2") => alu_memory!(Or, row, mode),
        AndMemory("001 row:r1 01 mode:r2") => alu_memory!(And, row, mode),
        EorMemory("010 row:r1 01 mode:r2") => alu_memory!(Eor, row, mode),
        CmpMemory("011 row:r1 01 mode:r2") => alu_memory!(Cmp, row, mode),
        AdcMemory("100 row:r1 01 mode:r2") => alu_memory!(Adc, row, mode),
        SbcMemory("101 row:r1 01 mode:r2") => alu_memory!(Sbc, row, mode),
        OrPair("000 row:r1 100 mode:r1") => alu_pair!(Or, row, mode),
        AndPair("001 row:r1 100 mode:r1") => alu_pair!(And, row, mode),
        EorPair("010 row:r1 100 mode:r1") => alu_pair!(Eor, row, mode),
        CmpPair("011 row:r1 100 mode:r1") => alu_pair!(Cmp, row, mode),
        AdcPair("100 row:r1 100 mode:r1") => alu_pair!(Adc, row, mode),
        SbcPair("101 row:r1 100 mode:r1") => alu_pair!(Sbc, row, mode),

        Nop(0x00) => program![[Io(1)]],
        Or1(0x0a) => bit_op_io!(Or1),
        AslDp(0x0b) => rmw_dp!(Modify::Asl),
        AslAbs(0x0c) => rmw_addr!(Modify::Asl),
        PushPsw(0x0d) => push!(Src::Psw),
        Tset1(0x0e) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            Read(Abs, Discard),
            RdOrA,
            Write(Abs, Src::Rd),
        ]],
        Brk(0x0f) => program![[
            Vect(0),
            Read(Indirect, AddrL),
            Read(Indirect1, AddrH),
            Io(2),
            Push(Src::PcH),
            Push(Src::PcL),
            Push(Src::Psw),
            Goto(Brk),
        ]],
        Bpl(0x10) => branch!(NotNegative),
        Decw(0x1a) => program![[
            Fetch(Dp),
            Read(Direct, Rd),
            RdStep(-1),
            Write(DirectPostInc, Src::Rd),
            Read(Direct, RdAddH),
            NzRd,
            Write(Direct, Src::RdH),
        ]],
        AslDpX(0x1b) => rmw_dp_x!(Modify::Asl),
        AslA(0x1c) => unary!(ModifyReg(ModifyReg::AslA)),
        DecX(0x1d) => unary!(ModifyReg(ModifyReg::DecX)),
        CmpXAbs(0x1e) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            AluWith(Cmp, Target::X),
        ]],
        JmpIndirectX(0x1f) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Io(1),
            Ptr(PtrBase::AbsX),
            Read(Indirect, AddrL),
            Read(Indirect1, AddrH),
            Goto(ToAddr),
        ]],
        Clrp(0x20) => psw_op!(ClrP),
        Or1Not(0x2a) => bit_op_io!(Or1Not),
        RolDp(0x2b) => rmw_dp!(Modify::Rol),
        RolAbs(0x2c) => rmw_addr!(Modify::Rol),
        PushA(0x2d) => push!(Src::A),
        Cbne(0x2e) => branch_bit!(ANeWr),
        Bra(0x2f) => branch!(Always),
        Bmi(0x30) => branch!(Negative),
        Incw(0x3a) => program![[
            Fetch(Dp),
            Read(Direct, Rd),
            RdStep(1),
            Write(DirectPostInc, Src::Rd),
            Read(Direct, RdAddH),
            NzRd,
            Write(Direct, Src::RdH),
        ]],
        RolDpX(0x3b) => rmw_dp_x!(Modify::Rol),
        RolA(0x3c) => unary!(ModifyReg(ModifyReg::RolA)),
        IncX(0x3d) => unary!(ModifyReg(ModifyReg::IncX)),
        CmpXDp(0x3e) => program![[Fetch(Dp), Read(Direct, Rd), AluWith(Cmp, Target::X)]],
        Call(0x3f) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Io(3),
            Push(Src::PcH),
            Push(Src::PcL),
            Goto(ToAddr),
        ]],
        Setp(0x40) => psw_op!(SetP),
        And1(0x4a) => bit_op!(And1),
        LsrDp(0x4b) => rmw_dp!(Modify::Lsr),
        LsrAbs(0x4c) => rmw_addr!(Modify::Lsr),
        PushX(0x4d) => push!(Src::X),
        Tclr1(0x4e) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            Read(Abs, Discard),
            RdAndNotA,
            Write(Abs, Src::Rd),
        ]],
        Pcall(0x4f) => program![[
            Fetch(Rd),
            Io(2),
            Push(Src::PcH),
            Push(Src::PcL),
            Goto(Pcall),
        ]],
        Bvc(0x50) => branch!(NotOverflow),
        Cmpw(0x5a) => program![[Fetch(Dp), Read(Direct, Rd), Read(Direct1, RdH), Ya(Cmpw)]],
        LsrDpX(0x5b) => rmw_dp_x!(Modify::Lsr),
        LsrA(0x5c) => unary!(ModifyReg(ModifyReg::LsrA)),
        MovXA(0x5d) => unary!(Move(XA)),
        CmpYAbs(0x5e) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            Read(Abs, Rd),
            AluWith(Cmp, Target::Y),
        ]],
        Jmp(0x5f) => program![[Fetch(AddrL), Fetch(AddrH), Goto(ToAddr)]],
        Clrc(0x60) => psw_op!(ClrC),
        And1Not(0x6a) => bit_op!(And1Not),
        RorDp(0x6b) => rmw_dp!(Modify::Ror),
        RorAbs(0x6c) => rmw_addr!(Modify::Ror),
        PushY(0x6d) => push!(Src::Y),
        DbnzDp(0x6e) => program![[
            Fetch(Dp),
            Read(Direct, Wr),
            WrDec,
            Write(Direct, Src::Wr),
            Fetch(Rd),
            Branch(WrNonZero),
        ]],
        Ret(0x6f) => program![[Pop(Rd), Pop(RdH), Io(2), Goto(ToRd)]],
        Bvs(0x70) => branch!(Overflow),
        Addw(0x7a) => program![[
            Fetch(Dp),
            Read(Direct, Rd),
            Io(1),
            Read(Direct1, RdH),
            Ya(Addw),
        ]],
        RorDpX(0x7b) => rmw_dp_x!(Modify::Ror),
        RorA(0x7c) => unary!(ModifyReg(ModifyReg::RorA)),
        MovAX(0x7d) => unary!(Move(AX)),
        CmpYDp(0x7e) => program![[Fetch(Dp)], [Read(Direct, Rd), AluWith(Cmp, Target::Y)]],
        Reti(0x7f) => program![[Pop(Psw), Pop(Rd), Pop(RdH), Io(2), Goto(ToRd)]],
        Setc(0x80) => psw_op!(SetC),
        Eor1(0x8a) => bit_op_io!(Eor1),
        DecDp(0x8b) => rmw_dp!(Modify::Dec),
        DecAbs(0x8c) => rmw_addr!(Modify::Dec),
        MovYImm(0x8d) => program![[Fetch(Y)]],
        PopPsw(0x8e) => pop!(Psw),
        MovDpImm(0x8f) => program![
            [Fetch(Rd), Fetch(Dp)],
            [Read(Direct, Discard)],
            [Write(Direct, Src::Rd)],
        ],
        Bcc(0x90) => branch!(NotCarry),
        Subw(0x9a) => program![[
            Fetch(Dp),
            Read(Direct, Rd),
            Io(1),
            Read(Direct1, RdH),
            Ya(Subw),
        ]],
        DecDpX(0x9b) => rmw_dp_x!(Modify::Dec),
        DecA(0x9c) => unary!(ModifyReg(ModifyReg::DecA)),
        MovXSp(0x9d) => unary!(Move(XSp)),
        Div(0x9e) => program![[Io(11), Ya(Div)]],
        Xcn(0x9f) => program![[Io(4), Ya(Xcn)]],
        Ei(0xa0) => psw_op_3!(Ei),
        Mov1Carry(0xaa) => program![
            [Fetch(AddrL), Fetch(AddrH)],
            [SplitBit, Read(Abs, Rd), BitUpdate(Mov1C)],
        ],
        IncDp(0xab) => rmw_dp!(Modify::Inc),
        IncAbs(0xac) => rmw_addr!(Modify::Inc),
        CmpYImm(0xad) => program![[Fetch(Rd), AluWith(Cmp, Target::Y)]],
        PopA(0xae) => pop!(A),
        MovPostIncA(0xaf) => program![[Io(2)], [Write(AtXPostInc, Src::A)]],
        Bcs(0xb0) => branch!(Carry),
        MovYaDp(0xba) => program![
            [Fetch(Sp)],
            [Read(DirectSp, A), Io(1)],
            [Read(DirectSp1, Y), Nz16],
        ],
        IncDpX(0xbb) => rmw_dp_x!(Modify::Inc),
        IncA(0xbc) => unary!(ModifyReg(ModifyReg::IncA)),
        MovSpX(0xbd) => unary!(Move(SpX)),
        Das(0xbe) => program![[Io(2), Ya(Das)]],
        MovAPostInc(0xbf) => program![[Io(1)], [Read(AtXPostInc, A), Io(1)]],
        Di(0xc0) => psw_op_3!(Di),
        MovDpA(0xc4) => store_dp!(Src::A),
        MovAbsA(0xc5) => store_addr!(Src::A),
        MovAtXA(0xc6) => program![[Io(1)], [Read(AtX, Discard)], [Write(AtX, Src::A)]],
        MovIndirectXA(0xc7) => program![
            [Fetch(Sp), Io(1)],
            [Ptr(PtrBase::SpX), Read(Indirect, AddrL)],
            [Read(Indirect1, AddrH)],
            [Read(Abs, Discard)],
            [Write(Abs, Src::A)],
        ],
        CmpXImm(0xc8) => program![[Fetch(Rd), AluWith(Cmp, Target::X)]],
        MovAbsX(0xc9) => store_addr!(Src::X),
        Mov1Mem(0xca) => program![
            [Fetch(AddrL), Fetch(AddrH)],
            [SplitBit, Read(Abs, Rd), BitUpdate(Mov1Mem), Io(1)],
            [Write(Abs, Src::Rd)],
        ],
        MovDpY(0xcb) => store_dp!(Src::Y),
        MovAbsY(0xcc) => store_addr!(Src::Y),
        MovXImm(0xcd) => program![[Fetch(X)]],
        PopX(0xce) => pop!(X),
        Mul(0xcf) => program![[Io(8), Ya(Mul)]],
        Bne(0xd0) => branch!(NotZero),
        MovDpXA(0xd4) => store_dp_index!(Src::A, DirectX),
        MovAbsXA(0xd5) => store_addr_index!(Src::A, AbsX),
        MovAbsYA(0xd6) => store_addr_index!(Src::A, AbsY),
        MovIndirectYA(0xd7) => program![
            [Fetch(Sp)],
            [Ptr(PtrBase::Sp), Read(Indirect, AddrL)],
            [Read(Indirect1, AddrH), Io(1)],
            [Read(AbsY, Discard)],
            [Write(AbsY, Src::A)],
        ],
        MovDpX(0xd8) => store_dp!(Src::X),
        MovDpYX(0xd9) => store_dp_index!(Src::X, DirectY),
        MovDpYa(0xda) => program![
            [Fetch(Dp)],
            [Read(Direct, Discard)],
            [Write(Direct, Src::A)],
            [Write(Direct1, Src::Y)],
        ],
        MovDpXY(0xdb) => store_dp_index!(Src::Y, DirectX),
        DecY(0xdc) => unary!(ModifyReg(ModifyReg::DecY)),
        MovAY(0xdd) => unary!(Move(AY)),
        CbneX(0xde) => program![[
            Fetch(Dp),
            Io(1),
            Read(DirectX, Wr),
            Fetch(Rd),
            Io(1),
            Branch(ANeWr),
        ]],
        Daa(0xdf) => program![[Io(2), Ya(Daa)]],
        Clrv(0xe0) => psw_op!(ClrV),
        MovADp(0xe4) => load_dp!(A),
        MovAAbs(0xe5) => load_addr!(A),
        MovAAtX(0xe6) => program![[Io(1)], [Read(AtX, A)]],
        MovAIndirectX(0xe7) => program![
            [Fetch(DpX), Io(1)],
            [Ptr(PtrBase::Dp), Read(Indirect, AddrL)],
            [Read(Indirect1, AddrH)],
            [Read(Abs, A)],
        ],
        MovAImm(0xe8) => program![[Fetch(A)]],
        MovXAbs(0xe9) => program![[Fetch(AddrL), Fetch(AddrH)], [Read(Abs, X)]],
        Not1(0xea) => program![[
            Fetch(AddrL),
            Fetch(AddrH),
            SplitBit,
            Read(Abs, Rd),
            BitUpdate(Not1),
            Write(Abs, Src::Rd),
        ]],
        MovYDp(0xeb) => program![[Fetch(Sp)], [Read(DirectSp, Y)]],
        MovYAbs(0xec) => program![[Fetch(AddrL), Fetch(AddrH)], [Read(Abs, Y)]],
        Notc(0xed) => psw_op_3!(NotC),
        PopY(0xee) => pop!(Y),
        Sleep(0xef) => program![[Io(2), Goto(PcDec)]],
        Beq(0xf0) => branch!(Zero),
        MovADpX(0xf4) => load_dp_index!(A, DirectSpX),
        MovAAbsX(0xf5) => load_addr_index!(A, AbsX),
        MovAAbsY(0xf6) => load_addr_index!(A, AbsY),
        MovAIndirectY(0xf7) => program![
            [Fetch(Dp), Io(1)],
            [Ptr(PtrBase::Dp), Read(Indirect, AddrL)],
            [Read(Indirect1, AddrH)],
            [Read(AbsY, A)],
        ],
        MovXDp(0xf8) => program![[Fetch(Sp)], [Read(DirectSp, X)]],
        MovXDpY(0xf9) => load_dp_index!(X, DirectSpY),
        MovDpDp(0xfa) => program![
            [Fetch(Sp)],
            [Read(DirectSp, Rd)],
            [Fetch(Dp)],
            [Write(Direct, Src::Rd)],
        ],
        MovYDpX(0xfb) => load_dp_index!(Y, DirectSpX),
        IncY(0xfc) => unary!(ModifyReg(ModifyReg::IncY)),
        MovYA(0xfd) => unary!(Move(YA)),
        DbnzY(0xfe) => program![[Fetch(Rd), Io(1), YDec, Io(1), Branch(YNonZero)]],
        Stop(0xff) => program![[Io(2), Goto(PcDec)]],
    }
}

/// Cycles executed per step call for an opcode: the fetch call carries the
/// first step (tests).
#[cfg(test)]
pub(crate) fn opcode_steps(opcode: u8) -> Vec<usize> {
    let mut steps = PROGRAMS[usize::from(opcode)].cycles.to_vec();
    steps[0] += 1;
    steps
}

#[cfg(test)]
#[path = "smp_tests.rs"]
mod tests;
