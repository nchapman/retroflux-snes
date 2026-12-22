use super::*;

fn active_dsp() -> (Dsp, Box<[u8; 0x10000]>) {
    let mut grouped = Dsp::new();
    let mut ram = Box::new([0; 0x10000]);
    // Loop the same BRR block at different pitches. Include pitch modulation,
    // noise, ADSR and direct gain, and let echo write back to shared RAM.
    ram[..4].copy_from_slice(&[0, 1, 0, 1]);
    ram[0x100..0x109].copy_from_slice(&[0xbf, 0x71, 0xf8, 0x24, 0xc5, 0x37, 0x61, 0x8d, 0xaa]);
    for voice in 0..8 {
        let base = voice * 16;
        grouped.write(base, 93);
        grouped.write(base + 1, 0xb5);
        grouped.write(base + 3, 9 + voice * 4);
        grouped.write(base + 5, if voice & 1 == 0 { 0x8f } else { 0 });
        grouped.write(base + 7, 0x66);
    }
    for (reg, data) in [
        (R_FLG, 31),
        (R_PMON, 0x52),
        (R_NON, 0x04),
        (R_EON, 0xff),
        (R_ESA, 0xf0),
        (R_EDL, 1),
        (R_FIR, 0x3f),
        (R_MVOLL, 0x77),
        (R_KON, 0xff),
    ] {
        grouped.write(reg as u8, data);
    }
    (grouped, ram)
}

#[test]
fn full_batches_keep_oldest_pairs_and_drain_even_on_error() {
    let mut dsp = Dsp::new();
    dsp.regs[R_FLG] = 0;
    dsp.regs[R_MVOLL + 0x10] = 0x80; // invert right channel
    for _ in 0..2 {
        for i in 1..=2049 {
            dsp.t_main_out = [i, i];
            dsp.echo_27();
        }
        let result = dsp.drain_samples(|pairs| {
            assert_eq!(pairs.len(), 2048);
            for (i, &pair) in (1..).zip(pairs) {
                assert_eq!(pair, [i, -i]);
            }
            Err::<(), _>("short write")
        });
        assert_eq!(result, Err("short write"));
        dsp.drain_samples(|pairs| assert!(pairs.is_empty()));
    }
}

#[test]
fn active_pipeline_round_trips_at_every_phase_and_rejects_bad_indices() {
    use crate::state::Field;
    use retroflux_state::{Reader, Writer};

    let (mut dsp, mut ram) = active_dsp();
    dsp.run(32 * 80, &mut ram);
    let mut bytes = vec![0; Dsp::SIZE];
    for phase in 0..32 {
        dsp.drain_samples(|_| ()); // the host already received the preceding batch
        assert_eq!(dsp.phase, phase);
        dsp.save(&mut Writer::new(&mut bytes)).unwrap();
        let mut restored = Dsp::new();
        restored.load(&mut Reader::new(&bytes)).unwrap();
        assert!(restored.valid());
        assert_eq!(dsp, restored);
        dsp.run(1, &mut ram);
    }
    let mut bad = dsp.clone();
    bad.phase = 32;
    assert!(!bad.valid());
    bad = dsp.clone();
    bad.echo_hist_pos = 8;
    assert!(!bad.valid());
    dsp.voices[7].buf_pos = 11;
    assert!(!dsp.valid());
}

#[test]
fn grouped_clocks_match_single_steps_at_every_sync_phase() {
    let (mut grouped, mut ram) = active_dsp();
    let mut stepped = grouped.clone();
    let mut other_ram = ram.clone();
    for clocks in [0, 1, 7, 8, 9, 31, 32, 33, 64, 65] {
        for phase in 0..32 {
            // Offset the next start by a clock even for aligned run lengths.
            let advance = (phase + 32 - grouped.phase) & 31;
            for count in [u32::from(advance), clocks] {
                grouped.run(count, &mut ram);
                for _ in 0..count {
                    stepped.run(1, &mut other_ram);
                }
                assert_eq!(grouped, stepped, "phase {phase}, {count} clocks");
                assert!(ram == other_ram, "phase {phase}, {count} clocks");
            }
            grouped.write(R_KOFF as u8, phase);
            stepped.write(R_KOFF as u8, phase);
        }
    }
    assert!(grouped.out.iter().any(|&pair| pair != [0, 0]));
    assert!(ram[0xf000..].iter().any(|&s| s != 0));
}

#[test]
fn brr_saturates_before_doubling_and_wrapping_to_signed_pcm() {
    let ram = [0; 0x10000];
    for (previous, first_byte, expected) in [(30000, 0x70, -2), (-30000, 0x80, 0)] {
        let mut dsp = Dsp::new();
        dsp.t_brr_header = 0xc8; // Shift 12, filter 2 pushes the first sample past the limit.
        dsp.t_brr_byte = first_byte;
        dsp.voices[0].buf[BRR_BUF_SIZE - 1] = previous;
        dsp.decode_brr(0, &ram);
        assert_eq!(dsp.voices[0].buf[0], expected);
    }
}

#[test]
fn echo_wraps_feedback_before_summing_then_saturates_and_clears_the_low_bit() {
    let mut dsp = Dsp::new();
    dsp.regs[R_EFB] = 0x80; // Negating -32768 wraps back to -32768.
    dsp.t_echo_in = [-32768, -2];
    dsp.t_echo_out = [-1, 32767];
    dsp.echo_26();
    assert_eq!(dsp.t_echo_out, [-32768, 32766]);
}

