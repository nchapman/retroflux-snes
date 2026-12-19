//! Column-opcode instruction implementations: the read, read-modify-write
//! and store families that share the addressing modes (ORA, AND, EOR, ADC,
//! LDA, CMP, SBC, STA, STX, STY, STZ, ASL, LSR, ROL, ROR, INC, DEC, TSB,
//! TRB, BIT, CPX, CPY).
//!
//! Each instruction mirrors the bus cycle sequence of the 5A22: operand
//! fetches, dummy cycles and the operand access are charged to the
//! scheduler in the order the hardware performs them.

use super::addr::{self};
use super::{Access, Cpu, DECIMAL, ZERO};
use crate::bus::Wrap;
use crate::system::System;

pub(super) type AddrFn = fn(&mut Cpu, &mut System, Access) -> u32;
pub(super) type ReadOp = fn(&mut Cpu, u16);
pub(super) type ModifyOp = fn(&mut Cpu, u16) -> u16;

/// True when a memory operand spans two bytes for this instruction:
/// accumulator-column opcodes follow the M flag, index-register opcodes
/// (LDX, LDY, CPX, CPY, STX, STY) the X flag.
fn wide(cpu: &Cpu, index: bool) -> bool {
    if index { !cpu.ix() } else { !cpu.m() }
}

fn read_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap, index: bool, op: ReadOp) {
    let address = resolve(cpu, sys, Access::Read);
    if !wide(cpu, index) {
        let value = sys.read(address);
        sys.open_bus = value;
        op(cpu, u16::from(value));
    } else {
        let value = sys.read_word(address, wrap);
        sys.open_bus = (value >> 8) as u8;
        op(cpu, value);
    }
}

fn modify_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap, op: ModifyOp) {
    let address = resolve(cpu, sys, Access::Modify);
    if cpu.m() {
        let value = sys.read(address);
        let result = op(cpu, u16::from(value)) as u8;
        sys.tick(6);
        sys.write(result, address);
        sys.open_bus = result;
        cpu.set_zn8(result);
    } else {
        let value = sys.read_word(address, wrap);
        let result = op(cpu, value);
        sys.tick(6);
        sys.write_word_high_first(result, address, wrap);
        sys.open_bus = result as u8;
        cpu.set_zn16(result);
    }
}

fn write_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap, index: bool, value: u16) {
    let address = resolve(cpu, sys, Access::Write);
    if !wide(cpu, index) {
        sys.write(value as u8, address);
        sys.open_bus = value as u8;
    } else {
        // Register stores write the low byte before the high byte.
        sys.write_word(value, address, wrap);
        sys.open_bus = (value >> 8) as u8;
    }
}

fn stz_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap) {
    let address = resolve(cpu, sys, Access::Write);
    if cpu.m() {
        sys.write(0, address);
    } else {
        sys.write_word(0, address, wrap);
    }
    sys.open_bus = 0;
}

/// Test-and-set: Z from `value & A`, then store `value | A`.
fn tsb_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap) {
    let address = resolve(cpu, sys, Access::Modify);
    let mask = if cpu.m() {
        u16::from(cpu.a as u8)
    } else {
        cpu.a
    };
    let value = read_operand(cpu, sys, address, wrap);
    set_zero(cpu, value & mask == 0);
    let result = value | mask;
    sys.tick(6);
    write_result(cpu, sys, result, address, wrap);
}

/// Test-and-reset: Z from `value & A`, then store `value & !A`.
fn trb_op(cpu: &mut Cpu, sys: &mut System, resolve: AddrFn, wrap: Wrap) {
    let address = resolve(cpu, sys, Access::Modify);
    let mask = if cpu.m() {
        u16::from(cpu.a as u8)
    } else {
        cpu.a
    };
    let value = read_operand(cpu, sys, address, wrap);
    set_zero(cpu, value & mask == 0);
    let result = value & !mask;
    sys.tick(6);
    write_result(cpu, sys, result, address, wrap);
}

fn read_operand(cpu: &Cpu, sys: &mut System, address: u32, wrap: Wrap) -> u16 {
    if cpu.m() {
        u16::from(sys.read(address))
    } else {
        sys.read_word(address, wrap)
    }
}

fn write_result(cpu: &Cpu, sys: &mut System, result: u16, address: u32, wrap: Wrap) {
    if cpu.m() {
        sys.write(result as u8, address);
    } else {
        sys.write_word_high_first(result, address, wrap);
    }
    sys.open_bus = result as u8;
}

