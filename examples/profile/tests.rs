use super::*;
use retroflux_recording::{Recording, Replay, content_id};
use serde_json::Value;

fn parse(args: &str) -> Result<Options, CoreError> {
    Options::parse(args.split_whitespace().map(String::from))
}

fn fixture(dir: &std::path::Path) -> Result<Value, CoreError> {
    let content = dir.join("probe.sfc");
    let recording = dir.join("probe.rfr");
    let mut rom = vec![0; 0x8000];
    rom[..4].copy_from_slice(&[0xe6, 0x00, 0x80, 0xfc]); // INC $00; BRA -4
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
    rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    std::fs::write(&content, &rom)?;
    let id = content_id(Some(rom.as_slice()))?;
    let mut writer = Recording::create(&recording, id).unwrap();
    for _ in 0..3 {
        writer.push(Frame::default()).unwrap();
    }
    writer.publish(3, |_| Ok(())).unwrap();
    let movie = Replay::open(&recording)?;
    Ok(json!({
        "schema":"retroflux.workload.v1", "project":env!("CARGO_PKG_NAME"),
        "cases":[{
            "group":"acceptance", "suite":"ntsc", "mode":"ntsc", "id":"probe",
            "content":content, "zip_member":null, "content_id":blake3::Hash::from(id).to_string(),
            "recording":recording, "encoding":movie.encoding(), "frames":3,
            "recording_checksum":blake3::Hash::from(movie.checksum()).to_string(),
            "candidate_options":[], "reference_options":{}
        }]
    }))
}

fn report(args: &str, workload: &Value) -> Result<Value, CoreError> {
    let mut out = Vec::new();
    run(parse(args)?, workload.to_string().as_bytes(), &mut out)?;
    assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 1);
    Ok(serde_json::from_slice(&out)?)
}

#[test]
fn validates_options_and_windows() -> Result<(), CoreError> {
    for args in [
        "",
        "--mode",
        "--mode x",
        "--mode time --first 0",
        "--mode time --frames 0",
        "--mode sample --repeat 0",
        "--mode sample --repeat 1001",
        "--mode time --frames 500001",
        "--mode time --repeat 2",
        "--mode time --mode time",
        "--mode time --other x",
    ] {
        assert!(parse(args).is_err(), "{args}");
    }
    #[cfg(not(feature = "profile"))]
    assert!(parse("--mode instrument").is_err());
    assert_eq!(parse("--mode time")?.window(3)?, 0..3);
    assert_eq!(parse("--first 2 --mode sample")?.window(3)?, 1..3);
    assert!(parse("--mode time --first 4")?.window(3).is_err());
    assert!(
        parse("--mode time --first 3 --frames 2")?
            .window(3)
            .is_err()
    );
    Ok(())
}

#[test]
fn bounded_verified_selection_only() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let mut workload = fixture(dir.path())?;
    for (key, value) in [
        ("mode", json!("pal")),
        ("group", json!("other")),
        ("suite", json!("other")),
        ("candidate_options", json!(["x=y"])),
        ("recording_checksum", json!("0".repeat(64))),
        ("content_id", json!("0".repeat(64))),
        ("frames", json!(LIMITS.max_frames + 1)),
    ] {
        let old = workload["cases"][0][key].take();
        workload["cases"][0][key] = value;
        assert!(report("--mode time", &workload).is_err(), "{key}");
        workload["cases"][0][key] = old;
    }
    let mut second = workload["cases"][0].clone();
    second["suite"] = json!("shared-snes");
    workload["cases"].as_array_mut().unwrap().push(second);
    let mut out = Vec::new();
    run(
        parse("--mode time")?,
        workload.to_string().as_bytes(),
        &mut out,
    )?;
    let rows = std::str::from_utf8(&out)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "ntsc/probe");
    assert_eq!(rows[1]["name"], "shared-snes/probe");
    assert_eq!(rows[1]["ns"].as_array().unwrap().len(), 3);
    let options = parse("--mode sample")?;
    assert!(selection(&mut format!("{workload}\n").as_bytes(), &options).is_err());
    let huge = format!("{}\n", " ".repeat(LIMITS.max_json as usize + 1));
    assert!(selection(&mut huge.as_bytes(), &options).is_err());
    Ok(())
}

#[test]
fn time_reports_only_selected_frames_but_identifies_whole_route() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let workload = fixture(dir.path())?;
    let row = report("--mode time --first 2 --frames 1", &workload)?;
    let rom = std::fs::read(dir.path().join("probe.sfc"))?;
    use retroflux_test_host::bench::{self, Inputs};
    let inputs = Inputs::Synthetic {
        warmup: 0,
        frames: 3,
    };
    let expected = bench::run::<Core>("probe", Content::Bytes(&rom), inputs)?;
    assert_eq!(row["digest"], expected.digest);
    assert_eq!(row["first"], 2);
    assert_eq!(row["name"], "ntsc/probe");
    for key in ["recording_checksum", "content_id"] {
        assert_eq!(row[key], workload["cases"][0][key]);
    }
    assert_eq!(row["ns"].as_array().unwrap().len(), 1);
    assert!(row["ns"][0].as_u64().unwrap() > 0);
    assert_eq!(row.as_object().unwrap().len(), 6);
    Ok(())
}

#[test]
fn sample_needs_signal_and_brackets_all_repeats_once() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let workload = fixture(dir.path())?;
    for signal in ["", "x", "\n"] {
        let mut out = io::BufWriter::new(Vec::new());
        let options = parse("--mode sample --first 2 --repeat 2")?;
        let input = format!("{workload}\n{signal}");
        let result = run(options, input.as_bytes(), &mut out);
        if signal == "\n" {
            result?;
            assert_eq!(out.get_ref(), b"READY\nDONE\n");
        } else {
            assert!(result.is_err());
            assert_eq!(out.get_ref(), b"READY\n");
        }
    }
    Ok(())
}

#[cfg(feature = "profile")]
#[test]
fn instrument_excludes_preroll_and_preserves_digest() -> Result<(), CoreError> {
    let dir = tempfile::tempdir()?;
    let workload = fixture(dir.path())?;
    let rom = std::fs::read(dir.path().join("probe.sfc"))?;
    let mut player = start(Content::Bytes(&rom), &[])?;
    let oversized = vec![Frame::default(); 16_384];
    assert!(instrument(&mut player, &oversized, true).is_err());
    let full = report("--mode instrument", &workload)?;
    let tail = report("--mode instrument --first 2", &workload)?;
    assert_eq!(tail["digest"], report("--mode time", &workload)?["digest"]);
    assert!(tail.get("ns").is_none());
    let mut expected = tail.clone();
    expected["counters"]
        .as_object_mut()
        .unwrap()
        .retain(|name, _| !name.contains(".opcode."));
    assert_eq!(report("--mode summary --first 2", &workload)?, expected);
    let counters = tail["counters"].as_object().unwrap();
    assert_eq!(
        counters.keys().filter(|k| k.starts_with("dist.")).count(),
        72
    );
    assert!(counters.values().any(|v| v[0].as_u64().unwrap() > 0));
    let mut opcodes = counters.iter().filter(|(key, _)| key.contains(".opcode."));
    assert!(opcodes.clone().next().is_some());
    assert!(opcodes.all(|(_, series)| series.as_array().unwrap().iter().any(|n| n != 0)));
    for (key, values) in counters {
        let series = full["counters"][key].as_array().unwrap();
        assert_eq!(series.len(), 3);
        assert_eq!(values.as_array().unwrap(), &series[1..]);
    }
    Ok(())
}