#[test]
fn brr_filters_preserve_history_across_ring_and_ram_wrap() {
    let mut dsp = Dsp::new();
    let mut ram = [0; 0x10000];
    dsp.voices[0].brr_addr = 0xfffe;
    dsp.t_brr_byte = 0x17;
    ram[0] = 0xf8;
    // Four signed nibbles, all predictors, then out-of-range shifts.
    for (header, expected) in [
        (0xc0, [4096, 28672, -4096, -32768]),
        (0xc4, [-26624, 3712, -616, 32190]),
        (0xc8, [-2, -1512, -6980, 20878]),
        (0xcc, [-18256, -21096, -27172, 1082]),
        (0xd0, [0, 0, -4096, -4096]),
        (0xf8, [-3968, -3724, -7476, -14858]),
    ] {
        dsp.t_brr_header = header;
        let pos = dsp.voices[0].buf_pos;
        dsp.decode_brr(0, &ram);
        let buf = &dsp.voices[0].buf;
        assert_eq!(buf[pos..pos + 4], expected);
        assert_eq!(buf[..BRR_BUF_SIZE], buf[BRR_BUF_SIZE..]);
    }
    assert_eq!(dsp.voices[0].buf_pos, 0);
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_voice_pipeline_across_partial_samples() {
    let (mut dsp, mut ram) = active_dsp();
    crate::profile::reset();
    dsp.run(5, &mut ram);
    dsp.run(32 * 80 - 5, &mut ram);
    let counts = crate::profile::take();
    assert_eq!(counts["dsp.samples"], 80);
    assert_eq!(counts["dsp.voice_steps"], 8 * 80);
    assert!((1..8 * 80).contains(&counts["dsp.interpolations"]));
    assert!(counts["dsp.brr_decodes"] > 0);
    assert_eq!(
        counts["dist.dsp.voice_path.gaussian"],
        counts["dsp.interpolations"]
    );
    assert_eq!(
        counts["dist.dsp.voice_path.zero_env"]
            + counts["dist.dsp.voice_path.noise"]
            + counts["dist.dsp.voice_path.gaussian"],
        counts["dsp.voice_steps"]
    );
    assert_eq!(
        counts["dist.dsp.voice_output.silent"] + counts["dist.dsp.voice_output.nonzero"],
        counts["dsp.voice_steps"]
    );
    assert_eq!(
        counts["dist.dsp.echo_input.silent"] + counts["dist.dsp.echo_input.signal"],
        counts["dsp.samples"]
    );
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_run_lengths_before_grouping() {
    let mut dsp = Dsp::new();
    let mut ram = [0; 0x10000];
    crate::profile::reset();
    for clocks in [0, 1, 3, 4, 8, 31, 32, 33, 64, 128] {
        dsp.run(clocks, &mut ram);
    }
    let counts = crate::profile::take_summary();
    assert_eq!(counts["dist.dsp.sync_clocks.zero"], 1);
    assert_eq!(counts["dist.dsp.sync_clocks.1-3"], 2);
    assert_eq!(counts["dist.dsp.sync_clocks.4-31"], 3);
    assert_eq!(counts["dist.dsp.sync_clocks.32plus"], 4);
}

#[cfg(feature = "profile")]
#[test]
fn profile_distinguishes_voice_path_from_scaled_output() {
    let mut dsp = Dsp::new();
    dsp.t_non = 0b111;
    dsp.noise = 32;
    dsp.voices[0].env = 1024;
    dsp.voices[0].kon_delay = 5; // Clears the envelope before noise selection.
    dsp.voices[1].env = 1; // Nonzero noise scales to zero.
    dsp.voices[2].env = 1024;
    dsp.voices[3].env = 1024; // Gaussian interpolation over a silent buffer.
    crate::profile::reset();
    for voice in 0..4 {
        dsp.voice_v3c(voice);
    }
    let counts = crate::profile::take_summary();
    assert_eq!(counts["dist.dsp.voice_path.zero_env"], 1);
    assert_eq!(counts["dist.dsp.voice_path.noise"], 2);
    assert_eq!(counts["dist.dsp.voice_path.gaussian"], 1);
    assert_eq!(counts["dist.dsp.voice_output.silent"], 3);
    assert_eq!(counts["dist.dsp.voice_output.nonzero"], 1);
}

#[cfg(feature = "profile")]
#[test]
fn profile_counts_stereo_echo_after_final_tap_before_volume() {
    let mut dsp = Dsp::new();
    let mut ram = [0; 0x10000];
    dsp.regs[R_FIR + 7 * 0x10] = 64; // Only the current pair, with echo volume zero.
    crate::profile::reset();
    for (left, right) in [(2, 2), (4, 0), (0, 4), (4, 4)] {
        // A RAM sample of 2 becomes 1 in history, then loses its low bit.
        ram[..4].copy_from_slice(&[left, 0, right, 0]);
        dsp.echo_22(&ram);
        dsp.echo_23(&ram);
        dsp.echo_24();
        dsp.echo_25();
    }
    let counts = crate::profile::take_summary();
    assert_eq!(counts["dist.dsp.echo_input.silent"], 1);
    assert_eq!(counts["dist.dsp.echo_input.signal"], 3);
}
