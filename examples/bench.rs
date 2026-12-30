//! Native SDK throughput, not a hardware correctness test. See `mise run bench:compare`.
use native_retroflux_snes::Core;
use retroflux_sdk::{Content, CoreError, Emulator, Load, Region};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::{self, Limits, Route},
};

const LIMITS: Limits = Limits {
    max_json: 512 * 1024,
    max_file: 64 * 1024 * 1024,
    max_content: 64 * 1024 * 1024,
    max_frames: 750_000,
};

fn lorom(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[..code.len()].copy_from_slice(code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

/// LoROM: enable BG1 at full brightness, increment direct-page RAM.
fn probe(wide: bool) -> Vec<u8> {
    let mut code = Vec::new();
    if wide {
        code.extend([0xa9, 12, 0x8d, 0x33, 0x21]); // pseudo-hires + overscan
    }
    code.extend([
        0xa9, 0x01, 0x8d, 0x2c, 0x21, // LDA #$01; STA $212c
        0xa9, 0x0f, 0x8d, 0x00, 0x21, // LDA #$0f; STA $2100
        0xe6, 0x00, 0x80, 0xfc, // INC $00; BRA -4
    ]);
    lorom(&code)
}

/// Keep both CPUs busy under forced blank. The SPC700 publishes the high
/// byte of a word counter so the main CPU can sample it in one port read.
fn cpu_probe() -> Vec<u8> {
    let sound = [
        0x8f, 1, 0x12, // MOV $12,#1 (boot cleared $10..$13)
        0xba, 0x10, // MOVW YA,$10
        0x7a, 0x12, // ADDW YA,$12
        0xda, 0x10, // MOVW $10,YA
        0xcb, 0xf6, // MOV $f6,Y
        0x2f, 0xf6, // BRA -10
    ];
    let mut code = vec![
        0xad, 0x40, 0x21, 0xc9, 0xaa, 0xd0, 0xf9, // wait for boot ready
        0x9c, 0x42, 0x21, 0xa9, 2, 0x8d, 0x43, 0x21, // destination $0200
        0x8d, 0x41, 0x21, // nonzero transfer mode
        0xa9, 0xcc, 0x8d, 0x40, 0x21, // connect
        0xcd, 0x40, 0x21, 0xd0, 0xfb, // CMP $2140; BNE -5
    ];
    for (index, byte) in sound.into_iter().enumerate() {
        code.extend([0xa9, byte, 0x8d, 0x41, 0x21]);
        code.extend([0xa9, index as u8, 0x8d, 0x40, 0x21]);
        code.extend([0xcd, 0x40, 0x21, 0xd0, 0xfb]); // wait for token echo
    }
    code.extend([0x9c, 0x41, 0x21, 0xa9, sound.len() as u8 + 1]); // skip a token
    code.extend([
        0x8d, 0x40, 0x21, // launch at $0200
        0x18, 0xfb, 0xc2, 0x30, // CLC; XCE; REP #$30 (native, 16-bit A/X/Y)
        0xa2, 0, 0, // LDX #0
    ]);
    let start = code.len();
    code.extend([
        0xe8, 0x8a, 0x18, 0x69, 0x34, 0x12, // INX; TXA; CLC; ADC #$1234
        0xe2, 0x20, 0x49, 0xa5, // SEP #$20; EOR #$a5 (low byte only)
        0xa8, 0x86, 0, 0x84, 2, // TAY (full word); STX $00; STY $02
        0xad, 0x42, 0x21, 0x85, 4, // LDA $2142; STA $04
        0xc2, 0x20, // REP #$20
    ]);
    code.extend([0x80, start.wrapping_sub(code.len() + 2) as u8]); // BRA
    lorom(&code)
}

fn selection(input: impl std::io::Read) -> Result<Vec<Route>, CoreError> {
    let routes = workload::read(input, env!("CARGO_PKG_NAME"), LIMITS)?;
    if routes.iter().any(|r| {
        r.group != "acceptance"
            || !matches!(r.suite.as_str(), "ntsc" | "shared-snes")
            || r.mode != "ntsc"
    }) {
        return Err("expected NTSC acceptance routes".into());
    }
    Ok(routes)
}

fn replay(route: &Route) -> Result<bench::Report, CoreError> {
    let (rom, frames) = route.load_member(retroflux_libretro::read_archive_member_exact)?;
    let content = Content::Bytes(&rom);
    if Load::content(content).build::<Core>()?.region() != Region::Ntsc {
        return Err("expected NTSC cartridge".into());
    }
    let name = format!("{}/{}", route.suite, route.id);
    bench::run::<Core>(&name, content, Inputs::Replay(&frames))
}

fn main() -> Result<(), CoreError> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => {
            for (name, rom) in [
                ("lorom-bg1", probe(false)),
                ("lorom-wide", probe(true)),
                ("lorom-65c816-spc700", cpu_probe()),
            ] {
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
    fn both_cpu_loops_keep_running_after_warmup() -> Result<(), CoreError> {
        let rom = cpu_probe();
        let mut host = retroflux_test_host::TestHost::<Core>::load_counting(Content::Bytes(&rom))?;
        host.run_frames(30)?;
        let mut previous = (0, 0);
        for _ in 0..3 {
            host.run_frames(1)?;
            let ram = host.session().system_ram();
            let x = u16::from_le_bytes([ram[0], ram[1]]);
            let y = u16::from_le_bytes([ram[2], ram[3]]);
            let spc = ram[4];
            assert_ne!(x, previous.0, "65C816 index stopped advancing");
            assert_ne!(spc, previous.1, "SPC700 counter stopped advancing");
            // A frame can end between STX and STY, leaving the previous result.
            let input = (y ^ 0xa5).wrapping_sub(0x1234);
            assert!(x.wrapping_sub(input) <= 1, "X={x:04x}, Y={y:04x}");
            previous = (x, spc);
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
                "recording_checksum":blake3::Hash::from(movie.checksum()).to_string(),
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
