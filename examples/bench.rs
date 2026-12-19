//! Native SDK throughput, not a hardware correctness test. See tools/bench_compare.py.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use native_retroflux_snes::Core;
use retroflux_sdk::{Content, Step, StereoSample};
use retroflux_test_host::TestHost;

const WARMUP: usize = 30;
const FRAMES: usize = 600;

/// LoROM: enable BG1 at full brightness, increment direct-page RAM.
fn probe() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    let code = [
        0xa9, 0x01, 0x8d, 0x2c, 0x21, // LDA #$01; STA $212c
        0xa9, 0x0f, 0x8d, 0x00, 0x21, // LDA #$0f; STA $2100
        0xe6, 0x00, 0x80, 0xfc, // INC $00; BRA -4
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn main() {
    let rom = probe();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut elapsed = Duration::ZERO;
    let mut checksum = DefaultHasher::new();
    for step in 0..WARMUP + FRAMES {
        let start = host.audio.samples().len();
        let clock = Instant::now();
        let result = host.run_frames(1).unwrap();
        let duration = clock.elapsed();
        assert_eq!(result, Step::Continue);
        if step >= WARMUP {
            elapsed += duration;
        }
        // Include warmup output, but never time the checksum. These probes have
        // one presentation per step, so the recorder retains every image we need.
        assert_eq!(host.video.presentations(), step + 1);
        let frame = host.video.last_frame().unwrap();
        (frame.width, frame.height, frame.pitch).hash(&mut checksum);
        format!("{:?} {:?}", frame.format, host.av.changes().last()).hash(&mut checksum);
        frame.data.hash(&mut checksum);
        StereoSample::as_pairs(&host.audio.samples()[start..]).hash(&mut checksum);
    }
    assert!(!host.audio.samples().is_empty());
    println!("{FRAMES} {} {:016x}", elapsed.as_nanos(), checksum.finish());
}
