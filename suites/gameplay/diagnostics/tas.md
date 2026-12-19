# Optional TASVideos diagnostics

These 4 power-on replays (78300 frames) are **not acceptance gates**.
They compare video, audio and AV timing against the pinned reference.
All cases are
reviewed excerpts, not claims of full synchronization with the original emulator.

With the private assets installed and a trusted candidate already built:

```sh
mise run verify:tas
mise run lab -- --local retroflux.local.toml suite run --suite tas-snes --case tas-aladdin
```

Only the listed suites run. Reference options are frozen per plan;
the candidate uses the project mode settings. The tas-snes suite runs in
the `ntsc-tas` mode, whose candidate option
`opposing_directions=enabled` matches the reference option its plan froze;
The Lion King uses the standard `ntsc` mode, where opposing directions are
dropped like the reference default.

## Sources and cut points

Shift adds (+) or removes (−) leading neutral frames only. The length
includes this adjustment. The plan labels observed milestones.

| Suite | Case | TASVideos publication and authors | Shift | Frames |
| --- | --- | --- | ---: | ---: |
| tas-snes | tas-aladdin | [3375M](https://tasvideos.org/3375M) SNES Disney's Aladdin "capeless" by jaysmad | +4 | 51000 |
| tas-snes | tas-contra-iii | [4363M](https://tasvideos.org/4363M) SNES Contra III: The Alien Wars "2 players" by Mr_K & EZGames69 | 0 | 15300 |
| tas-snes | tas-sparkster | [2004M](https://tasvideos.org/2004M) SNES Sparkster by Dooty | 0 | 9500 |
| tas-snes-default | tas-lion-king | [6987M](https://tasvideos.org/6987M) SNES The Lion King by EZGames69, SBDWolf, Akiteru & ShgofcTAS | 0 | 2500 |

Each private `.retroflux/gameplay/<suite>/` contains the original
publication ZIPs under `sources/`, the game and recording files named in
the plan, and the approved `lock.json`. From the repository root,
`shasum -a 256 -c suites/gameplay/diagnostics/tas*.sha256` checks the
archives, public plans and private locks. Lab verifies replay assets.
Keep all private assets out of Git.
