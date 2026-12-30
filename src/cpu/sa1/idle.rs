//! Replay SA-1 loops that only poll memory. Between messages from the
//! S-CPU this processor usually spins on a flag. A pass that starts and
//! ends in the same state, performs no write and samples no port repeats
//! exactly until an interrupt or the S-CPU changes something.

use super::Cpu;
use crate::system::System;

const MAX_STEPS: usize = 8;

/// Processor and bus latches after one instruction of the loop.
#[derive(Clone)]
struct Step {
    cpu: Cpu,
    cycles: i32,
    open_bus: u8,
    pc_base: u32,
}

/// Derived acceleration state, never part of a snapshot.
#[derive(Default)]
pub(crate) struct Watch {
    /// Whether `steps` describes what the processor does next.
    active: bool,
    steps: Vec<Step>,
    /// The step that runs next.
    next: usize,
    /// State at the previous short backward branch or WAI.
    previous: Option<Cpu>,
    #[cfg(test)]
    disabled: bool,
}

impl Watch {
    /// Shared memory, a register or the processor may have changed.
    pub(crate) fn cancel(&mut self) {
        self.active = false;
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }
}

/// Spend the rest of the slice's budget in the known loop.
pub(super) fn replay(chip: &mut crate::sa1::Sa1) {
    let watch = &mut chip.watch;
    let mut last = None;
    while chip.cycles < 0 {
        let step = &watch.steps[watch.next];
        chip.cycles += step.cycles;
        last = Some(step);
        watch.next += 1;
        if watch.next == watch.steps.len() {
            watch.next = 0;
        }
    }
    if let Some(step) = last {
        chip.cpu = step.cpu.clone();
        chip.open_bus = step.open_bus;
        chip.pc_base = step.pc_base;
    }
}

/// Called with the SA-1 on the bus after a short backward branch or WAI.
/// Returns whether the processor has entered a loop that can be replayed.
pub(super) fn observe(cpu: &Cpu, sys: &mut System) -> bool {
    let watch = &mut sys.sa1.as_mut().unwrap().watch;
    #[cfg(test)]
    if watch.disabled {
        return false;
    }
    if watch.previous.as_ref() != Some(cpu) {
        watch.previous = Some(cpu.clone());
        return false;
    }
    let mut steps = std::mem::take(&mut watch.steps);
    steps.clear();
    let active = trace(cpu, sys, &mut steps);
    let watch = &mut sys.sa1.as_mut().unwrap().watch;
    watch.steps = steps;
    watch.next = 0;
    watch.active = active;
    if !active {
        watch.previous = None; // Wait two passes before trying again.
    }
    active
}

/// Execute one pass on a copy of the processor. Every instruction is
/// checked before it runs, so the pass has no effect outside the latches
/// restored here.
fn trace(start: &Cpu, sys: &mut System, steps: &mut Vec<Step>) -> bool {
    let clock = (sys.clock.cycles, sys.clock.absolute);
    let latches = (
        sys.open_bus,
        sys.cpu_pc_base,
        sys.cpu_pc_window,
        sys.cpu_mem_speed,
    );
    let mut cpu = start.clone();
    let mut complete = false;
    while !complete && steps.len() < MAX_STEPS {
        let before = sys.clock.cycles;
        let opcode = cpu.fetch_opcode(sys);
        let Some(operands) = sys.rom_operands else {
            break;
        };
        if !only_polls(&cpu, sys, opcode, operands) {
            break;
        }
        super::dispatch(&mut cpu, sys, opcode);
        steps.push(Step {
            cpu: cpu.clone(),
            cycles: sys.clock.cycles - before,
            open_bus: sys.open_bus,
            pc_base: sys.cpu_pc_base,
        });
        complete = cpu == *start;
    }
    // The replay keeps these latches, so the pass must not move them.
    complete &= sys.open_bus == latches.0
        && sys.cpu_pc_base == latches.1
        && sys.cpu_pc_window == latches.2
        && sys.cpu_mem_speed == latches.3;
    (sys.clock.cycles, sys.clock.absolute) = clock;
    (
        sys.open_bus,
        sys.cpu_pc_base,
        sys.cpu_pc_window,
        sys.cpu_mem_speed,
    ) = latches;
    complete
}

/// Whether an instruction only changes registers, reading at most ROM,
/// I-RAM or BW-RAM.
fn only_polls(cpu: &Cpu, sys: &System, opcode: u8, operands: u16) -> bool {
    let direct = || u32::from(cpu.dp.wrapping_add(operands & 0xff));
    let absolute = || u32::from(cpu.db) << 16 | u32::from(operands);
    let address = match opcode {
        // Branches, WAI, REP, SEP and immediate operands.
        0x10 | 0x30 | 0x50 | 0x70 | 0x80 | 0x90 | 0xb0 | 0xd0 | 0xf0 => return true,
        0xcb | 0xc2 | 0xe2 => return true,
        0x09 | 0x29 | 0x49 | 0x89 | 0xa0 | 0xa2 | 0xa9 | 0xc0 | 0xc9 | 0xe0 => return true,
        // ORA, BIT, AND, EOR, LDY, LDA, LDX, CPY, CMP, CPX.
        0x05 | 0x24 | 0x25 | 0x45 | 0xa4 | 0xa5 | 0xa6 | 0xc4 | 0xc5 | 0xe4 => direct(),
        0x0d | 0x2c | 0x2d | 0x4d | 0xac | 0xad | 0xae | 0xcc | 0xcd | 0xec => absolute(),
        _ => return false,
    };
    let board = &sys.sa1.as_ref().unwrap().board;
    board.is_memory(address) && board.is_memory(address.wrapping_add(1) & 0xff_ffff)
}

#[cfg(test)]
#[path = "idle_tests.rs"]
mod tests;
