use super::*;
use retroflux_recording::{Recording, Replay, content_id};
use std::fs;
use std::path::Path;

fn fixture(dir: &Path) -> Value {
    let mut rom = vec![0; 0x8000];
    let code = [
        0xa9, 1, 0x8d, 0x16, 0x40, // keep latch high
        0xad, 0x17, 0x40, // read B on port two
        0x80, 0xfb,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fd5] = 0x20;
    rom[0x7ffd] = 0x80;
    let content = dir.join("fixture.sfc");
    fs::write(&content, &rom).unwrap();
    let id = content_id(Some(rom.as_slice())).unwrap();
    let recording = dir.join("fixture.rfr");
    let mut writer = Recording::create(&recording, id).unwrap();
    writer.push(Frame::default()).unwrap();
    let mut last = Frame::default();
    last.0[10] = 1; // B on port 2, only on the final step
    writer.push(last).unwrap();
    writer.publish(2, |_| Ok(())).unwrap();
    let movie = Replay::open(&recording).unwrap();
    let mut cases = Vec::new();
    for &(suite, mode, plan) in PLANS {
        let plan: Value = serde_json::from_str(plan).unwrap();
        for case in plan["cases"].as_array().unwrap() {
            cases.push(json!({
                "suite":suite, "group":"acceptance", "mode":mode, "id":case["id"],
                "content":content, "zip_member":null, "content_id":blake3::Hash::from(id).to_string(),
                "recording":recording,"encoding":movie.encoding(),
                "recording_checksum":blake3::Hash::from(movie.checksum()).to_string(),
                "frames":movie.frames(), "candidate_options":[], "reference_options":{}
            }));
        }
    }
    json!({"schema":"retroflux.workload.v1","project":PROJECT,"cases":cases})
}

#[test]
fn final_input_reaches_each_machine_and_combined_totals_omit_paths() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path()).to_string();
    let report = report(input.as_bytes()).unwrap();
    assert!(!report.to_string().contains("fixture."));
    let routes = report["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 150);
    let reads = |entry: &Value| {
        entry["registers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["address"] == 0x4017)
            .unwrap()["reads"]
            .clone()
    };
    let mut sum = 0;
    for route in routes {
        let r = reads(route);
        for mask in ["seen_zero", "seen_one"] {
            assert_eq!(r[mask].as_u64().unwrap() & 1, 1);
        }
        sum += r["count"].as_u64().unwrap();
    }
    assert_eq!(reads(&report["io"])["count"], sum);
}

#[test]
fn bounded_reads_reject_growth_past_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let json = fixture(dir.path()).to_string();
    let limits = Limits {
        max_json: json.len() as u64,
        ..LIMITS
    };
    assert!(workload::read(json.as_bytes(), PROJECT, limits).is_ok());
    let padded = format!("{json}  ");
    let mut stream = padded.as_bytes();
    assert!(workload::read(&mut stream, PROJECT, limits).is_err());
    assert_eq!(stream, b" ");
}

#[test]
fn rejects_partial_duplicate_and_unsupported_workloads() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture(dir.path());
    assert!(workload(&vec![b' '; LIMITS.max_json as usize + 1][..]).is_err());
    for (key, value) in [
        ("group", json!("diagnostics")),
        ("mode", json!("unknown")),
        ("frames", json!(0)),
        ("frames", json!(LIMITS.max_frames)),
        ("candidate_options", json!(["other=1"])),
    ] {
        let mut bad = data.clone();
        bad["cases"][0][key] = value;
        assert!(workload(bad.to_string().as_bytes()).is_err(), "{key}");
    }
    let last = data["cases"].as_array_mut().unwrap().pop().unwrap();
    assert!(workload(data.to_string().as_bytes()).is_err());
    data["cases"][0] = last.clone();
    data["cases"].as_array_mut().unwrap().push(last);
    assert!(workload(data.to_string().as_bytes()).is_err());
}

#[test]
fn rechecks_open_files_against_exported_identities() {
    let dir = tempfile::tempdir().unwrap();
    let data = fixture(dir.path());
    for (key, value) in [
        ("content_id", json!("0".repeat(64))),
        ("recording_checksum", json!("0".repeat(64))),
        ("frames", json!(1)),
        ("encoding", json!("raw")),
        ("zip_member", json!("absent")),
    ] {
        let mut bad = data.clone();
        bad["cases"][0][key] = value;
        assert!(
            workload(bad.to_string().as_bytes())
                .and_then(|routes| replay(&routes[0]))
                .is_err(),
            "{key}"
        );
    }
    let row = workload(data.to_string().as_bytes()).unwrap().remove(0);
    fs::write(dir.path().join("fixture.sfc"), b"replaced").unwrap();
    assert!(replay(&row).is_err());
}

#[test]
fn zip_requires_the_exported_name_and_content_not_a_unique_hash() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture(dir.path());
    let rom = fs::read(dir.path().join("fixture.sfc")).unwrap();
    let archive = dir.path().join("fixture.zip");
    let write_archive = |entries: &[(&str, &[u8])]| {
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for &(name, bytes) in entries {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    };
    data["cases"][0]["content"] = json!(archive);
    data["cases"][0]["zip_member"] = json!("game.sfc");
    let routes = workload(data.to_string().as_bytes()).unwrap();
    write_archive(&[("game.sfc", &rom)]);
    assert!(replay(&routes[0]).is_ok());
    write_archive(&[("renamed.sfc", &rom)]);
    assert!(replay(&routes[0]).is_err());
    write_archive(&[
        ("copy.sfc", &rom),
        ("game.sfc", &rom),
        ("notes.txt", b"note"),
    ]);
    assert!(replay(&routes[0]).is_ok());
    write_archive(&[("copy.sfc", &rom), ("Game.sfc", &rom)]);
    assert!(replay(&routes[0]).is_err());
    write_archive(&[("copy.sfc", &rom), ("game.sfc", b"replaced")]);
    assert!(replay(&routes[0]).is_err());
    data["cases"][0]["zip_member"] = json!("../game.sfc");
    assert!(workload(data.to_string().as_bytes()).is_err());
}
