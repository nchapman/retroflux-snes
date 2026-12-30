# Checking retroflux-snes

The SDK boundary and machine owner are in `src/lib.rs`. The machine uses
checked CPU decoders, timed DMA/HDMA, PPU rendering and SPC700/DSP audio.
See the [implementation plan](../PLAN.md) for device boundaries. Start with
`src/bus.rs`, `src/clock.rs` and `src/system/events.rs` for CPU/device
ordering. Cartridge mapping belongs in `src/cart.rs`; machine restore belongs
in `src/state/`, not the host's battery buffer. The export adapts geometry,
not CPU, PPU or audio behavior. Leave `RETROFLUX_SNES_ROM` and `IPL_REPLAY` unset
for public checks.

## Audio qualification

- **Hardware fidelity.** Check the order of DSP phases, BRR history and echo feedback in `src/apu/dsp/tests.rs`. Emulator parity alone cannot establish the response of a console's analog output. Independent hardware captures are still needed.
- **Signal integrity.** Compare grouped and single clocks at every sync phase. Round-trip the active DSP pipeline and verify FIFO order across a full batch. Preserve intermediate narrowing, not just the final saturation.
- **Playback quality.** Capture the 32,040 Hz guest output before host conversion. Check queue depth, underruns, drops and latency separately on desktop and handheld. Level-matched listening during pause, resume and rate changes is still needed.

