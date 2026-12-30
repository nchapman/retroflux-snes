//! Memory operands and register operations. Each mode resolves exactly once,
//! before the data transfer. The bus owns split accesses at mapping boundaries.

use super::addr;
use super::{Access, Cpu, DECIMAL, NEGATIVE, ZERO};
use crate::bus::Wrap;
use crate::system::System;
use retroflux_cpu::Word;

pub(super) type ModifyOp = fn(&mut Cpu, u16) -> u16;

/// The wrap rule here applies to the data word, not to any pointer used
/// to reach it. Only direct-page data words stay in bank zero.
struct Operand {
    address: u32,
    wrap: Wrap,
}

impl Operand {
    fn read(&self, sys: &mut System, byte: bool) -> u16 {
        if byte {
            u16::from(sys.read(self.address))
        } else {
            sys.read_word(self.address, self.wrap)
        }
    }

    fn load(self, sys: &mut System, byte: bool) -> u16 {
        let value = self.read(sys, byte);
        sys.open_bus = if byte {
            value as u8
        } else {
            (value >> 8) as u8
        };
        value
    }

    fn store(self, sys: &mut System, byte: bool, value: u16) {
        if byte {
            sys.write(value as u8, self.address);
            sys.open_bus = value as u8;
        } else {
            sys.write_word(value, self.address, self.wrap);
            sys.open_bus = (value >> 8) as u8;
        }
    }

    // RMW doesn't explicitly latch the data read (the bus may still latch
    // split reads). Unlike stores, the last byte written is always the low one.
    fn modify(self, cpu: &mut Cpu, sys: &mut System, op: impl FnOnce(&mut Cpu, u16) -> u16) -> u16 {
        let byte = cpu.m();
        let value = self.read(sys, byte);
        let result = op(cpu, value);
        sys.tick(6);
        if byte {
            sys.write(result as u8, self.address);
        } else {
            sys.write_word_high_first(result, self.address, self.wrap);
        }
        sys.open_bus = result as u8;
        result
    }
}

fn tsb(cpu: &mut Cpu, value: u16) -> u16 {
    set_zero(cpu, value & cpu.a == 0);
    value | cpu.a
}

fn trb(cpu: &mut Cpu, value: u16) -> u16 {
    set_zero(cpu, value & cpu.a == 0);
    value & !cpu.a
}

fn set_zero(cpu: &mut Cpu, value: bool) {
    cpu.p = (cpu.p & !ZERO) | if value { ZERO } else { 0 };
}

// Bind each data wrap once. The decoder calls these handlers directly;
// neither the resolver nor the register operation needs a function pointer.
macro_rules! memory_mode {
    ($mode:ident, $wrap:ident;
        $(read $width:ident { $($load:ident: $op:ident),+ })*
        $(store $size:ident { $($store:ident: $reg:ident),+ })*
        $(zero $zero:ident;)?
        $(modify { $($modify:ident: $change:ident),+ })?
        $(test { $($test:ident: $bits:ident),+ })?
    ) => {
        fn $mode(cpu: &mut Cpu, sys: &mut System, access: Access) -> Operand {
            Operand { address: addr::$mode(cpu, sys, access), wrap: Wrap::$wrap }
        }
        $($(
            pub(super) fn $load(cpu: &mut Cpu, sys: &mut System) {
                let operand = $mode(cpu, sys, Access::Read);
                let value = operand.load(sys, cpu.$width());
                $op(cpu, value);
            }
        )+)*
        $($(
            pub(super) fn $store(cpu: &mut Cpu, sys: &mut System) {
                let operand = $mode(cpu, sys, Access::Write);
                operand.store(sys, cpu.$size(), cpu.$reg);
            }
        )+)*
        $(
            pub(super) fn $zero(cpu: &mut Cpu, sys: &mut System) {
                let operand = $mode(cpu, sys, Access::Write);
                operand.store(sys, cpu.m(), 0);
            }
        )?
        $($(
            pub(super) fn $modify(cpu: &mut Cpu, sys: &mut System) {
                let operand = $mode(cpu, sys, Access::Modify);
                let result = operand.modify(cpu, sys, $change);
                if cpu.m() {
                    cpu.set_zn8(result as u8);
                } else {
                    cpu.set_zn16(result);
                }
            }
        )+)?
        $($(
            pub(super) fn $test(cpu: &mut Cpu, sys: &mut System) {
                let operand = $mode(cpu, sys, Access::Modify);
                operand.modify(cpu, sys, $bits);
            }
        )+)?
    };
}