fn set_zero(cpu: &mut Cpu, value: bool) {
    cpu.p = (cpu.p & !ZERO) | if value { ZERO } else { 0 };
}

macro_rules! read_ops {
    ($($name:ident = ($resolve:path, $wrap:expr, $index:expr, $op:ident);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { read_op(cpu, sys, $resolve, $wrap, $index, $op) })*
    };
}

macro_rules! modify_ops {
    ($($name:ident = ($resolve:path, $wrap:expr, $op:ident);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { modify_op(cpu, sys, $resolve, $wrap, $op) })*
    };
}

macro_rules! write_ops {
    ($($name:ident = ($resolve:path, $wrap:expr, $index:expr, $value:ident);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { write_op(cpu, sys, $resolve, $wrap, $index, cpu.$value) })*
    };
}

macro_rules! stz_ops {
    ($($name:ident = ($resolve:path, $wrap:expr);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { stz_op(cpu, sys, $resolve, $wrap) })*
    };
}

macro_rules! tsb_ops {
    ($($name:ident = ($resolve:path, $wrap:expr);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { tsb_op(cpu, sys, $resolve, $wrap) })*
    };
}

macro_rules! trb_ops {
    ($($name:ident = ($resolve:path, $wrap:expr);)*) => {
        $(pub(super) fn $name(cpu: &mut Cpu, sys: &mut System) { trb_op(cpu, sys, $resolve, $wrap) })*
    };
}

use Wrap::{Bank as B, None as N};

