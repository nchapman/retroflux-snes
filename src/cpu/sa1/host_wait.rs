//! Keep the SA-1 running while the S-CPU only waits for it. The S-CPU
//! usually hands over work and spins on a flag. One pass of that loop is
//! recorded by the interpreter; its instruction times then drive the SA-1
//! in the same slices, without executing the S-CPU or switching between
//! the processors.

use super::{Cpu, IRQ_DISABLE, idle, run_slices};
use crate::bus::FAST;
use crate::system::{PcWindow, System, Target};

const MAX_STEPS: usize = 8;
/// Shorter waits cost more to replay than to execute.
const MIN_CLOCKS: i32 = 64;
/// More than the longest loop that ends in a short backward branch.
const CODE: usize = 28;
/// Passes to execute before trying again to record a loop that didn't
/// qualify.
const BACKOFF: u8 = 16;

/// The loop seen last. Derived acceleration state, never part of a
/// snapshot: everything it depends on is compared before each use.
#[derive(Default)]
pub(crate) struct Wait {
    /// Processor state at the start of the loop.
    start: Option<Cpu>,
    backoff: u8,
    pass: Option<Pass>,
}

/// One recorded pass.
struct Pass {
    entry: Latches,
    code: [u8; CODE],
    steps: Vec<Step>,
}

impl Pass {
    /// Whether the S-CPU would execute this pass again from `entry`. The
    /// shared memory it reads is compared at each step instead.
    fn repeats(&self, sys: &System, entry: &Latches, pc: u16) -> bool {
        self.entry.fetches_like(entry)
            && code(sys, pc) == Some(&self.code)
            && !sys.sa1.as_ref().unwrap().board.converting()
            && self.steps.iter().all(|step| match step.source {
                Some(Source::Work(index, bytes)) => sys.wram[index..index + 2] == bytes,
                _ => true,
            })
    }
}

/// Memory an instruction reads, and what it held.
#[derive(Clone, Copy)]
enum Source {
    /// Work RAM, which only the S-CPU and scheduler events change.
    Work(usize, [u8; 2]),
    /// Memory or message flags that the SA-1 may change at any time.
    Shared(u32, [u8; 2]),
    /// The bits of `$4212`, which follow the beam.
    Beam(u8),
}

/// The S-CPU and its bus latches after one instruction of the loop.
struct Step {
    cpu: Cpu,
    clocks: i32,
    source: Option<Source>,
    latches: Latches,
}

#[derive(Clone, PartialEq)]
struct Latches {
    open_bus: u8,
    pc_base: u32,
    window: Option<PcWindow>,
    mem_speed: i32,
    operands: Option<u16>,
    slow_fetch: bool,
}

impl Latches {
    fn of(sys: &System) -> Self {
        Self {
            open_bus: sys.open_bus,
            pc_base: sys.cpu_pc_base,
            window: sys.cpu_pc_window,
            mem_speed: sys.cpu_mem_speed,
            operands: sys.rom_operands,
            slow_fetch: sys.slow_fetch,
        }
    }

    fn restore(&self, sys: &mut System) {
        sys.open_bus = self.open_bus;
        sys.cpu_pc_base = self.pc_base;
        sys.cpu_pc_window = self.window;
        sys.cpu_mem_speed = self.mem_speed;
        sys.rom_operands = self.operands;
        sys.slow_fetch = self.slow_fetch;
    }

    /// Whether the next pass fetches the same way.
    fn fetches_like(&self, other: &Self) -> bool {
        (self.pc_base, self.window, self.mem_speed, self.slow_fetch)
            == (
                other.pc_base,
                other.window,
                other.mem_speed,
                other.slow_fetch,
            )
    }
}

/// Called after a short backward branch or WAI and its SA-1 slice. Spends
/// at most `available` clocks, which must end before the next scheduler
/// event, and stops as soon as the SA-1 changes what the loop reads or
/// interrupts the S-CPU. Returns the number of instructions replayed.
pub(in crate::cpu) fn replay(cpu: &mut Cpu, sys: &mut System, available: i32) -> usize {
    if available < MIN_CLOCKS || sys.slow_fetch {
        return 0;
    }
    let wait = &mut sys.sa1.as_mut().unwrap().host_wait;
    if wait.start.as_ref() != Some(cpu) {
        // Most short loops count something. Wait for one that doesn't.
        wait.start = Some(cpu.clone());
        wait.backoff = 0;
        wait.pass = None;
        return 0;
    }
    if wait.backoff != 0 {
        wait.backoff -= 1;
        return 0;
    }
    let entry = Latches::of(sys);
    let pass = sys.sa1.as_mut().unwrap().host_wait.pass.take();
    let pass = pass
        .filter(|pass| pass.repeats(sys, &entry, cpu.pc))
        .or_else(|| {
            let pass = record(cpu, sys);
            entry.restore(sys);
            pass
        });
    let Some(pass) = pass else {
        sys.sa1.as_mut().unwrap().host_wait.backoff = BACKOFF;
        return 0;
    };
    let count = follow(cpu, sys, &pass.steps, available);
    // Stopping at once means the shared memory no longer matches.
    if count != 0 {
        sys.sa1.as_mut().unwrap().host_wait.pass = Some(pass);
    }
    count
}

