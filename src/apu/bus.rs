//! SPC700 bus: the 64 KiB RAM, the `$00F0-$00FF` control ports, the
//! timers, the DSP register port and the main CPU's input ports.

use super::dsp::Dsp;
use super::smp::Timer;

/// SPC700-visible memory, I/O and the DSP.
pub(crate) struct SpcBus {
    pub ram: Box<[u8; 0x10000]>,
    pub dsp: Dsp,
    /// `$2140-$2143` as last written by the main CPU.
    pub cpu_ports: [u8; 4],
    /// Enable the boot service at the SPC700 reset entry.
    pub ipl_enable: bool,
    /// `$F2`: DSP register address.
    pub dsp_addr: u8,
    /// `$F8`/`$F9`: the auxiliary RAM ports.
    pub aux: [u8; 2],
    pub timers: [Timer; 3],
    /// SPC700 cycles executed since the DSP last ran.
    pub dsp_clock: u32,
    /// DSP clock at the last timer catch-up.
    timer_clock: u32,
    /// SPC700 cycles executed so far (traces and replay tests).
    #[cfg(any(test, feature = "trace"))]
    pub(crate) now: u64,
    /// Program counter of the instruction performing the current write
    /// (trace feature).
    #[cfg(feature = "trace")]
    pub(crate) trace_pc: u16,
    /// Port traffic, for replay tests.
    #[cfg(test)]
    pub(crate) trace: Option<PortTrace>,
}

/// Cycle-stamped port traffic (tests).
#[cfg(test)]
#[derive(Default)]
pub(crate) struct PortTrace {
    /// (time, write?, address, value) for every `$F4`/`$F5` access.
    pub events: Vec<(u64, bool, u16, u8)>,
}

crate::state::record!(SpcBus {
    ram, dsp, cpu_ports, ipl_enable, dsp_addr, aux, timers, dsp_clock, timer_clock,
} skip {
    #[cfg(any(test, feature = "trace"))] now,
    #[cfg(feature = "trace")] trace_pc,
    #[cfg(test)] trace,
});

impl SpcBus {
    pub(super) fn valid(&self) -> bool {
        // At most one scanline plus instruction overshoot since DSP sync.
        self.timer_clock <= self.dsp_clock
            && self.dsp_clock <= 128
            && self
                .timers
                .iter()
                .zip([128, 128, 16])
                .all(|(timer, rate)| timer.valid(rate))
            && self.dsp.valid()
    }

    /// Power-on state.
    pub(crate) fn new() -> Self {
        Self {
            ram: Box::new([0; 0x10000]),
            dsp: Dsp::new(),
            cpu_ports: [0; 4],
            ipl_enable: true,
            dsp_addr: 0,
            aux: [0; 2],
            timers: [Timer::new(), Timer::new(), Timer::new()],
            dsp_clock: 0,
            timer_clock: 0,
            #[cfg(any(test, feature = "trace"))]
            now: 0,
            #[cfg(feature = "trace")]
            trace_pc: 0,
            #[cfg(test)]
            trace: None,
        }
    }

    /// Power-on: RAM cleared, boot service enabled, DSP at its power-on state.
    pub(crate) fn power(&mut self) {
        self.ram.fill(0);
        self.cpu_ports = [0; 4];
        self.ipl_enable = true;
        self.dsp_addr = 0;
        self.aux = [0; 2];
        self.timers = [Timer::new(), Timer::new(), Timer::new()];
        self.dsp_clock = 0;
        self.timer_clock = 0;
        #[cfg(any(test, feature = "trace"))]
        {
            self.now = 0;
        }
        self.dsp.power();
    }

    /// Reset switch: RAM cleared, boot service enabled, DSP soft reset.
    pub(crate) fn reset(&mut self) {
        self.ram.fill(0);
        self.cpu_ports = [0; 4];
        self.ipl_enable = true;
        self.dsp_addr = 0;
        self.aux = [0; 2];
        self.timers = [Timer::new(), Timer::new(), Timer::new()];
        self.dsp_clock = 0;
        self.timer_clock = 0;
        #[cfg(any(test, feature = "trace"))]
        {
            self.now = 0;
        }
        self.dsp.soft_reset();
    }

