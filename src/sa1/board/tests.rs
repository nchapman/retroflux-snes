use super::{Board, Cartridge, Target};

fn fixture() -> (Board, Cartridge) {
    let mut image = vec![0; 0x8000];
    image[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 8]);
    image[0x7ffd] = 0x80;
    image[..4].copy_from_slice(&[0x21, 0x43, 0x65, 0x87]);
    (Board::default(), Cartridge::load(&image).unwrap())
}

#[test]
fn control_messages_survive_irq_ack_and_late_enable() {
    let (mut b, mut cart) = fixture();
    b.write(0x2200, 0x13, false, &mut cart);
    assert!(b.reset_pending);
    assert_eq!(b.read(0x2301, true, &cart, 0), 0x13);
    b.write(0x2209, 0xca, true, &mut cart);
    assert!(!b.irq);
    b.write(0x2201, 0x80, false, &mut cart);
    assert!(b.irq);
    assert_eq!(b.read(0x2300, false, &cart, 0), 0xca);
    b.write(0x2202, 0x80, false, &mut cart);
    assert!(!b.irq);
    assert_eq!(b.read(0x2300, false, &cart, 0), 0x4a);
}

#[test]
fn bank_selects_and_shared_ram_are_bus_specific() {
    let (mut b, mut cart) = fixture();
    assert_eq!(b.target(0x801234, false), None);
    assert_eq!(b.target(0x7e0000, true), Some(Target::Open));
    assert_eq!(b.target(0x808123, true), Some(Target::Rom(0x123)));
    b.write(0x2222, 5, true, &mut cart);
    assert_eq!(b.target(0xe00123, false), Some(Target::Rom(0x500123)));
    assert_eq!(b.target(0x808123, true), Some(Target::Rom(0x200123)));
    b.write(0x2222, 0x85, true, &mut cart);
    assert_eq!(b.target(0x808123, false), Some(Target::Rom(0x500123)));
    b.write(0x803456, 0xb7, false, &mut cart);
    assert_eq!(b.read(0x456, true, &cart, 0), 0xb7);
    b.write(0x400000, 0xff, true, &mut cart);
    assert_eq!(cart.sram_read(0), 0);
    b.write(0x2228, 0, false, &mut cart);
    b.write(0x400100, 0x5a, false, &mut cart);
    assert_eq!(b.read(0x6100, true, &cart, 0), 0x5a);
    b.write(0x2225, 0x80, true, &mut cart);
    b.write(0x6001, 0xa, true, &mut cart);
    b.write(0x223f, 0x80, true, &mut cart);
    b.write(0x600001, 0xff, true, &mut cart);
    assert_eq!(b.read(0x6000, false, &cart, 0), 0xac);
}

#[test]
fn arithmetic_distinguishes_product_accumulate_and_euclidean_division() {
    let (mut b, mut cart) = fixture();
    let mut compute = |mode: u8, divisor: u8| {
        for (n, value) in [mode, 0xf9, 0xff, divisor, 0].into_iter().enumerate() {
            b.write(0x2250 + n as u32, value, true, &mut cart);
        }
        std::array::from_fn(|i| b.read(0x2306 + i as u32, true, &cart, 0))
    };
    assert_eq!(compute(0, 3), [0xeb, 0xff, 0xff, 0xff, 0, 0]);
    assert_eq!(compute(1, 3), [0xfd, 0xff, 2, 0, 0, 0]);
    assert_eq!(compute(1, 0), [0; 6]);
    assert_eq!(compute(2, 3), [0xeb, 0xff, 0xff, 0xff, 0xff, 0x80]);
}

#[test]
fn bit_stream_advances_only_after_high_read_and_carries_to_address() {
    let (mut b, mut cart) = fixture();
    b.write(0x225b, 0xc0, true, &mut cart);
    b.write(0x2258, 0x88, true, &mut cart);
    assert_eq!(b.read(0x230c, true, &cart, 0), 0x43);
    assert_eq!(b.read(0x230d, true, &cart, 0), 0x65);
    assert_eq!(b.read(0x230c, true, &cart, 0), 0x65);
    assert_eq!(b.regs[0x59], 2);
}

#[test]
fn dma_triggers_on_destination_and_latches_completion() {
    let (mut b, mut cart) = fixture();
    for (reg, value) in [
        (0x220b, 0x20),
        (0x220a, 0x20),
        (0x2230, 0x80),
        (0x2234, 0xc0),
        (0x2238, 4),
        (0x2235, 7),
    ] {
        b.write(reg, value, true, &mut cart);
    }
    assert_eq!(b.regs[0x101], 0);
    b.write(0x2236, 4, true, &mut cart);
    assert_eq!(&b.iram[7..11], &[0x21, 0x43, 0x65, 0x87]);
    assert_eq!(b.regs[0x101], 0x20);
    assert_eq!(b.regs[0xb], 0);
    b.write(0x2230, 0x86, true, &mut cart);
    b.write(0x2232, 7, true, &mut cart);
    b.write(0x2237, 1, true, &mut cart);
    assert_eq!(&cart.sram()[0x10407..0x1040b], &[0x21, 0x43, 0x65, 0x87]);
}

