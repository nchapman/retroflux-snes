//! Original LoROM probes for CPU-visible register timing and bus conflicts.

use native_retroflux_snes::Core;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

fn store(code: &mut Vec<u8>, address: u16, value: u8) {
    let [lo, hi] = address.to_le_bytes();
    code.extend([0xa9, value, 0x8d, lo, hi]); // LDA #value; STA abs
}

fn store_bytes(code: &mut Vec<u8>, start: u16, bytes: &[u8]) {
    for (i, &value) in bytes.iter().enumerate() {
        store(code, start + i as u16, value);
    }
}

fn sample(code: &mut Vec<u8>, address: u16, index: u8) {
    let [lo, hi] = address.to_le_bytes();
    code.extend([0xad, lo, hi, 0x8d, index, 1]); // LDA abs; STA $0100+index
}

fn results<const N: usize>(mut code: Vec<u8>) -> [u8; N] {
    code.extend([0x80, 0xfe]); // BRA -2
    let mut rom = vec![0; 0x8000];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5] = 0x20;
    rom[0x7fd7] = 5;
    rom[0x7fde..0x7fe0].fill(0xff);
    rom[0x7ffd] = 0x80;
    let mut host = TestHost::<Core>::load_counting(Content::Bytes(&rom)).unwrap();
    host.run_frames(2).unwrap();
    host.session().system_ram()[0x100..0x100 + N]
        .try_into()
        .unwrap()
}

#[test]
fn next_instruction_reads_the_new_math_result() {
    // The pinned reference does not expose an intermediate arithmetic result.
    let mut code = Vec::new();
    store(&mut code, 0x4202, 13);
    store(&mut code, 0x4203, 19);
    sample(&mut code, 0x4216, 0);
    store(&mut code, 0x4204, 0xcd);
    store(&mut code, 0x4205, 0xab);
    store(&mut code, 0x4206, 16);
    sample(&mut code, 0x4214, 1);
    sample(&mut code, 0x4215, 2);
    sample(&mut code, 0x4216, 3);
    store(&mut code, 0x4206, 0);
    for i in 0..4 {
        sample(&mut code, 0x4214 + u16::from(i), 4 + i);
    }
    assert_eq!(results(code), [247, 0xbc, 0x0a, 13, 255, 255, 0xcd, 0xab]);
}

#[test]
fn reverse_dma_blocks_the_wram_port_only_for_bytes_targeting_wram() {
    for (bank, address, next) in [
        (0x7e, 0x0400_u16, 0x78),
        (0x80, 0x0400, 0x78), // Low WRAM mirror.
        (0x00, 0x1fff, 0x65), // Second byte leaves the mirror.
        (0x00, 0xffff, 0x65), // Second byte wraps into the mirror.
    ] {
        let mut code = Vec::new();
        store_bytes(&mut code, 0x0300, &[0x78, 0x65, 0x54]);
        store_bytes(&mut code, 0x2181, &[0, 3, 0]);
        let [lo, hi] = address.to_le_bytes();
        store_bytes(&mut code, 0x4300, &[0x80, 0x80, lo, hi, bank, 2, 0]);
        store(&mut code, 0x420b, 1);
        sample(&mut code, 0x2180, 0);
        sample(&mut code, if address == 0xffff { 0 } else { address }, 1);
        sample(&mut code, 0x4305, 2);
        // A blocked read supplies open bus ($01) without stepping WMADD.
        assert_eq!(results(code), [next, 1, 0], "{bank:02x}:{address:04x}");
    }
}

#[test]
fn direct_hdma_from_wram_blocks_the_port_in_both_directions() {
    for (mode, expected) in [
        (2, [0x12, 0x23]),
        (0x82, [0x30, 0x30]),
        (0x81, [0x30, 0x30]),
    ] {
        // Set up during VBlank so line zero initializes HDMA from the table.
        let mut code = vec![0xad, 0x12, 0x42, 0x10, 0xfb]; // LDA $4212; BPL -5
        store_bytes(&mut code, 0x0300, &[0x78, 0x65, 0x54]);
        store_bytes(&mut code, 0x0400, &[1, 0x12, 0x23, 0]);
        store_bytes(&mut code, 0x2181, &[0, 3, 0]);
        store_bytes(&mut code, 0x4300, &[mode, 0x80, 0, 4, 0x7e]);
        store(&mut code, 0x420c, 1);
        store_bytes(&mut code, 0x4207, &[5, 0, 1, 0]);
        store(&mut code, 0x4200, 0x30);
        code.push(0xcb); // WAI until line one, leaving $30 on open bus.
        sample(&mut code, 0x2180, 0);
        sample(&mut code, 0x0401, 1);
        sample(&mut code, 0x0402, 2);
        sample(&mut code, 0x4308, 3);
        sample(&mut code, 0x430a, 4);
        // Table and line counters advance through the terminator even on conflict.
        assert_eq!(results(code), [0x78, expected[0], expected[1], 4, 0]);
    }
}

#[test]
fn wram_address_registers_read_as_cpu_open_bus() {
    let mut code = Vec::new();
    store_bytes(&mut code, 0x2181, &[0x31, 3, 0]);
    store(&mut code, 0x0331, 0xa5);
    for i in 0..4 {
        sample(&mut code, 0x2181 + u16::from(i), i);
    }
    sample(&mut code, 0x2180, 4);
    // Absolute reads leave the high address byte on the CPU bus.
    assert_eq!(results(code), [0x21, 0x21, 0x21, 0x21, 0xa5]);
}

#[test]
fn partial_timer_writes_keep_the_unwritten_compare_bits_set() {
    // Only program one byte, then latch the beam as soon as the IRQ wakes WAI.
    // The high counter reads expose just one counter bit; the rest is open bus.
    for (register, value, enable, expected) in [
        (0x4207, 196, 0x10, (125, 1)), // H=$1c4: spills into the next line.
        (0x4208, 0, 0x10, (270, 0)),   // H=$0ff
        (0x4209, 2, 0x20, (14, 258)),  // V=$102
        (0x420a, 0, 0x20, (13, 255)),  // V=$0ff
    ] {
        let mut code = Vec::new();
        store(&mut code, register, value);
        store(&mut code, 0x4200, enable);
        code.push(0xcb);
        sample(&mut code, 0x2137, 0);
        sample(&mut code, 0x213c, 1);
        sample(&mut code, 0x213c, 2);
        sample(&mut code, 0x213d, 3);
        sample(&mut code, 0x213d, 4);
        let [_, hl, hh, vl, vh] = results(code);
        let h = u16::from_le_bytes([hl, hh & 1]);
        let v = u16::from_le_bytes([vl, vh & 1]);
        assert_eq!((h, v), expected, "${register:04x}");
    }
}
