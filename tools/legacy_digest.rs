// The original pinned SDK only exposes verification through a full benchmark.
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, Emulator};
use retroflux_test_host::bench::{self, Inputs};

pub(super) fn replay_digest<E: Emulator>(
    name: &str,
    content: Content<'_>,
    frames: &[Frame],
) -> Result<String, CoreError> {
    Ok(bench::run::<E>(name, content, Inputs::Replay(frames))?.digest)
}
