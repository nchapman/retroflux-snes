# NTSC gameplay verification

The [acceptance plan](acceptance/ntsc.json) pins reviewed AI inputs via the
[plan and lock digests](acceptance/ntsc.sha256). The [presets](presets/ntsc.json)
are for new trials, not reproducing the frozen bytes. Keep authorized ZIPs,
recordings, lock and review reports private under `.retroflux/gameplay/ntsc/`.
Use trusted local core paths in `retroflux.local.toml`. No model or prior save
is needed to replay.

```sh
mise run doctor:public
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite ntsc --case mega-man-x
mise run verify:full
```

The last two commands test the candidate. The single case is for triage;
only the full acceptance run can establish a match for this revision.
After verifying parity, use
`mise run bench:suite -- --suite ntsc --trials 3` to time the candidate export.
The pinned Lab measures speed only. With a trusted newer Lab selected via
`RETROFLUX_LAB` that lists both flags in `suite bench --help`, append
`--paired --verify-first` to require a match before timing both cores.

For a reference control, run from the project root:

```sh
core=.retroflux/reference/snes9x_libretro.dylib
mise run lab -- suite run .retroflux/gameplay/ntsc/lock.json \
  --reference "$core" --candidate "$core" --candidate-option snes9x_overscan=auto
```

## Evidence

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
- The independent [Retroflux generated LoROM probe](https://github.com/nchapman/retroflux/blob/75cb0559868b9c61e3758f88b5e39c1186c3d47f/docs/compatibility.md#phase-7e-nestopia-and-snes9x)
  passed again against the same binary. With automatic overscan it returned
  21,249 stereo frames in 40 steps, 5,256 after a 10-step restart, and
  31,485 in 60 steps from the snapshot. The last run changed from 256×224
  to 256×239 and restored the prior battery counter. This is a transport and
  persistence test, not gameplay coverage.

For additions use only the approved model, stop if unavailable, inspect and
watch the replay, label an observed gameplay event, then freeze and rerun
from clean storage. Never overwrite the accepted inputs with a fresh trial.
