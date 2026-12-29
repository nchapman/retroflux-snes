use super::*;

fn run(code: &[u8]) -> Gsu {
    let mut gsu = Gsu::default();
    let mut ram = vec![0; 0x20000];
    gsu.write(0x303a, 0x18, code, &mut ram);
    gsu.write(0x301f, 0x80, code, &mut ram);
    assert_eq!(gsu.status & GO, 0);
    gsu
}

#[test]
fn signed_branches_execute_the_delay_slot_on_both_paths() {
    // $7fff + 1 sets S and V: BGE skips INC R2, BLT falls through.
    let mut code = [0xf0, 0xff, 0x7f, 0x3e, 0x51, 6, 2, 0xd1, 0xd2, 0];
    let gsu = run(&code);
    assert_eq!(&gsu.r[..3], &[0x8000, 1, 0]);
    code[5] = 7;
    assert_eq!(&run(&code).r[..3], &[0x8000, 1, 1]);
}

#[test]
fn register_prefixes_arithmetic_and_signed_products() {
    let gsu = run(&[
        0xa0, 0xfe, 0xa1, 3, // IBT R0,#-2; IBT R1,#3
        0x12, 0x81, // TO R2; MULT R1
        0x13, 0x3d, 0x81, // TO R3; UMULT R1
        0xf6, 0, 0x40, 0x15, 0x3d, 0x9f, // IWT R6,#$4000; TO R5; LMULT
        0x27, 0xb2, // MOVES R7,R2
        0x23, 0x18, // MOVE R8,R3
        0x3f, 0x61, // CMP R1 (no writeback)
        0,
    ]);
    assert_eq!(
        &gsu.r[..9],
        &[0xfffe, 3, 0xfffa, 762, 0x8000, 0xffff, 0x4000, 0xfffa, 762]
    );
    assert_eq!(gsu.status, IRQ | SIGN | CARRY);
    let gsu = run(&[0xa0, 0xff, 0x3e, 0x51, 0x3f, 0x51, 0]); // ADD #1; ADC #1
    assert_eq!(gsu.r[0], 2);
    assert_eq!(gsu.status, IRQ);
}

#[test]
fn buffered_rom_reads_advance_on_r14_writes_and_long_jumps_change_banks() {
    let mut rom = vec![0; 0x20000];
    let program = [
        0xa0, 0x41, 0x3f, 0xdf, // ROMB $41
        0xfe, 0x40, 0, 0xef, 0xde, 0x3d, 0xef, // GETB, INC R14, GETBH
        0xf8, 0x41, 0, 0xf9, 0x80, 0, // R8 = bank, R9 = target
        0xb9, 0x3d, 0x98, 0xd1, // LJMP R8, increment R1 in delay slot
    ];
    rom[..program.len()].copy_from_slice(&program);
    rom[0x10040..0x10042].copy_from_slice(&[0x55, 0xaa]);
    rom[0x10080..0x10082].copy_from_slice(&[0xd1, 0]);
    let gsu = run(&rom);
    assert_eq!(&gsu.r[..2], &[0xaa55, 2]);
    assert_eq!(gsu.ports[PBR], 0x41);
    assert_eq!(gsu.ports[CBR], 0x80);
}

#[test]
fn ram_bank_word_byte_and_store_back_accesses() {
    let mut gsu = Gsu::default();
    let mut ram = vec![0; 0x20000];
    let rom = [
        0xa0, 1, 0x3e, 0xdf, // RAMB 1
        0xf0, 0xef, 0xbe, 0x3e, 0xa0, 0x40, // SMS ($80),R0
        0x3d, 0xf1, 0x81, 0, // LM R1,($81) reads reversed word
        0xa0, 0x33, 0x90, // SBK writes reversed at same address
        0xf2, 0x80, 0, 0x3d, 0x32, // STB (R2)
        0x3d, 0xa3, 0x40, // LMS R3,($80)
        0,
    ];
    gsu.write(0x303a, 0x18, &rom, &mut ram);
    gsu.write(0x301f, 0x80, &rom, &mut ram);
    assert_eq!(gsu.r[1], 0xefbe);
    assert_eq!(gsu.r[3], 0x3333);
    assert_eq!(&ram[0x10080..0x10082], &[0x33, 0x33]);
    assert_eq!(&ram[0x80..0x82], &[0, 0]);
}