// ORA
read_ops! {
    ora_dix = (addr::direct_indexed_indirect, N, false, ora);
    ora_dsy = (addr::stack_relative_indirect_y, N, false, ora);
    ora_s = (addr::stack_relative, N, false, ora);
    ora_d = (addr::direct, B, false, ora);
    ora_diy = (addr::direct_indirect_y, N, false, ora);
    ora_di = (addr::direct_indirect, N, false, ora);
    ora_dil = (addr::direct_indirect_long, N, false, ora);
    ora_dx = (addr::direct_x, B, false, ora);
    ora_dily = (addr::direct_indirect_long_y, N, false, ora);
    ora_abs = (addr::absolute, N, false, ora);
    ora_absy = (addr::absolute_y, N, false, ora);
    ora_absx = (addr::absolute_x, N, false, ora);
    ora_long = (addr::long, N, false, ora);
    ora_longx = (addr::long_x, N, false, ora);
}
// AND
read_ops! {
    and_dix = (addr::direct_indexed_indirect, N, false, and);
    and_dsy = (addr::stack_relative_indirect_y, N, false, and);
    and_s = (addr::stack_relative, N, false, and);
    and_d = (addr::direct, B, false, and);
    and_diy = (addr::direct_indirect_y, N, false, and);
    and_di = (addr::direct_indirect, N, false, and);
    and_dil = (addr::direct_indirect_long, N, false, and);
    and_dx = (addr::direct_x, B, false, and);
    and_dily = (addr::direct_indirect_long_y, N, false, and);
    and_abs = (addr::absolute, N, false, and);
    and_absy = (addr::absolute_y, N, false, and);
    and_absx = (addr::absolute_x, N, false, and);
    and_long = (addr::long, N, false, and);
    and_longx = (addr::long_x, N, false, and);
}
// EOR
read_ops! {
    eor_dix = (addr::direct_indexed_indirect, N, false, eor);
    eor_dsy = (addr::stack_relative_indirect_y, N, false, eor);
    eor_s = (addr::stack_relative, N, false, eor);
    eor_d = (addr::direct, B, false, eor);
    eor_diy = (addr::direct_indirect_y, N, false, eor);
    eor_di = (addr::direct_indirect, N, false, eor);
    eor_dil = (addr::direct_indirect_long, N, false, eor);
    eor_dx = (addr::direct_x, B, false, eor);
    eor_dily = (addr::direct_indirect_long_y, N, false, eor);
    eor_abs = (addr::absolute, N, false, eor);
    eor_absy = (addr::absolute_y, N, false, eor);
    eor_absx = (addr::absolute_x, N, false, eor);
    eor_long = (addr::long, N, false, eor);
    eor_longx = (addr::long_x, N, false, eor);
}
// ADC
read_ops! {
    adc_dix = (addr::direct_indexed_indirect, N, false, adc);
    adc_dsy = (addr::stack_relative_indirect_y, N, false, adc);
    adc_s = (addr::stack_relative, N, false, adc);
    adc_d = (addr::direct, B, false, adc);
    adc_diy = (addr::direct_indirect_y, N, false, adc);
    adc_di = (addr::direct_indirect, N, false, adc);
    adc_dil = (addr::direct_indirect_long, N, false, adc);
    adc_dx = (addr::direct_x, B, false, adc);
    adc_dily = (addr::direct_indirect_long_y, N, false, adc);
    adc_abs = (addr::absolute, N, false, adc);
    adc_absy = (addr::absolute_y, N, false, adc);
    adc_absx = (addr::absolute_x, N, false, adc);
    adc_long = (addr::long, N, false, adc);
    adc_longx = (addr::long_x, N, false, adc);
}
// LDA
read_ops! {
    lda_dix = (addr::direct_indexed_indirect, N, false, lda);
    lda_dsy = (addr::stack_relative_indirect_y, N, false, lda);
    lda_s = (addr::stack_relative, N, false, lda);
    lda_d = (addr::direct, B, false, lda);
    lda_diy = (addr::direct_indirect_y, N, false, lda);
    lda_di = (addr::direct_indirect, N, false, lda);
    lda_dil = (addr::direct_indirect_long, N, false, lda);
    lda_dx = (addr::direct_x, B, false, lda);
    lda_dily = (addr::direct_indirect_long_y, N, false, lda);
    lda_abs = (addr::absolute, N, false, lda);
    lda_absy = (addr::absolute_y, N, false, lda);
    lda_absx = (addr::absolute_x, N, false, lda);
    lda_long = (addr::long, N, false, lda);
    lda_longx = (addr::long_x, N, false, lda);
}
// CMP
read_ops! {
    cmp_dix = (addr::direct_indexed_indirect, N, false, cmp_a);
    cmp_dsy = (addr::stack_relative_indirect_y, N, false, cmp_a);
    cmp_s = (addr::stack_relative, N, false, cmp_a);
    cmp_d = (addr::direct, B, false, cmp_a);
    cmp_diy = (addr::direct_indirect_y, N, false, cmp_a);
    cmp_di = (addr::direct_indirect, N, false, cmp_a);
    cmp_dil = (addr::direct_indirect_long, N, false, cmp_a);
    cmp_dx = (addr::direct_x, B, false, cmp_a);
    cmp_dily = (addr::direct_indirect_long_y, N, false, cmp_a);
    cmp_abs = (addr::absolute, N, false, cmp_a);
    cmp_absy = (addr::absolute_y, N, false, cmp_a);
    cmp_absx = (addr::absolute_x, N, false, cmp_a);
    cmp_long = (addr::long, N, false, cmp_a);
    cmp_longx = (addr::long_x, N, false, cmp_a);
}
// SBC
read_ops! {
    sbc_dix = (addr::direct_indexed_indirect, N, false, sbc);
    sbc_dsy = (addr::stack_relative_indirect_y, N, false, sbc);
    sbc_s = (addr::stack_relative, N, false, sbc);
    sbc_d = (addr::direct, B, false, sbc);
    sbc_diy = (addr::direct_indirect_y, N, false, sbc);
    sbc_di = (addr::direct_indirect, N, false, sbc);
    sbc_dil = (addr::direct_indirect_long, N, false, sbc);
    sbc_dx = (addr::direct_x, B, false, sbc);
    sbc_dily = (addr::direct_indirect_long_y, N, false, sbc);
    sbc_abs = (addr::absolute, N, false, sbc);
    sbc_absy = (addr::absolute_y, N, false, sbc);
    sbc_absx = (addr::absolute_x, N, false, sbc);
    sbc_long = (addr::long, N, false, sbc);
    sbc_longx = (addr::long_x, N, false, sbc);
}
// STA
write_ops! {
    sta_dix = (addr::direct_indexed_indirect, N, false, a);
    sta_dsy = (addr::stack_relative_indirect_y, N, false, a);
    sta_s = (addr::stack_relative, N, false, a);
    sta_d = (addr::direct, B, false, a);
    sta_diy = (addr::direct_indirect_y, N, false, a);
    sta_di = (addr::direct_indirect, N, false, a);
    sta_dil = (addr::direct_indirect_long, N, false, a);
    sta_dx = (addr::direct_x, B, false, a);
    sta_dily = (addr::direct_indirect_long_y, N, false, a);
    sta_abs = (addr::absolute, N, false, a);
    sta_absy = (addr::absolute_y, N, false, a);
    sta_absx = (addr::absolute_x, N, false, a);
    sta_long = (addr::long, N, false, a);
    sta_longx = (addr::long_x, N, false, a);
}
// STX / STY
write_ops! {
    stx_d = (addr::direct, B, true, x);
    stx_dy = (addr::direct_y, B, true, x);
    stx_abs = (addr::absolute, N, true, x);
    sty_d = (addr::direct, B, true, y);
    sty_dx = (addr::direct_x, B, true, y);
    sty_abs = (addr::absolute, N, true, y);
}
// STZ
stz_ops! {
    stz_d = (addr::direct, B);
    stz_dx = (addr::direct_x, B);
    stz_abs = (addr::absolute, N);
    stz_absx = (addr::absolute_x, N);
}
// ASL / LSR / ROL / ROR / INC / DEC
modify_ops! {
    asl_d = (addr::direct, B, asl);
    asl_dx = (addr::direct_x, B, asl);
    asl_abs = (addr::absolute, N, asl);
    asl_absx = (addr::absolute_x, N, asl);
    lsr_d = (addr::direct, B, lsr);
    lsr_dx = (addr::direct_x, B, lsr);
    lsr_abs = (addr::absolute, N, lsr);
    lsr_absx = (addr::absolute_x, N, lsr);
    rol_d = (addr::direct, B, rol);
    rol_dx = (addr::direct_x, B, rol);
    rol_abs = (addr::absolute, N, rol);
    rol_absx = (addr::absolute_x, N, rol);
    ror_d = (addr::direct, B, ror);
    ror_dx = (addr::direct_x, B, ror);
    ror_abs = (addr::absolute, N, ror);
    ror_absx = (addr::absolute_x, N, ror);
    inc_d = (addr::direct, B, inc);
    inc_dx = (addr::direct_x, B, inc);
    inc_abs = (addr::absolute, N, inc);
    inc_absx = (addr::absolute_x, N, inc);
    dec_d = (addr::direct, B, dec);
    dec_dx = (addr::direct_x, B, dec);
    dec_abs = (addr::absolute, N, dec);
    dec_absx = (addr::absolute_x, N, dec);
}
tsb_ops! {
    tsb_d = (addr::direct, B);
    tsb_abs = (addr::absolute, N);
}
trb_ops! {
    trb_d = (addr::direct, B);
    trb_abs = (addr::absolute, N);
}
// BIT (memory forms only; the immediate form lives in ops_implied).
read_ops! {
    bit_d = (addr::direct, B, false, bit);
    bit_dx = (addr::direct_x, B, false, bit);
    bit_abs = (addr::absolute, N, false, bit);
    bit_absx = (addr::absolute_x, N, false, bit);
}
// LDX / LDY / CPX / CPY (index-width reads).
read_ops! {
    ldx_d = (addr::direct, B, true, ldx);
    ldx_dy = (addr::direct_y, B, true, ldx);
    ldx_abs = (addr::absolute, N, true, ldx);
    ldx_absy = (addr::absolute_y, N, true, ldx);
    ldy_d = (addr::direct, B, true, ldy);
    ldy_dx = (addr::direct_x, B, true, ldy);
    ldy_abs = (addr::absolute, N, true, ldy);
    ldy_absx = (addr::absolute_x, N, true, ldy);
    cpx_d = (addr::direct, B, true, cmp_x);
    cpx_abs = (addr::absolute, N, true, cmp_x);
    cpy_d = (addr::direct, B, true, cmp_y);
    cpy_abs = (addr::absolute, N, true, cmp_y);
}

