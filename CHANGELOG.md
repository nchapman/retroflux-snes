# Retroflux SNES changelog

## 0.1.0 — unreleased

- Native Super Nintendo Entertainment System core and libretro export, with battery saves
  and [machine snapshots](src/state/mod.rs) (format v2).
- Boot the sound processor through a high-level upload service without
  embedded firmware. Old v1 machine snapshots are incompatible; the
  battery save format is unchanged.
- Frozen acceptance and lifecycle checks, original `.sfc` export probe
  and RetroArch metadata generation.
- Overscan changes use the reserved viewport without restarting frontend drivers.

See [release preparation](RELEASE.md) for qualification and distribution
requirements. This version does not indicate a published binary.
