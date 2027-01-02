# Retroflux SNES changelog

## 0.4.0 — 2027-01-01

- Correct DSP-1 rounding and camera projection, mosaic rendering across windows and game-specific RAM initialization.
- Improve SA-1, Super FX and S-DD1 execution. Enhancement chip support remains experimental.
- Update the Retroflux SDK and Lab to `d8d51d9` and add Linux ARM64 builds (glibc 2.28+).

## 0.3.0 — 2026-12-29

- Add experimental enhancement chips including SA-1, Super FX and SPC7110. Schedule PAL fields by region and fix SPC warm startup.
- Link the Android ARM64 library for 16 KB memory pages.

## 0.2.1 — 2026-12-22

- Add a Linux ARM 32-bit (ARMv7 hard-float) libretro build for devices
  such as the Miyoo Mini. Emulator code and SDK pin are unchanged.

## 0.2.0 — 2026-12-21

- Preserve the accepted raster if a host rejects a width change and retry
  on later frames. Reject unsupported DSP cartridge types explicitly.
- Reject invalid snapshots without ending the native or exported session.
  Use standard NTSC cartridges; PAL and enhancement chips remain unqualified.

## 0.1.0 — 2026-12-19

- Native Super Nintendo Entertainment System core and libretro export, with battery saves
  and [machine snapshots](src/state/mod.rs) (format v2).
- Boot the sound processor through a high-level upload service without
  embedded firmware. Old v1 machine snapshots are incompatible; the
  battery save format is unchanged.
- Frozen acceptance and lifecycle checks, original `.sfc` export probe
  and RetroArch metadata generation.
- Overscan changes use the reserved viewport without restarting frontend drivers.

See [release preparation](RELEASE.md) for qualification and distribution
requirements. Desktop binaries and corresponding source are available on the release page.
