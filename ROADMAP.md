# Roadmap

- **L0 — adapters implemented.** One Rust machine serves native and libretro
  hosts. Original LoROM probes compare RGB565 output, audio and battery RAM,
  including 512-dot pictures and accepted/rejected overscan.
- **L1 — reference baseline frozen.** The [NTSC plan](suites/gameplay/README.md)
  covers 50 games from power-on (106,560 steps). Reference self-replay and a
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

## Compatibility gaps outside NTSC acceptance

Source assessment at `259d798`, not gameplay evidence. The comparator is the
Snes9x contributors’ [libretro Snes9x 1.63, af870e0](https://github.com/libretro/snes9x/tree/af870e0e46e02c64818d02db221040cc06d4aafc).
Its [noncommercial license](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/LICENSE)
is separate. Observe behavior only; do not import code, tables or firmware.

- **PAL is not supported.** Region detection, advertised frame rate and APU
  ratios are region-aware. But [clock validation](src/clock.rs) and
  [field rollover](src/system/events.rs) still assume 262 lines (263 on long
  interlaced fields) and apply the NTSC short line. Compare the reference’s
  [region choice](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2368-L2380),
  [counter selection](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2452)
  and [312-line PAL baseline](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/snes9x.h#L49-L50).
  Before claiming PAL, test field lengths, IRQ/VBlank timing, stereo counts,
  reset and state continuation with original probes and a separate PAL suite.
- **DSP-1 is a cartridge coprocessor, not the sound DSP.** The
  [loader](src/cart.rs) rejects some DSP signatures but misses cartridge types
  `$03` and `$05`; those can load as plain boards. The reference distinguishes
  [several DSP variants and three DSP-1 mappings](https://github.com/libretro/snes9x/blob/af870e0e46e02c64818d02db221040cc06d4aafc/memmap.cpp#L2104-L2163).
  First test explicit refusal with synthetic headers. Support would require
  board decoding, mapped data/status ports, independent command arithmetic
  and tests for reset, save RAM and snapshots partway through a command.

## Next steps when accuracy work resumes

**Paused with 50/50 NTSC acceptance routes matching.**
[Register coverage](docs/quality.md#inspect-register-accesses-during-frozen-gameplay)
found just 18 OAM reads (`$2138`) across three routes and 476 CGRAM reads
(`$213B`) across two. These counts don't establish correct readback.

Start with original probes under forced blank. Write known sprite and
palette bytes, reset the address, then compare successive reads with
pinned Snes9x. Check address increments and the open-bus bit on the high
palette byte. Preserve any mismatch as a regression test before changing
the PPU, then rerun the full NTSC suite.
