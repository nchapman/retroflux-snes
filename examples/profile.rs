//! Profile verified Lab routes. Sample mode uses a line-oriented stdin handshake.
use std::io::{self, BufRead, Write};

use native_retroflux_snes::Core;
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, Emulator, Load, Region};
use retroflux_test_host::profile as worker;
use retroflux_test_host::{
    CountingHost, TestHost, bench,
    workload::{self, Limits, Route},
};
use serde_json::json;

const LIMITS: Limits = Limits {
    max_json: 512 * 1024,
    max_file: 64 * 1024 * 1024,
    max_content: 64 * 1024 * 1024,
    max_frames: 750_000,
};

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
        let repeat = worker::repeats(repeat.unwrap_or(1))?;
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
        worker::window(self.first, self.frames, total)
    }
}

type Player = CountingHost<Core>;

fn start(content: Content<'_>, preroll: &[Frame]) -> Result<Player, CoreError> {
    let mut player = TestHost::load_counting(content)?;
    worker::advance(&mut player, preroll)?;
    Ok(player)
}

// The external sampler retains only stacks through this exact window.
#[inline(never)]
fn profile_window(player: &mut Player, frames: &[Frame]) -> Result<(), CoreError> {
    std::hint::black_box(worker::advance(player, frames))
}

#[cfg(feature = "profile")]
fn instrument(
    player: &mut Player,
    frames: &[Frame],
    opcodes: bool,
) -> Result<serde_json::Value, CoreError> {
    use native_retroflux_snes::profile;
    profile::reset();
    let mut series = worker::counters(player, frames, 8 << 20, |session, host| {
        let step = session.step(host)?;
        let counts = if opcodes {
            profile::take()
        } else {
            profile::take_summary()
        };
        Ok((step, counts))
    })?;
    series.retain(|name, values| !name.contains(".opcode.") || values.iter().any(|&n| n != 0));
    Ok(serde_json::to_value(series)?)
}

fn sample(
    input: &mut impl BufRead,
    out: &mut impl Write,
    content: Content<'_>,
    script: &[Frame],
    skip: usize,
    repeat: usize,
) -> Result<(), CoreError> {
    let (preroll, frames) = script.split_at(skip);
    let mut first = Some(start(content, preroll)?);
    worker::sample(input, out, repeat, script.len(), |_| {
        let mut player = match first.take() {
            Some(player) => player,
            None => start(content, preroll)?,
        };
        profile_window(&mut player, frames)
    })
}

fn selection(input: &mut impl BufRead, options: &Options) -> Result<Vec<Route>, CoreError> {
    let project = env!("CARGO_PKG_NAME");
    let routes = if options.mode == Mode::Sample {
        let line = worker::workload_line(input, LIMITS.max_json)?;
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
        let (rom, script) = route.load_member(retroflux_libretro::read_archive_member_exact)?;
        let content = Content::Bytes(&rom);
        if Load::content(content).build::<Core>()?.region() != Region::Ntsc {
            return Err("expected NTSC cartridge".into());
        }
        let range = options.window(script.len())?;
        if options.mode == Mode::Sample {
            return sample(
                &mut input,
                &mut out,
                content,
                &script[..range.end],
                range.start,
                options.repeat,
            );
        }
        let preroll = &script[..range.start];
        let frames = &script[range];
        let name = format!("{}/{}", route.suite, route.id);
        let mut row = json!({
            "name": name, "content_id": route.content_id,
            "recording_checksum": route.recording_checksum, "first": options.first,
        });
        let mut player = start(content, preroll)?;
        #[cfg(feature = "profile")]
        if let Mode::Instrument { opcodes } = options.mode {
            row["counters"] = instrument(&mut player, frames, opcodes)?;
        }
        if options.mode == Mode::Time {
            row["ns"] = worker::timings(&mut player, frames)?.into();
        }
        drop(player);
        // Always identify the full route, independent of the observed interval.
        row["digest"] = bench::replay_digest::<Core>(&name, content, &script)?.into();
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
