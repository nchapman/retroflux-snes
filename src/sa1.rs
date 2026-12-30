//! SA-1 cartridge execution context. Bus and timing follow Snes9x 1.63
//! (af870e0, sa1.cpp, sa1cpu.cpp, cpuops.cpp and memmap.cpp). The two
//! processors share the opcode decoder but have independent fetch latches.

mod board;

use crate::{cpu::Cpu, state::record, system::PcWindow};
use board::Board;

pub(crate) struct Sa1 {
    pub board: Board,
    pub cpu: Cpu,
    pub cycles: i32,
    pub last_clock: u64,
    pub open_bus: u8,
    pub irq_changing: u8,
    pub mem_speed: i32,
    pub pc_base: u32,
    pub window: Option<PcWindow>,
    pub watch: crate::cpu::sa1::idle::Watch,
    #[cfg(not(feature = "trace"))]
    pub host_wait: crate::cpu::sa1::host_wait::Wait,
}

#[test]
fn mapping_rom_beyond_the_image_disconnects_the_reset_mirror() {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0xea, 0xcb]);
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 3]);
    rom[0x7ffd] = 0x80;
    let mut sys = crate::System::new(crate::cart::Cartridge::load(&rom).unwrap());
    assert_eq!(sys.peek(0xd00000), 0xea);
    assert_eq!(sys.read_word(0xd00000, crate::bus::Wrap::None), 0xcbea);
    sys.poke(1, 0x2221);
    assert_eq!(sys.peek(0xd00000), 0);
}

#[cfg(test)]
#[test]
fn secondary_stack_starts_in_page_one_and_writes_do_not_charge_reads() {
    let chip = Sa1::default();
    assert_eq!(chip.cpu.sp, 0x1ff);
    let mut rom = vec![0; 0x8000];
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 3]);
    rom[0x7ffd] = 0x80;
    let mut sys = crate::System::new(crate::cart::Cartridge::load(&rom).unwrap());
    sys.secondary = true;
    sys.clock.cycles = 0;
    sys.write(0x5c, 0x0100);
    assert_eq!(sys.clock.cycles, 0);
    assert_eq!(sys.read(0x0100), 0x5c);
    assert_eq!(sys.clock.cycles, 6);
    sys.secondary = false;
    sys.poke(0xc0, 0x225b);
    assert_eq!(sys.sa1.as_ref().unwrap().cycles, 24);
    sys.secondary = true;
    sys.poke(0x40, 0x225b);
    assert_eq!(sys.clock.cycles, 54);
}

impl Default for Sa1 {
    fn default() -> Self {
        Self {
            board: Board::default(),
            cpu: Cpu {
                sp: 0x01ff,
                ..Cpu::new()
            },
            cycles: 0,
            last_clock: 0,
            open_bus: 0,
            irq_changing: 0,
            mem_speed: 6,
            pc_base: 0,
            window: None,
            watch: Default::default(),
            #[cfg(not(feature = "trace"))]
            host_wait: Default::default(),
        }
    }
}

record!(Sa1 {
    board,
    cpu,
    cycles,
    last_clock,
    open_bus,
    irq_changing,
    mem_speed,
    pc_base,
    window
} skip { watch, #[cfg(not(feature = "trace"))] host_wait });
