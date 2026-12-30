//! Run the cartridge 65C816 at S-CPU instruction boundaries.

pub(crate) mod idle;

use super::{Cpu, IRQ_DISABLE, Interrupt, ops_implied, table};
use crate::system::System;
use std::mem;

const SLEEP_OR_RESET: u8 = 0x60;

/// `cycles` is the signed lead over the host, in SA-1 timing units. Using
/// absolute time carries both partial instructions and stalls across H-Max.
pub(crate) fn run(sys: &mut System) {
    let Some(chip) = sys.sa1.as_mut() else {
        return;
    };
    let elapsed = sys.clock.absolute - chip.last_clock;
    chip.last_clock = sys.clock.absolute;
    // The SA-1 charges six units per internal cycle (two master clocks).
    let budget = i32::try_from(elapsed.saturating_mul(3)).unwrap_or(i32::MAX);
    chip.cycles = chip.cycles.saturating_sub(budget);
    let start = chip.cycles;
    let pal = sys.cart.pal();
    if chip.board.regs[0] & SLEEP_OR_RESET != 0 && !chip.board.reset_pending {
        // Held slices still clock the timer once, without fetching an opcode.
        chip.cycles += 6;
        chip.board.advance(6, pal);
        return;
    }

    if chip.watch.active() {
        if pending(&chip.board.regs, chip.cpu.p) == 0 {
            idle::replay(chip);
            chip.board.advance(chip.cycles.saturating_sub(start), pal);
            return;
        }
        chip.watch.cancel();
    }

    let mut cpu = mem::replace(&mut chip.cpu, Cpu::new());
    // Lend the decoder a private cycle counter with no scheduler deadline.
    // This keeps every internal cycle on the same branch-free path on
    // ordinary boards. Restore the host clock before advancing the timer.
    let host_time = (sys.clock.cycles, sys.clock.absolute, sys.clock.next_event);
    sys.clock.cycles = start;
    sys.clock.next_event = i32::MAX;
    let operands = sys.rom_operands.take();
    let slow = mem::take(&mut sys.slow_fetch);
    swap_bus(sys);
    execute(&mut cpu, sys);
    swap_bus(sys);
    sys.rom_operands = operands;
    sys.slow_fetch = slow;
    let chip = sys.sa1.as_mut().unwrap();
    chip.cpu = cpu;
    chip.cycles = sys.clock.cycles;
    (sys.clock.cycles, sys.clock.absolute, sys.clock.next_event) = host_time;
    if chip.watch.active() {
        idle::replay(chip);
    }
    chip.board.advance(chip.cycles.saturating_sub(start), pal);
}

/// Keep the board in the system for register and memory accesses. Only the
/// instruction engine's active bus latches change owners.
fn swap_bus(sys: &mut System) {
    let chip = sys.sa1.as_mut().unwrap();
    sys.secondary = !sys.secondary;
    mem::swap(&mut sys.open_bus, &mut chip.open_bus);
    mem::swap(&mut sys.cpu_irq_changing, &mut chip.irq_changing);
    mem::swap(&mut sys.cpu_mem_speed, &mut chip.mem_speed);
    mem::swap(&mut sys.cpu_pc_base, &mut chip.pc_base);
    mem::swap(&mut sys.cpu_pc_window, &mut chip.window);
}