#[test]
fn character_dma_converts_at_tile_boundary_and_buffers_the_other_planes() {
    let (mut b, mut cart) = fixture();
    cart.sram_write(0, 0x21);
    for (reg, value) in [(0x2201, 0x20), (0x2230, 0xb0), (0x2231, 1), (0x2236, 0)] {
        b.write(reg, value, true, &mut cart);
    }
    assert!(b.irq);
    assert_eq!(b.read(0x400000, false, &cart, 0), 0x80);
    cart.sram_write(0, 0);
    assert_eq!(b.read(0x400001, false, &cart, 0), 0x40);
    b.write(0x2231, 0x81, true, &mut cart);
    assert_eq!(b.read(0x400001, false, &cart, 0), 0);
    b.write(0x2230, 0xa0, true, &mut cart);
    b.write(0x2240, 4, true, &mut cart);
    for _ in 0..4 {
        b.write(0x224f, 8, true, &mut cart);
    }
    assert_eq!(&b.iram[16..20], &[0x80, 0, 0, 1]);
}

#[test]
fn timer_retires_one_scanline_per_slice_even_after_a_long_hold() {
    let (mut b, mut cart) = fixture();
    b.write(0x2210, 2, true, &mut cart);
    b.write(0x2214, 1, true, &mut cart); // compare at line four
    b.advance(6 * 1364, false);
    assert_eq!(b.vertical, 1);
    for _ in 0..3 {
        b.advance(6, false);
    }
    assert_eq!(b.regs[0x101] & 0x40, 0x40);
}

#[test]
fn timer_matches_on_crossing_and_latches_both_axes() {
    let (mut b, mut cart) = fixture();
    b.write(0x2210, 1, true, &mut cart);
    b.write(0x2212, 3, true, &mut cart);
    b.advance(11, false);
    assert_eq!(b.regs[0x101], 0);
    b.advance(1, false);
    assert_eq!(b.regs[0x101], 0x40);
    b.advance(1364, false);
    assert_eq!(b.read(0x2302, true, &cart, 0), 3);
    b.advance(1364, false);
    assert_eq!(b.read(0x2304, true, &cart, 0), 1);
}

#[test]
fn snapshot_resumes_a_partial_pixel_tile_and_bit_cursor() {
    use crate::state::Field;
    use retroflux_state::{Reader, Writer};

    let (mut b, mut cart) = fixture();
    for (reg, value) in [
        (0x225b, 0xc0),
        (0x2258, 0x84),
        (0x2230, 0xa0),
        (0x2240, 1),
        (0x224f, 2),
    ] {
        b.write(reg, value, true, &mut cart);
    }
    let mut bytes = vec![0; Board::SIZE];
    b.save(&mut Writer::new(&mut bytes)).unwrap();
    let mut restored = Board::default();
    restored.load(&mut Reader::new(&bytes)).unwrap();
    restored.read(0x230d, true, &cart, 0);
    assert_eq!(restored.read(0x230c, true, &cart, 0), 0x43);
    restored.write(0x2240, 0, true, &mut cart);
    for _ in 0..3 {
        restored.write(0x224f, 0, true, &mut cart);
    }
    assert_eq!(&restored.iram[..4], &[0x80, 0, 0, 1]);
}

#[test]
fn indirect_dma_resolves_the_start_window_before_overlapping_copy() {
    let (mut b, mut cart) = fixture();
    b.iram[..4].copy_from_slice(&[9, 8, 7, 6]);
    for (reg, value) in [
        (0x2230, 0x80),
        (0x2233, 0x30),
        (0x2238, 4),
        (0x2235, 1),
        (0x2236, 0),
    ] {
        b.write(reg, value, true, &mut cart);
    }
    assert_eq!(&b.iram[..5], &[9, 9, 8, 7, 6]);
}

#[test]
fn unmapped_register_backing_is_shared_but_only_writable_by_the_host() {
    let (mut b, mut cart) = fixture();
    assert_eq!(b.read(0x2b47, true, &cart, 0xff), 0x2b);
    b.write(0x2b47, 0xab, false, &mut cart);
    b.write(0x2b47, 0xcd, true, &mut cart);
    assert_eq!(b.read(0x802b47, true, &cart, 0), 0xab);
}

#[test]
fn only_host_linear_banks_mirror_the_declared_save_size() {
    let mut image = vec![0; 0x8000];
    image[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 5, 5]);
    image[0x7ffd] = 0x80;
    let mut cart = Cartridge::load(&image).unwrap();
    let mut b = Board::default();
    b.write(0x2226, 0x80, false, &mut cart);
    b.write(0x410000, 1, false, &mut cart);
    b.write(0x410000, 2, true, &mut cart);
    b.write(0x2224, 8, false, &mut cart);
    assert_eq!(b.read(0x6000, false, &cart, 0), 2);
    assert_eq!(b.read(0x410000, false, &cart, 0), 1);
    assert_eq!(cart.sram_read(0), 1);
}

#[test]
fn dma_initial_rom_mirrors_give_way_to_explicit_page_selection() {
    let (mut b, mut cart) = fixture();
    for (reg, value) in [(0x2230, 0x80), (0x2234, 0xd0), (0x2238, 1), (0x2236, 0)] {
        b.write(reg, value, true, &mut cart);
    }
    assert_eq!(b.iram[0], 0x21);
    b.write(0x2221, 1, true, &mut cart);
    b.write(0x2236, 0, true, &mut cart);
    assert_eq!(b.iram[0], 0);
}

#[test]
fn stream_fetches_charge_the_secondary_bus_at_the_source_speed() {
    let (mut b, mut cart) = fixture();
    b.write(0x225b, 0xc0, false, &mut cart);
    assert_eq!(std::mem::take(&mut b.stream_cycles), 24);
    b.write(0x225b, 0x40, true, &mut cart);
    assert_eq!(std::mem::take(&mut b.stream_cycles), 48);
    b.read(0x230d, true, &cart, 0);
    assert_eq!(b.stream_cycles, 0);
}
