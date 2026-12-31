# Retroflux SNES

A Super Nintendo emulator for Retroflux, RetroArch and other libretro frontends.

[Releases](https://github.com/nchapman/retroflux-snes/releases) · [Installation and checksums](RELEASE.md) · [Changelog](CHANGELOG.md)

<a id="play-a-cartridge"></a>

## Quick start

1. Download the core ZIP for your platform from **Releases**, verify it against
   `SHA256SUMS` and extract it. The Android build is a library, not an APK.
2. In RetroArch, put the library in **Cores** and the `.info` file in **Core Info**.
   Choose **Load Core** and select Retroflux SNES.
3. Choose **Load Content** and open your own uncompressed NTSC `.sfc` or `.smc`
   cartridge image. No BIOS or [sound firmware](PLAN.md#sound-processor-startup) is needed.

With the Retroflux frontend instead, run this from the extracted directory
(macOS example; substitute your library and game paths):

```sh
retroflux run --core ./retroflux_snes_libretro.dylib game.sfc
```

Use plain LoROM or HiROM cartridges and up to two standard controllers.
Version 0.3.0 also includes [experimental cartridge support](ROADMAP.md#cartridge-compatibility-gaps)
for SA-1, C4, DSP-1, DSP-2, DSP-4, OBC1, S-DD1, S-RTC, SETA, SPC7110 and Super FX.
DSP-1 runs commands, not firmware. Its diagnostic ROM dump stops with an
error; no chip firmware is bundled.
PAL, multitaps and special controllers remain outside the supported scope.
The core also advertises `.swc`, `.fig`, `.bs` and `.st`, but a filename
extension does not imply support for a [cartridge board](src/cart.rs).

## Settings

The only [core option](src/lib.rs), **Allow opposing directions**
(`opposing_directions`), defaults to `disabled`: pressing left and right
or up and down together cancels both. Set it to `enabled` to pass both
presses through, for example when replaying a recording that needs them.

## Snapshots and cartridge saves

**Loading a snapshot does not rewind battery saves or RTC calendars.** To resume with the same
persistent data, restore the matching frontend save first, then the snapshot.
Use the **same image bytes** (including any copier header) and the same
`opposing_directions` setting. Snes9x states and old v1 snapshots won't load.
A rejected snapshot leaves the live session and battery data intact.

Native `capture_state` / `restore_state` and libretro serialization share
[SNES state v2](PLAN.md#snapshot-boundary). Capture between steps. The size
stays fixed for that load and includes volatile cartridge RAM. The frontend
keeps its negotiated video mode; the next picture requests any needed change.

<a id="public-checks"></a>

## Build and test

From the repository root, use [mise](https://mise.jdx.dev/), Python 3 and a
C compiler/linker. On Debian or Ubuntu also install `pkg-config`,
`libasound2-dev` and `libudev-dev`. Review [mise.toml](mise.toml) (Rust 1.99.0)
and leave `RETROFLUX_SNES_ROM` and `IPL_REPLAY` unset for ROM-free checks.

```sh
mise trust
mise install
mise run check
mise run build:export
```

`check` runs formatting, lint, documentation and tests, including a comparison
of the native machine and compiled debug core with an original test cartridge.
`build:export` writes the optimized library to `target/release/`:
`libretroflux_snes_libretro.dylib` on macOS, `libretroflux_snes_libretro.so`
on Linux or `retroflux_snes_libretro.dll` on Windows.

The [native adapter](src/lib.rs) and [libretro export](libretro/src/lib.rs)
share one Rust machine. The [SDK](https://github.com/nchapman/retroflux-sdk/blob/89f5a67b81629aa1133f30fd260a24df1c7f2566/CORE_SDK.md)
and [Lab](tools/lab.sh) use revision `89f5a67`. Release v0.2.1 uses `5f0edbb`
and predates the rendering, CPU wait-loop and audio optimizations in v0.3.0.

For additional ROM-free checks, `mise run doctor:public` validates project
metadata and pins. `mise run conformance` exercises the compiled release
library and generates [RetroArch metadata](RELEASE.md#check-the-actual-export).
The Lab launcher builds and caches the pinned Lab on first use unless
`RETROFLUX_LAB` points to a trusted executable. See [quality checks](docs/quality.md)
for coverage, audits and benchmarks.

## Trusted local verification

Public checks don't establish gameplay compatibility. `mise run verify` compares video,
audio and timing with Snes9x on 150 gameplay routes: 50 `ntsc` and 100
[shared-snes](suites/gameplay/README.md#shared-gameplay). The [earlier results](ROADMAP.md)
cover only `ntsc`.

With authorized private inputs, copy [retroflux.local.example.toml](retroflux.local.example.toml)
to `retroflux.local.toml` and configure trusted paths. Loading a core executes
native code. Keep binaries, content, saves, recordings and credentials out of Git.
Run `mise run verify:full` for acceptance, reset, restore and battery checks.
[Release qualification](RELEASE.md#qualification-gates) and optional
[TAS diagnostics](suites/gameplay/diagnostics/tas.md) are separate.

## License

Retroflux SNES is free software under the [GNU General Public License,
version 2 only](LICENSE) (`GPL-2.0-only`), without warranty. The original
starter material retains its [MIT notice](NOTICE-Retroflux).