fn execute(cpu: &mut Cpu, sys: &mut System) {
    let board = &mut sys.sa1.as_mut().unwrap().board;
    if mem::take(&mut board.reset_pending) {
        let pc = u16::from_le_bytes([board.regs[3], board.regs[4]]);
        cpu.halted = false;
        cpu.waiting_for_interrupt = false;
        cpu.set_pc_base(sys, u32::from(pc));
    }
    if sys.sa1.as_ref().unwrap().board.regs[0] & SLEEP_OR_RESET != 0 || cpu.halted {
        sys.tick(6);
        return;
    }

    // Interrupts are sampled once per host instruction, not between the
    // individual SA-1 opcodes that catch up to it.
    poll(cpu, sys);
    loop {
        let chip = sys.sa1.as_ref().unwrap();
        if sys.clock.cycles >= 0 || chip.board.regs[0] & SLEEP_OR_RESET != 0 || cpu.halted {
            break;
        }
        let opcode = cpu.fetch_opcode(sys);
        let pc = cpu.pc;
        dispatch(cpu, sys, opcode);
        if (opcode & 0x1f == 0x10 || matches!(opcode, 0x80 | 0xcb))
            && pc.wrapping_sub(cpu.pc) < 24
            && idle::observe(cpu, sys)
        {
            break;
        }
    }
}

#[inline(always)]
fn dispatch(cpu: &mut Cpu, sys: &mut System, opcode: u8) {
    sys.open_bus = opcode;
    cpu.pc = cpu.pc.wrapping_add(1);
    sys.cpu_pc_base = u32::from(cpu.pb) << 16 | u32::from(cpu.pc);
    table::execute(cpu, sys, opcode);
    // CLI/SEI take effect immediately here. Both forms of JML cost an
    // additional internal cycle on this processor.
    cpu.check_irq_change(sys);
    if matches!(opcode, 0x5c | 0xdc) {
        sys.tick(6);
    }
}

/// Interrupts that would be taken now. External requests come from CCNT,
/// timer/DMA from CIE. CIC masks all four; only NMI acknowledges itself
/// on entry.
fn pending(regs: &[u8; 512], status: u8) -> u8 {
    let enabled = if status & IRQ_DISABLE == 0 {
        0xf0
    } else {
        0x10
    };
    ((regs[0] & 0x90) | (regs[0x0a] & 0x60)) & !regs[0x0b] & enabled
}

fn poll(cpu: &mut Cpu, sys: &mut System) {
    let regs = &mut sys.sa1.as_mut().unwrap().board.regs;
    let pending = pending(regs, cpu.p);
    let source = if pending & 0x10 != 0 {
        regs[0x0b] |= 0x10;
        regs[0x101] |= 0x10;
        Interrupt::Nmi
    } else {
        let Some(bit) = [0x40, 0x20, 0x80]
            .into_iter()
            .find(|bit| pending & bit != 0)
        else {
            return;
        };
        regs[0x101] |= bit;
        Interrupt::Irq
    };
    if mem::take(&mut cpu.waiting_for_interrupt) {
        cpu.pc = cpu.pc.wrapping_add(1);
    }
    ops_implied::interrupt(cpu, sys, source);
}

#[cfg(test)]
pub(super) mod tests {
    use super::run;
    use crate::cart::Cartridge;
    use crate::cpu::{DECIMAL, IRQ_DISABLE, IRQ_SET};
    use crate::system::System;

