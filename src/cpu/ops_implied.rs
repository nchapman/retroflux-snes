//! Immediate, accumulator, implied, stack, branch, jump, trap and block
//! move instructions: every opcode that is not a column read/store form.
//!
//! Eight-bit register operations only touch the low byte, leaving the
//! high byte intact as the 65C816 does.

use super::addr::{self};
use super::ops::{
    acc_shift, acc_step, adc, and, asl, bit_immediate, cmp_a, cmp_x, cmp_y, eor, lda, ldx, ldy,
    lsr, ora, rol, ror, sbc,
};
use super::{Access, Cpu, DECIMAL, INDEX, IRQ_CLEAR, IRQ_DISABLE, IRQ_SET, MEMORY, ZERO};
use crate::bus::Wrap;
use crate::system::System;

/// Fetch an immediate operand at the memory width.
#[inline(always)]
fn imm(cpu: &mut Cpu, sys: &mut System) -> u16 {
    if cpu.m() {
        u16::from(addr::immediate8(cpu, sys, Access::Read))
    } else {
        addr::immediate16(cpu, sys, Access::Read)
    }
}

/// Fetch an immediate operand at the index width.
#[inline(always)]
fn imm_index(cpu: &mut Cpu, sys: &mut System) -> u16 {
    if cpu.ix() {
        u16::from(addr::immediate8(cpu, sys, Access::Read))
    } else {
        addr::immediate16(cpu, sys, Access::Read)
    }
}

pub(super) fn ora_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    ora(cpu, v);
}
pub(super) fn and_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    and(cpu, v);
}
pub(super) fn eor_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    eor(cpu, v);
}
pub(super) fn adc_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    adc(cpu, v);
}
pub(super) fn sbc_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    sbc(cpu, v);
}
pub(super) fn cmp_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    cmp_a(cpu, v);
}
pub(super) fn lda_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    lda(cpu, v);
}
pub(super) fn bit_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm(cpu, sys);
    bit_immediate(cpu, v);
}
pub(super) fn ldx_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm_index(cpu, sys);
    ldx(cpu, v);
}
pub(super) fn ldy_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm_index(cpu, sys);
    ldy(cpu, v);
}
pub(super) fn cpx_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm_index(cpu, sys);
    cmp_x(cpu, v);
}
pub(super) fn cpy_imm(cpu: &mut Cpu, sys: &mut System) {
    let v = imm_index(cpu, sys);
    cmp_y(cpu, v);
}

/* Accumulator shifts and steps ********************************************/

pub(super) fn asl_a(cpu: &mut Cpu, sys: &mut System) {
    acc_shift(cpu, sys, asl)
}
pub(super) fn lsr_a(cpu: &mut Cpu, sys: &mut System) {
    acc_shift(cpu, sys, lsr)
}
pub(super) fn rol_a(cpu: &mut Cpu, sys: &mut System) {
    acc_shift(cpu, sys, rol)
}
pub(super) fn ror_a(cpu: &mut Cpu, sys: &mut System) {
    acc_shift(cpu, sys, ror)
}
pub(super) fn inc_a(cpu: &mut Cpu, sys: &mut System) {
    acc_step(cpu, sys, 1)
}
pub(super) fn dec_a(cpu: &mut Cpu, sys: &mut System) {
    acc_step(cpu, sys, -1)
}

fn index_step(cpu: &mut Cpu, sys: &mut System, delta: i16, use_y: bool) {
    sys.tick(6);
    if !cpu.ix() {
        let value = if use_y { cpu.y } else { cpu.x }.wrapping_add(delta as u16);
        if use_y {
            cpu.y = value;
        } else {
            cpu.x = value;
        }
        cpu.set_zn16(value);
        return;
    }
    let value = (if use_y { cpu.y as u8 } else { cpu.x as u8 }).wrapping_add(delta as u8);
    if use_y {
        cpu.y = (cpu.y & 0xff00) | u16::from(value);
    } else {
        cpu.x = (cpu.x & 0xff00) | u16::from(value);
    }
    cpu.set_zn8(value);
}

