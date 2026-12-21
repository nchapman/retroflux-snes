//! Addressing modes. Each function fetches operands and consumes the
//! cycles the 5A22 spends before the operand access itself.

use super::{Access, Cpu};
use crate::bus::Wrap;
use crate::system::System;

/// Wrap rule for a pointer fetch from the direct page: no wrap in native
/// mode, within the bank in emulation mode unless the direct page is page
/// aligned, in which case the pointer wraps within the page.
pub(crate) fn pointer_wrap(cpu: &Cpu) -> Wrap {
    if !cpu.e {
        Wrap::None
    } else if cpu.dp & 0xff != 0 {
        Wrap::Bank
    } else {
        Wrap::Page
    }
}

/// Absolute indexed and (d),Y add the index *after* selecting DB. Only
/// reads with a narrow index can avoid the internal cycle.
#[inline(always)]
fn indexed(cpu: &Cpu, sys: &mut System, access: Access, base: u32, index: u16) -> u32 {
    if access.is_write() || !cpu.ix() || (base as u8).checked_add(index as u8).is_none() {
        sys.tick(6);
    }
    base.wrapping_add(u32::from(index))
}

#[inline(always)]
pub(crate) fn immediate8(cpu: &mut Cpu, sys: &mut System, access: Access) -> u8 {
    let value = sys.fetch_byte(u32::from(cpu.pb) << 16 | u32::from(cpu.pc));
    if access.updates_bus() {
        sys.open_bus = value;
    }
    cpu.pc = cpu.pc.wrapping_add(1);
    value
}

#[inline(always)]
pub(crate) fn immediate16(cpu: &mut Cpu, sys: &mut System, access: Access) -> u16 {
    let value = sys.fetch_word(u32::from(cpu.pb) << 16 | u32::from(cpu.pc));
    if access.updates_bus() {
        sys.open_bus = (value >> 8) as u8;
    }
    cpu.pc = cpu.pc.wrapping_add(2);
    value
}

#[inline(always)]
pub(crate) fn direct(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = cpu.dp.wrapping_add(u16::from(immediate8(cpu, sys, access)));
    // A direct page that is not page aligned (low byte of D set) costs
    // one more cycle.
    if cpu.dp & 0xff != 0 {
        sys.tick(6);
    }
    u32::from(base)
}

fn direct_indexed(cpu: &mut Cpu, sys: &mut System, access: Access, index: u16) -> u32 {
    let base = direct(cpu, sys, access) as u16;
    let address = if cpu.e && cpu.dp & 0xff == 0 {
        retroflux_cpu::add_in_page(base, index as u8)
    } else {
        base.wrapping_add(index)
    };
    sys.tick(6);
    u32::from(address)
}

pub(crate) fn direct_x(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let x = cpu.x;
    direct_indexed(cpu, sys, access, x)
}

pub(crate) fn direct_y(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let y = cpu.y;
    direct_indexed(cpu, sys, access, y)
}

/// Pointer reads and final data accesses have independent wrap rules.
fn bank_pointer(cpu: &Cpu, sys: &mut System, access: Access, pointer: u32, wrap: Wrap) -> u32 {
    let address = sys.read_word(pointer, wrap);
    if access.updates_bus() {
        sys.open_bus = (address >> 8) as u8;
    }
    u32::from(cpu.db) << 16 | u32::from(address)
}

pub(crate) fn direct_indirect(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let pointer = direct(cpu, sys, Access::Read);
    bank_pointer(cpu, sys, access, pointer, pointer_wrap(cpu))
}

pub(crate) fn direct_indirect_y(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = direct_indirect(cpu, sys, access);
    indexed(cpu, sys, access, base, cpu.y)
}

pub(crate) fn direct_indexed_indirect(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let pointer = direct_x(cpu, sys, Access::Read);
    bank_pointer(cpu, sys, access, pointer, pointer_wrap(cpu))
}

// Long pointers latch both the high byte and bank even for stores.
fn indirect_long(sys: &mut System, pointer: u32) -> u32 {
    let low = u32::from(sys.read_word(pointer, Wrap::None));
    sys.open_bus = (low >> 8) as u8;
    let bank = sys.read(pointer + 2);
    sys.open_bus = bank;
    u32::from(bank) << 16 | low
}