/* Register operations on a fetched value ***********************************/

pub(super) fn ora(cpu: &mut Cpu, value: u16) {
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | (cpu.a | value) & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a |= value;
        cpu.set_zn16(cpu.a);
    }
}

pub(super) fn and(cpu: &mut Cpu, value: u16) {
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | cpu.a & value & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a &= value;
        cpu.set_zn16(cpu.a);
    }
}

pub(super) fn eor(cpu: &mut Cpu, value: u16) {
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | (cpu.a ^ value) & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a ^= value;
        cpu.set_zn16(cpu.a);
    }
}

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

fn bit(cpu: &mut Cpu, value: u16) {
    if cpu.m() {
        let v = value as u8;
        cpu.set_overflow(v & 0x40 != 0);
        set_zero(cpu, v & cpu.a as u8 == 0);
        cpu.p = cpu.p & !0x80 | v & 0x80;
    } else {
        cpu.set_overflow(value & 0x4000 != 0);
        set_zero(cpu, value & cpu.a == 0);
        cpu.p = cpu.p & !0x80 | (value >> 8) as u8 & 0x80;
    }
}

fn compare(cpu: &mut Cpu, register: u16, value: u16, wide: bool) {
    let masked = if wide { register } else { register & 0x00ff };
    let diff = i32::from(masked) - i32::from(value);
    cpu.set_carry(diff >= 0);
    if wide {
        cpu.set_zn16(diff as u16)
    } else {
        cpu.set_zn8(diff as u8)
    }
}

