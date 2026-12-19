//! Write the original battery-backed counter cartridge for conformance checks.
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

#[path = "../tests/common/mod.rs"]
mod fixture;

fn write_fixture(path: &Path) -> io::Result<()> {
    File::create_new(path)?.write_all(&fixture::counter(true))
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: conformance PATH.sfc",
        ));
    };
    write_fixture(Path::new(&path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use native_retroflux_snes::Core;
    use retroflux_sdk::{Content, Step, StereoSample};
    use retroflux_test_host::TestHost;

    #[test]
    fn snapshots_reject_bad_magic_and_keep_newer_battery_data() {
        use retroflux_test_host::conformance::{Checks, Frame};

        let rom = fixture::counter(true);
        let frames = [Frame::default(); 20];
        let checks = Checks::<Core>::new(Content::Bytes(&rom), &frames).with_state();
        checks.rejects_corruption(5, |bytes| bytes[0] ^= 1).unwrap();
        checks.restore_with_newer_persistence(5, 15).unwrap();
    }

    #[test]
    fn counter_updates_save_ram_and_delivers_video_and_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counter.sfc");
        write_fixture(&path).unwrap();
        let rom = std::fs::read(path).unwrap();
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        let initial = host.save_ram().unwrap()[0];
        assert_eq!(host.run_frames(60).unwrap(), Step::Continue);
        assert_ne!(host.save_ram().unwrap()[0], initial);
        assert!(!host.video.last_frame().unwrap().data.is_empty());
        assert!(
            StereoSample::as_pairs(host.audio.samples())
                .iter()
                .any(|&pair| pair != [0, 0])
        );
    }

    #[test]
    fn refuses_to_overwrite_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("existing.sfc");
        std::fs::write(&path, b"keep").unwrap();
        assert_eq!(
            write_fixture(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
    }
}