pub(crate) fn direct_indirect_long(cpu: &mut Cpu, sys: &mut System, _access: Access) -> u32 {
    let pointer = direct(cpu, sys, Access::Read);
    indirect_long(sys, pointer)
}

pub(crate) fn direct_indirect_long_y(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = direct_indirect_long(cpu, sys, access);
    base.wrapping_add(u32::from(cpu.y))
}

#[inline(always)]
pub(crate) fn absolute(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    u32::from(cpu.db) << 16 | u32::from(immediate16(cpu, sys, access))
}

pub(crate) fn absolute_x(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = absolute(cpu, sys, access);
    indexed(cpu, sys, access, base, cpu.x)
}

pub(crate) fn absolute_y(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = absolute(cpu, sys, access);
    indexed(cpu, sys, access, base, cpu.y)
}

pub(crate) fn long(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let address = u32::from(cpu.pb) << 16 | u32::from(cpu.pc);
    let (offset, bank) = if sys.slow_fetch {
        let offset = u32::from(sys.read_instruction_word(address, Wrap::Bank));
        let bank = sys.read_instruction(address & 0x00ff_0000 | u32::from(cpu.pc.wrapping_add(2)));
        (offset, bank)
    } else {
        let (offset, bank) = sys.fetch_long(address);
        (u32::from(offset), bank)
    };
    if access.updates_bus() {
        sys.open_bus = bank;
    }
    cpu.pc = cpu.pc.wrapping_add(3);
    u32::from(bank) << 16 | offset
}

pub(crate) fn long_x(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let base = long(cpu, sys, access);
    base.wrapping_add(u32::from(cpu.x))
}

pub(crate) fn stack_relative(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let offset = immediate8(cpu, sys, access);
    sys.tick(6);
    u32::from(cpu.sp.wrapping_add(u16::from(offset)))
}

pub(crate) fn stack_relative_indirect_y(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let pointer = stack_relative(cpu, sys, Access::Read);
    let base = bank_pointer(cpu, sys, access, pointer, Wrap::None);
    base.wrapping_add(u32::from(cpu.y))
}

pub(crate) fn absolute_indirect(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let pointer = u32::from(immediate16(cpu, sys, access));
    let target = sys.read_word(pointer, Wrap::None);
    sys.open_bus = (target >> 8) as u8;
    u32::from(cpu.pb) << 16 | u32::from(target)
}

pub(crate) fn absolute_indexed_indirect(cpu: &mut Cpu, sys: &mut System, _access: Access) -> u32 {
    // The pointer operand is always read through the bus, in one access.
    let pointer =
        sys.read_instruction_word(u32::from(cpu.pb) << 16 | u32::from(cpu.pc), Wrap::Bank);
    cpu.pc = cpu.pc.wrapping_add(2);
    let x = cpu.x;
    sys.tick(6);
    let pointer = pointer.wrapping_add(x);
    let target = sys.read_word(u32::from(cpu.pb) << 16 | u32::from(pointer), Wrap::Bank);
    sys.open_bus = (target >> 8) as u8;
    u32::from(cpu.pb) << 16 | u32::from(target)
}

pub(crate) fn absolute_indirect_long(cpu: &mut Cpu, sys: &mut System, access: Access) -> u32 {
    let pointer = u32::from(immediate16(cpu, sys, access));
    indirect_long(sys, pointer)
}

/// Branch target relative to the operand that was just fetched.
#[inline(always)]
pub(crate) fn relative(cpu: &mut Cpu, sys: &mut System) -> u16 {
    let offset = immediate8(cpu, sys, Access::None) as i8 as i16;
    cpu.pc.wrapping_add(offset as u16)
}

/// Long branch target.
pub(crate) fn relative_long(cpu: &mut Cpu, sys: &mut System) -> u16 {
    let offset = immediate16(cpu, sys, Access::None) as i16;
    cpu.pc.wrapping_add(offset as u16)
}