pub(super) fn inx(cpu: &mut Cpu, sys: &mut System) {
    index_step(cpu, sys, 1, false)
}
pub(super) fn dex(cpu: &mut Cpu, sys: &mut System) {
    index_step(cpu, sys, -1, false)
}
pub(super) fn iny(cpu: &mut Cpu, sys: &mut System) {
    index_step(cpu, sys, 1, true)
}
pub(super) fn dey(cpu: &mut Cpu, sys: &mut System) {
    index_step(cpu, sys, -1, true)
}

/* Implied *****************************************************************/

pub(super) fn nop(cpu: &mut Cpu, sys: &mut System) {
    let _ = cpu;
    sys.tick(6);
}

pub(super) fn wdm(cpu: &mut Cpu, sys: &mut System) {
    let at = u32::from(cpu.pb) << 16 | u32::from(cpu.pc);
    sys.read_instruction_word(at, Wrap::None);
    cpu.pc = cpu.pc.wrapping_add(1);
}

/* Transfers ***************************************************************/

fn transfer_low(cpu: &mut Cpu, value: u8) {
    cpu.a = (cpu.a & 0xff00) | u16::from(value);
    cpu.set_zn8(value);
}

/// Copy `src` into A honouring the memory width.
pub(super) fn to_a(cpu: &mut Cpu, src: u16) {
    if cpu.m() {
        transfer_low(cpu, src as u8)
    } else {
        cpu.a = src;
        cpu.set_zn16(src)
    }
}

/// Copy `src` into X honouring the index width.
pub(super) fn to_x(cpu: &mut Cpu, src: u16) {
    if cpu.ix() {
        cpu.x = (cpu.x & 0xff00) | src & 0x00ff;
        cpu.set_zn8(cpu.x as u8)
    } else {
        cpu.x = src;
        cpu.set_zn16(src)
    }
}

/// Copy `src` into Y honouring the index width.
pub(super) fn to_y(cpu: &mut Cpu, src: u16) {
    if cpu.ix() {
        cpu.y = (cpu.y & 0xff00) | src & 0x00ff;
        cpu.set_zn8(cpu.y as u8)
    } else {
        cpu.y = src;
        cpu.set_zn16(src)
    }
}

pub(super) fn tax(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_x(cpu, cpu.a)
}
pub(super) fn tay(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_y(cpu, cpu.a)
}
pub(super) fn txa(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_a(cpu, cpu.x)
}
pub(super) fn tya(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_a(cpu, cpu.y)
}
pub(super) fn tsx(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_x(cpu, cpu.sp)
}
pub(super) fn txy(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_y(cpu, cpu.x)
}
pub(super) fn tyx(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    to_x(cpu, cpu.y)
}
pub(super) fn tcd(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.dp = cpu.a;
    cpu.set_zn16(cpu.dp)
}
pub(super) fn tdc(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.a = cpu.dp;
    cpu.set_zn16(cpu.a)
}

pub(super) fn txs(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.sp = cpu.x;
    if cpu.e {
        cpu.sp = (cpu.sp & 0x00ff) | 0x0100;
    }
}

pub(super) fn tcs(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.sp = cpu.a;
    if cpu.e {
        cpu.sp = (cpu.sp & 0x00ff) | 0x0100;
    }
}

/// TSC copies the full 16-bit stack pointer into the accumulator and
/// sets N and Z from that value, whatever the memory width.
pub(super) fn tsc(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.a = cpu.sp;
    cpu.set_zn16(cpu.a);
}

/* Status flags ************************************************************/

