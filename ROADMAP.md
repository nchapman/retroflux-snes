# Roadmap

- **L0 — adapters implemented.** One Rust machine serves native and libretro
  hosts. Original LoROM probes compare RGB565 output, audio and battery RAM,
  including 512-dot pictures and accepted/rejected overscan.
- **L1 — reference baseline frozen.** The [NTSC plan](suites/gameplay/README.md)
  covers 50 games from power-on (106,560 steps). `shared-snes` adds 100
  required gameplay routes. Reference self-replay and a
  deliberate AV mismatch are controls, not evidence of candidate parity.
  Independent reproduction on another machine remains outstanding.
- **L2 — machine implemented, validation ongoing.** The CPU, bus, scheduler,
  DMA/HDMA, PPU, SPC700/DSP and two pads run cartridge programs. Keep adding
  isolated timing and rendering probes for first divergences. The presence
  of PAL timing does not establish PAL compatibility.
- **L3 — verify each release candidate.** Build the locked export and run
  `mise run verify:full` with trusted inputs. Report revision, lock digest,
  matched/differing/blocked counts and the first differing step and channel.
  The Mega Man X highway at step 1,800 is a fast diagnostic, not a substitute
  for every acceptance route through its endpoint. Keep TAS diagnostics separate.
- **L4 — verify lifecycle behavior on every release candidate.**
  Original programs exercise v2 snapshots across native and exported hosts,
  including resumed pixels, stereo samples, WRAM, VRAM, volatile SRAM and a
  newer host battery save. Run acceptance transitions for reset and full-context
  replay. The separate save-discovery pass must exercise battery restart,
  save ownership and full-context restore on at least one route. A skip at
  the midpoint does not count as evidence. RTC, expansion boards
  and special controllers are outside this release scope. The [workspace](Cargo.toml)
  and [core metadata](libretro/core-info.toml) declare [GPL-2.0-only](LICENSE).
  Retain Nick Chapman's [MIT starter notice](NOTICE-Retroflux) and follow the
  [distribution checklist](RELEASE.md#distribution) for each build.

## Cartridge compatibility gaps

Source assessment and synthetic probes, not gameplay evidence. The comparator is the
Snes9x contributors’ [libretro Snes9x 1.63, af870e0](https://github.com/libretro/snes9x/tree/af870e0e46e02c64818d02db221040cc06d4aafc).
Its [noncommercial license](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/LICENSE)
is separate. Observe behavior only; do not import code, tables or firmware.

- **PAL remains outside acceptance.** [Clock validation](src/clock.rs) and
  [field rollover](src/system/events.rs) use 312 lines (313 on long interlaced
  fields), retaining the pin’s short line on odd non-interlaced fields.
  Older PAL snapshots with an NTSC field length are rejected. Compare the reference’s
  [region choice](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2368-L2380),
  [counter selection](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2452)
  and [312-line PAL baseline](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/snes9x.h#L49-L50).
  Before claiming PAL, test field lengths, IRQ/VBlank timing, stereo counts,
  reset and state continuation with original probes and a separate PAL suite.
- **[Super FX](src/cart/gsu/mod.rs)** runs GSU code from ROM or shared RAM on
  standard LoROM boards up to 2 MiB. The instruction pipeline, cache, bank
  registers and planar pixel operations use the pin’s default weighted
  scanline budget. Cache fills, pixel writes and bus contention are not
  cycle-accurate. No title-specific timing adjustments are applied. Neutral
  launches do not validate later gameplay or special peripherals.
- **[Title overrides](src/cart/quirks.rs)** follow the pin for the line render
  position and initial RAM contents of 15 games. Lines sample their registers
  once, so mid-line effects still differ from hardware. Only NHL '94 has a
  gameplay route. The pin's remaining overrides are not applied: Uniracers
  object memory, Battle Grand Prix and Koryu no Mimi DMA timing, Circuit USA
  sound timing, Hitomi 3 RAM size, Winter Gold and title-selected boards.
- **Standalone Sufami Turbo base.** The SFC-ADX format signatures identify
  a supplied 256 KiB base cassette with empty slots. Its program only mirrors
  in the base banks. The two RAM windows overlap, with 32 KiB exported as
  save RAM and a 16 KiB volatile tail, following the pin's
  [single-image map](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2891-L2915).
  This does not supply a BIOS, attach games or implement combined images.
- **[SA-1](src/sa1.rs)** shares the 65C816 decoder and runs between
  S-CPU instructions. It has independent interrupt, memory and timer state.
  The mapper supports standard LoROM SA-1 headers, not BS-X combinations.
  Memory contention and timer timing are approximate. Neutral starts are
  tested separately from frozen gameplay; a matching boot is not evidence
  that later cartridge code or character conversion is accurate.
- **BS-X base cartridge.** The 1 MiB FastROM base board boots with eight
  4 KiB battery pages at `$10–17:5000–5FFF`, initially zero per the pin’s
  [`bsx.c`](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/bsx.c#L286-L298).
  This does not implement flash packs, dynamic mapping, PSRAM or streams.
- **Experimental cartridge devices.** [Header decoding](src/cart.rs) selects
  C4, the three DSP-1 mappings, DSP-2, DSP-4, OBC1, S-DD1, S-RTC and SPC7110. DSP-3 still
  fails at load. These devices were outside the original `ntsc` plan.
  Neutral launch comparisons do not establish playability. In particular,
  OBC1 object RAM does not provide a Super Scope controller.
- **[C4](src/cart/c4/mod.rs)** maps an 8 KiB volatile workspace in LoROM
  banks `$00–3F` and `$80–BF` at `$6000–7FFF`. Reset clears it; snapshots
  include it and battery saves do not. Cartridge DMA, math, sprite, tile and
  wireframe commands complete on the trigger write, without a firmware CPU
  or cycle-accurate busy timing. Transfers stop at the workspace boundary.
- **[DSP-1](src/cart/dsp1/mod.rs) and [DSP-2](src/cart/dsp2.rs)** run commands,
  not instructions or cycle-accurate busy timing. DSP-1 uses generated
  trigonometric samples and integer geometry rather than a chip ROM. In
  randomized comparisons its arithmetic, rotation, raster and targeting
  commands match the pin. Points projected at zero depth still differ, as
  do rare extreme viewport shifts.
  The diagnostic data-ROM dump (`$1F` and aliases) fails the step explicitly.
- **[DSP-4](src/cart/dsp4/mod.rs)** handles streamed road, window, lighting
  and sprite commands, including partial packets and raster replies across
  snapshots. The status port is always ready. Geometry and clipping are
  command-level approximations, not firmware or cycle-accurate simulation.
- **[S-DD1](src/cart/sdd1.rs)** decodes fixed-source ROM DMA one byte at
  a time. The [pinned DMA behavior](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/dma.cpp#L128-L157)
  treats any nonzero `$4801` as a one-shot request rather than gating each
  channel with `$4800`. This is not a claim of cycle-accurate chip timing.
  Snapshots preserve the registers, including pending requests and ROM page
  selections. Battery RAM remains a separate frontend save.
- **[SETA](src/cart/seta.rs)** uses a zero-filled 4 KiB save shared with
  the cartridge. ST010 runs commands `$01`–`$08` immediately. Generated
  angles and rotation coefficients can differ from the pin's lookups;
  ranking is bounded to 32 entries. ST011 provides packet framing, status
  and result clears, not a shogi engine. Its extra 28 KiB and packet cursor
  are volatile snapshot data. ST018 only reproduces the pin's observable
  handshake: `$3804` returns `$81` for idle and both known exchanges, and
  status is zero. There is no ARM execution or firmware. Matching a startup
  picture cannot establish support for later game logic. With automatic
  overscan, the adapter can report a height change one step earlier than
  the pin even for plain LoROM, despite matching pixels and audio.
- **[S-RTC](src/cart/srtc.rs)** uses 20 frontend RTC bytes separate from SRAM.
  Its deterministic initial date is 2000-01-01, not host local time. The clock
  advances once per 60 emulated NTSC fields (50 PAL), not while powered off.
  This differs from the pin's host seed and horizontal-counter tick site.
  Only the serial cursor, mode and fractional second rewind with a snapshot.
- **[SPC7110](src/cart/spc7110/mod.rs)** supports HiROM boards with and
  without the RTC-4513, including streamed text and planar graphics. Math
  and decompression do not model busy timing. As observed on the pin,
  `$4830` reads back but does not block SRAM writes. The optional clock
  follows the same deterministic field clock and save ownership as S-RTC.
  A neutral launch can stop at a static self-test prompt on both cores.

## Next steps when accuracy work resumes

**Before `shared-snes`: 50/50 `ntsc` routes matched.**
[Register coverage](docs/quality.md#inspect-register-accesses-during-frozen-gameplay)
found just 18 OAM reads (`$2138`) across three routes and 476 CGRAM reads
(`$213B`) across two. These counts don't establish correct readback.

Start with original probes under forced blank. Write known sprite and
palette bytes, reset the address, then compare successive reads with
pinned Snes9x. Check address increments and the open-bus bit on the high
palette byte. Preserve any mismatch as a regression test before changing
the PPU, then rerun the full NTSC suite.
