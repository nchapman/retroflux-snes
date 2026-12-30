//! Profile verified Lab routes. Sample mode uses a line-oriented stdin handshake.
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;

use native_retroflux_snes::Core;
use retroflux_core::{Host, Session};
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession, Region, Step};
use retroflux_test_host::{
    AudioCount, LatestAv, VideoCount,
    workload::{self, Limits, Route},
};
use serde_json::json;

#[path = "profile/digest.rs"]
mod digest;

const LIMITS: Limits = Limits {
    max_json: 512 * 1024,
    max_file: 64 * 1024 * 1024,
    max_content: 64 * 1024 * 1024,
    max_frames: 750_000,
};
const MAX_SAFE: u64 = (1 << 53) - 1;

#[derive(PartialEq)]
enum Mode {
    Time,
    #[cfg(feature = "profile")]
    Instrument {
        opcodes: bool,
    },
    Sample,
}

struct Options {
    mode: Mode,
    first: usize,
    frames: Option<usize>,
    repeat: usize,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, CoreError> {
        let (mut mode, mut first, mut frames, mut repeat) = (None, None, None, None);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or("missing option value")?;
            let count = || -> Result<usize, CoreError> {
                let n = value.parse::<usize>()?;
                if n == 0 || n > 500_000 {
                    return Err("expected a positive count within the frame budget".into());
                }
                Ok(n)
            };
            match flag.as_str() {
                "--mode" if mode.is_none() => {
                    mode = Some(match value.as_str() {
                        "time" => Mode::Time,
                        "sample" => Mode::Sample,
                        #[cfg(feature = "profile")]
                        "instrument" => Mode::Instrument { opcodes: true },
                        #[cfg(feature = "profile")]
                        "summary" => Mode::Instrument { opcodes: false },
                        #[cfg(not(feature = "profile"))]
                        "instrument" | "summary" => {
                            return Err("instrument requires --features profile".into());
                        }
                        _ => return Err("expected --mode time|instrument|summary|sample".into()),
                    })
                }
                "--first" if first.is_none() => first = Some(count()?),
                "--frames" if frames.is_none() => frames = Some(count()?),
                "--repeat" if repeat.is_none() => repeat = Some(count()?),
                _ => return Err("unknown or duplicate profile option".into()),
            }
        }
        let mode = mode.ok_or("expected --mode time|instrument|summary|sample")?;
        let repeat = repeat.unwrap_or(1);
        if mode != Mode::Sample && repeat != 1 {
            return Err("only sample mode supports multiple repeats".into());
        }
        Ok(Self {
            mode,
            first: first.unwrap_or(1),
            frames,
            repeat,
        })
    }

    fn window(&self, total: usize) -> Result<std::ops::Range<usize>, CoreError> {
        let start = self.first - 1;
        let end = self.frames.map_or(total, |count| start + count);
        if start >= end || end > total {
            return Err("profile window outside recording".into());
        }
        Ok(start..end)
    }
}

struct Player {
    session: NativeSession<Core>,
    video: VideoCount,
    audio: AudioCount,
    av: LatestAv,
}

impl Player {
    fn start(content: Content<'_>, preroll: &[Frame]) -> Result<Self, CoreError> {
        let mut player = Self {
            session: NativeSession::load(content)?,
            video: VideoCount::default(),
            audio: AudioCount::default(),
            av: LatestAv::default(),
        };
        for frame in preroll {
            player.step::<false>(*frame)?;
        }
        Ok(player)
    }

    fn step<const TIMED: bool>(&mut self, mut input: Frame) -> Result<u64, CoreError> {
        let mut host = std::hint::black_box(Host {
            input: &mut input,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        });
        let start = TIMED.then(Instant::now);
        let result = self.session.step(&mut host)?;
        let ns = start.map_or(0, |t| t.elapsed().as_nanos());
        if result != Step::Continue {
            return Err("unexpected shutdown during profile replay".into());
        }
        if ns > MAX_SAFE.into() {
            return Err("step duration exceeds safe integer range".into());
        }
        Ok(ns as u64)
    }
}

// The external sampler retains only stacks through this exact window.
#[inline(never)]
fn profile_window(player: &mut Player, frames: &[Frame]) -> Result<(), CoreError> {
    for frame in frames {
        player.step::<false>(*frame)?;
    }
    Ok(())
}

