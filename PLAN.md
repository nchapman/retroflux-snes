# SNES implementation plan

Build one deterministic Rust machine behind the native SDK and libretro export.
Target NTSC, plain LoROM and HiROM, standard joypads and software AV.
The design goals below are not a claim of full hardware accuracy. See the
[roadmap](ROADMAP.md) for gates and [gameplay verification](suites/gameplay/README.md)
for evidence.

## Oracle and scope

The [binary pin](retroflux.toml) identifies an official macOS ARM64 libretro
nightly, not a local build. Its version identifies [Snes9x 1.63 at af870e0](https://github.com/libretro/snes9x/tree/af870e0e46e02c64818d02db221040cc06d4aafc).
Build flags are not independently known. Keep the binary private. Respect the
[noncommercial license](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/LICENSE);
use the reference for observation, not code, tables, firmware or translated logic.
Use hardware documentation and original tiny programs for implementation.

Set `snes9x_overscan=auto` so geometry changes remain observable. Keep the
remaining effective options pinned in the lock. Don't force 60 Hz, a fixed
pixel width or an audio batch size. Defer PAL, further enhancement chips, MSU-1,
multitaps and special controllers. Identify unsupported boards explicitly;
a game title is not a mapper and an unsupported chip is not plain LoROM.

### Experimental cartridge observations

The experimental cartridge devices use the same Snes9x pin and noncommercial
[license and contributor credits](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/LICENSE#L47-L102)
as above. Consulted `memmap.cpp` for board identification and windows,
`c4emu.c` for C4 command interfaces and workspace layout,
`dsp.c` for command framing and numerical behavior, `obc1.c` for object
selection and packed attributes, `sdd1.c`, `ppu.cpp` and `dma.cpp` for S-DD1
mapping and transfer behavior, and `srtc.c`, `cpuexec.cpp` and the libretro
adapter for the serial clock and persistence contract. For SA-1, the same
revision's `sa1.cpp`, `sa1cpu.cpp`, `sa1hw.c` and `cpuops.cpp` describe bus
windows, DMA, interrupt vectors and interleaved execution. For SETA, observed
`memmap.cpp`, `seta.c` and the adapter for board selection, port behavior
and exported save size. ST010 uses generated integer trigonometry and a
reciprocal-depth projection, not reference data. Original cartridge
probes exercise ports, arithmetic, reset and snapshot continuation. No
reference code, data tables or chip firmware ship here. See the
[known differences](ROADMAP.md#cartridge-compatibility-gaps).

For SPC7110, the port and coding descriptions in Martin Korth’s
[Fullsnes](https://problemkaputt.de/fullsnes.htm#snescartspc7110datadecompressor3games)
are the hardware reference. The decoder generates the quantized probability
widths with integer recurrences and packs planes directly. Consulted the
pin’s `spc7110.c`, `getset.h`, `ppu.cpp` and `dma.cpp` for observable port,
mapping and DMA behavior and `controls.cpp` for exhausted serial reads.
Synthetic streams check all three formats independently of commercial images.

For Super FX, see the same revision’s [contributor credits](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/LICENSE#L109-L117),
`fxinst.h` and `fxemu.c` for register and timing observations. An original
instruction-counting loop distinguishes the automatic region setting from
forced PAL: it gets the same dispatch budget per line as NTSC, but more
lines per field. The CPU and GSU share cartridge RAM; snapshots exclude
only the host-backed prefix, not the remaining work or pixel storage.

## Machine boundaries

- **Clock and bus.** The machine owns an integer master clock. The 65C816
  requests timed reads, writes and internal cycles. The bus decodes 24-bit
  addresses, mirrors, WRAM, cartridge, save RAM and I/O; it owns access cost
  and bus latches. Keep ROM immutable. Validate mapping, header location,
  reset vector and size before reset. Test LoROM and HiROM behind the same
  interface.
- **CPU.** Test reset in emulation mode, native transitions, M/X widths,
  stack and bank wrapping, decimal arithmetic and interrupt entry with
  original programs. Poll interrupts at legal boundaries. WAI stops CPU
  work, not the clock. Trace the first wrong bus transaction, not just PCs.
- **Video and arbitration.** Derive scanline and field events from the master
  clock. Handle refresh stalls and DMA ownership even during CPU instructions.
  Transfer a byte at a time initially. Model eight channels, including HDMA
  initialization, repeat/indirect modes and conflicts with active DMA. A bulk
  copy must not skip a deadline. Test a transfer spanning HBlank and an NMI
  arriving while the bus is occupied.
- **PPU.** Separate register latches and memory ports from pixel composition.
  Start with forced blank, brightness and CGRAM, then Mode 1 tiles, scroll,
  OBJ evaluation and priorities. Preserve register changes before rendering
  affected pixels. Add windows, main/subscreen math, mosaics, Mode 7 and
  high resolution against failing probes. Keep interlace field history in
  machine state. Emit visible rows, never host pitch padding.
- **Sound.** Synchronize the SPC700 to master time with a rational remainder.
  Advance through both CPU port accesses and regular deadlines. Implement the
  boot handshake independently, then timers, DSP voices, BRR, envelopes,
  mixing and echo. Diagnose upload stalls before chasing missing pixels.
  Keep DSP history, sample phase and queued stereo data across steps.
- **Input and state.** Latch the supplied pad for the step; model serial
  reads and automatic polling separately. Keep battery storage distinct from
  snapshots. Save pending events, partially completed transfers, bus latches,
  controller shifts and AV history. Version the state and reject incompatible
  content before mutating the machine. Compare resumed output, not opaque
  Snes9x snapshot bytes.

## Sound processor startup

The [SPC700 boot service](src/apu/boot.rs) handles uploads without bundled
firmware. While enabled, the reset vector points to `$FFC0`; execution there
restarts the service. Warm entry at `$FFC2` uses X as the stack top and
clear limit for ordinary low-page RAM (`$01`–`$EF`). `$FFC9` announces readiness
without clearing RAM or changing the stack. Other entry points and non-vector
data reads see RAM, not a firmware overlay. Old v1 snapshots cannot safely
resume boot execution and are rejected.

## Snapshot boundary

[Version 2](src/state/mod.rs) is a fixed-width little-endian record using
`retroflux-state` cursors. It binds the input image by BLAKE3 before header
stripping or padding, checks the live direction option, and ends with a BLAKE3
checksum for corruption detection, not authentication. The loaded board alone
determines the volatile SRAM and cartridge-device suffix. ROM, persistent
SRAM and the SDK RTC region are not snapshot fields. Decode and validate a separate candidate, rebuild
derived render tables, then install the CPU and system together.

The host can capture at power-on, after reset or between completed steps, not
inside a CPU instruction or AV callback. A long DMA may leave a partially drawn
next field: preserve pending rows, both dot planes and HDMA cursors. Already
submitted pictures and drained stereo batches are not replayed. The receiving
host retains its accepted geometry. Check continuation with the same subsequent
inputs and battery contents, and test battery ownership separately with newer
bytes. Public adapter tests do not establish private gameplay parity.

## Oracle observations to test

These are behaviors of this revision, not universal hardware specifications.

| Source at the pinned revision | Regression target |
|---|---|
| [Frontend](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/libretro/libretro.cpp#L2270-L2325) and [presentation](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/libretro/libretro.cpp#L2476-L2625) | Input polling precedes the main loop. A step is not a count of video callbacks. Check timing, geometry, pixels and audio independently. Test frontend soft reset separately from cold boot. |
| [Scanline events](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/cpuexec.cpp#L275-L434) | The loop requests exit at VBlank (line 225 or 240), not field wrap. Test the first short step, the 1,360-clock short line versus normal 1,364 clocks, and auto-read after VBlank entry. Don't hard-code one field length. |
| [DMA](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/dma.cpp#L28-L51) | An HDMA event can interrupt a transfer on the same channel. Assert the next address and byte count, not only final VRAM. |
| [APU](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/apu/apu.cpp#L169-L202) | Sound advances on port reads, writes and scanline boundaries. Verify bidirectional handshake timing and stereo counts before comparing waveforms. |

## First-divergence loop

Start with the generated battery counter, then the frozen pilot. Build release
locally. Compare from clean power-on, locate the first differing step and
channel, then narrow it with a bounded trace of clock, scanline, owner,
address, value and interrupt flags. Turn the smallest reproducer into a
failing test. Fix shared machine behavior and rerun both adapters. Avoid
timing offsets fitted to recordings and pin changes. Reproduce a per-title
override only when the pin has the same one, in [`quirks.rs`](src/cart/quirks.rs).
Only optimize after measuring the same release replay before and after.
