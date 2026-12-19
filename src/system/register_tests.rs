//! Original bus probes, with no external cartridge or host inputs.

use super::{Cartridge, System, Wrap};
use crate::cpu::Cpu;
use crate::registers::capture;

fn machine() -> System {
    let mut sys = System::new(Cartridge::load(&[0; 0x8000]).unwrap());
    sys.power_on();
    sys
}

#[test]
fn only_low_bank_mmio_data_bytes_are_counted() {
    let mut sys = machine();
    let ports = [
        0x2100, 0x21ff, 0x4016, 0x4017, 0x4200, 0x421f, 0x4300, 0x437f,
    ];
    let (_, rows) = capture(|| {
        for port in ports {
            sys.write(0, 0xbf_0000 | port);
            sys.read(0x3f_0000 | port);
            sys.write(1, 0x7e_0000 | port);
            sys.read(0x40_0000 | port);
        }
        for address in [
            0x20ff, 0x2200, 0x4015, 0x4018, 0x41ff, 0x4220, 0x42ff, 0x4380,
        ] {
            sys.write(0, address);
            sys.read(address);
        }
    });
    assert_eq!(rows.len(), ports.len());
    for port in ports {
        let row = &rows[&port];
        assert_eq!((row.reads.count, row.writes.count), (1, 1));
        assert_eq!(row.writes.seen_one, 0);
    }
}

#[test]
fn word_paths_count_each_byte_once_and_merge_mirrors() {
    let mut sys = machine();
    let (_, rows) = capture(|| {
        sys.write_word(0x1234, 0x80_4302, Wrap::Bank);
        sys.write_word_high_first(0x9234, 0x4302, Wrap::None);
        assert_eq!(sys.read_word(0x01_4302, Wrap::Bank), 0x9234);
        sys.write_word(0xaa55, 0x21ff, Wrap::Page);
        sys.read_word(0x421f, Wrap::None);
    });
    assert_eq!(rows.len(), 5);
    for (port, byte) in [(0x4302, 0x34), (0x4303, 0x92)] {
        let row = &rows[&port];
        assert_eq!((row.reads.count, row.writes.count), (1, 2));
        assert_eq!((row.reads.seen_one, row.reads.seen_zero), (byte, !byte));
    }
    assert_eq!(rows[&0x4303].writes.seen_zero, !0x12);
    assert_eq!(rows[&0x21ff].writes.seen_one, 0x55);
    assert_eq!(rows[&0x2100].writes.seen_one, 0xaa);
    assert_eq!(rows[&0x421f].reads.count, 1);
}

#[test]
fn executing_from_mmio_observes_data_not_instruction_or_setup() {
    let mut sys = machine();
    let mut cpu = Cpu::new();
    let (_, rows) = capture(|| {
        // LDA $804305, executed out of DMA channel registers.
        for (i, byte) in [0xaf, 0x05, 0x43, 0x80, 0, 0x69].into_iter().enumerate() {
            sys.poke(byte, 0x4300 + i as u32);
        }
        assert_eq!(sys.peek(0x4305), 0x69);
        cpu.set_pc_base(&mut sys, 0x4300);
        cpu.run(&mut sys, 1);
    });
    assert_eq!(cpu.a as u8, 0x69);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[&0x4305].reads.count, 1);
    assert_eq!(rows[&0x4305].writes.count, 0);
}

fn channel(sys: &mut System, control: u8, port: u8, address: u32) {
    let [lo, hi, bank, _] = address.to_le_bytes();
    for (i, byte) in [control, port, lo, hi, bank, 2, 0].into_iter().enumerate() {
        sys.poke(byte, 0x4300 + i as u32);
    }
}

#[test]
fn dma_counts_both_buses_and_wraps_the_b_port() {
    let mut sys = machine();
    sys.poke(0x93, 0x4201);
    channel(&mut sys, 1, 0xff, 0x80_4213);
    let (_, rows) = capture(|| sys.write(1, 0x420b));
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[&0x420b].writes.count, 1);
    assert_eq!(rows[&0x4213].reads.seen_one, 0x93);
    assert_eq!(rows[&0x21ff].writes.seen_one, 0x93);
    assert_eq!(rows[&0x4214].reads.count, 1);
    assert_eq!(rows[&0x2100].writes.count, 1);

    channel(&mut sys, 0x80, 0x81, 0x01_4202);
    sys.open_bus = 0x76;
    let (_, rows) = capture(|| sys.write(1, 0x420b));
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[&0x2181].reads.count, 2);
    assert_eq!(rows[&0x4202].writes.seen_one, 0x76);
    assert_eq!(rows[&0x4203].writes.seen_one, 0x76);
}

#[test]
fn hdma_counts_repeated_port_accesses_in_each_direction() {
    for control in [2, 0x82] {
        let mut sys = machine();
        channel(&mut sys, control, 0x18, 0x7e_1000);
        sys.wram[0x1000..0x1004].copy_from_slice(&[1, 0x55, 0xaa, 0]);
        sys.poke(1, 0x420c);
        let (_, rows) = capture(|| {
            sys.dma_start_hdma();
            sys.dma_transfer_hdma();
        });
        assert_eq!(rows.len(), 1);
        let row = &rows[&0x2118];
        if control == 2 {
            assert_eq!((row.reads.count, row.writes.count), (0, 2));
            assert_eq!(row.writes.seen_one, 0xff);
        } else {
            assert_eq!((row.reads.count, row.writes.count), (2, 0));
        }
    }
}

#[test]
fn hdma_observes_mmio_table_reads_but_not_channel_bookkeeping() {
    let mut sys = machine();
    // $4213 supplies a one-line descriptor, $4214-$4215 its pointer.
    sys.poke(1, 0x4201);
    channel(&mut sys, 0x40, 0x18, 0x81_4213);
    sys.poke(1, 0x420c);
    let (_, rows) = capture(|| sys.dma_start_hdma());
    assert_eq!(rows.len(), 3);
    for port in 0x4213..=0x4215 {
        assert_eq!(rows[&port].reads.count, 1);
    }
}