#[cfg(feature = "profile")]
fn instrument(
    player: &mut Player,
    frames: &[Frame],
    opcodes: bool,
) -> Result<serde_json::Value, CoreError> {
    use native_retroflux_snes::profile;
    let mut series = std::collections::BTreeMap::new();
    profile::reset();
    for (index, frame) in frames.iter().enumerate() {
        player.step::<false>(*frame)?;
        let counts = if opcodes {
            profile::take()
        } else {
            profile::take_summary()
        };
        // Even zeroes take two JSON bytes each. Bound the in-memory matrix
        // before allocating hundreds of opcode series for a long recording.
        if counts.len().saturating_mul(frames.len()) > 8 * 1024 * 1024 {
            return Err("counter matrix too large; select a shorter window".into());
        }
        for (name, count) in counts {
            if count > MAX_SAFE {
                return Err("counter exceeds safe integer range".into());
            }
            series.entry(name).or_insert_with(|| vec![0; frames.len()])[index] = count;
        }
    }
    series.retain(|name, values| !name.contains(".opcode.") || values.iter().any(|&n| n != 0));
    Ok(serde_json::to_value(series)?)
}

fn sample(
    input: &mut impl BufRead,
    out: &mut impl Write,
    content: Content<'_>,
    preroll: &[Frame],
    frames: &[Frame],
    repeat: usize,
) -> Result<(), CoreError> {
    for pass in 0..repeat {
        let mut player = Player::start(content, preroll)?;
        if pass == 0 {
            writeln!(out, "READY")?;
            out.flush()?;
            let mut signal = [0];
            input.read_exact(&mut signal)?;
            if signal != *b"\n" {
                return Err("expected newline to start sampling".into());
            }
        }
        profile_window(&mut player, frames)?;
    }
    writeln!(out, "DONE")?;
    out.flush()?;
    Ok(())
}

fn selection(input: &mut impl BufRead, options: &Options) -> Result<Vec<Route>, CoreError> {
    let project = env!("CARGO_PKG_NAME");
    let routes = if options.mode == Mode::Sample {
        let mut line = Vec::new();
        input
            .take(LIMITS.max_json + 1)
            .read_until(b'\n', &mut line)?;
        if line.pop() != Some(b'\n') {
            return Err("expected one bounded workload line".into());
        }
        let routes = workload::read(line.as_slice(), project, LIMITS)?;
        if routes.len() != 1 {
            return Err("sample requires exactly one route".into());
        }
        routes
    } else {
        workload::read(input, project, LIMITS)?
    };
    for route in &routes {
        if route.group != "acceptance"
            || !matches!(route.suite.as_str(), "ntsc" | "shared-snes")
            || route.mode != "ntsc"
        {
            return Err("expected NTSC acceptance routes".into());
        }
        options.window(route.frames as usize)?;
    }
    Ok(routes)
}

fn run(options: Options, mut input: impl BufRead, mut out: impl Write) -> Result<(), CoreError> {
    for route in selection(&mut input, &options)? {
        let (rom, script) =
            route.load(|path| retroflux_libretro::read_archive_member(path, &[]))?;
        let content = Content::Bytes(&rom);
        if Core::load(content)?.region() != Region::Ntsc {
            return Err("expected NTSC cartridge".into());
        }
        let range = options.window(script.len())?;
        let preroll = &script[..range.start];
        let frames = &script[range];
        if options.mode == Mode::Sample {
            return sample(
                &mut input,
                &mut out,
                content,
                preroll,
                frames,
                options.repeat,
            );
        }
        let name = format!("{}/{}", route.suite, route.id);
        let mut row = json!({
            "name": name, "content_id": route.content_id,
            "recording_checksum": route.recording_checksum, "first": options.first,
        });
        let mut player = Player::start(content, preroll)?;
        #[cfg(feature = "profile")]
        if let Mode::Instrument { opcodes } = options.mode {
            row["counters"] = instrument(&mut player, frames, opcodes)?;
        }
        if options.mode == Mode::Time {
            let mut ns = Vec::with_capacity(frames.len());
            for frame in frames {
                ns.push(player.step::<true>(*frame)?);
            }
            row["ns"] = serde_json::to_value(ns)?;
        }
        drop(player);
        // Always identify the full route, independent of the observed interval.
        row["digest"] = digest::verify::<Core>(&name, content, &script)?.into();
        serde_json::to_writer(&mut out, &row)?;
        writeln!(out)?;
    }
    Ok(())
}

fn main() -> Result<(), CoreError> {
    run(
        Options::parse(std::env::args().skip(1))?,
        io::stdin().lock(),
        io::stdout().lock(),
    )
}

#[cfg(test)]
#[path = "profile/tests.rs"]
mod tests;
