//! Guest work, not host timings. Counters belong to the calling thread, not
//! the machine or its save state. Run one machine synchronously between reads.
//!
//! - CPU and SPC700 opcode suffixes are hexadecimal. CPU counts include the
//!   instructions represented by folded index updates and whole polling loops,
//!   including each repeated WAI period (the interpreter's convention, not
//!   hardware retirements). Data bytes include stack, pointers and MMIO but
//!   exclude instruction fetches and DMA. SPC700 counts at fetch, not on
//!   resumption. SPC bus bytes include fetches, stack and MMIO. SPC cycles
//!   and bus calls include the boot service, but its direct RAM bookkeeping
//!   and DSP accesses are not SPC bus calls.
//! - Scheduler clocks are master clocks including stalls. Events count actual
//!   dispatches; PPU lines count scanline ends, including vertical blank.
//!   Mode lines count main-screen composition only. Subscreen, forced blank
//!   and snapshot reuse are separate; repeated draws count again.
//! - DMA counts channel starts and byte slots charged (including suppressed
//!   WRAM writes), not requested lengths. HDMA counts channel payload transfers
//!   and their bytes, excluding table descriptors and skipped lines.
//! - DSP samples are stereo pairs computed before output buffering/resampling.
//!   Voice steps count V3c evaluations, even with zero envelope. Interpolations
//!   exclude noise and silent envelopes; each BRR decode processes four samples.

use std::cell::Cell;
use std::collections::BTreeMap;

macro_rules! counters {
    ($($id:ident => $name:literal),+ $(,)?) => {
        pub(crate) enum Counter { $($id),+ }
        const NAMES: &[&str] = &[$($name),+];
    };
}

counters! {
    MasterClocks => "scheduler.master_clocks",
    Events => "scheduler.events",
    DataRead => "cpu.data_read_bytes",
    DataWrite => "cpu.data_write_bytes",
    DmaTransfers => "dma.transfers",
    DmaBytes => "dma.bytes",
    HdmaTransfers => "hdma.transfers",
    HdmaBytes => "hdma.bytes",
    Lines => "ppu.lines",
    Blank => "ppu.blank_lines",
    Reused => "ppu.reused_lines",
    Subscreen => "ppu.subscreen_lines",
    SpcRead => "spc700.bus_read_bytes",
    SpcWrite => "spc700.bus_write_bytes",
    SpcCycles => "spc700.cycles",
    Empty => "ppu.empty_sub_spans",
    BlackFixed => "ppu.black_fixed_candidates",
    Indexed => "ppu.indexed_pixels",
    Fixed => "ppu.fixed_palette_pixels",
    Blend => "ppu.blend_candidates",
    Active => "ppu.math_pixels",
    Other => "ppu.sub_operands",
    Half => "ppu.half_candidates",
    Samples => "dsp.samples",
    Voices => "dsp.voice_steps",
    Interpolations => "dsp.interpolations",
    BrrDecodes => "dsp.brr_decodes",
}

pub(crate) use Counter::*;

const MODES: [&str; 8] = [
    "ppu.mode0_lines",
    "ppu.mode1_lines",
    "ppu.mode2_lines",
    "ppu.mode3_lines",
    "ppu.mode4_lines",
    "ppu.mode5_lines",
    "ppu.mode6_lines",
    "ppu.mode7_lines",
];

// Make static names at compile time. Even the first frame needs no string
// interning, formatting or shared name cache.
macro_rules! opcode_names {
    ($prefix:literal) => {{
        macro_rules! row {
            ($hi:literal) => {
                [
                    concat!($prefix, $hi, "0"),
                    concat!($prefix, $hi, "1"),
                    concat!($prefix, $hi, "2"),
                    concat!($prefix, $hi, "3"),
                    concat!($prefix, $hi, "4"),
                    concat!($prefix, $hi, "5"),
                    concat!($prefix, $hi, "6"),
                    concat!($prefix, $hi, "7"),
                    concat!($prefix, $hi, "8"),
                    concat!($prefix, $hi, "9"),
                    concat!($prefix, $hi, "a"),
                    concat!($prefix, $hi, "b"),
                    concat!($prefix, $hi, "c"),
                    concat!($prefix, $hi, "d"),
                    concat!($prefix, $hi, "e"),
                    concat!($prefix, $hi, "f"),
                ]
            };
        }
        [
            row!("0"),
            row!("1"),
            row!("2"),
            row!("3"),
            row!("4"),
            row!("5"),
            row!("6"),
            row!("7"),
            row!("8"),
            row!("9"),
            row!("a"),
            row!("b"),
            row!("c"),
            row!("d"),
            row!("e"),
            row!("f"),
        ]
    }};
}