    /// Read as the processor does (after the cycle has been charged).
    #[inline]
    pub(crate) fn read(&mut self, addr: u16) -> u8 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::SpcRead, 1);
        match addr {
            0x00f0..=0x00ff => {
                let value = self.mmio_read(addr);
                #[cfg(feature = "trace")]
                crate::trace::spc_read(self.trace_pc, addr, value, self.now);
                value
            }
            // Uploaded programs can return through the reset vector. The
            // enable bit selects the service without hiding writes to RAM.
            0xfffe..=0xffff if self.ipl_enable => {
                super::boot::ENTRY.to_le_bytes()[usize::from(addr & 1)]
            }
            _ => self.ram[usize::from(addr)],
        }
    }

    /// Write as the processor does: every write lands in RAM, I/O writes
    /// also take their side effect.
    #[inline]
    pub(crate) fn write(&mut self, addr: u16, value: u8) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::SpcWrite, 1);
        if (0x00f0..=0x00ff).contains(&addr) {
            self.mmio_write(addr, value);
        }
        self.ram[usize::from(addr)] = value;
        #[cfg(feature = "trace")]
        self.trace_write(addr, value);
    }

    /// Record a processor write with the SPC700 cycle it landed on.
    #[cfg(feature = "trace")]
    fn trace_write(&self, addr: u16, value: u8) {
        crate::trace::spc_write(self.trace_pc, addr, value, self.now);
    }

    pub(crate) fn stack_read(&self, sp: u8) -> u8 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::SpcRead, 1);
        self.ram[0x0100 | usize::from(sp)]
    }

    pub(crate) fn stack_write(&mut self, sp: u8, value: u8) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::SpcWrite, 1);
        self.ram[0x0100 | usize::from(sp)] = value;
        #[cfg(feature = "trace")]
        self.trace_write(0x0100 | u16::from(sp), value);
    }

    /// Timers are only observable at timer MMIO and slice boundaries. Use
    /// the DSP clock as a shared time base, catching up before it resets.
    pub(crate) fn sync_timers(&mut self) {
        let cycles = self.dsp_clock - self.timer_clock;
        self.timer_clock = self.dsp_clock;
        self.timers[0].advance(cycles, 128);
        self.timers[1].advance(cycles, 128);
        self.timers[2].advance(cycles, 16);
    }

    /// Run the DSP for every cycle the processor has executed since the
    /// last catch-up.
    pub(crate) fn sync_dsp(&mut self) {
        if self.dsp_clock != 0 {
            if self.timer_clock != self.dsp_clock {
                self.sync_timers();
            }
            self.timer_clock = 0;
            let clocks = self.dsp_clock;
            self.dsp_clock = 0;
            self.dsp.run(clocks, &mut self.ram);
        }
    }

    #[inline(never)]
    fn mmio_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x00f2 => self.dsp_addr,
            0x00f3 => {
                self.sync_dsp();
                let value = self.dsp.read(self.dsp_addr & 0x7f);
                #[cfg(feature = "trace")]
                crate::trace::dsp_io(false, self.dsp_addr & 0x7f, value, self.now);
                value
            }
            0x00f4..=0x00f7 => {
                let value = self.cpu_ports[usize::from(addr & 3)];
                #[cfg(test)]
                if addr < 0x00f6
                    && let Some(trace) = &mut self.trace
                {
                    trace.events.push((self.now, false, addr, value));
                }
                value
            }
            0x00f8 | 0x00f9 => self.aux[usize::from(addr & 1)],
            0x00fd..=0x00ff => {
                self.sync_timers();
                self.timers[usize::from(addr - 0x00fd)].read_output()
            }
            _ => 0,
        }
    }

    #[inline(never)]
    fn mmio_write(&mut self, addr: u16, value: u8) {
        match addr {
            0x00f1 => {
                self.sync_timers();
                self.ipl_enable = value & 0x80 != 0;
                if value & 0x20 != 0 {
                    self.cpu_ports[3] = 0;
                    self.cpu_ports[2] = 0;
                }
                if value & 0x10 != 0 {
                    self.cpu_ports[1] = 0;
                    self.cpu_ports[0] = 0;
                }
                self.timers[2].set_enable(value & 0x04 != 0);
                self.timers[1].set_enable(value & 0x02 != 0);
                self.timers[0].set_enable(value & 0x01 != 0);
            }
            0x00f2 => self.dsp_addr = value,
            0x00f3 => {
                if self.dsp_addr & 0x80 == 0 {
                    self.sync_dsp();
                    #[cfg(feature = "trace")]
                    crate::trace::dsp_io(true, self.dsp_addr, value, self.now);
                    self.dsp.write(self.dsp_addr, value);
                }
            }
            0x00f4..=0x00f7 => {
                #[cfg(test)]
                if addr < 0x00f6
                    && let Some(trace) = &mut self.trace
                {
                    trace.events.push((self.now, true, addr, value));
                }
            }
            0x00f8 | 0x00f9 => self.aux[usize::from(addr & 1)] = value,
            0x00fa..=0x00fc => {
                self.sync_timers();
                self.timers[usize::from(addr - 0x00fa)].target = value;
            }
            _ => {}
        }
    }

    /// `$2140-$2143` as the main CPU reads them.
    pub(crate) fn cpu_read_port(&self, port: u8) -> u8 {
        self.ram[0x00f4 + usize::from(port & 3)]
    }

    /// `$2140-$2143` as the main CPU writes them.
    pub(crate) fn cpu_write_port(&mut self, port: u8, value: u8) {
        self.cpu_ports[usize::from(port & 3)] = value;
    }
}