For an output-preserving change require identical sample counts, PCM digests
and restored output, and no new steady-state allocations. The historical
[paired calibration](https://github.com/nchapman/retroflux/blob/c3f47c0b7dec7b9ec516ce0c4f8c6b4bda75ba4e/docs/dsp.md#post-review-calibration)
measured 200,230 ns p95 per synthetic frame on `lorom-65c816-spc700`.
Use that result as a reference, not a portable time limit. Recalibrate with
identical builds on the test host, then alternate base and candidate.
Investigate repeatable slowdowns outside the same-build noise on each
workload. Record intentional sound changes against a separate audio baseline.

## Public checks

Start with `mise run check`. The two lint reviews, `mise run lint:strict`
and `mise run lint:complexity`, are advisory. Inspect panic paths and large
functions in context. Explain surprising timing constants with a regression
test. For a fast path, compare against simple execution both inside its safe
window and at the first event that must stop it.

`check` builds the debug workspace before explicitly running
`cargo test --locked --test parity -- --ignored`. This test loads that trusted
export and runs the original counter cartridge alongside the native session.
It compares AV, both pads via WRAM, VRAM, v2 state bytes and battery data
across restore, reset and a fresh load. The [C ABI tests](../libretro/src/tests.rs)
change width and overscan in one load, reject and retry height updates, and
check that soft reset preserves the host save and its address. They also
submit a corrupt, full-size snapshot to `retro_unserialize`, then compare
state bytes, battery data and the next step against a live native session.

The Retroflux contributors’ [bridge at b6e28c7](https://github.com/nchapman/retroflux/blob/b6e28c7e5c8a34e2c0f70a4aa0071c7bad9da032/crates/retroflux-libretro-export/src/ffi/callbacks.rs#L253-L304)
compares [nominal modes](https://github.com/nchapman/retroflux/blob/b6e28c7e5c8a34e2c0f70a4aa0071c7bad9da032/crates/retroflux-libretro-export/src/geometry.rs#L52-L80).
With a fixed 256-dot base and 512-dot maximum, width-only changes are local:
a frontend declining `SET_GEOMETRY` rejects a height change, not hires.
[Headless tests](../tests/headless.rs) exercise the same `Core` with a
restrictive SDK sink. On a width refusal, keep the main dot of each wide pair
or double each narrow dot, then retry on the next differing picture. This is
an adapter fallback, not a claim about Snes9x filtering or hardware behavior.

Library tests also check the pre-migration running v2
snapshot digest and compare the same generated SPC700 handlers under
single-cycle and batched schedules across timer, port and DSP deadlines.

- `mise run coverage` requires at least 90% total native line coverage from
  library and integration tests with default features. CI installs `cargo-llvm-cov` 0.9.1 and
  `mise exec -- rustup component add llvm-tools-preview`. Inline tests
  contribute to the total. Look for missed branches in image validation,
  restore and device scheduling, not a target percentage.
- `mise run audit` needs `cargo-deny` (tested with 0.22.3) and current
  RustSec data. It checks advisories, licenses, duplicate versions and
  sources, including development dependencies. Inspect warnings and review
  [the policy](../deny.toml) on lockfile changes. The [export check](../tools/audit_export.py)
  separately
  reviews exact license expressions for the locked normal/build dependencies
  on all targets, including the SDK. It does not clear the core's own sources,
  native libraries or binary distribution rights.

Install both tools before `mise run release:check`, which also needs trusted
private inputs. A public check cannot establish frozen gameplay parity.

## Parallel verification

With trusted private inputs, run independent cases concurrently:

```sh
mise run verify -- --jobs 4
mise run verify:full -- --jobs 4
```

Both default to one case at a time. The full task applies the same limit
(1–32) to gameplay, transitions and save checks in sequence. Each case can
launch multiple core processes. Reduce the limit if memory is tight or
workers time out. Reports keep suite order, but stderr can interleave.
Use serial runs for lifecycle timings; benchmark and profiler trials are
not parallelized.

## Inspect register accesses during frozen gameplay

From this checkout with private [acceptance inputs](../suites/gameplay/README.md):

```sh
umask 077
mkdir -p target
mise run coverage:registers > target/registers.json
jq '.routes[] | {suite, id, frames, addresses: (.registers | length)}' target/registers.json
jq '.io.registers[] | select(.writes.count > 0 and .reads.count == 0)' target/registers.json
```

Pinned Lab verifies the complete group and pipes the private workload to
the [native runner](../examples/registers.rs). It rechecks input identities
and plays every step from a fresh load using SDK defaults. No reference,
new recordings, external saves or decision server. Keep reports private:
they include case and input identities. Use only successful output. The
runner rejects incomplete rosters, option overrides, workloads over 512 KiB
and groups over 750,000 steps. The shared workload reader checks the exact
public acceptance roster before replay. Archive replay requires the exact exported
member name and matching content identity, even when other files have identical
bytes. Each loaded cartridge must select NTSC. Use trusted, immutable files:
the runner
preflights file sizes (64 MiB each) and limits ROMs to 64 MiB. Lab's archive
and recording readers reopen paths; don't modify inputs during verification
or replay.

Banks `$00–$3f` and `$80–$bf` fold to bank zero. The ranges are
`$2100–$21ff`, `$4016–$4017`, `$4200–$421f` and `$4300–$437f`.
Counts CPU data bytes, DMA/HDMA A-bus accesses in range (including table
reads), and B-bus transfers with eight-bit port wrap. Excludes instruction
bytes, direct inspection, bookkeeping and transfers without a modeled bus
transaction. The separate TAS diagnostics are not part of acceptance.

In `retroflux-snes.register-coverage.v1`, each route lists sorted numeric
addresses. `io.registers` combines all routes. Each direction has a `count`
and byte masks `seen_zero` and `seen_one` (bits observed clear or set at
least once). Reads include open bus; writes include ignored values. Missing
rows mean unobserved, not unused. These candidate-only observations prove
neither device effects nor reference parity. They do not affect the Rust
line coverage gate. The `registers` feature is off in ordinary builds.

## Comparing throughput

The default run uses three original LoROM probes. `lorom-bg1` and `lorom-wide`
increment direct-page RAM with BG1 enabled, the latter in pseudo-hires with
overscan. `lorom-65c816-spc700` runs mixed-width register operations under
forced blank while an uploaded SPC700 program increments a 16-bit counter
and reports its high byte through an APU port.

The digest includes AV changes. `lorom-wide` now negotiates 512 dots on
both paths, so its digest differs from the old native 256-dot metadata.
At `771740e`, running the same benchmark with `ExportCore` instead of `Core`
reproduces the new digest for all three probes. Compare like-for-like
rasters; do not drop AV or pixel checks to force a match.

From a trusted checkout, run the probes or compare against a compatible local
revision:

```sh
cargo run --release --locked --example bench
mise run bench:compare -- HEAD --pairs 4
```

For authorized private NTSC acceptance inputs, pipe a verified Lab export
directly to either command. Unlike register coverage, these commands accept
a filtered selection. Use the same file, frame, archive and default-option rules
as above. Keep workload JSON, diagnostics and results private.

```sh
set -o pipefail
mise run lab -- suite workload --json --suite ntsc --case "$CASE" |
  cargo run --release --locked --example bench -- --workload
mise run lab -- suite workload --json --suite ntsc --case "$CASE" |
  mise run bench:compare -- --base HEAD --workload - --timeout 600 --json
```

Synthetic trials warm up for 30 steps and time 600. Replay trials preload
one recording at a time and measure from step one. The SDK times native
steps with counting sinks, then replays separately to hash AV callbacks,
the final snapshot and persistent data. The example emits one JSON line per
case; `bench:suite` remains a separate Lab timing workflow.

The pinned Lab `bench-compare` command executes both revisions. Use Python 3,
Git and tar on an idle machine. It copies only the self-contained current
[example](../examples/bench.rs) into the archived base; both locked manifests
must already support the same SDK benchmark and workload APIs. Runs alternate
order and must match case names, frame counts and digests before reporting
median paired change (negative is faster), frame percentiles and slowest
60-step windows. Matching digests are not hardware verification.

## Profile one bottleneck

Run on an idle host with trusted frozen NTSC inputs. Choose a fresh local
output directory for each command; the default is under `target/profiles`.

```sh
mise run profile -- --suite ntsc --output target/profiles/map
mise run profile -- --case sparkster --first 1500 --frames 240 --sample --repeat 10
mise run profile:compare -- --base HEAD --case sparkster --first 1500 --frames 240
```

Open `index.html` locally. Sort by p95, select a game, then zoom to its
slowest 60 frames. The counter overlay and histogram follow the selection;
the flame graph covers the captured interval. Re-run with a smaller range
for narrower sampling. Keep all captures private. Lab validates the raw measurements
(`capture.json`, plus `base.json` for paired runs) and renders HTML and
`report.json` offline.

The Lab `profile capture` command builds separate locked release targets:

- Timing starts from power-on with exact pre-roll and one-based frame indices.
  Each pass also checks a fresh full-route SDK benchmark digest outside the
  measured window. The digest-only API avoids a second, discarded timing
  run. Bases predating that API use the original full benchmark for the
  same digest. `--timing-only` skips counters.
- `--features profile` gathers [work counts](../src/profile.rs), not timings.
  In the indexed PPU, blend candidates include inactive dots; `math_pixels`
  counts actual enabled math including fixed-palette paths. Sub operands count
  supplied colours irrespective of math enable. Empty sub spans count complete
  eight-dot groups. Select one case for per-opcode series; unused opcodes are
  omitted. Suite captures aggregate instruction totals before sending data
  to the driver. Never use the instrumented build for release timings or exports.
- `--sample` requires one case and macOS `sample` or Linux `perf` with
  permission to attach. It retains only `profile_window` stacks, excluding
  load, pre-roll and verification. Increase repeats for short selections.
  For Rust v0 names use `rustfilt` or a compatible LLVM/GNU demangler.

`profile:compare` **executes the trusted base** with the current profiling
example and its own manifest and lockfile. Use a compatible base. Each run
extracts fresh source and builds the base in a temporary directory. Eight
alternating pairs are the default; increase `--trials` for noisy workloads.
Change is the median of paired trial-total percentage changes. Fewer than
six pairs are always inconclusive. Otherwise look for a 95% median interval
entirely outside ±2% and confirm across games. Do not substitute a digest
match or a short interval for `mise run verify:full`.

### Challenge a ranking

Run these offline on the raw capture, not the rendered report:

```sh
sh tools/lab.sh profile opportunities --input target/profiles/map/capture.json
sh tools/lab.sh profile explain --input target/profiles/map/capture.json \
  --case ntsc/clay-fighter --first 2350 --frames 240 --counter dist.ppu.tile_height.1
```

Compare a second case with different work. For independent sampled windows
from one build, repeat `--input` on `profile opportunities` or `profile report`.
Check that the builds actually match, especially for dirty checkouts.

For example, with the probes on top of `bdcb75c`, in the 240 steps starting
at 2350 in Clay Fighter, 98% of tile runs were one row high and 94% of
nonempty flushes came from CGRAM. One-row counts varied little (about 20,300
per step); a ranking by timing correlation alone missed how common they were.
In Super Turrican 2 starting at 1200, CGRAM still triggered 98% of flushes
but only 55% of tile runs were one row high. Check **both** distributions:
these are separate counts, not a per-write attribution. In the same windows
81% of Clay Fighter CPU back edges were already folded versus none in Super
Turrican 2. Don't treat guest counts as host dispatch cost.

Inspect the correlation of adjacent changes as well as raw levels. A strong
association confined to levels can just mark a phase. Neither proves cause.
Check callers and alternate explanations before testing a general change
with paired release timings and parity checks.

### SNES work distributions

`--features profile` adds 72 fixed distribution series to both summary and single-case
counts. Each `dist.<group>.<bucket>` is a count for one host step, including
zero. Split at the **last** dot. Sum a bucket across the selected frames,
then divide by the sum of its group for its share. Buckets within a group
are exclusive and exhaustive; different groups are separate views, not a
cross-tabulation. Counters are collected once, not once per timing trial.

| Group (after `dist.`) | Buckets | One observation |
| --- | --- | --- |
| `ppu.tile_height` | `1`, `2`, `3-7`, `8` | Rows in one visible-width tile run |
| `ppu.tile_path` | `direct`, `indexed`, `clipped`, `other` | Dispatch for that same run |
| `ppu.flush_size` | `1`, `2`, `3-7`, `8plus` | Visible lines in one nonempty flush |
| `ppu.flush_cause` | `cgram`, `window`, `color`, `frame`, `vram_dma`, `other` | Trigger for that same flush |
| `cpu.backedge_pattern` | `load`, `compare`, `threshold`, `other` | Taken backward 65C816 conditional branch |
| `cpu.backedge_target` | `wram`, `apu`, `hvbjoy`, `other` | Inferred data source of that loop |
| `cpu.backedge_activity` | `executed`, `folded` | Interpreted branch or iteration represented by batching |
| `spc700.backedge_pattern` | `mov_dp`, `mov_abs`, `compare`, `other` | Taken backward SPC700 conditional branch |
| `spc700.backedge_target` | `timer`, `port`, `other` | Inferred data source of that loop |
| `spc700.backedge_activity` | `executed`, `folded` | Interpreted branch or iteration represented by batching |
| `ppu.indexed_rows` | `blank_tile`, `covered`, `transparent`, `masked`, `partial`, `full` | One full-width indexed row, classified by actual exit or winning mask |
| `ppu.row_reuse` | `cold`, `invalidated`, `1-8`, `9-64`, `65-512`, `513plus` | One bitplane row decode request |
| `ppu.vram_write` | `changed`, `unchanged` | One accepted VRAM port byte write |
| `ppu.sub_usage` | `used`, `unused` | One supplied subscreen pixel in a non-interleaved indexed main resolve sourcing the subscreen |
| `ppu.sub_pass_pixels` | `no_math`, `no_overlap`, `used` | All pixel positions in that resolve, classified together by whole-pass demand |
| `cpu.headroom` | `blocked`, `1-47`, `48-95`, `96-255`, `256plus` | Scheduler budget in master clocks before each actual opcode fetch |
| `dsp.sync_clocks` | `zero`, `1-3`, `4-31`, `32plus` | Requested clocks per DSP run call |
| `dsp.voice_path` | `zero_env`, `noise`, `gaussian` | Voice output path before scaling |
| `dsp.voice_output` | `silent`, `nonzero` | Same voice step after scaling, before channel volumes |
| `dsp.echo_input` | `silent`, `signal` | Stereo FIR result before echo volume; silent requires both channels zero |

Use Lab's **Work by game** or `profile breakdown --input map/capture.json
--counter dist.ppu.sub_pass_pixels.no_math` to compare volume with share.
The producer keeps dense v1 when possible, otherwise packs repeated counts
as v2 runs. Neither form drops idle series. If the capture still exceeds
32 MiB or 16,777,216 counter values, narrow the selection.

`covered` means rejected **before** decode; `masked` means a nontransparent
row wrote nothing. Both blank tiles and covered rows already avoid work.
Reuse keys combine wrapped VRAM row address and bit depth before flipping
or colouring. The first request per host step is cold. A changed byte of
any contributing plane pair since the last request invalidates it, even
if restored. Otherwise the gap counts requests (immediate repeat = 1),
not distinct keys, cache hits or savings.

Only `no_math` has no active math anywhere in the pass. In `no_overlap`
math was active but no supplied pixel coincided with it. Even a single
consumed pixel places the entire pass in `used`. Do not infer skippable
passes from unused pixel counts alone. Likewise scheduler room ignores
fetch eligibility, instruction effects and folded iterations; silence
does not imply that DSP state or memory traffic can be skipped.

Tile runs include ordinary and offset backgrounds and objects on either
screen, before transparency/depth rejection. Mosaic cells and Mode 7 samples
are not tile runs. `direct` is the short plain-background indexed fast path
(one or two rows, counted once); `indexed` is the general full-width indexed
path, including blank-tile skips. Add both for all full indexed runs.
`clipped` means fewer than eight columns, `other` full non-indexed runs.
Flushes count after visible-height clipping, even if blank or reused.
Triggers are changed palette entries, window selection/bounds/logic,
colour math or fixed colour registers, end of frame, pre-VRAM DMA and all
other triggers (including layer enables and object updates), respectively.
Empty flush requests never count.

Back edges land strictly before the branch opcode by signed relative
displacement. Exclude unconditional jumps, self-branches and fallthrough.
Pattern and target are **polling candidates**, not verified waits. They
inspect the loop body at branch completion without bus reads. A target is
the first data byte's mapping, not the branch destination. Unknown bodies
contribute to both `other` buckets; known patterns can also read other
memory. No loop bytes, addresses or per-program identifiers are exported.

- CPU: one direct-page or absolute load or compare (A/X/Y), long LDA or CMP,
  `SEP #$20` followed by absolute LDA (`load`), or LDA followed by immediate
  CMP of the current accumulator width (`threshold`). Recognize bodies within
  one mapped fetch block. Respect
  direct page, data bank and mirrors, including APU communication ports
  and display/joypad status (`hvbjoy`).
- SPC700: one direct-page or absolute MOV into A/X/Y, or CMP of A/X/Y
  against such an operand, followed by a flag branch. Respect direct-page
  relocation; `timer` means timer output and `port` means CPU input port.
  Code overlapping I/O or reset vectors is unclassified. Taken conditional
  bit, compare-and-branch and decrement branches count under `other`.
- Each folded, taken polling iteration contributes one branch to
  **all three** groups for its processor, including `folded` rather than
  `executed`. The initial interpreted branch still counts as `executed`.
  In CPU port loops, a final untaken BNE still counts as an instruction
  but not a back edge. A folded compare still synchronizes the SPC700 at
  **every byte read**; folding removes CPU dispatch, not audio work.
  For byte LDA of HVBJOY followed by BMI/BPL, VBlank stays constant
  between scheduler events. Only the last load is needed, at its original
  clock so HBlank and the data latch are correct. Register coverage builds
  interpret both kinds of I/O loops to observe every read.
  WAI repeats and folded index updates are instructions, not back edges.
  Tracing disables batching. SPC700 branch completion can fall in a different
  host step from opcode fetch.

### Worked example: colour math and CPU waits

The following 240-frame windows on the `5c738c3` baseline illustrate how to
choose what to measure. Reproduce with `mise run profile -- --case ID --first
FRAME --frames 240 --sample --repeat 12`. Sample counts vary by host.

- `earthworm-jim`, frame 1420: 193 of 851 in-window samples ended in the
  indexed blend loop. About 55,905 candidate pixels per frame yielded only
  29,129 enabled math pixels. Dispatch common effects once per span and
  skip inactive colour operations, not depth or window resolution.
- `clay-fighter`, frame 2350: palette updates accounted for 46 of 828
  samples even though the subscreen blend count was zero. Full brightness
  permits a channel shuffle; other brightness levels still use scaled tables.
- `super-turrican-2`, frame 1200: CPU execution accounted for 134 of 708
  leaf samples. Roughly 3,374 direct loads and 1,684 immediate compares per
  frame prompted a separate check of taken back edges across the route.
  Only batch complete, stable WRAM polls before the next deadline. The
  WRAM shortcut must reject I/O. For `SEP #$20; LDA abs; BPL/BMI`, folding
  starts only once the accumulator is already narrow, and charges the full
  SEP cost on every iteration. The separate I/O paths above also leave
  the iteration that reaches an event to the interpreter.

Recheck the **whole** route with `mise run profile:compare -- --base 5c738c3
--case ID --trials 10`. Window samples guide the investigation; they do not
measure the speedup. Compare the suite with the pinned oracle separately.
