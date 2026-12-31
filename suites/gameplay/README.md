# NTSC gameplay verification

The original [acceptance plan](acceptance/ntsc.json) pins reviewed AI inputs via the
[plan and lock digests](acceptance/ntsc.sha256). The [presets](presets/ntsc.json)
are for new trials, not reproducing the frozen bytes. Keep authorized ZIPs,
recordings, lock and review reports private under `.retroflux/gameplay/ntsc/`.
Use trusted local core paths in `retroflux.local.toml`. No model or prior save
is needed to replay. `mise run lab -- suite list` lists the suites.

```sh
mise run doctor:public
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite ntsc --case mega-man-x
mise run verify:full
```

The last two commands test the candidate. The single case is for triage;
only the full acceptance run can establish a match for this revision.
`doctor` checks prerequisites without loading cores. `verify` builds the
release export and replays acceptance. `verify:full` also runs `doctor`
before replay, then checks reset and full-context replay on every route.

The final `suite saves --suite ntsc` pass finds the first change to persistent
data. At least one route must exercise battery restart, save ownership and
full-context replay. F-Zero writes before the midpoint checkpoint, so midpoint
replay alone would miss rollback. Report skips separately: unchanged saves
cannot demonstrate rollback protection. RTC is unsupported.

After verifying parity, use
`mise run bench:suite -- --suite ntsc --trials 3` to time the candidate export.
Append `--paired --verify-first` to require a match before timing both cores.

For a reference control, run from the project root:

```sh
core=.retroflux/reference/snes9x_libretro.dylib
mise run lab -- suite run .retroflux/gameplay/ntsc/lock.json \
  --reference "$core" --candidate "$core" --candidate-option snes9x_overscan=auto
```

## Shared gameplay

`mise run verify` rebuilds the candidate and checks **150 acceptance cases**:
`ntsc` plus [**shared-snes**](acceptance/shared-snes.json) (100 reviewed gameplay
routes, 499,310 steps). These are not neutral boots. Earlier parity results
cover only `ntsc`. The fast pilot is for triage, not a substitute for the
full gate. Always specify both IDs because case names can repeat:

```sh
mise run build:export &&
  mise run lab -- --local retroflux.local.toml suite run --suite shared-snes --case super-mario-kart
```

Lab exits 0 for a match, 1 for differences and 2 for a blocked run.
Report differences without changing the recordings or pins.

### Restore on a new checkout

Configure trusted paths in `retroflux.local.toml` and set `ROM_LIBRARY` to
an absolute path to the exact cartridge library. From the port root, create
a **new** ignored workspace. Copy the recordings (do not symlink them) and
approved review from the sibling checkout. Only `roms/` is a link.

```sh
(
  set -eu
  src=../retroflux-sdk/regressions/snes
  work=.retroflux/gameplay/shared-snes
  mkdir -p .retroflux/gameplay
  mkdir "$work"
  cp -RL "$src/recordings" "$work/recordings"
  cp "$src/baseline.json" "$work/review.json"
  ln -s "${ROM_LIBRARY:?set the exact library path}" "$work/roms"
  mise run lab -- --local retroflux.local.toml suite freeze --suite shared-snes
)
```

Project freeze enforces the [approved lock digest](acceptance/shared-snes.sha256)
(`--expect-lock-sha256`). If restoration fails, check the inputs and reference
build; never repin or generate replacement trials. Restore the other suites
separately before running `mise run doctor`.

## Original `ntsc` evidence

The NTSC suite covers **50 distinct games** from power-on: 39 routes of
1,920 steps and 11 of 2,880 (106,560 total). The original 22 retain their
recording checksums and expected observations. Mega Man X remains the fast
case. Reference self-replay checks the frozen inputs; `verify` compares the
candidate on video, audio and AV metadata.

The four [TAS excerpts](diagnostics/tas.md) are separate diagnostics.

| Coverage | Games |
|---|---|
| Action and platforming | Mega Man X, Contra III, Super Castlevania IV, Aladdin, Earthworm Jim, Earthworm Jim 2, Castlevania: Dracula X, Super Turrican, Super Turrican 2, The Lion King, Run Saber, Sparkster, Cool Spot, Super Adventure Island, Alien 3, Super Star Wars, Pitfall: The Mayan Adventure, Ninja Gaiden Trilogy, Bubsy, Super Ghouls ’n Ghosts, Aero the Acro-Bat, The Addams Family |
| Fighting | Street Fighter II, Street Fighter II Turbo, TMNT: Tournament Fighters, Mortal Kombat, Clay Fighter |
| Beat ’em ups | TMNT IV: Turtles in Time, Final Fight, Final Fight 2, Batman Returns, The Ninja Warriors, Super Double Dragon, Battletoads in Battlemaniacs, Knights of the Round, Mighty Morphin Power Rangers, Sonic Blast Man |
| Shooting | Aero Fighters, Super R-Type, Wild Guns, Pocky & Rocky, Thunder Spirits, Zombies Ate My Neighbors |
| Racing, arcade and puzzles | F-Zero, Bust-A-Move, Arkanoid: Doh It Again, Ms. Pac-Man, Tetris 2, Super Buster Bros., Goof Troop |

Routes are short gameplay samples, not level completions. The acceptance
plan lists the observed checkpoint for each. Menu-only trials and failed
checkpoint replays are excluded.

- The AI reached the opening highway in Mega Man X. At step 1,800 X is
  beside a yellow car. The pilot matched Snes9x against itself for all
  1,920 steps on video, audio and AV metadata. Changing only candidate
  overscan to `disabled` produced the expected AV mismatch at step 0.
- The independent [Retroflux generated LoROM probe](https://github.com/nchapman/retroflux/blob/d9effdcbe65e6a38987587f0d5508f070fe7415a/docs/compatibility.md#phase-7e-nestopia-and-snes9x)
  passed again against the same binary. With automatic overscan it returned
  21,249 stereo frames in 40 steps, 5,256 after a 10-step restart, and
  31,485 in 60 steps from the snapshot. The last run changed from 256×224
  to 256×239 and restored the prior battery counter. This is a transport and
  persistence test, not gameplay coverage.

For additions use only the approved model, stop if unavailable, inspect and
watch the replay, label an observed gameplay event, then freeze and rerun
from clean storage. Never overwrite the accepted inputs with a fresh trial.
