use super::*;
use crate::state::Field;
use retroflux_state::{Reader, Writer};

fn send(dsp: &mut Dsp4, packet: &[i16]) {
    for byte in packet.iter().flat_map(|word| word.to_le_bytes()) {
        dsp.write(byte);
    }
    assert!(dsp.valid());
}

fn expect(dsp: &mut Dsp4, words: &[i16]) {
    for &word in words {
        assert_eq!(i16::from_le_bytes([dsp.read(), dsp.read()]), word);
    }
    assert_eq!(dsp.read(), 0xff);
}

fn restore(dsp: &mut Dsp4) {
    let mut bytes = vec![0; Dsp4::SIZE];
    dsp.save(&mut Writer::new(&mut bytes)).unwrap();
    *dsp = Dsp4::default();
    dsp.load(&mut Reader::new(&bytes)).unwrap();
    assert!(dsp.valid());
}

#[test]
fn half_words_unread_bytes_and_signed_packed_offsets() {
    let mut d = Dsp4::default();
    send(&mut d, &[0x1234, 0, i16::MIN]);
    d.write(0);
    restore(&mut d);
    d.write(128);
    d.write(0); // Discard the low byte of the signed 31-bit product.
    assert_eq!(d.read(), 0);
    restore(&mut d);
    expect(&mut d, &[-16384]);
    send(&mut d, &[10, 0, 0x1f28, 0]);
    expect(&mut d, &[-48, 48, -384, 96]);
    send(&mut d, &[17, 49, 97, -48, -96]);
    expect(&mut d, &[0xef21u16 as i16]);
}

#[test]
fn road_scales_points_interpolates_scroll_and_steps_world_velocity() {
    let mut d = Dsp4::default();
    send(
        &mut d,
        &[
            1, 0, 4, 4, 0, 30, 20, 0, 12, 100, 200, 0, 0, 0, 0, 1, 16384, 0, 0, 0, 0, 256, 1,
        ],
    );
    expect(&mut d, &[12, 6, 4, 2, 2, 200, 11, 112, 196, 12, 109]);
    send(&mut d, &[8192, 0, 0, 0]);
    expect(&mut d, &[14, 3, 4, 1, 1, 192, 12, 106]);
    send(&mut d, &[i16::MIN, 0, 5, -6]);
    expect(&mut d, &[-30, -1]);
}

#[test]
fn lit_branch_defers_raster_until_four_colors_have_been_scaled() {
    let mut d = Dsp4::default();
    send(
        &mut d,
        &[
            16, 0, 0, 5, 5, 1, 2, 5, 0, 10, 40, 100, 0, 16384, 5, -2, 8, 2, 0,
        ],
    );
    expect(&mut d, &[9, 4, 1]);
    for _ in 0..3 {
        send(&mut d, &[16384, 0x7fff]);
        expect(&mut d, &[0x3def]);
    }
    restore(&mut d);
    send(&mut d, &[16384, 0x4000]);
    expect(&mut d, &[0x2000, 100, -3, 50]);
    send(&mut d, &[i16::MIN]);
}

#[test]
fn polygon_clips_both_edges_and_terminates_with_zero() {
    let mut d = Dsp4::default();
    let mut packet = [0; 46];
    packet[0] = 8;
    packet[1..5].fill(100);
    packet[17..19].copy_from_slice(&[10, 80]);
    packet[21] = 500;
    packet[37..].copy_from_slice(&[16384, 0, 6, 0, 4, -20, 30, 0, 0]);
    send(&mut d, &packet);
    expect(&mut d, &[0x6400]);
    send(&mut d, &[16384, 4, 4, 0, 4, 0, 0, 0, 0]);
    expect(&mut d, &[2, 500, 0x4e08, 496, 0x4c06, 0]);
    send(&mut d, &[i16::MIN]);
    expect(&mut d, &[0]);
}

