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
  and special controllers are outside this release scope. Resolve emulator
  licensing before redistribution.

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