    pub(in crate::cpu::sa1) fn machine(code: &[u8]) -> System {
        let mut rom = vec![0; 0x10_0000];
        rom[0x7fb0..0x7fd5].fill(b' ');
        rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 10, 5]);
        rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
        rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
        rom[..code.len()].copy_from_slice(code);
        rom[0x100] = 0x40; // RTI from NMI
        let mut sys = System::new(Cartridge::load(&rom).unwrap());
        let chip = sys.sa1.as_mut().unwrap();
        chip.last_clock = sys.clock.absolute;
        chip.board.regs[3..9].copy_from_slice(&[0, 0x80, 0, 0x81, 0, 0x82]);
        chip.board.regs[0] = 0;
        chip.board.reset_pending = true;
        sys
    }

    #[test]
    fn instruction_overshoot_survives_scanline_wrap_without_borrowing_main_cpu_state() {
        let mut sys = machine(&[0xe8, 0xe8, 0xcb]); // INX; INX; WAI
        sys.open_bus = 0x42;
        sys.cpu_irq_changing = IRQ_SET;
        sys.rom_operands = Some(0x1234);
        sys.slow_fetch = true;
        sys.clock.absolute += 2;
        sys.clock.cycles = sys.clock.h_max - 2;
        let before = sys.clock.clone();
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!((chip.cpu.x, chip.cycles, chip.open_bus), (1, 6, 0xe8));
        assert_eq!(sys.clock, before);
        assert!(!sys.secondary);
        assert_eq!((sys.open_bus, sys.cpu_irq_changing), (0x42, IRQ_SET));
        assert_eq!(sys.rom_operands, Some(0x1234));
        assert!(sys.slow_fetch);

        sys.clock.absolute += 2;
        sys.clock.cycles = 0;
        run(&mut sys);
        assert_eq!(sys.sa1.as_ref().unwrap().cpu.x, 1);
        sys.clock.absolute += 4;
        run(&mut sys);
        assert_eq!(sys.sa1.as_ref().unwrap().cpu.x, 2);
    }

    #[test]
    fn sleep_advances_one_internal_cycle_and_preserves_the_execution_deficit() {
        let mut sys = machine(&[0xe8, 0xe8, 0xcb]);
        sys.sa1.as_mut().unwrap().board.regs[0] = 0x40;
        sys.clock.absolute += 8;
        run(&mut sys);
        let chip = sys.sa1.as_mut().unwrap();
        assert_eq!((chip.cpu.x, chip.cycles), (0, -18));
        chip.board.regs[0] = 0;
        sys.clock.absolute += 2;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!((chip.cpu.x, chip.cycles), (2, 0));
        assert_eq!(sys.peek(0x2302), 7); // (6 held + 24 executing) / 4 dots
    }

    #[test]
    fn long_jump_pays_an_extra_cycle_before_the_destination_runs() {
        let mut sys = machine(&[0x5c, 4, 0x80, 0, 0xe8]);
        sys.clock.absolute += 10;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!((chip.cpu.pc, chip.cpu.x, chip.cycles), (0x8004, 0, 0));
    }

    #[test]
    fn nmi_wakes_masked_wait_once_and_returns_after_wai() {
        let mut sys = machine(&[0xcb, 0xe8, 0xcb]);
        sys.clock.absolute += 6;
        run(&mut sys);
        let chip = sys.sa1.as_mut().unwrap();
        assert!(chip.cpu.waiting_for_interrupt);
        assert_eq!(chip.cycles, 0);
        chip.board.regs[0] = 0x90;
        chip.board.regs[0x0a] = 0x90;
        chip.cpu.p |= DECIMAL;
        sys.clock.absolute += 2;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!((chip.cpu.pc, chip.open_bus), (0x8100, 0x81));
        assert_eq!(chip.cpu.p & DECIMAL, 0);
        assert!(!chip.cpu.waiting_for_interrupt);
        assert_eq!(chip.board.regs[0x0b] & 0x10, 0x10);
        sys.clock.absolute += 40;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!((chip.cpu.x, chip.cpu.pc), (1, 0x8002));
        assert_ne!(chip.cpu.p & DECIMAL, 0);
    }

    #[test]
    fn cli_is_immediate_but_timer_preempts_dma_and_external_irq_only_on_next_slice() {
        let mut sys = machine(&[0x58, 0xcb]); // CLI; WAI
        let chip = sys.sa1.as_mut().unwrap();
        chip.board.regs[0] = 0x80;
        chip.board.regs[0x0a] = 0xe0;
        sys.clock.absolute += 10;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!(chip.cpu.p & IRQ_DISABLE, 0);
        assert!(chip.cpu.waiting_for_interrupt);
        sys.clock.absolute += 2;
        run(&mut sys);
        let chip = sys.sa1.as_ref().unwrap();
        assert_eq!(chip.cpu.pc, 0x8200);
        assert_eq!(chip.board.regs[0x101] & 0xe0, 0x40);
        assert_eq!(chip.cpu.p & IRQ_DISABLE, IRQ_DISABLE);
    }
}
