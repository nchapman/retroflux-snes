//! Run frames with the instruction trace enabled (`--features trace`).
//!
//! ```sh
//! RETROFLUX_SNES_ROM=path/to/game.sfc cargo run --release --features trace --example trace -- 3
//! ```
//!
//! `RETROFLUX_INPUTS` may name a file with one player 1 joypad mask in
//! hexadecimal per frame, in libretro button bit order, to replay a
//! recorded route.

use std::collections::HashMap;

use native_retroflux_snes::Core;
use retroflux_sdk::{Content, Control, Device};
use retroflux_test_host::TestHost;

fn main() {
    let path = std::env::var_os("RETROFLUX_SNES_ROM").expect("RETROFLUX_SNES_ROM is set");
    let rom = std::fs::read(path).expect("ROM file is readable");
    let frames: u32 = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(1);
    let inputs: Vec<u16> = std::env::var_os("RETROFLUX_INPUTS")
        .map(|path| {
            std::fs::read_to_string(path)
                .expect("input file is readable")
                .lines()
                .map(|line| u16::from_str_radix(line.trim(), 16).expect("hex mask"))
                .collect()
        })
        .unwrap_or_default();
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).expect("the ROM loads");
    for frame in 0..frames {
        println!("--- frame {frame}");
        let mask = inputs.get(frame as usize).copied().unwrap_or(0);
        let pressed: HashMap<(u32, Control), i16> = (0..12)
            .filter(|id| mask & (1 << id) != 0)
            .map(|id| {
                (
                    (
                        0,
                        Control {
                            device: Device::Joypad,
                            index: 0,
                            id,
                        },
                    ),
                    1,
                )
            })
            .collect();
        host.input.push(pressed);
        host.run_frames(1).expect("the frame runs");
    }
    if let Some(path) = std::env::var_os("RETROFLUX_WRAMDUMP") {
        std::fs::write(path, host.session().system_ram()).expect("WRAM dump is written");
    }
}