#[test]
fn pixels_round_trip_in_column_and_object_tiles() {
    for (mode, options, planes, tile) in [
        (0, 0, 2, 17),
        (5, 0, 4, 21),
        (0x23, 0, 8, 25),
        (1, 16, 4, 17),
    ] {
        let mut gsu = Gsu::default();
        let mut ram = vec![0; 0x20000];
        let rom = [
            0xa0, options, 0x3d, 0x4e, // CMODE
            0xa0, 0xa5, 0x4e, // COLOR
            0xa1, 9, 0xa2, 10, 0x4c, // PLOT (9,10)
            0xe1, 0x13, 0x3d, 0x4c, // DEC R1; TO R3; RPIX
            0xa0, 0, 0x4e, 0x4c, // transparent PLOT leaves pixel intact
            0,
        ];
        gsu.write(0x3038, 2, &rom, &mut ram);
        gsu.write(0x303a, 0x18 | mode, &rom, &mut ram);
        gsu.write(0x301f, 0x80, &rom, &mut ram);
        assert_eq!(gsu.r[1], 10);
        assert_eq!(gsu.r[3], 0xa5 & ((1 << planes) - 1));
        let row = 2048 + tile * planes * 8 + 4;
        assert_eq!(ram[row], 0x40);
        assert_eq!(ram[row + 1], 0);
        if planes == 8 {
            assert_eq!(ram[row + 49], 0x40);
        }
    }
}

#[test]
fn line_budget_responds_to_clock_and_multiplier_and_grants() {
    for (clock, config, pc) in [(0, 0, 318), (0, 0x20, 476), (1, 0x20, 953)] {
        let rom = vec![0x80; 0x8000]; // MULT R0
        let mut ram = vec![0; 0x20000];
        let mut gsu = Gsu::default();
        gsu.write(0x3039, clock, &rom, &mut ram);
        gsu.write(0x3037, config, &rom, &mut ram);
        gsu.write(0x3030, 0x20, &rom, &mut ram);
        gsu.end_scanline(&rom, &mut ram);
        assert_eq!(gsu.r[15], 0);
        gsu.write(0x303a, 0x10, &rom, &mut ram);
        gsu.end_scanline(&rom, &mut ram);
        assert_eq!(gsu.r[15], pc);
        gsu.write(0x3030, 0, &rom, &mut ram);
        gsu.end_scanline(&rom, &mut ram);
        assert_eq!(gsu.r[15], pc);
    }
}

#[test]
fn board_maps_half_and_full_rom_banks_and_two_distinct_ram_banks() {
    use crate::{cart::Cartridge, system::System};
    let mut rom = vec![0; 0x20000];
    rom[0x7fd5..0x7fdb].copy_from_slice(&[0x30, 0x1a, 7, 0, 1, 0x33]);
    rom[0x7fbd] = 6;
    rom[0x7ffd] = 0x80;
    rom[0x8000] = 0xa1;
    rom[0x10000] = 0xb2;
    let mut sys = System::new(Cartridge::load(&rom).unwrap());
    assert_eq!(sys.cart.battery_bytes(), 0x10000);
    assert_eq!(sys.peek(0x018000), 0xa1);
    assert_eq!(sys.peek(0xc08000), 0xa1);
    assert_eq!(sys.peek(0x410000), 0xb2);
    assert_eq!(sys.peek(0x828000), 0xb2);
    sys.poke(0x44, 0xbf6000);
    sys.poke(0x88, 0xf10000);
    assert_eq!(sys.peek(0xf00000), 0x44);
    assert_eq!(sys.peek(0x710000), 0x88);
    // The Super FX map wires these as direct bus windows for code and DMA.
    let full = sys.pc_window(0xf10000).unwrap();
    let small = sys.pc_window(0x806000).unwrap();
    assert_eq!(sys.window_read(full, 0), 0x88);
    assert_eq!(sys.window_read(small, 0x6000), 0x44);
    sys.open_bus = 0xaa;
    assert_eq!(sys.peek(0x608000), 0xaa);
    assert_eq!(sys.peek(0x720000), 0xaa);
    sys.poke(0x77, 0x3f32ff);
    assert_eq!(sys.peek(0x8032ff), 0x77);
}

#[test]
fn cache_fetches_whole_lines_and_accepts_host_uploads() {
    let mut gsu = Gsu::default();
    let mut ram = vec![0; 0x20000];
    let mut rom = vec![0; 0x8000];
    rom[..3].copy_from_slice(&[2, 1, 0]); // CACHE; NOP; STOP
    rom[15] = 0xa5;
    gsu.write(0x303a, 0x18, &rom, &mut ram);
    gsu.write(0x301f, 0x80, &rom, &mut ram);
    assert_eq!(gsu.read(0x310f), 0xa5);
    gsu.end_scanline(&rom, &mut ram);
    // A completed line upload takes precedence over the backing ROM.
    gsu.write(0x3110, 0xd4, &rom, &mut ram); // INC R4
    gsu.write(0x311f, 0, &rom, &mut ram);
    gsu.write(0x301e, 0x10, &rom, &mut ram);
    gsu.write(0x301f, 0x80, &rom, &mut ram);
    assert_eq!(gsu.r[4], 1);
}