memory_mode! { direct, Bank;
    read m { ora_d: ora, and_d: and, eor_d: eor, adc_d: adc, lda_d: lda, cmp_d: cmp_a, sbc_d: sbc, bit_d: bit }
    read ix { ldx_d: ldx, ldy_d: ldy, cpx_d: cmp_x, cpy_d: cmp_y }
    store m { sta_d: a }
    store ix { stx_d: x, sty_d: y }
    zero stz_d;
    modify { asl_d: asl, lsr_d: lsr, rol_d: rol, ror_d: ror, inc_d: inc, dec_d: dec }
    test { tsb_d: tsb, trb_d: trb }
}
memory_mode! { direct_x, Bank;
    read m { ora_dx: ora, and_dx: and, eor_dx: eor, adc_dx: adc, lda_dx: lda, cmp_dx: cmp_a, sbc_dx: sbc, bit_dx: bit }
    read ix { ldy_dx: ldy }
    store m { sta_dx: a }
    store ix { sty_dx: y }
    zero stz_dx;
    modify { asl_dx: asl, lsr_dx: lsr, rol_dx: rol, ror_dx: ror, inc_dx: inc, dec_dx: dec }
}
memory_mode! { direct_y, Bank;
    read ix { ldx_dy: ldx }
    store ix { stx_dy: x }
}
memory_mode! { direct_indirect, None;
    read m { ora_di: ora, and_di: and, eor_di: eor, adc_di: adc, lda_di: lda, cmp_di: cmp_a, sbc_di: sbc }
    store m { sta_di: a }
}
memory_mode! { direct_indexed_indirect, None;
    read m { ora_dix: ora, and_dix: and, eor_dix: eor, adc_dix: adc, lda_dix: lda, cmp_dix: cmp_a, sbc_dix: sbc }
    store m { sta_dix: a }
}
memory_mode! { direct_indirect_y, None;
    read m { ora_diy: ora, and_diy: and, eor_diy: eor, adc_diy: adc, lda_diy: lda, cmp_diy: cmp_a, sbc_diy: sbc }
    store m { sta_diy: a }
}
memory_mode! { direct_indirect_long, None;
    read m { ora_dil: ora, and_dil: and, eor_dil: eor, adc_dil: adc, lda_dil: lda, cmp_dil: cmp_a, sbc_dil: sbc }
    store m { sta_dil: a }
}
memory_mode! { direct_indirect_long_y, None;
    read m { ora_dily: ora, and_dily: and, eor_dily: eor, adc_dily: adc, lda_dily: lda, cmp_dily: cmp_a, sbc_dily: sbc }
    store m { sta_dily: a }
}
memory_mode! { absolute, None;
    read m { ora_abs: ora, and_abs: and, eor_abs: eor, adc_abs: adc, lda_abs: lda, cmp_abs: cmp_a, sbc_abs: sbc, bit_abs: bit }
    read ix { ldx_abs: ldx, ldy_abs: ldy, cpx_abs: cmp_x, cpy_abs: cmp_y }
    store m { sta_abs: a }
    store ix { stx_abs: x, sty_abs: y }
    zero stz_abs;
    modify { asl_abs: asl, lsr_abs: lsr, rol_abs: rol, ror_abs: ror, inc_abs: inc, dec_abs: dec }
    test { tsb_abs: tsb, trb_abs: trb }
}
memory_mode! { absolute_x, None;
    read m { ora_absx: ora, and_absx: and, eor_absx: eor, adc_absx: adc, lda_absx: lda, cmp_absx: cmp_a, sbc_absx: sbc, bit_absx: bit }
    read ix { ldy_absx: ldy }
    store m { sta_absx: a }
    zero stz_absx;
    modify { asl_absx: asl, lsr_absx: lsr, rol_absx: rol, ror_absx: ror, inc_absx: inc, dec_absx: dec }
}
memory_mode! { absolute_y, None;
    read m { ora_absy: ora, and_absy: and, eor_absy: eor, adc_absy: adc, lda_absy: lda, cmp_absy: cmp_a, sbc_absy: sbc }
    read ix { ldx_absy: ldx }
    store m { sta_absy: a }
}
memory_mode! { long, None;
    read m { ora_long: ora, and_long: and, eor_long: eor, adc_long: adc, lda_long: lda, cmp_long: cmp_a, sbc_long: sbc }
    store m { sta_long: a }
}
memory_mode! { long_x, None;
    read m { ora_longx: ora, and_longx: and, eor_longx: eor, adc_longx: adc, lda_longx: lda, cmp_longx: cmp_a, sbc_longx: sbc }
    store m { sta_longx: a }
}
memory_mode! { stack_relative, None;
    read m { ora_s: ora, and_s: and, eor_s: eor, adc_s: adc, lda_s: lda, cmp_s: cmp_a, sbc_s: sbc }
    store m { sta_s: a }
}
memory_mode! { stack_relative_indirect_y, None;
    read m { ora_dsy: ora, and_dsy: and, eor_dsy: eor, adc_dsy: adc, lda_dsy: lda, cmp_dsy: cmp_a, sbc_dsy: sbc }
    store m { sta_dsy: a }
}

