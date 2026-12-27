//! Super Nintendo Entertainment System core.
//!
//! One 65C816 machine serves both the native SDK adapter and the libretro
//! export. The modules mirror the console: `bus` decodes addresses, `cpu`
//! executes, `ppu` draws, `apu` sounds, and `system` wires them to the
//! scheduler in `clock` with DMA in `dma`.

#![forbid(unsafe_code)]

mod apu;
mod bus;
mod cart;
mod clock;
mod cpu;
mod dma;
mod io;
mod joypad;
mod ppu;
#[cfg(feature = "profile")]
pub mod profile;
#[cfg(feature = "registers")]
pub mod registers;
mod sa1;
mod state;
mod system;
mod trace;
mod util;

use cpu::Cpu;
use retroflux_sdk::{
    AvInfo, Button, Content, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry,
    Region, Step,
};
use std::borrow::Cow;
use system::System;

/// Frame rate of the NTSC video system.
const NTSC_FPS: f64 = 21_477_272.0 / 357_366.0;
/// Frame rate of the PAL video system.
const PAL_FPS: f64 = 21_281_370.0 / 425_568.0;
/// Sample rate of the sound DSP.
const SAMPLE_RATE: f64 = 32_040.0;
/// Display aspect ratio the reference reports.
const ASPECT_RATIO: f32 = 4.0 / 3.0;
/// Base geometry; pseudo-hires presents twice as many dots per line.
const WIDTH: usize = 256;
/// Standard controller buttons in JoyBus order, most significant first.
const BUTTONS: [(Button, u16); 12] = [
    (Button::B, 0x8000),
    (Button::Y, 0x4000),
    (Button::Select, 0x2000),
    (Button::Start, 0x1000),
    (Button::Up, 0x0800),
    (Button::Down, 0x0400),
    (Button::Left, 0x0200),
    (Button::Right, 0x0100),
    (Button::A, 0x0080),
    (Button::X, 0x0040),
    (Button::L, 0x0020),
    (Button::R, 0x0010),
];

/// Input descriptors for both controller ports.
const INPUT_DESCRIPTORS: [retroflux_sdk::InputDescriptor; 24] = {
    let mut descriptors = [retroflux_sdk::InputDescriptor {
        port: 0,
        control: BUTTONS[0].0.control(),
        description: "B",
    }; 24];
    let mut button = 0;
    while button < 12 {
        descriptors[button] = retroflux_sdk::InputDescriptor {
            port: 0,
            control: BUTTONS[button].0.control(),
            description: LABELS[button],
        };
        descriptors[button + 12] = retroflux_sdk::InputDescriptor {
            port: 1,
            control: BUTTONS[button].0.control(),
            description: LABELS[button],
        };
        button += 1;
    }
    descriptors
};

/// Button labels in [`BUTTONS`] order.
const LABELS: [&str; 12] = [
    "B", "Y", "Select", "Start", "Up", "Down", "Left", "Right", "A", "X", "L", "R",
];

/// Core options, matching the reference's option and default.
const OPTIONS: [CoreOption; 1] = [CoreOption {
    key: "opposing_directions",
    description: "Allow opposing directions (left and right, up and down at once)",
    default: "disabled",
    values: &["disabled", "enabled"],
}];

/// Native SDK core. The nominal AV width is independent of the raster width.
pub type Core = Machine<false>;

/// The pinned libretro bridge requires the exact submitted size internally.
/// The export adapter maps that size to base and maximum geometry.
pub type ExportCore = Machine<true>;

/// The same machine for both hosts; only the AV negotiation differs.
pub struct Machine<const EXACT_WIDTH: bool> {
    cpu: Cpu,
    system: System,
    /// Geometry accepted by the host.
    presented_width: u32,
    presented_height: u32,
    /// Whether a pad may report both directions of an axis at once.
    opposing_directions: bool,
}

