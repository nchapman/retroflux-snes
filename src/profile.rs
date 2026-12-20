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
//! - `dist.*` counts are per-bucket event counts. See docs/quality.md for
//!   populations, recognition limits and folded back edges.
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

mod reuse;
pub(crate) use reuse::{decode, vram_write};

use std::cell::Cell;
use std::collections::BTreeMap;

macro_rules! counters {
    ($($id:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum Counter { $($id),+ }
        const NAMES: &[(Counter, &str)] = &[$((Counter::$id, $name)),+];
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

    DspVoiceZero => "dist.dsp.voice_path.zero_env",
    DspVoiceNoise => "dist.dsp.voice_path.noise",
    DspVoiceGaussian => "dist.dsp.voice_path.gaussian",
    DspOutputSilent => "dist.dsp.voice_output.silent",
    DspOutputNonzero => "dist.dsp.voice_output.nonzero",
    DspSyncZero => "dist.dsp.sync_clocks.zero",
    DspSyncSmall => "dist.dsp.sync_clocks.1-3",
    DspSyncMedium => "dist.dsp.sync_clocks.4-31",
    DspSyncLarge => "dist.dsp.sync_clocks.32plus",
    DspEchoSilent => "dist.dsp.echo_input.silent",
    DspEchoSignal => "dist.dsp.echo_input.signal",
    CpuRoomBlocked => "dist.cpu.headroom.blocked",
    CpuRoomShort => "dist.cpu.headroom.1-47",
    CpuRoomOne => "dist.cpu.headroom.48-95",
    CpuRoomFew => "dist.cpu.headroom.96-255",
    CpuRoomLong => "dist.cpu.headroom.256plus",
    RowBlank => "dist.ppu.indexed_rows.blank_tile",
    RowCovered => "dist.ppu.indexed_rows.covered",
    RowClear => "dist.ppu.indexed_rows.transparent",
    RowMiss => "dist.ppu.indexed_rows.masked",
    RowPartial => "dist.ppu.indexed_rows.partial",
    RowFull => "dist.ppu.indexed_rows.full",
    SubNoMath => "dist.ppu.sub_pass_pixels.no_math",
    SubNoOverlap => "dist.ppu.sub_pass_pixels.no_overlap",
    SubConsumed => "dist.ppu.sub_pass_pixels.used",
    SubUsed => "dist.ppu.sub_usage.used",
    SubUnused => "dist.ppu.sub_usage.unused",
    VramSame => "dist.ppu.vram_write.unchanged",
    VramChanged => "dist.ppu.vram_write.changed",
    ReuseCold => "dist.ppu.row_reuse.cold",
    ReuseInvalid => "dist.ppu.row_reuse.invalidated",
    ReuseNear => "dist.ppu.row_reuse.1-8",
    ReuseMid => "dist.ppu.row_reuse.9-64",
    ReuseFar => "dist.ppu.row_reuse.65-512",
    ReuseDistant => "dist.ppu.row_reuse.513plus",

    TileHeight1 => "dist.ppu.tile_height.1",
    TileHeight2 => "dist.ppu.tile_height.2",
    TileHeight3to7 => "dist.ppu.tile_height.3-7",
    TileHeight8 => "dist.ppu.tile_height.8",
    TilePathDirect => "dist.ppu.tile_path.direct",
    TilePathIndexed => "dist.ppu.tile_path.indexed",
    TilePathClipped => "dist.ppu.tile_path.clipped",
    TilePathOther => "dist.ppu.tile_path.other",
    FlushCauseCgram => "dist.ppu.flush_cause.cgram",
    FlushCauseWindow => "dist.ppu.flush_cause.window",
    FlushCauseColor => "dist.ppu.flush_cause.color",
    FlushCauseFrame => "dist.ppu.flush_cause.frame",
    FlushCauseVramDma => "dist.ppu.flush_cause.vram_dma",
    FlushCauseOther => "dist.ppu.flush_cause.other",
    FlushSize1 => "dist.ppu.flush_size.1",
    FlushSize2 => "dist.ppu.flush_size.2",
    FlushSize3to7 => "dist.ppu.flush_size.3-7",
    FlushSize8plus => "dist.ppu.flush_size.8plus",
    CpuLoad => "dist.cpu.backedge_pattern.load",
    CpuCompare => "dist.cpu.backedge_pattern.compare",
    CpuThreshold => "dist.cpu.backedge_pattern.threshold",
    CpuOtherPattern => "dist.cpu.backedge_pattern.other",
    CpuWram => "dist.cpu.backedge_target.wram",
    CpuApu => "dist.cpu.backedge_target.apu",
    CpuStatus => "dist.cpu.backedge_target.hvbjoy",
    CpuOtherTarget => "dist.cpu.backedge_target.other",
    CpuExecuted => "dist.cpu.backedge_activity.executed",
    CpuFolded => "dist.cpu.backedge_activity.folded",
    SpcMovDp => "dist.spc700.backedge_pattern.mov_dp",
    SpcMovAbs => "dist.spc700.backedge_pattern.mov_abs",
    SpcCompare => "dist.spc700.backedge_pattern.compare",
    SpcOtherPattern => "dist.spc700.backedge_pattern.other",
    SpcTimer => "dist.spc700.backedge_target.timer",
    SpcPort => "dist.spc700.backedge_target.port",
    SpcOtherTarget => "dist.spc700.backedge_target.other",
    SpcExecuted => "dist.spc700.backedge_activity.executed",
    SpcFolded => "dist.spc700.backedge_activity.folded",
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

pub(crate) fn tile(lines: usize, path: Counter) {
    let height = match lines {
        1 => TileHeight1,
        2 => TileHeight2,
        3..=7 => TileHeight3to7,
        8 => TileHeight8,
        _ => unreachable!("tile runs span one to eight rows"),
    };
    add(height, 1);
    add(path, 1);
}

pub(crate) fn flush(lines: usize, cause: Counter) {
    let size = match lines {
        1 => FlushSize1,
        2 => FlushSize2,
        3..=7 => FlushSize3to7,
        _ => FlushSize8plus,
    };
    add(size, 1);
    add(cause, 1);
}

pub(crate) fn mode_lines(mode: u8, n: u64) {
    COUNTS.with(|counts| counts.modes[usize::from(mode)].update(|v| v + n));
}

pub(crate) fn cpu_opcode(opcode: u8, n: u64) {
    COUNTS.with(|counts| counts.cpu[usize::from(opcode)].update(|v| v + n));
}

pub(crate) fn spc_opcode(opcode: u8, n: u64) {
    COUNTS.with(|counts| counts.spc[usize::from(opcode)].update(|v| v + n));
}

/// Discard all work on this thread, e.g. after preroll.
pub fn reset() {
    reuse::clear();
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

/// Return device counters, distributions and instruction totals; clear all counts.
/// Suite profiles do not need 512 per-opcode series on every frame.
pub fn take_summary() -> BTreeMap<&'static str, u64> {
    collect(false)
}

fn collect(opcodes: bool) -> BTreeMap<&'static str, u64> {
    reuse::clear();
    COUNTS.with(|counts| {
        let mut result = BTreeMap::new();
        for &(id, name) in NAMES {
            result.insert(name, counts.named[id as usize].take());
        }
        for (name, cell) in MODES.into_iter().zip(&counts.modes) {
            result.insert(name, cell.take());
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
            spc_opcode(opcode, 1);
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
        spc_opcode(0, 1);
        mode_lines(7, 2);
        add(Events, 3);
        reset();
        assert!(take().values().all(|&v| v == 0));
    }
}
