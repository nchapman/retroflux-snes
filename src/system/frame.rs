//! Power-on and reset sequencing and the per-frame entry point.

use crate::cpu::Cpu;
use crate::util::boxed_array;

use super::{System, WRAM_FILL};

impl System {
    /// Apply the power-on memory patterns and register states.
    pub(crate) fn power_on(&mut self) {
        self.wram = boxed_array(WRAM_FILL);
        self.ppu = crate::ppu::Ppu::new(self.ppu.pal);
        self.io = crate::io::Io::new();
        self.dma = crate::dma::Dma::new();
        self.joypad = crate::joypad::Joypad::new();
        self.apu.power();
        self.cart.clear_sram();
        self.cart.device.reset();
        if let Some(sa1) = self.sa1.as_mut() {
            **sa1 = crate::sa1::Sa1::default();
        }
        self.clock = crate::clock::Clock::new(self.ppu.pal, self.cart.render_start());
        self.open_bus = 0;
        self.in_dma = false;
        self.in_event = false;
        self.in_hdma = false;
        self.in_wram_dma = false;
        self.dma_reverse = false;
        self.fast_rom = crate::bus::SLOW;
        self.cpu_mem_speed = crate::bus::SLOW;
        self.cpu_pc_base = 0;
        self.cpu_pc_window = None;
        self.slow_fetch = false;
        self.cpu_irq_changing = 0;

        // Register file power-on pattern: each page holds its page number
        // as a byte, except the register pages, which start at zero.
        for page in 0..0x80 {
            self.fill[page * 0x100..page * 0x100 + 0x100].fill(page as u8);
        }
        self.fill[0x2100..0x2200].fill(0);
        self.fill[0x4200..0x4300].fill(0);
        self.fill[0x4000..0x4100].fill(0);
        self.fill[0x1000..0x2000].fill(0);
        self.fill[0x4201] = 0xff;
        self.fill[0x4213] = 0xff;
        self.fill[0x2126] = 1;
        self.fill[0x2128] = 1;
    }

    /// Front-panel reset: registers and scheduler restart, memory
    /// contents stay.
    pub(crate) fn soft_reset(&mut self) {
        let pal = self.ppu.pal;
        self.ppu = crate::ppu::Ppu::new(pal);
        self.io = crate::io::Io::new();
        self.dma = crate::dma::Dma::new();
        self.joypad = crate::joypad::Joypad::new();
        self.apu.reset();
        self.cart.device.reset();
        if let Some(sa1) = self.sa1.as_mut() {
            **sa1 = crate::sa1::Sa1::default();
        }
        self.clock = crate::clock::Clock::new(self.ppu.pal, self.cart.render_start());
        self.fill.fill(0);
        self.fill[0x4201] = 0xff;
        self.fill[0x4213] = 0xff;
        self.open_bus = 0;
        self.in_dma = false;
        self.in_event = false;
        self.in_hdma = false;
        self.in_wram_dma = false;
        self.dma_reverse = false;
        self.fast_rom = crate::bus::SLOW;
        self.cpu_mem_speed = crate::bus::SLOW;
        self.cpu_pc_base = 0;
        self.cpu_pc_window = None;
        self.slow_fetch = false;
        self.cpu_irq_changing = 0;
    }

    /// Run the CPU until the vertical blank boundary ends the frame.
    pub(crate) fn run_frame(&mut self, cpu: &mut Cpu) {
        self.ppu.begin_step();
        self.clock.frame_end = false;
        cpu.run(self, u64::MAX);
    }
}
