//! Original LoROM probe shared by the native and C ABI tests.

/// Upload a noise voice to the SPC700, then count VBlanks in cartridge RAM.
/// The count drives the backdrop, a VRAM stream and a WRAM observation.
pub fn counter(battery: bool) -> Vec<u8> {
    let mut sound = Vec::new();
    for (reg, value) in [
        (0x6d, 0x40), // echo buffer at $4000
        (0x7d, 1),    // 512 stereo frames
        (0x0f, 72),   // delayed FIR tap
        (0x0d, 45),   // echo feedback
        (0x2c, 60),
        (0x3c, 58),
        (0x4d, 1),    // voice 0 feeds the echo buffer
        (0x6c, 0x1f), // noise clock at full rate, enable echo writes
        (0x0c, 100),
        (0x1c, 96), // master volumes
        (0x00, 110),
        (0x01, 90), // voice 0 volumes
        (0x07, 0x7f),
        (0x3d, 1),
        (0x4c, 1), // direct gain, noise, key on
    ] {
        sound.extend([0x8f, reg, 0xf2, 0x8f, value, 0xf3]);
    }
    sound.extend([
        0x8f, 7, 0xfa, 0x8f, 1, 0xf1, // enable timer 0
        0xe4, 0xfd, 0xc4, 0xf5, 0x2f, 0xfa, // publish and clear its output in a loop
    ]);

    let mut code = vec![
        0xad, 0x40, 0x21, 0xc9, 0xaa, 0xd0, 0xf9, // wait for boot ready
        0x9c, 0x42, 0x21, 0xa9, 2, 0x8d, 0x43, 0x21, // upload to $0200
        0x8d, 0x41, 0x21, 0xa9, 0xcc, 0x8d, 0x40, 0x21, 0xcd, 0x40, 0x21, 0xd0,
        0xfb, // wait for echo
    ];
    for (index, byte) in sound.iter().enumerate() {
        code.extend([
            0xa9,
            *byte,
            0x8d,
            0x41,
            0x21,
            0xa9,
            index as u8,
            0x8d,
            0x40,
            0x21,
        ]);
        code.extend([0xcd, 0x40, 0x21, 0xd0, 0xfb]);
    }
    code.extend([
        0x9c,
        0x41,
        0x21,
        0xa9,
        sound.len() as u8 + 1,
        0x8d,
        0x40,
        0x21, // execute
        0xa9,
        12,
        0x8d,
        0x33,
        0x21, // pseudo-hires and overscan
        0xa9,
        15,
        0x8d,
        0,
        0x21, // unblank
    ]);
    let start = code.len();
    code.extend([
        0xad, 0x12, 0x42, 0x10, 0xfb, // wait for VBlank
        0xaf, 0, 0, 0x70, 0x1a, 0x8f, 0, 0, 0x70, // increment SRAM
        0x85, 0, 0x8d, 0x18, 0x21, // WRAM, VRAM
        0x9c, 0x21, 0x21, 0x8d, 0x22, 0x21, 0x9c, 0x22, 0x21, // backdrop
        0xad, 0x16, 0x40, 0x85, 1, 0xad, 0x17, 0x40, 0x85, 2, // shift both pads
        0xad, 0x12, 0x42, 0x30, 0xfb, // wait for visible field
    ]);
    code.extend([0x80, start.wrapping_sub(code.len() + 2) as u8]);
    let mut rom = vec![0; 0x8000];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7fc0..0x7fd5].fill(b' ');
    rom[0x7fd5..0x7fd9].copy_from_slice(&[0x20, if battery { 2 } else { 1 }, 5, 3]);
    rom[0x7fde..0x7fe0].fill(0xff);
    rom[0x7ffd] = 0x80;
    rom
}