pub(super) fn clc(cpu: &mut Cpu, sys: &mut System) {
    cpu.set_carry(false);
    sys.tick(6)
}
pub(super) fn sec(cpu: &mut Cpu, sys: &mut System) {
    cpu.set_carry(true);
    sys.tick(6)
}
pub(super) fn cli(cpu: &mut Cpu, sys: &mut System) {
    let _ = cpu;
    sys.tick(6);
    sys.cpu_irq_changing |= IRQ_CLEAR;
}
pub(super) fn sei(cpu: &mut Cpu, sys: &mut System) {
    let _ = cpu;
    sys.tick(6);
    sys.cpu_irq_changing |= IRQ_SET;
}
pub(super) fn clv(cpu: &mut Cpu, sys: &mut System) {
    cpu.set_overflow(false);
    sys.tick(6)
}
pub(super) fn cld(cpu: &mut Cpu, sys: &mut System) {
    cpu.p &= !DECIMAL;
    sys.tick(6)
}
pub(super) fn sed(cpu: &mut Cpu, sys: &mut System) {
    cpu.p |= DECIMAL;
    sys.tick(6)
}

pub(super) fn rep(cpu: &mut Cpu, sys: &mut System) {
    let clear = addr::immediate8(cpu, sys, Access::Read);
    cpu.p &= !clear;
    sys.tick(6);
    if cpu.e {
        cpu.p |= MEMORY | INDEX;
    }
    cpu.after_status_load();
}

pub(super) fn sep(cpu: &mut Cpu, sys: &mut System) {
    let set = addr::immediate8(cpu, sys, Access::Read);
    cpu.p |= set;
    sys.tick(6);
    if cpu.e {
        cpu.p |= MEMORY | INDEX;
    }
    cpu.after_status_load();
}

pub(super) fn xce(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    let old_carry = cpu.carry();
    cpu.set_carry(cpu.e);
    cpu.e = old_carry;
    if cpu.e {
        cpu.p |= MEMORY | INDEX;
        cpu.sp = (cpu.sp & 0x00ff) | 0x0100;
    }
    cpu.after_status_load();
}

pub(super) fn xba(cpu: &mut Cpu, sys: &mut System) {
    cpu.a = cpu.a.rotate_left(8);
    cpu.set_zn8(cpu.a as u8);
    sys.tick(12);
}

/* Stack *******************************************************************/

fn force_stack_high(cpu: &mut Cpu) {
    cpu.sp = (cpu.sp & 0x00ff) | 0x0100;
}

pub(super) fn php(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e {
        cpu.push_byte_emu(sys, cpu.p)
    } else {
        cpu.push_byte(sys, cpu.p)
    }
    sys.open_bus = cpu.p;
}

pub(super) fn plp(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    cpu.p = if cpu.e {
        cpu.pull_byte_emu(sys)
    } else {
        cpu.pull_byte(sys)
    };
    sys.open_bus = cpu.p;
    if cpu.e {
        cpu.p |= MEMORY | INDEX;
    } else {
        cpu.after_status_load();
    }
}

pub(super) fn pha(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e || cpu.m() {
        if cpu.e {
            cpu.push_byte_emu(sys, cpu.a as u8)
        } else {
            cpu.push_byte(sys, cpu.a as u8)
        }
    } else {
        cpu.push_word(sys, cpu.a);
    }
    sys.open_bus = cpu.a as u8;
}

pub(super) fn phb(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e {
        cpu.push_byte_emu(sys, cpu.db)
    } else {
        cpu.push_byte(sys, cpu.db)
    }
    sys.open_bus = cpu.db;
}

pub(super) fn phd(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    cpu.push_word(sys, cpu.dp);
    sys.open_bus = cpu.dp as u8;
    if cpu.e {
        force_stack_high(cpu)
    }
}

pub(super) fn phk(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e {
        cpu.push_byte_emu(sys, cpu.pb)
    } else {
        cpu.push_byte(sys, cpu.pb)
    }
    sys.open_bus = cpu.pb;
}

pub(super) fn phx(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e || cpu.ix() {
        if cpu.e {
            cpu.push_byte_emu(sys, cpu.x as u8)
        } else {
            cpu.push_byte(sys, cpu.x as u8)
        }
    } else {
        cpu.push_word(sys, cpu.x);
    }
    sys.open_bus = cpu.x as u8;
}

pub(super) fn phy(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(6);
    if cpu.e || cpu.ix() {
        if cpu.e {
            cpu.push_byte_emu(sys, cpu.y as u8)
        } else {
            cpu.push_byte(sys, cpu.y as u8)
        }
    } else {
        cpu.push_word(sys, cpu.y);
    }
    sys.open_bus = cpu.y as u8;
}

