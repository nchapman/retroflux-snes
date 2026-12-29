// The original pinned SDK only exposes verification through a full benchmark.
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, Emulator};
use retroflux_test_host::bench::{self, Inputs};

pub(super) fn verify<E: Emulator>(
    name: &str,
    content: Content<'_>,
    frames: &[Frame],
) -> Result<String, CoreError> {
    // This inner import shadows the fallback only on SDKs with a digest-only API.
    #[allow(unused_imports, reason = "older SDKs only expose bench::run")]
    use retroflux_test_host::bench::*;
    replay_digest::<E>(name, content, frames)
}

#[allow(dead_code, reason = "only needed when profiling pre-digest revisions")]
fn replay_digest<E: Emulator>(
    name: &str,
    content: Content<'_>,
    frames: &[Frame],
) -> Result<String, CoreError> {
    Ok(bench::run::<E>(name, content, Inputs::Replay(frames))?.digest)
}
