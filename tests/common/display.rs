//! Original battery LoROM for live geometry and reset tests.

/// SRAM[0] selects SETINI. SRAM[1] counts boots, including soft resets.
/// BG1 shows alternating red and black main dots over a black subscreen.
pub fn cartridge() -> Vec<u8> {
    let mut code = vec![
        0xaf, 1, 0, 0x70, 0x1a, 0x8f, 1, 0, 0x70, // increment boot count
    ];
    let mut write = |port, value| code.extend([0xa9, value, 0x8d, port, 0x21]);
    write(0x00, 0x80); // forced blank
    write(0x07, 4); // BG1 map away from tile zero
    write(0x16, 0);
    write(0x17, 0);
    for _ in 0..8 {
        write(0x18, 0xaa);
    }
    write(0x21, 0);
    for byte in [0, 0, 15, 0] {
        write(0x22, byte);
    }
    write(0x2c, 1); // BG1 on main only
    write(0x00, 15);
    code.extend([
        0xaf, 0, 0, 0x70, // read mode from SRAM
        0x8d, 0x33, 0x21, // STA SETINI
        0x80, 0xf7, // loop
    ]);
    let mut rom = vec![0; 0x8000];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x20, 2, 5, 3]);
    rom[0x7fde..0x7fe0].fill(0xff);
    rom[0x7ffd] = 0x80;
    rom
}