/* Register operations on a fetched value ***********************************/

pub(super) fn ora(cpu: &mut Cpu, value: u16) {
    lda(cpu, cpu.a | value);
}

pub(super) fn and(cpu: &mut Cpu, value: u16) {
    lda(cpu, cpu.a & value);
}

pub(super) fn eor(cpu: &mut Cpu, value: u16) {
    lda(cpu, cpu.a ^ value);
}

// Loads, transfers and arithmetic share destination-width writeback and N/Z.
pub(super) fn lda(cpu: &mut Cpu, value: u16) {
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | value & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a = value;
        cpu.set_zn16(value);
    }
}

pub(super) fn ldx(cpu: &mut Cpu, value: u16) {
    if cpu.ix() {
        cpu.x = (cpu.x & 0xff00) | value & 0x00ff;
        cpu.set_zn8(cpu.x as u8);
    } else {
        cpu.x = value;
        cpu.set_zn16(value);
    }
}

pub(super) fn ldy(cpu: &mut Cpu, value: u16) {
    if cpu.ix() {
        cpu.y = (cpu.y & 0xff00) | value & 0x00ff;
        cpu.set_zn8(cpu.y as u8);
    } else {
        cpu.y = value;
        cpu.set_zn16(value);
    }
}

// Memory BIT copies N/V from the operand, not the masked result.
pub(super) fn bit_flags<W: Word + Clone>(a: W, value: W) -> (W::Flag, W::Flag, W::Flag) {
    let negative = value.high_bit();
    let overflow = value.clone().wrapping_shl(1).high_bit();
    (negative, overflow, (a & value).is_zero())
}

pub(super) fn bit(cpu: &mut Cpu, value: u16) {
    let (negative, overflow, zero) = if cpu.m() {
        bit_flags(cpu.a as u8, value as u8)
    } else {
        bit_flags(cpu.a, value)
    };
    cpu.set_overflow(overflow);
    set_zero(cpu, zero);
    cpu.p = (cpu.p & !NEGATIVE) | if negative { NEGATIVE } else { 0 };
}

pub(super) fn compare(cpu: &mut Cpu, register: u16, value: u16, narrow: bool) {
    if narrow {
        let (diff, borrow) = (register as u8).overflowing_sub(value as u8);
        cpu.set_carry(!borrow);
        cpu.set_zn8(diff);
    } else {
        let (diff, borrow) = register.overflowing_sub(value);
        cpu.set_carry(!borrow);
        cpu.set_zn16(diff);
    }
}

pub(super) fn cmp_a(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.a, value, cpu.m());
}

pub(super) fn cmp_x(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.x, value, cpu.ix());
}

pub(super) fn cmp_y(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.y, value, cpu.ix());
}