#[test]
fn projected_sprites_emit_clip_tiles_and_packed_oam() {
    let mut d = Dsp4::default();
    send(
        &mut d,
        &[
            3, 5, 9, 100, 50, 0, 0, 255, 0, 220, 30, 16384, 0, 0, 20, -4, 3, 0x2001, 0, 0,
        ],
    );
    expect(&mut d, &[1, 0x506e, 0xee, 1, 0x4e6e, 0x2004, 0]);
    send(&mut d, &[i16::MIN, 11, -1, 12, 0x345]);
    expect(&mut d, &[1, 0xcff, 0x345]);
    restore(&mut d);
    send(&mut d, &[6]);
    let mut oam = [0; 16];
    oam[0] = 0x1a;
    expect(&mut d, &oam);
    send(&mut d, &[5, 6]);
    expect(&mut d, &[0; 16]);
}

#[test]
fn multiplayer_uses_short_envelope_and_separate_row_budget() {
    let mut d = Dsp4::default();
    send(
        &mut d,
        &[
            13, 0, 4, 4, 0, 30, 20, 0, 12, 100, 200, 0, 0, 0, 0, 1, 16384, 0, -256, 0, 256, 1,
        ],
    );
    expect(&mut d, &[11, 5, 4, 2, 2, 200, 11, 112, 196, 12, 109]);
    send(&mut d, &[i16::MIN, 14, 5]);
    for _ in 0..16 {
        send(&mut d, &[11, 12, 3, 7]);
        expect(&mut d, &[1, 0x030c, 7]);
    }
    // Clearing the packed high bits does not replenish the row budget.
    send(&mut d, &[5, 11, 12, 3, 7]);
    expect(&mut d, &[0]);
    send(&mut d, &[11, 12, 8, 7]);
    expect(&mut d, &[1, 0x080c, 7]);
}

#[test]
fn lit_track_skips_colors_for_hidden_lines_and_waits_for_new_depth_after_fork() {
    let mut d = Dsp4::default();
    let mut road = [0; 24];
    road[0] = 15;
    road[3] = 4;
    road[4] = 2;
    road[17] = 16384;
    send(&mut d, &road);
    expect(&mut d, &[0, 0, 4, 2, 0]);
    send(&mut d, &[-32767, 16384, 8, 2]);
    restore(&mut d);
    send(&mut d, &[8192, 0, 0, 0]);
    expect(&mut d, &[0, 0, 4, 1, 1]);
    for _ in 0..3 {
        send(&mut d, &[0, 0x7fff]);
        expect(&mut d, &[0]);
    }
    send(&mut d, &[0, 0]);
    expect(&mut d, &[0, 0, 0, 4]);
}

#[test]
fn branch_clips_to_top_and_suppresses_overdraw() {
    let mut d = Dsp4::default();
    send(
        &mut d,
        &[
            7, 0, 5, 5, 4, 2, 5, 0, 10, 40, 100, 0, 16384, 5, -4, 8, 2, 0,
        ],
    );
    expect(&mut d, &[9, 3, 1, 100, -3, 50]);
    send(&mut d, &[8192, 5, 0, 6, 4, 1]);
    expect(&mut d, &[7, 5, 0]);
    send(&mut d, &[i16::MIN]);
}

#[test]
fn oversized_raster_wraps_storage_without_shortening_the_reply() {
    let mut d = Dsp4::default();
    let mut road = [0; 23];
    road[0] = 1;
    road[2] = 170;
    road[3] = 170;
    road[10] = 600;
    road[16] = 16384;
    send(&mut d, &road);
    // 10 header bytes + 85 six-byte rows. The last eight bytes overwrite
    // the first eight, but all 520 bytes must be consumed before new input.
    let bytes: Vec<_> = (0..520).map(|_| d.read()).collect();
    assert_eq!(&bytes[..8], &bytes[512..]);
    assert_eq!(&bytes[8..12], &[85, 0, 88, 2]);
    assert_eq!(&bytes[514..516], &264_u16.to_le_bytes());
    assert_eq!(d.read(), 0xff);
    send(&mut d, &[i16::MIN, 0, 9, 7]);
    expect(&mut d, &[63, 0]);
}
