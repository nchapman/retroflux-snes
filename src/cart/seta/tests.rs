use crate::{cart::Cartridge, system::System};

fn system() -> System {
    let mut rom = vec![0; 0x8000];
    rom[0x7fd5..=0x7fd7].copy_from_slice(&[0x30, 0xf6, 10]);
    rom[0x7ffd] = 0x80;
    let mut s = System::new(Cartridge::load(&rom).unwrap());
    s.poke(0, 0x60_0000);
    s
}

fn command(s: &mut System, op: u8, args: &[i16]) {
    for (i, value) in args.iter().enumerate() {
        s.write_word(
            *value as u16,
            0x68_0000 + 2 * i as u32,
            crate::bus::Wrap::Bank,
        );
    }
    s.poke(op, 0x68_0020);
    s.poke(0xff, 0x68_0021);
}

fn word(s: &System, at: usize) -> u16 {
    u16::from_le_bytes(s.cart.sram()[at..at + 2].try_into().unwrap())
}

#[test]
fn zero_vector_uses_the_horizontal_quadrant() {
    let mut s = system();
    command(&mut s, 1, &[0, 0]);
    assert_eq!([word(&s, 0), word(&s, 2)], [0, 0]);
    assert_eq!(word(&s, 4), 0x4000);
    assert_eq!(word(&s, 16), 0xc000);
}

#[test]
fn geometry_and_raster_outputs_share_the_save_window() {
    let s = &mut system();
    command(s, 1, &[-80, 80]);
    assert_eq!(word(s, 0), 20);
    assert_eq!(word(s, 2), 20);
    assert_eq!(word(s, 4), 0xc000);
    assert_eq!(word(s, 6), 80);
    assert_eq!(word(s, 16), 0x6000);
    command(s, 3, &[7, -5, -6]);
    assert_eq!(word(s, 16) as i16, -84);
    assert_eq!(word(s, 18), 0xffff);
    assert_eq!(word(s, 20), 60);
    command(s, 4, &[-7, 7]);
    assert_eq!(word(s, 16), 9);
    command(s, 4, &[i16::MIN, i16::MIN]);
    assert_eq!(word(s, 16), 46340);
    command(s, 6, &[i16::MIN, i16::MIN]);
    assert_eq!(word(s, 18), 0x8000);
    command(s, 7, &[0x40ab]);
    assert_eq!(word(s, 0), 64);
    assert_eq!(word(s, 0xf0), 0);
    assert_eq!(word(s, 0x250), 895);
    assert_eq!(word(s, 0x3b0), !895);
    assert_eq!(word(s, 0x50e), !42);
    command(s, 8, &[100, 200, 0x4000]);
    assert_eq!(word(s, 16), 199);
    assert_eq!(word(s, 18) as i16, -99);
}

#[test]
fn stable_ranking_and_target_arrival() {
    let s = &mut system();
    s.poke(3, 0x68_0024);
    s.cart.sram_mut()[0x40..0x46].copy_from_slice(&[3, 0, 1, 128, 1, 128]);
    s.cart.sram_mut()[0x80..0x86].copy_from_slice(&[5, 0, 6, 0, 7, 0]);
    command(s, 2, &[]);
    assert_eq!(&s.cart.sram()[0x80..0x86], &[6, 0, 7, 0, 5, 0]);
    s.poke(0xc0, 0x68_00cd);
    s.poke(1, 0x68_00d7);
    s.poke(4, 0x68_00d9);
    s.poke(9, 0x68_00de);
    s.poke(0x81, 0x68_00e1);
    command(s, 5, &[]);
    assert_eq!(word(s, 0xc0), 9);
    assert_eq!(word(s, 0xc2), 256);
    assert_eq!(word(s, 0xc4), 2048);
    assert_eq!(word(s, 0xd2), 0xffff);
    assert_eq!(word(s, 0xd4), 256);
    assert_eq!(word(s, 0xdc), 8);
}

#[test]
fn steering_wraps_and_brakes_without_reversing() {
    let s = &mut system();
    // A negative horizontal delta gives a target heading of zero.
    s.cart.sram_mut()[0xc2..0xc4].copy_from_slice(&(-200i16).to_le_bytes());
    s.poke(0xff, 0x68_00cd);
    s.poke(8, 0x68_00d5);
    s.poke(10, 0x68_00d9);
    command(s, 5, &[]);
    assert_eq!(word(s, 0xcc), 0x0180);
    assert_eq!(word(s, 0xd4), 0x800);
    assert_eq!(word(s, 0xdc), 0);
    s.cart.sram_mut()[0xc4..0xcc].fill(0);
    s.cart.sram_mut()[0xcc..0xce].copy_from_slice(&0x4000u16.to_le_bytes());
    s.poke(1, 0x68_00d5);
    command(s, 5, &[]);
    assert_eq!(word(s, 0xcc), 0x3d80);
    assert_eq!(word(s, 0xd4), 0);
    assert_eq!(word(s, 0xc8), 0);
}