pub(super) fn adc(cpu: &mut Cpu, value: u16) {
    if cpu.p & DECIMAL != 0 {
        decimal(cpu, value, false);
    } else {
        binary(cpu, value);
    }
}

pub(super) fn sbc(cpu: &mut Cpu, value: u16) {
    // A - value - !C = A + !value + C; carry out means no borrow.
    if cpu.p & DECIMAL != 0 {
        decimal(cpu, !value, true);
    } else {
        binary(cpu, !value);
    }
}

fn binary(cpu: &mut Cpu, rhs: u16) {
    let (result, carry, overflow) = if cpu.m() {
        let sum = (cpu.a as u8).add_flags(rhs as u8, cpu.carry(), 0);
        (u16::from(sum.value), sum.carry, sum.overflow)
    } else {
        let sum = cpu.a.add_flags(rhs, cpu.carry(), 0);
        (sum.value, sum.carry, sum.overflow)
    };
    cpu.set_carry(carry);
    cpu.set_overflow(overflow);
    lda(cpu, result);
}

#[cold]
fn decimal(cpu: &mut Cpu, rhs: u16, subtract: bool) {
    let top = if cpu.m() { 4 } else { 12 };
    let mut result = 0;
    let mut carry = cpu.carry();
    for shift in (0..=top).step_by(4) {
        let a = (cpu.a >> shift) & 0xf;
        let b = (rhs >> shift) & 0xf;
        let sum = a + b + u16::from(carry);
        // V samples the unadjusted top digit, including earlier decimal carries.
        if shift == top {
            cpu.set_overflow(!(a ^ b) & (a ^ sum) & 8 != 0);
        }
        // Only one carry propagates, even for non-BCD input digits.
        carry = if subtract { sum >= 16 } else { sum >= 10 };
        let digit = if subtract && !carry {
            sum.wrapping_sub(6)
        } else if !subtract && carry {
            sum + 6
        } else {
            sum
        };
        result |= (digit & 0xf) << shift;
    }
    cpu.set_carry(carry);
    lda(cpu, result);
}

/* Read-modify-write operations ******************************************** */

pub(super) fn asl(cpu: &mut Cpu, value: u16) -> u16 {
    if cpu.m() {
        let byte = value as u8;
        cpu.set_carry(byte.high_bit());
        u16::from(byte << 1)
    } else {
        cpu.set_carry(value.high_bit());
        value << 1
    }
}

pub(super) fn lsr(cpu: &mut Cpu, value: u16) -> u16 {
    cpu.set_carry(value & 1 != 0);
    value >> 1
}

pub(super) fn rol(cpu: &mut Cpu, value: u16) -> u16 {
    let carry_in = cpu.carry();
    asl(cpu, value) | u16::from(carry_in)
}

pub(super) fn ror(cpu: &mut Cpu, value: u16) -> u16 {
    let carry_in = u16::from(cpu.carry()) << if cpu.m() { 7 } else { 15 };
    lsr(cpu, value) | carry_in
}

pub(super) fn inc(_cpu: &mut Cpu, value: u16) -> u16 {
    value.wrapping_add(1)
}

pub(super) fn dec(_cpu: &mut Cpu, value: u16) -> u16 {
    value.wrapping_sub(1)
}

/// Apply a read-modify-write operation to the accumulator.
pub(super) fn acc_shift(cpu: &mut Cpu, sys: &mut System, op: ModifyOp) {
    let value = if cpu.m() { cpu.a & 0x00ff } else { cpu.a };
    let result = op(cpu, value);
    sys.tick(6);
    lda(cpu, result);
}

/// Increment or decrement the accumulator by `delta` (1 or -1).
pub(super) fn acc_step(cpu: &mut Cpu, sys: &mut System, delta: i16) {
    sys.tick(6);
    lda(cpu, cpu.a.wrapping_add_signed(delta));
}

/// Apply the immediate BIT test (Z only).
pub(super) fn bit_immediate(cpu: &mut Cpu, value: u16) {
    set_zero(
        cpu,
        value & cpu.a & if cpu.m() { 0x00ff } else { 0xffff } == 0,
    );
}