pub(super) fn pla(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    if cpu.e {
        let value = cpu.pull_byte_emu(sys);
        transfer_low(cpu, value);
        sys.open_bus = cpu.a as u8;
    } else if cpu.m() {
        let value = cpu.pull_byte(sys);
        transfer_low(cpu, value);
        sys.open_bus = cpu.a as u8;
    } else {
        cpu.a = cpu.pull_word(sys);
        cpu.set_zn16(cpu.a);
        sys.open_bus = (cpu.a >> 8) as u8;
    }
}

pub(super) fn plb(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    cpu.db = if cpu.e {
        cpu.pull_byte_emu(sys)
    } else {
        cpu.pull_byte(sys)
    };
    cpu.set_zn8(cpu.db);
    sys.open_bus = cpu.db;
}

pub(super) fn pld(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    cpu.dp = cpu.pull_word(sys);
    cpu.set_zn16(cpu.dp);
    sys.open_bus = (cpu.dp >> 8) as u8;
    if cpu.e {
        force_stack_high(cpu)
    }
}

fn pull_index(cpu: &mut Cpu, sys: &mut System, into_y: bool) {
    sys.tick(12);
    let apply = if into_y { to_y } else { to_x };
    if cpu.e || cpu.ix() {
        let v = if cpu.e {
            cpu.pull_byte_emu(sys)
        } else {
            cpu.pull_byte(sys)
        };
        apply(cpu, u16::from(v));
        sys.open_bus = v;
    } else {
        let v = cpu.pull_word(sys);
        apply(cpu, v);
        sys.open_bus = (v >> 8) as u8;
    }
}

pub(super) fn plx(cpu: &mut Cpu, sys: &mut System) {
    pull_index(cpu, sys, false)
}
pub(super) fn ply(cpu: &mut Cpu, sys: &mut System) {
    pull_index(cpu, sys, true)
}

pub(super) fn pea(cpu: &mut Cpu, sys: &mut System) {
    let value = addr::immediate16(cpu, sys, Access::None);
    cpu.push_word(sys, value);
    sys.open_bus = value as u8;
    if cpu.e {
        force_stack_high(cpu)
    }
}

pub(super) fn pei(cpu: &mut Cpu, sys: &mut System) {
    let pointer = addr::direct(cpu, sys, Access::None);
    let value = sys.read_word(pointer, addr::pointer_wrap(cpu));
    cpu.push_word(sys, value);
    sys.open_bus = value as u8;
    if cpu.e {
        force_stack_high(cpu)
    }
}

pub(super) fn per(cpu: &mut Cpu, sys: &mut System) {
    let value = addr::relative_long(cpu, sys);
    cpu.push_word(sys, value);
    sys.open_bus = value as u8;
    if cpu.e {
        force_stack_high(cpu)
    }
}

/* Branches ****************************************************************/

#[inline(always)]
fn branch(cpu: &mut Cpu, sys: &mut System, taken: bool) {
    let target = addr::relative(cpu, sys);
    if !taken {
        return;
    }
    sys.tick(6);
    if cpu.e && cpu.pc & 0xff00 != target & 0xff00 {
        sys.tick(6);
    }
    cpu.jump_in_bank(sys, target);
}

#[inline(always)]
pub(super) fn bcc(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, !cpu.carry())
}
#[inline(always)]
pub(super) fn bcs(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.carry())
}
#[inline(always)]
pub(super) fn bne(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & ZERO == 0)
}
#[inline(always)]
pub(super) fn beq(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & ZERO != 0)
}
#[inline(always)]
pub(super) fn bpl(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & 0x80 == 0)
}
#[inline(always)]
pub(super) fn bmi(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & 0x80 != 0)
}
pub(super) fn bvc(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & 0x40 == 0)
}
pub(super) fn bvs(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, cpu.p & 0x40 != 0)
}
#[inline(always)]
pub(super) fn bra(cpu: &mut Cpu, sys: &mut System) {
    branch(cpu, sys, true)
}

