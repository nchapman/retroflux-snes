# Retroflux SNES

[Download v0.1.0](https://github.com/nchapman/retroflux-snes/releases/tag/v0.1.0) · [Core installation](RELEASE.md)

One Rust SNES machine drives the native
[Retroflux SDK](https://github.com/nchapman/retroflux/blob/5f0edbb64e400f819bf04ff0456f3364cce81fd8/CORE_SDK.md)
adapter in `src/lib.rs` and the libretro export in `libretro/`. It implements
plain LoROM and HiROM, 65C816 execution, timed DMA/HDMA, PPU rendering,
SPC700/DSP audio and two standard pads. The verification target is the frozen
50-game NTSC suite, not general SNES compatibility. See [ROADMAP.md](ROADMAP.md)
for evidence still needed.

This development branch uses checked CPU decoders. The SDK and Lab pin
`5f0edbb` is local: Cargo needs the revision cached or a trusted local
Retroflux checkout configured as its Git source.

## Play a cartridge

With Rust 1.99 and a native toolchain installed, build the libretro core.
For example, on macOS with the Retroflux frontend on your path:

```sh
cargo build --locked --release -p retroflux-snes-libretro
retroflux run --core target/release/libretroflux_snes_libretro.dylib game.sfc
```

Use your own cartridge image. On Linux use `libretroflux_snes_libretro.so`;
on Windows use `retroflux_snes_libretro.dll`. In RetroArch choose **Load Core**
and select the library, then **Load Content**. To exercise the compiled core
without a game, run `mise run conformance` after the setup below.

## Public checks

Install mise and a C compiler/linker (on Linux also install `pkg-config`,
`libasound2-dev` and `libudev-dev`). Review `mise.toml`, then run:

```sh
mise trust
mise install
mise run check
mise run doctor:public
mise run build:export
```

Run `mise run lab -- suite list` to see gameplay suites. The first Lab run
builds the pinned revision with Cargo and caches it across projects. This
requires access to the local revision above. For a trusted development build, set
`RETROFLUX_LAB` to its executable path.

See [quality checks](docs/quality.md) for coverage, dependency audits,
advisory lints and ROM-free benchmark comparisons.
The locked release build produces `target/release/libretroflux_snes_libretro.dylib`
on macOS (`.so` on Linux). Tests use original tiny programs. Leave
`RETROFLUX_SNES_ROM` and `IPL_REPLAY` unset for ROM-free runs.

## Snapshots and cartridge saves

Native `capture_state` / `restore_state` and libretro serialization share
[SNES state v2](src/state/mod.rs). The sound processor starts through a
high-level upload service, not a bundled firmware image. While enabled,
the reset vector points to `$FFC0`; execution there restarts the service.
Other entry points and data reads see RAM, not a firmware overlay. The old v1 boot
execution state cannot safely resume and is rejected. Battery saves are
separate. Capture between steps and restore with the
**same image bytes** (including any copier header) and `opposing_directions`
setting. The size stays fixed for that load. This is not a Snes9x state.

Snapshots include volatile cartridge RAM but **do not rewind battery RAM**.
To resume with the same persistent data, restore the matching host save first,
then restore the snapshot. The host keeps its negotiated AV mode; the next
picture requests any needed change. If the decoder rejects a snapshot, both
native and libretro sessions keep their live state and battery data. Continue
playing or retry with a compatible snapshot without reloading.

## Trusted local verification

Read [PLAN.md](PLAN.md) and [gameplay verification](suites/gameplay/README.md).
Copy `retroflux.local.example.toml` to `retroflux.local.toml` and configure
trusted paths privately. Loading a core executes native code. Keep binaries,
content, saves, recordings and credentials out of Git.

- `mise run doctor` checks local acceptance prerequisites without loading cores.
- `mise run verify` builds the release export and replays frozen acceptance.
- `mise run verify:full` builds, runs `doctor`, then runs Lab verification and
  acceptance transitions. Require reset and full-context replay on every route.
  Finally, `suite saves --suite ntsc` finds the first change to persistent data
  and requires at least one route to exercise battery restart, save ownership
  and full-context replay. F-Zero writes before the midpoint checkpoint, so
  midpoint replay alone would miss rollback. Report skips separately; unchanged
  saves cannot demonstrate protection against rollback. RTC is unsupported.
- `mise run release:check` runs `check`, `doctor:public`, `audit`, `coverage`
  and `verify:full` in order, stopping on failure. It does not publish. Optional `verify:tas`
  diagnostics are separate and use the already built candidate.

See [v0.1 release preparation](RELEASE.md) for the original test cartridge,
export checks, RetroArch metadata and remaining distribution gates.

## License

Retroflux SNES is free software under the [GNU General Public License,
version 2 only](LICENSE) (`GPL-2.0-only`), without warranty. The original
starter material retains its [MIT notice](NOTICE-Retroflux).