pub(super) fn cmp_a(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.a, value, !cpu.m());
}

pub(super) fn cmp_x(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.x, value, !cpu.ix());
}

pub(super) fn cmp_y(cpu: &mut Cpu, value: u16) {
    compare(cpu, cpu.y, value, !cpu.ix());
}

pub(super) fn adc(cpu: &mut Cpu, value: u16) {
    if cpu.p & DECIMAL != 0 {
        if cpu.m() {
            adc_decimal8(cpu, value as u8)
        } else {
            adc_decimal16(cpu, value)
        }
        return;
    }
    let mask = sign_mask(cpu);
    let limit = mask << 1;
    let a = cpu.a & (limit - 1) as u16;
    let sum = u32::from(a) + u32::from(value) + u32::from(cpu.carry());
    cpu.set_carry(sum >= limit);
    cpu.set_overflow(!(a ^ value) & (value ^ sum as u16) & mask as u16 != 0);
    store_result(cpu, sum as u16 & (limit - 1) as u16);
}

pub(super) fn sbc(cpu: &mut Cpu, value: u16) {
    if cpu.p & DECIMAL != 0 {
        if cpu.m() {
            sbc_decimal8(cpu, value as u8)
        } else {
            sbc_decimal16(cpu, value)
        }
        return;
    }
    let mask = sign_mask(cpu);
    let limit = mask << 1;
    let a = cpu.a & (limit - 1) as u16;
    let diff = i32::from(a) - i32::from(value) + i32::from(cpu.carry()) - 1;
    cpu.set_carry(diff >= 0);
    cpu.set_overflow((a ^ value) & (a ^ diff as u16) & mask as u16 != 0);
    store_result(cpu, diff as u16 & (limit - 1) as u16);
}

/// Store an arithmetic result into A honouring the memory select flag.
fn store_result(cpu: &mut Cpu, result: u16) {
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | result & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a = result;
        cpu.set_zn16(result);
    }
}

#[cold]
fn adc_decimal8(cpu: &mut Cpu, v: u8) {
    let a = cpu.a as u8;
    let mut r = u32::from(a & 0x0f) + u32::from(v & 0x0f) + u32::from(cpu.carry());
    if r > 9 {
        r += 6;
    }
    let c = u32::from(r > 0x0f);
    r = u32::from(a & 0xf0) + u32::from(v & 0xf0) + (r & 0x0f) + c * 0x10;
    cpu.set_overflow((a & 0x80) == (v & 0x80) && (a & 0x80) != (r as u8 & 0x80));
    if r > 0x9f {
        r += 0x60;
    }
    cpu.set_carry(r > 0xff);
    store_result(cpu, (r & 0xff) as u16);
}

#[cold]
fn adc_decimal16(cpu: &mut Cpu, v: u16) {
    let a = cpu.a;
    let mut r = u32::from(a & 0x000f) + u32::from(v & 0x000f) + u32::from(cpu.carry());
    if r > 0x0009 {
        r += 0x0006;
    }
    let mut c = u32::from(r > 0x000f);
    r = u32::from(a & 0x00f0) + u32::from(v & 0x00f0) + (r & 0x000f) + c * 0x10;
    if r > 0x009f {
        r += 0x0060;
    }
    c = u32::from(r > 0x00ff);
    r = u32::from(a & 0x0f00) + u32::from(v & 0x0f00) + (r & 0x00ff) + c * 0x100;
    if r > 0x09ff {
        r += 0x0600;
    }
    c = u32::from(r > 0x0fff);
    r = u32::from(a & 0xf000) + u32::from(v & 0xf000) + (r & 0x0fff) + c * 0x1000;
    cpu.set_overflow((a & 0x8000) == (v & 0x8000) && u32::from(a & 0x8000) != r & 0x8000);
    if r > 0x9fff {
        r += 0x6000;
    }
    cpu.set_carry(r > 0xffff);
    store_result(cpu, r as u16);
}