pub(super) fn brl(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::relative_long(cpu, sys);
    cpu.jump_in_bank(sys, target);
    sys.tick(6);
}

/* Jumps and subroutines ***************************************************/

pub(super) fn jmp_abs(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute(cpu, sys, Access::Jump);
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | target & 0xffff);
}

pub(super) fn jmp_ind(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute_indirect(cpu, sys, Access::Jump);
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | target & 0xffff);
}

pub(super) fn jmp_indx(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute_indexed_indirect(cpu, sys, Access::Jump);
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | target & 0xffff);
}

pub(super) fn jml_long(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::long(cpu, sys, Access::Jump);
    cpu.set_pc_base(sys, target);
}

pub(super) fn jml_ind(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute_indirect_long(cpu, sys, Access::Jump);
    cpu.set_pc_base(sys, target);
}

pub(super) fn jsr(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute(cpu, sys, Access::JumpSub) & 0xffff;
    sys.tick(6);
    let return_address = cpu.pc.wrapping_sub(1);
    if cpu.e {
        cpu.push_word_emu(sys, return_address);
    } else {
        cpu.push_word(sys, return_address);
    }
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | target);
}

pub(super) fn jsr_ind(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::absolute_indexed_indirect(cpu, sys, Access::JumpSub) & 0xffff;
    cpu.push_word(sys, cpu.pc.wrapping_sub(1));
    if cpu.e {
        force_stack_high(cpu)
    }
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | target);
}

pub(super) fn jsl(cpu: &mut Cpu, sys: &mut System) {
    let target = addr::long(cpu, sys, Access::JumpSub);
    sys.tick(6);
    cpu.push_byte(sys, cpu.pb);
    cpu.push_word(sys, cpu.pc.wrapping_sub(1));
    if cpu.e {
        force_stack_high(cpu)
    }
    cpu.set_pc_base(sys, target);
}

pub(super) fn rts(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    let pc = if cpu.e {
        cpu.pull_word_emu(sys)
    } else {
        cpu.pull_word(sys)
    };
    sys.tick(6);
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | u32::from(pc.wrapping_add(1)));
}

pub(super) fn rtl(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    let pc = cpu.pull_word(sys);
    cpu.pb = cpu.pull_byte(sys);
    if cpu.e {
        force_stack_high(cpu)
    }
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | u32::from(pc.wrapping_add(1)));
}

pub(super) fn rti(cpu: &mut Cpu, sys: &mut System) {
    sys.tick(12);
    if cpu.e {
        cpu.p = cpu.pull_byte_emu(sys);
        cpu.p |= MEMORY | INDEX;
        let pc = cpu.pull_word_emu(sys);
        sys.open_bus = (pc >> 8) as u8;
        cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | u32::from(pc));
        return;
    }
    cpu.p = cpu.pull_byte(sys);
    let pc = cpu.pull_word(sys);
    cpu.pb = cpu.pull_byte(sys);
    sys.open_bus = cpu.pb;
    cpu.set_pc_base(sys, u32::from(cpu.pb) << 16 | u32::from(pc));
    cpu.after_status_load();
}

/* Traps and interrupts ****************************************************/

pub(super) fn brk(cpu: &mut Cpu, sys: &mut System) {
    trap(cpu, sys, 0xffe6, 0xfffe)
}
pub(super) fn cop(cpu: &mut Cpu, sys: &mut System) {
    trap(cpu, sys, 0xffe4, 0xfff4)
}

