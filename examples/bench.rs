//! Native SDK throughput, not a hardware correctness test. See tools/bench_compare.py.
use native_retroflux_snes::Core;
use retroflux_sdk::{Content, CoreError, Emulator, Region};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::{self, Limits, Route},
};

const LIMITS: Limits = Limits {
    max_json: 256 * 1024,
    max_file: 64 * 1024 * 1024,
    max_content: 64 * 1024 * 1024,
    max_frames: 500_000,
};

/// LoROM: enable BG1 at full brightness, increment direct-page RAM.
fn probe(wide: bool) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    let code = [
        0xa9, 0x01, 0x8d, 0x2c, 0x21, // LDA #$01; STA $212c
        0xa9, 0x0f, 0x8d, 0x00, 0x21, // LDA #$0f; STA $2100
        0xe6, 0x00, 0x80, 0xfc, // INC $00; BRA -4
    ];
    let start = if wide {
        rom[..5].copy_from_slice(&[0xa9, 12, 0x8d, 0x33, 0x21]); // pseudo-hires + overscan
        5
    } else {
        0
    };
    rom[start..start + code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn selection(input: impl std::io::Read) -> Result<Vec<Route>, CoreError> {
    let routes = workload::read(input, env!("CARGO_PKG_NAME"), LIMITS)?;
    if routes
        .iter()
        .any(|r| r.group != "acceptance" || r.suite != "ntsc" || r.mode != "ntsc")
    {
        return Err("expected NTSC acceptance routes".into());
    }
    Ok(routes)
}

fn replay(route: &Route) -> Result<bench::Report, CoreError> {
    let (rom, frames) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
    let content = Content::Bytes(&rom);
    if Core::load(content)?.region() != Region::Ntsc {
        return Err("expected NTSC cartridge".into());
    }
    let name = format!("{}/{}", route.suite, route.id);
    bench::run::<Core>(&name, content, Inputs::Replay(&frames))
}

fn main() -> Result<(), CoreError> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => {
            for (name, wide) in [("lorom-bg1", false), ("lorom-wide", true)] {
                let rom = probe(wide);
                let inputs = Inputs::Synthetic {
                    warmup: 30,
                    frames: 600,
                };
                bench::run::<Core>(name, Content::Bytes(&rom), inputs)?.print()?;
            }
        }
        (Some(arg), None) if arg == "--workload" => {
            for route in selection(std::io::stdin().lock())? {
                replay(&route)?.print()?;
            }
        }
        _ => return Err("usage: bench [--workload]".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_recording::{Frame, Recording, Replay, content_id};
    use serde_json::json;

    #[test]
    fn probes_submit_one_picture_per_step_and_stereo_audio() -> Result<(), CoreError> {
        for (wide, size) in [(false, (256, 224)), (true, (512, 239))] {
            let rom = probe(wide);
            let mut host = retroflux_test_host::TestHost::<Core>::load(Content::Bytes(&rom))?;
            for step in 1..=3 {
                assert_eq!(host.run_frames(1)?, retroflux_sdk::Step::Continue);
                assert_eq!(host.video.presentations(), step);
            }
            let picture = host.video.last_frame().unwrap();
            assert_eq!((picture.width, picture.height), size);
            assert!(!host.audio.samples().is_empty());
        }
        Ok(())
    }

    #[test]
    fn filtered_replay_matches_neutral_probe_without_warmup() -> Result<(), CoreError> {
        let dir = tempfile::tempdir()?;
        let content = dir.path().join("probe.sfc");
        let recording = dir.path().join("probe.rfr");
        let rom = probe(true);
        std::fs::write(&content, &rom)?;
        let id = content_id(Some(rom.as_slice()))?;
        let mut writer = Recording::create(&recording, id).unwrap();
        writer.push(Frame::default()).unwrap();
        writer.publish(1, |_| Ok(())).unwrap();
        let movie = Replay::open(&recording)?;
        let mut export = json!({
            "schema":"retroflux.workload.v1", "project":env!("CARGO_PKG_NAME"),
            "cases":[{
                "group":"acceptance", "suite":"ntsc", "mode":"ntsc", "id":"wide",
                "content":content, "zip_member":null, "content_id":blake3::Hash::from(id).to_string(),
                "recording":recording, "encoding":movie.encoding(), "frames":1,
                "recording_checksum":blake3::Hash::from(movie.checksum).to_string(),
                "candidate_options":[], "reference_options":{}
            }]
        });
        let routes = selection(export.to_string().as_bytes())?;
        let report = replay(&routes[0])?;
        assert_eq!(report.name, "ntsc/wide");
        assert_eq!(report.frames, 1);
        let inputs = Inputs::Synthetic {
            warmup: 0,
            frames: 1,
        };
        let synthetic = |rom: &[u8]| bench::run::<Core>("probe", Content::Bytes(rom), inputs);
        assert_eq!(report.digest, synthetic(&rom)?.digest);
        assert_ne!(report.digest, synthetic(&probe(false))?.digest);
        for (key, value) in [
            ("mode", json!("pal")),
            ("group", json!("other")),
            ("candidate_options", json!(["x=y"])),
        ] {
            let previous = export["cases"][0][key].take();
            export["cases"][0][key] = value;
            assert!(selection(export.to_string().as_bytes()).is_err());
            export["cases"][0][key] = previous;
        }
        Ok(())
    }
}