#[cold]
fn sbc_decimal8(cpu: &mut Cpu, v: u8) {
    let a = cpu.a as u8;
    let v = !v;
    let mut r = i32::from(a & 0x0f) + i32::from(v & 0x0f) + i32::from(cpu.carry());
    if r < 0x10 {
        r -= 6;
    }
    let c = i32::from(r > 0x0f);
    r = i32::from(a & 0xf0) + i32::from(v & 0xf0) + (r & 0x0f) + c * 0x10;
    cpu.set_overflow((a & 0x80) == (v & 0x80) && (a & 0x80) != (r as u8 & 0x80));
    if r < 0x100 {
        r -= 0x60;
    }
    cpu.set_carry(r > 0xff);
    store_result(cpu, r as u16 & 0x00ff);
}

#[cold]
fn sbc_decimal16(cpu: &mut Cpu, v: u16) {
    let a = cpu.a;
    let v = !v;
    let mut r = i32::from(a & 0x000f) + i32::from(v & 0x000f) + i32::from(cpu.carry());
    if r < 0x10 {
        r -= 0x6;
    }
    let mut c = i32::from(r > 0x0f);
    r = i32::from(a & 0x00f0) + i32::from(v & 0x00f0) + (r & 0x000f) + c * 0x10;
    if r < 0x100 {
        r -= 0x60;
    }
    c = i32::from(r > 0xff);
    r = i32::from(a & 0x0f00) + i32::from(v & 0x0f00) + (r & 0x00ff) + c * 0x100;
    if r < 0x1000 {
        r -= 0x600;
    }
    c = i32::from(r > 0xfff);
    r = i32::from(a & 0xf000) + i32::from(v & 0xf000) + (r & 0x0fff) + c * 0x1000;
    cpu.set_overflow((a ^ v) & 0x8000 == 0 && (a ^ r as u16) & 0x8000 != 0);
    if r < 0x10000 {
        r -= 0x6000;
    }
    cpu.set_carry(r > 0xffff);
    store_result(cpu, r as u16);
}

/* Read-modify-write operations ******************************************** */

/// Bit mask of the sign bit for the current memory width.
fn sign_mask(cpu: &Cpu) -> u32 {
    if cpu.m() { 0x0080 } else { 0x8000 }
}

pub(super) fn asl(cpu: &mut Cpu, value: u16) -> u16 {
    let sign = sign_mask(cpu);
    cpu.set_carry(u32::from(value) & sign != 0);
    ((u32::from(value) << 1) & ((sign << 1) - 1)) as u16
}

pub(super) fn lsr(cpu: &mut Cpu, value: u16) -> u16 {
    cpu.set_carry(value & 1 != 0);
    value >> 1
}

pub(super) fn rol(cpu: &mut Cpu, value: u16) -> u16 {
    let sign = sign_mask(cpu);
    let carry_in = cpu.carry();
    cpu.set_carry(u32::from(value) & sign != 0);
    (((u32::from(value) << 1) & ((sign << 1) - 1)) | u32::from(carry_in)) as u16
}

pub(super) fn ror(cpu: &mut Cpu, value: u16) -> u16 {
    let sign = sign_mask(cpu);
    let carry_in = cpu.carry();
    cpu.set_carry(value & 1 != 0);
    ((u32::from(value) >> 1) | (u32::from(carry_in) * sign)) as u16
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
    if cpu.m() {
        cpu.a = (cpu.a & 0xff00) | result & 0x00ff;
        cpu.set_zn8(cpu.a as u8);
    } else {
        cpu.a = result;
        cpu.set_zn16(result);
    }
}

/// Increment or decrement the accumulator by `delta` (1 or -1).
pub(super) fn acc_step(cpu: &mut Cpu, sys: &mut System, delta: i16) {
    sys.tick(6);
    if cpu.m() {
        let result = (cpu.a as u8).wrapping_add(delta as u8);
        cpu.a = (cpu.a & 0xff00) | u16::from(result);
        cpu.set_zn8(result);
    } else {
        cpu.a = cpu.a.wrapping_add(delta as u16);
        cpu.set_zn16(cpu.a);
    }
}

/// Apply the immediate BIT test (Z only).
pub(super) fn bit_immediate(cpu: &mut Cpu, value: u16) {
    set_zero(
        cpu,
        value & cpu.a & if cpu.m() { 0x00ff } else { 0xffff } == 0,
    );
}
