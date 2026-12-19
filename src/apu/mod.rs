//! Audio processing unit: the SPC700 CPU, its 64 KiB of RAM, the DSP and
//! the synchronisation with the main CPU's clock.
//!
//! The SPC700 runs in slices: whenever the main CPU reads or writes an
//! audio port and at the end of every scanline, the processor catches up
//! with the master clock through a rational ratio with a carried remainder.
//! The DSP catches up at scanline ends and whenever its registers are
//! touched.

mod boot;
mod bus;
mod dsp;
mod smp;

#[cfg(test)]
mod tests;

use bus::SpcBus;
use smp::Spc700;

/// SPC700 cycles per master clock, NTSC: 15664/328125.
const NTSC_NUMERATOR: i64 = 15664;
const NTSC_DENOMINATOR: i64 = 328125;
/// SPC700 cycles per master clock, PAL.
const PAL_NUMERATOR: i64 = 34176;
const PAL_DENOMINATOR: i64 = 709379;

/// SPC700 and DSP state.
pub(crate) struct Apu {
    /// Memory, I/O ports, timers and DSP.
    pub bus: SpcBus,
    /// The processor.
    pub smp: Spc700,
    numerator: i64,
    denominator: i64,
    /// Master clock the SPC700 was last synchronised to.
    reference_time: i32,
    /// Fractional SPC700 cycles, in denominator units.
    remainder: i64,
}

// The loaded image determines the region and therefore the clock ratio.
crate::state::record!(Apu {
    bus, smp, reference_time, remainder,
} skip {
    numerator, denominator,
});

impl Apu {
    pub(crate) fn valid(&self, cycles: i32) -> bool {
        (0..=cycles).contains(&self.reference_time)
            && (0..self.denominator).contains(&self.remainder)
            && self.bus.valid()
            && self.smp.valid()
    }

    /// Power-on state.
    pub(crate) fn new(pal: bool) -> Self {
        let (numerator, denominator) = if pal {
            (PAL_NUMERATOR, PAL_DENOMINATOR)
        } else {
            (NTSC_NUMERATOR, NTSC_DENOMINATOR)
        };
        Self {
            bus: SpcBus::new(),
            smp: Spc700::new(),
            numerator,
            denominator,
            reference_time: 0,
            remainder: 0,
        }
    }

    /// Power-on: RAM cleared, processor at the reset vector.
    pub(crate) fn power(&mut self) {
        self.bus.power();
        self.smp = Spc700::new();
        self.reference_time = 0;
        self.remainder = 0;
    }

    /// Reset switch: RAM cleared, DSP soft reset, processor restarted.
    pub(crate) fn reset(&mut self) {
        self.bus.reset();
        // Restart the program, but don't charge the DSP a second time for
        // SPC cycles already executed past the last synchronization point.
        let ahead = self.smp.clock;
        self.smp = Spc700::new();
        self.smp.clock = ahead;
        self.reference_time = 0;
        self.remainder = 0;
    }

    /// Run the SPC700 up to master clock `cycles`.
    pub(crate) fn execute(&mut self, cycles: i32) {
        let elapsed = i64::from(cycles) - i64::from(self.reference_time);
        let total = self.numerator * elapsed + self.remainder;
        let due = total.div_euclid(self.denominator);
        self.remainder = total.rem_euclid(self.denominator);
        self.smp.run(due, &mut self.bus);
        self.reference_time = cycles;
    }

    /// End of scanline: catch the processor and the DSP up.
    pub(crate) fn end_scanline(&mut self, cycles: i32) {
        self.execute(cycles);
        #[cfg(feature = "trace")]
        self.trace_dump_ram();
        self.bus.sync_dsp();
    }

    /// Write the SPC700 RAM to `RETROFLUX_SPCDUMP` once the SPC700 cycle
    /// `RETROFLUX_SPCDUMP_AT` has passed (trace feature).
    #[cfg(feature = "trace")]
    fn trace_dump_ram(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let Some(path) = std::env::var_os("RETROFLUX_SPCDUMP") else {
            return;
        };
        let at: u64 = std::env::var("RETROFLUX_SPCDUMP_AT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if self.bus.now < at {
            return;
        }
        let _ = std::fs::write(path, &self.bus.ram[..]);
        DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Re-anchor the clock after the scanline counter rolls over.
    pub(crate) fn set_reference_time(&mut self, cycles: i32) {
        self.reference_time = cycles;
    }

    /// Stereo samples produced since the last call (interleaved, left
    /// first), then start a fresh buffer.
    pub(crate) fn take_samples(&mut self) -> Vec<i16> {
        self.bus.dsp.take_samples()
    }
}

impl crate::system::System {
    /// Read an APU port (`$2140-$2143`): the SPC700 catches up first.
    pub(crate) fn apu_read_port(&mut self, port: u8) -> u8 {
        let cycles = self.clock.cycles;
        self.apu.execute(cycles);
        let value = self.apu.bus.cpu_read_port(port);
        #[cfg(feature = "trace")]
        crate::trace::port(false, port, value, self.clock.absolute, self.apu.bus.now);
        value
    }

    /// Write an APU port (`$2140-$2143`): the SPC700 catches up first.
    pub(crate) fn apu_write_port(&mut self, value: u8, port: u8) {
        let cycles = self.clock.cycles;
        self.apu.execute(cycles);
        #[cfg(feature = "trace")]
        crate::trace::port(true, port, value, self.clock.absolute, self.apu.bus.now);
        self.apu.bus.cpu_write_port(port, value);
    }

    /// Stereo samples produced by the DSP since the last call.
    pub(crate) fn audio_samples(&mut self) -> Vec<i16> {
        self.apu.take_samples()
    }
}
