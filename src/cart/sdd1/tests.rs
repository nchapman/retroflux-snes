//! Synthetic S-DD1 cartridges. No external ROMs or compressed art.
use crate::{Core, Emulator, System};
use retroflux_sdk::{Content, Load};

fn image(battery: bool) -> Vec<u8> {
    let mut rom = vec![0; if battery { 0x60_0000 } else { 0x40_0000 }];
    rom[0x7fd5..=0x7fd8].copy_from_slice(if battery {
        &[0x32, 0x45, 13, 3]
    } else {
        &[0x32, 0x43, 12, 0]
    });
    rom[0x7ffd] = 0x80;
    rom
}

fn transfer(sys: &mut System, mode: u8, address: u32, count: u16) {
    let [lo, hi, bank, _] = address.to_le_bytes();
    let [len, high] = count.to_le_bytes();
    for (i, byte) in [mode, 0x80, lo, hi, bank, len, high]
        .into_iter()
        .enumerate()
    {
        sys.poke(byte, 0x4300 + i as u32);
    }
    sys.poke(1, 0x420b);
}

#[test]
fn sdd1_mixed_rom_windows_and_latched_page_selection() {
    let mut rom = image(true);
    for (bank, chunk) in rom.chunks_mut(65536).enumerate() {
        chunk[0x1234] = bank as u8;
        chunk[0x9234] = 0x80 | bank as u8;
    }
    let mut sys = Load::content(Content::Bytes(&rom))
        .build::<Core>()
        .unwrap()
        .system;
    assert_eq!(sys.peek(0x009234), 0);
    assert_eq!(sys.peek(0x819234), 0x80);
    assert_eq!(sys.peek(0x631234), 3);
    assert_eq!(sys.peek(0x719234), 0x91);
    assert_eq!(sys.peek(0xf11234), 0x31);
    sys.open_bus = 0x76;
    assert_eq!(sys.peek(0x408000), 0x76);
    assert_eq!(sys.peek(0x206000), 0x76);
    let mut cpu = crate::Cpu::new();
    cpu.set_pc_base(&mut sys, 0xf11234);
    sys.poke(0xfd, 0x804807);
    assert_eq!(sys.cpu_pc_window, sys.pc_window(0xf11234));
    assert_eq!(sys.peek(0x4807), 0xfd);
    assert_eq!(sys.peek(0xf11234), 0x51);
    sys.poke(6, 0x4804); // Unpopulated pages 6/7 mirror pages 4/5.
    assert_eq!(sys.peek(0xc19234), 0xc1);
    assert_eq!(sys.peek(0xd19234), 0x91);
}

#[test]
fn sdd1_snapshot_rearms_dma_without_rewinding_battery() {
    let mut rom = image(true);
    rom[0x50_0000..0x50_0004].copy_from_slice(&[3, 92, 165, 238]);
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    assert_eq!(core.save_ram_bytes(), 8192);
    core.system.poke(5, 0x4804);
    core.system.poke(1, 0x4800);
    core.system.poke(1, 0x4801);
    core.system.poke(0x12, 0xa06000);
    assert_eq!(core.system.peek(0x700000), 0x12);
    let mut state = vec![0; core.state_bytes()];
    core.serialize(&mut state).unwrap();
    core.reset().unwrap();
    assert_eq!(core.system.peek(0x4804), 0);
    assert_eq!(core.system.peek(0x4801), 0);
    core.system.poke(0x67, 0x716000);
    core.unserialize(&state).unwrap();
    assert_eq!(core.system.peek(0xbf6000), 0x67);
    assert_eq!(core.system.peek(0xc00000), 3);
    transfer(&mut core.system, 8, 0xc00000, 1);
    assert_eq!(core.system.wram[0], 0x4a);
    assert_eq!(core.system.peek(0x4801), 0);
    assert_eq!(core.system.peek(0x4800), 1);
    assert_eq!(core.system.peek(0x4302), 1);
    transfer(&mut core.system, 8, 0xc00000, 3);
    assert_eq!(&core.system.wram[1..4], &[3; 3]);
    core.system.poke(1, 0x4801);
    transfer(&mut core.system, 0, 0xc00000, 2);
    assert_eq!(&core.system.wram[4..6], &[3, 92]);
    assert_eq!(core.system.peek(0x4801), 0);
}

#[test]
fn sdd1_all_plane_and_history_modes_on_dense_and_sparse_streams() {
    // Digest the WRAM produced by the same sixteen 1 KiB DMAs in the pinned
    // libretro oracle. Sparse input exercises adaptation to long runs.
    for (sparse, expected) in [
        (
            false,
            "0efaebbbb639783bfc8a59f9ee71c5c1e9426601bca84f510328f3f44c28b87c",
        ),
        (
            true,
            "2620a689b5abac30d0bc03bec68b2277edbc6a8c20b2e3e2957c7a55c2a5eac8",
        ),
    ] {
        let mut rom = image(false);
        for (mode, block) in rom[0x20_0000..0x21_0000].chunks_mut(4096).enumerate() {
            for (i, byte) in block.iter_mut().enumerate() {
                *byte = if sparse {
                    u8::from(i % 7 == 1) << (i % 8)
                } else {
                    (i * 73 + 19) as u8
                };
            }
            block[0] = (mode as u8) << 4 | 3;
        }
        let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
        assert_eq!(core.save_ram_bytes(), 0);
        let sys = &mut core.system;
        sys.poke(1, 0x4800);
        for mode in 0..16 {
            sys.poke(1, 0x4801);
            transfer(sys, 8, 0xe00000 + mode * 4096, 1024);
        }
        assert_eq!(blake3::hash(&sys.wram[..16384]).to_hex().as_str(), expected);
    }
}

#[test]
fn sdd1_zero_count_outputs_a_full_bank_even_at_the_end_of_rom() {
    let mut rom = image(false);
    // Packed mode, no misses. The unused backing beyond the image is zero,
    // not a wrap to the beginning of the cartridge or the CPU bank.
    rom[..256].fill(0xff);
    rom[0x3f_0000..0x3f_0100].fill(0xff);
    rom[0x3f_ffff] = 0xc0;
    let mut sys = Load::content(Content::Bytes(&rom))
        .build::<Core>()
        .unwrap()
        .system;
    let untouched = sys.wram[0x10000];
    sys.poke(1, 0x4800);
    sys.poke(1, 0x4801);
    transfer(&mut sys, 8, 0xff_ffff, 0);
    assert!(sys.wram[..0x10000].iter().all(|&byte| byte == 0));
    assert_eq!(sys.wram[0x10000], untouched);
    assert_eq!(sys.dma.channels[0].a_address, 0xffff);
    assert_eq!(sys.dma.channels[0].count, 0);
}