const CPU_NAMES: [[&str; 16]; 16] = opcode_names!("cpu.opcode.");
const SPC_NAMES: [[&str; 16]; 16] = opcode_names!("spc700.opcode.");

struct Counts {
    named: [Cell<u64>; NAMES.len()],
    modes: [Cell<u64>; MODES.len()],
    cpu: [Cell<u64>; 256],
    spc: [Cell<u64>; 256],
}

thread_local! {
    static COUNTS: Counts = const { Counts {
        named: [const { Cell::new(0) }; NAMES.len()],
        modes: [const { Cell::new(0) }; MODES.len()],
        cpu: [const { Cell::new(0) }; 256],
        spc: [const { Cell::new(0) }; 256],
    } };
}

pub(crate) fn add(counter: Counter, n: u64) {
    COUNTS.with(|counts| counts.named[counter as usize].update(|v| v + n));
}

pub(crate) fn mode_lines(mode: u8, n: u64) {
    COUNTS.with(|counts| counts.modes[usize::from(mode)].update(|v| v + n));
}

pub(crate) fn cpu_opcode(opcode: u8, n: u64) {
    COUNTS.with(|counts| counts.cpu[usize::from(opcode)].update(|v| v + n));
}

pub(crate) fn spc_opcode(opcode: u8) {
    COUNTS.with(|counts| counts.spc[usize::from(opcode)].update(|v| v + 1));
}

/// Discard all work on this thread, e.g. after preroll.
pub fn reset() {
    COUNTS.with(|counts| {
        for cell in counts
            .named
            .iter()
            .chain(&counts.modes)
            .chain(&counts.cpu)
            .chain(&counts.spc)
        {
            cell.set(0);
        }
    });
}

/// Return and clear this thread's counts, including zeroes for idle series.
pub fn take() -> BTreeMap<&'static str, u64> {
    collect(true)
}

/// Clear all counts but only return device counters and instruction totals.
/// Suite profiles do not need 512 per-opcode series on every frame.
pub fn take_summary() -> BTreeMap<&'static str, u64> {
    collect(false)
}

fn collect(opcodes: bool) -> BTreeMap<&'static str, u64> {
    COUNTS.with(|counts| {
        let mut result = BTreeMap::new();
        for (names, cells) in [(NAMES, &counts.named[..]), (&MODES[..], &counts.modes[..])] {
            for (&name, cell) in names.iter().zip(cells) {
                result.insert(name, cell.take());
            }
        }
        for (total, names, cells) in [
            ("cpu.instructions", &CPU_NAMES, &counts.cpu),
            ("spc700.instructions", &SPC_NAMES, &counts.spc),
        ] {
            let mut instructions = 0;
            for (&name, cell) in names.as_flattened().iter().zip(cells) {
                let n = cell.take();
                instructions += n;
                if opcodes {
                    result.insert(name, n);
                }
            }
            result.insert(total, instructions);
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_reset_and_take_are_thread_local_and_clear_every_series() {
        reset();
        cpu_opcode(0xff, 7);
        std::thread::spawn(|| {
            assert!(take().values().all(|&v| v == 0));
            cpu_opcode(0xff, 1);
        })
        .join()
        .unwrap();
        assert_eq!(take()["cpu.opcode.ff"], 7);
        for opcode in 0..=255 {
            cpu_opcode(opcode, u64::from(opcode));
            spc_opcode(opcode);
        }
        let counts = take();
        for opcode in 0..=255u8 {
            assert_eq!(
                counts[format!("cpu.opcode.{opcode:02x}").as_str()],
                u64::from(opcode)
            );
            assert_eq!(counts[format!("spc700.opcode.{opcode:02x}").as_str()], 1);
        }
        assert_eq!(counts["spc700.instructions"], 256);
        assert_eq!(counts["cpu.instructions"], 255 * 128);
        assert!(take().values().all(|&v| v == 0));
        cpu_opcode(1, 23);
        spc_opcode(0);
        mode_lines(7, 2);
        add(Events, 3);
        reset();
        assert!(take().values().all(|&v| v == 0));
    }
}