/// Replay `steps` for as long as the S-CPU would execute them.
fn follow(cpu: &mut Cpu, sys: &mut System, steps: &[Step], available: i32) -> usize {
    let masked = cpu.p & IRQ_DISABLE != 0 && !cpu.waiting_for_interrupt;
    let entry = sys.clock.cycles;
    let (mut elapsed, mut count, mut index) = (0, 0, 0);
    run_slices(sys, |sys| {
        let step = &steps[index];
        if elapsed + step.clocks > available || (!masked && sys.cartridge_irq()) {
            return None;
        }
        elapsed += step.clocks;
        let changed = match step.source {
            Some(Source::Shared(address, bytes)) => shared(sys, address) != bytes,
            // The single data byte is the instruction's last bus access.
            Some(Source::Beam(value)) => sys.beam_status(entry + elapsed - FAST) != value,
            Some(Source::Work(..)) | None => false,
        };
        if changed {
            return None;
        }
        count += 1;
        index += 1;
        if index == steps.len() {
            index = 0;
        }
        Some(step.clocks)
    });
    if count != 0 {
        let last = &steps[(count - 1) % steps.len()];
        *cpu = last.cpu.clone();
        last.latches.restore(sys);
    }
    count
}

#[inline]
fn shared(sys: &mut System, address: u32) -> [u8; 2] {
    let board = &mut sys.sa1.as_mut().unwrap().board;
    if address & 0x40_f800 == 0x3000
        && let Some(bytes) = board.iram[address as usize & 0x7ff..].first_chunk()
    {
        return *bytes;
    }
    [address, address + 1].map(|address| board.read(address, false, &sys.cart, 0))
}

/// Execute one pass on a copy of the processor with the clock stopped.
/// Every instruction is checked before it runs, so nothing but the bus
/// latches changes. The caller restores those.
fn record(start: &Cpu, sys: &mut System) -> Option<Pass> {
    let clock = (
        sys.clock.cycles,
        sys.clock.absolute,
        std::mem::replace(&mut sys.clock.next_event, i32::MAX),
    );
    let entry = Latches::of(sys);
    let mut cpu = start.clone();
    let mut steps = Vec::with_capacity(MAX_STEPS);
    let mut complete = false;
    while !complete && steps.len() < MAX_STEPS {
        let Some(mut source) = reads(&cpu, sys) else {
            break;
        };
        let before = sys.clock.cycles;
        let opcode = cpu.fetch_opcode(sys);
        cpu.pc = cpu.pc.wrapping_add(1);
        sys.cpu_pc_base = sys.cpu_pc_base & 0xffff_0000 | u32::from(cpu.pc);
        super::table::execute(&mut cpu, sys, opcode);
        if let Some(Source::Beam(value)) = &mut source {
            *value = sys.beam_status(sys.clock.cycles - FAST);
        }
        steps.push(Step {
            cpu: cpu.clone(),
            clocks: sys.clock.cycles - before,
            source,
            latches: Latches::of(sys),
        });
        complete = cpu == *start;
    }
    (sys.clock.cycles, sys.clock.absolute, sys.clock.next_event) = clock;
    let code = *code(sys, start.pc)?;
    (complete && Latches::of(sys).fetches_like(&entry)).then_some(Pass { entry, code, steps })
}

/// The program at `pc`, if it lies well within one mapping block.
fn code(sys: &System, pc: u16) -> Option<&[u8; CODE]> {
    if usize::from(pc & 0xfff) + CODE > 0xffc {
        return None;
    }
    match sys.cpu_pc_window? {
        PcWindow::Rom(base) => {
            let start = usize::try_from(base + i64::from(pc)).ok()?;
            sys.cart.rom().get(start..)?.first_chunk()
        }
        PcWindow::Wram(base) => sys.wram.get(base + usize::from(pc)..)?.first_chunk(),
        PcWindow::Sram(_) => None,
    }
}

/// The memory read by the next instruction, or `None` if it may do
/// anything besides changing registers.
#[expect(clippy::option_option, reason = "most instructions read nothing")]
fn reads(cpu: &Cpu, sys: &mut System) -> Option<Option<Source>> {
    let &[opcode, low, high, bank] = code(sys, cpu.pc)?.first_chunk()?;
    let operands = u16::from_le_bytes([low, high]);
    let address = match opcode {
        // CMP, AND and LDA long.
        0x2f | 0xaf | 0xcf => u32::from(bank) << 16 | u32::from(operands),
        _ => match idle::polls(cpu, opcode, operands)? {
            Some(address) => address,
            None => return Some(None),
        },
    };
    if address & 0xfff == 0xfff {
        return None;
    }
    match sys.target(address) {
        Target::Wram(index) => {
            let bytes = *sys.wram.get(index..)?.first_chunk()?;
            Some(Some(Source::Work(index, bytes)))
        }
        Target::Sa1(_) | Target::Sram(_) => sys
            .sa1
            .as_ref()?
            .board
            .host_can_poll(address)
            .then(|| Some(Source::Shared(address, shared(sys, address)))),
        // BIT and LDA of a single byte.
        #[cfg(not(feature = "registers"))]
        Target::Io(0x4212) if cpu.m() && matches!(opcode, 0x2c | 0xad | 0xaf) => {
            Some(Some(Source::Beam(0)))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "host_wait_tests.rs"]
mod tests;
