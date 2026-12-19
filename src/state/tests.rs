//! Exercise structural checks with valid checksums, independently of the
//! SDK's policy of stopping a session after a rejected snapshot.
use super::*;
use crate::{Content, Core, Emulator};

fn machine() -> Core {
    let mut rom = vec![0; 0x8000];
    rom[..2].copy_from_slice(&[0x80, 0xfe]); // BRA -2
    rom[0x7fd5] = 0x20;
    rom[0x7ffd] = 0x80;
    Core::load(Content::Bytes(&rom)).unwrap()
}

fn capture(core: &Core) -> Vec<u8> {
    let mut bytes = vec![0; core.state_bytes()];
    core.serialize(&mut bytes).unwrap();
    bytes
}

#[test]
fn checksum_is_not_a_substitute_for_decoding_and_validation() {
    let mut live = machine();
    live.system.run_frame(&mut live.cpu);
    live.system.audio_samples();
    live.system.wram[0] = 0x42;
    live.system.ppu.vram[0] = 0x81;
    let before = capture(&live);
    let mut reject = |bytes: &[u8]| {
        assert!(live.unserialize(bytes).is_err());
        assert!(before == capture(&live));
    };
    for offset in [HEADER - 1, HEADER + Cpu::SIZE - 1, HEADER + Cpu::SIZE + 12] {
        let mut bad = before.clone();
        let (payload, checksum) = bad.split_at_mut(before.len() - DIGEST);
        payload[offset] = 0xff; // noncanonical bool or unknown scheduler tag
        checksum.copy_from_slice(blake3::hash(payload).as_bytes());
        reject(&bad);
    }
    // Each candidate starts at power-on, so any partial installation would
    // change the live registers, absolute clock and the rendered picture.
    let corruptions: &[fn(&mut System)] = &[
        |s| s.clock.absolute = u64::MAX,
        |s| s.clock.v = s.clock.v_max,
        |s| s.clock.next_event = i32::MAX,
        |s| s.clock.cycles = -1,
        |s| s.clock.cycles = 0, // waiting for Render before HDMA initialization
        |s| s.cpu_pc_window = Some(PcWindow::Rom(0x40_0000)),
        |s| s.cpu_mem_speed = 0,
        |s| s.dma.channels[7].mode = 8,
        |s| s.ppu.vma.shift = 64,
        |s| s.ppu.saved_oam_addr = 0x200,
        |s| s.ppu.current_line = 255,
        |s| s.ppu.bg[0].size = 2,
        |s| s.apu.smp.clock = i64::MIN,
        |s| s.apu.bus.dsp_clock = u32::MAX,
    ];
    for corrupt in corruptions {
        let mut bad = machine();
        corrupt(&mut bad.system);
        reject(&capture(&bad));
    }
}

#[test]
fn fixed_width_writes_and_v2_layout() {
    let core = machine();
    let size = core.state_bytes();
    for len in [0, size - 1, size + 1] {
        let mut out = vec![0x5a; len];
        assert!(core.serialize(&mut out).is_err());
        assert!(out.iter().all(|&b| b == 0x5a));
    }
    // V1 could suspend inside the old sound boot overlay. Even a valid
    // checksum cannot make those program counters safe to resume in RAM.
    let mut legacy = core;
    legacy.system.io.irq_h_pos = 0;
    legacy.system.io.irq_v_pos = 0;
    let state = capture(&legacy);
    let mut v1 = state.clone();
    v1[8..10].copy_from_slice(&1u16.to_le_bytes());
    let (body, digest) = v1.split_at_mut(size - DIGEST);
    digest.copy_from_slice(blake3::hash(body).as_bytes());
    // Apart from the version and checksum the power-on layout is unchanged.
    assert_eq!(
        blake3::hash(&v1).to_hex().as_str(),
        "caddd663825653090a481be91a8e542d13b1a4b2cdfa58e93e7ed16f7cf79368"
    );
    let mut restored = machine();
    assert!(restored.unserialize(&v1).is_err());
    assert_eq!(&state[..10], b"RFLXSNES\x02\x00");
    assert_eq!(restored.system.io.irq_h_pos, 0x1ff);
    assert_eq!(restored.system.io.irq_v_pos, 0x1ff);
    restored.unserialize(&state).unwrap();
    assert!(capture(&restored) == state);
}