impl<const EXACT_WIDTH: bool> Emulator for Machine<EXACT_WIDTH> {
    const INFO: CoreInfo = CoreInfo {
        name: "Retroflux SNES",
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["sfc", "smc", "swc", "fig", "bs", "st"],
        supports_no_content: false,
    };
    const INPUT_DESCRIPTORS: &'static [retroflux_sdk::InputDescriptor] = &INPUT_DESCRIPTORS;
    const OPTIONS: &'static [CoreOption] = &OPTIONS;

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        let Content::Bytes(image) = content else {
            return Err("the Super Nintendo needs a cartridge image".into());
        };
        let cart = cart::Cartridge::load(image).map_err(|e| format!("invalid cartridge: {e}"))?;
        let mut system = System::new(cart);
        system.power_on();
        let mut cpu = Cpu::new();
        cpu.power_on(&mut system);
        let presented_height = system.screen_height();
        Ok(Self {
            cpu,
            system,
            presented_width: WIDTH as u32,
            presented_height,
            opposing_directions: false,
        })
    }

    fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        match (key, value) {
            ("opposing_directions", "disabled") => self.opposing_directions = false,
            ("opposing_directions", "enabled") => self.opposing_directions = true,
            _ => return Err(format!("unknown option {key:?} value {value:?}").into()),
        }
        Ok(())
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: self.presented_width,
                height: self.presented_height,
                aspect_ratio: Some(ASPECT_RATIO),
            },
            frames_per_second: if self.system.ppu.pal {
                PAL_FPS
            } else {
                NTSC_FPS
            },
            sample_rate_hz: SAMPLE_RATE,
        }
    }

    fn region(&self) -> Region {
        if self.system.ppu.pal {
            Region::Pal
        } else {
            Region::Ntsc
        }
    }

    fn system_ram(&self) -> &[u8] {
        self.system.wram.as_slice()
    }

    fn video_ram(&self) -> &[u8] {
        self.system.ppu.vram.as_slice()
    }

    fn save_ram_bytes(&self) -> usize {
        self.system.cart.battery_bytes()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        bytes.fill(self.system.cart.sram_fill());
    }

    fn rtc_bytes(&self) -> usize {
        self.system
            .cart
            .device
            .clock()
            .map_or(0, |clock| clock.storage.len())
    }

    fn init_rtc(&self, bytes: &mut [u8]) {
        if let Some(clock) = self.system.cart.device.clock() {
            bytes.copy_from_slice(&clock.storage);
        }
    }

    fn state_bytes(&self) -> usize {
        self.snapshot_size()
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.save_snapshot(bytes)
            .map_err(|e| format!("cannot save SNES state: {e}").into())
    }

    // restore_snapshot validates an isolated candidate before its infallible
    // commit. No error path touches live RAM, AV negotiation or options.
    const ATOMIC_RESTORE: bool = true;

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.restore_snapshot(bytes)
            .map_err(|e| format!("invalid SNES state: {e}").into())
    }

    fn reset(&mut self) {
        self.system.soft_reset();
        self.cpu.soft_reset(&mut self.system);
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        const DUMP_ERROR: &str = "DSP-1 diagnostic ROM dump requires unavailable chip data";
        if self.system.cart.device.needs_data_rom() {
            return Err(DUMP_ERROR.into());
        }
        let mut buttons = [0u16; 2];
        for (port, word) in buttons.iter_mut().enumerate() {
            let pad = frame.joypad(port as u32);
            for &(button, mask) in &BUTTONS {
                if pad.pressed(button) {
                    *word |= mask;
                }
            }
            if !self.opposing_directions {
                *word = joypad::reject_opposing_directions(*word);
            }
        }
        self.system.joypad.buttons = buttons;
        // Hosts may restore battery bytes between steps. Keep the bus's raw
        // RAM view local to the machine and publish writes before AV callbacks.
        let battery = frame.save_ram();
        for (slot, cell) in self.system.cart.sram_mut().iter_mut().zip(battery) {
            *slot = cell.get();
        }
        if let Some(clock) = self.system.cart.device.clock_mut() {
            frame.copy_rtc_into(&mut clock.storage)?;
        }
        self.system.run_frame(&mut self.cpu);
        if let Some(clock) = self.system.cart.device.clock() {
            frame.copy_rtc_from(&clock.storage)?;
        }
        for (cell, &byte) in battery.iter().zip(self.system.cart.sram()) {
            cell.set(byte);
        }

        if self.system.cart.device.needs_data_rom() {
            return Err(DUMP_ERROR.into());
        }

        // DMA can span several VBlanks before the CPU retires the instruction.
        for picture in self.system.ppu.pictures() {
            // Width is internal to the exporter. Negotiate it separately so
            // a frontend that rejects overscan still receives wide pictures.
            if EXACT_WIDTH && picture.width as u32 != self.presented_width {
                let mut next = self.av_info();
                next.geometry.width = picture.width as u32;
                if frame.configure(next) {
                    self.presented_width = next.geometry.width;
                }
            }
            if picture.height != self.presented_height {
                let mut next = self.av_info();
                next.geometry.height = picture.height;
                if frame.configure(next) {
                    self.presented_height = picture.height;
                }
            }
            let width = if EXACT_WIDTH {
                self.presented_width as usize
            } else {
                picture.width
            };
            let pixels = presentation(picture, width, self.presented_height);
            frame.present_rgb565(&pixels, width as u32, self.presented_height, width)?;
        }
        self.write_audio(frame)?;
        Ok(Step::Continue)
    }
}

impl<const EXACT_WIDTH: bool> Machine<EXACT_WIDTH> {
    /// Hand this frame's DSP output to the frontend.
    fn write_audio(&mut self, frame: &mut FrameContext<'_>) -> Result<(), CoreError> {
        self.system
            .drain_audio(|pairs| frame.write_audio_pairs(pairs))
    }
}

/// Fit a rejected mode to the last accepted raster without changing PPU state.
/// Keep main-screen dots when narrowing pseudo-hires; repeat low-res dots when
/// widening. Height changes crop or blank only the bottom of the picture.
fn presentation(picture: &ppu::Picture, width: usize, height: u32) -> Cow<'_, [u16]> {
    let visible = width * height as usize;
    if width == picture.width && height <= picture.height {
        return (&picture.pixels[..visible]).into();
    }
    let mut pixels = Vec::with_capacity(visible);
    // The PPU emits only 256 or 512 dots per row.
    let source = &picture.pixels[..picture.width * picture.height.min(height) as usize];
    if width < picture.width {
        pixels.extend(source.iter().skip(1).step_by(2));
    } else if width > picture.width {
        pixels.extend(source.iter().flat_map(|&dot| [dot, dot]));
    } else {
        pixels.extend_from_slice(source);
    }
    pixels.resize(visible, 0);
    pixels.into()
}