fn trap(cpu: &mut Cpu, sys: &mut System, native_vector: u16, emu_vector: u16) {
    sys.tick(sys.cpu_mem_speed);
    if cpu.e {
        cpu.push_word_emu(sys, cpu.pc.wrapping_add(1));
        cpu.push_byte_emu(sys, cpu.p);
        sys.open_bus = cpu.p;
        cpu.p = (cpu.p & !DECIMAL) | IRQ_DISABLE;
        let target = sys.read_word(u32::from(emu_vector), Wrap::None);
        cpu.set_pc_base(sys, u32::from(target));
    } else {
        cpu.push_byte(sys, cpu.pb);
        cpu.push_word(sys, cpu.pc.wrapping_add(1));
        cpu.push_byte(sys, cpu.p);
        sys.open_bus = cpu.p;
        cpu.p = (cpu.p & !DECIMAL) | IRQ_DISABLE;
        let target = sys.read_word(u32::from(native_vector), Wrap::None);
        cpu.set_pc_base(sys, u32::from(target));
    }
    sys.open_bus = (cpu.pc >> 8) as u8;
}

/// Hardware interrupt entry (NMI or IRQ) at the current program counter.
/// The vector is fetched from bank zero as an ordinary bus read.
pub(crate) fn interrupt(cpu: &mut Cpu, sys: &mut System, nmi: bool) {
    sys.tick(sys.cpu_mem_speed + 6);
    let vector = match (cpu.e, nmi) {
        (true, true) => 0xfffa,
        (true, false) => 0xfffe,
        (false, true) => 0xffea,
        (false, false) => 0xffee,
    };
    if cpu.e {
        let pc = cpu.pc;
        cpu.push_word_emu(sys, pc);
        let p = cpu.p;
        cpu.push_byte_emu(sys, p);
        sys.open_bus = p;
        cpu.p = (p & !DECIMAL) | IRQ_DISABLE;
        let target = sys.read_word(vector, Wrap::None);
        sys.open_bus = (target >> 8) as u8;
        cpu.set_pc_base(sys, u32::from(target));
        return;
    }
    let (pb, pc, p) = (cpu.pb, cpu.pc, cpu.p);
    cpu.push_byte(sys, pb);
    cpu.push_word(sys, pc);
    cpu.push_byte(sys, p);
    sys.open_bus = p;
    cpu.p = (p & !DECIMAL) | IRQ_DISABLE;
    let target = sys.read_word(vector, Wrap::None);
    sys.open_bus = (target >> 8) as u8;
    cpu.set_pc_base(sys, u32::from(target));
}

pub(super) fn stp(cpu: &mut Cpu, _sys: &mut System) {
    cpu.pc = cpu.pc.wrapping_sub(1);
    cpu.halted = true;
}

pub(super) fn wai(cpu: &mut Cpu, sys: &mut System) {
    cpu.waiting_for_interrupt = true;
    cpu.pc = cpu.pc.wrapping_sub(1);
    sys.tick(6);
}

/* Block moves *************************************************************/

pub(super) fn mvn(cpu: &mut Cpu, sys: &mut System) {
    block_move(cpu, sys, 1)
}
pub(super) fn mvp(cpu: &mut Cpu, sys: &mut System) {
    block_move(cpu, sys, -1)
}

fn block_move(cpu: &mut Cpu, sys: &mut System, step: i16) {
    let dest_bank = addr::immediate8(cpu, sys, Access::None);
    cpu.db = dest_bank;
    // MVN/MVP alone fetch their second operand as a separate byte.
    sys.rom_operands = None;
    let src_bank = addr::immediate8(cpu, sys, Access::None);
    let src = u32::from(src_bank) << 16 | u32::from(cpu.x);
    let dest = u32::from(dest_bank) << 16 | u32::from(cpu.y);
    let value = sys.read(src);
    sys.write(value, dest);
    // With 8-bit indexes only the low bytes step, wrapping in page.
    if cpu.ix() {
        cpu.x = cpu.x & 0xff00 | u16::from((cpu.x as u8).wrapping_add(step as u8));
        cpu.y = cpu.y & 0xff00 | u16::from((cpu.y as u8).wrapping_add(step as u8));
    } else {
        cpu.x = cpu.x.wrapping_add(step as u16);
        cpu.y = cpu.y.wrapping_add(step as u16);
    }
    cpu.a = cpu.a.wrapping_sub(1);
    if cpu.a != 0xffff {
        cpu.pc = cpu.pc.wrapping_sub(3);
    }
    sys.tick(12);
}
