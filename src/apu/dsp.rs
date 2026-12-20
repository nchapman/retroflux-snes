//! Sound DSP: eight BRR voices with Gaussian interpolation, ADSR/GAIN
//! envelopes, pitch modulation, noise, an 8-tap FIR echo and the main mixer.
//!
//! The DSP advances one clock at a time through a 32-phase schedule and
//! emits a stereo sample at phase 27. The arithmetic (shifts before adds,
//! 16-bit truncation points, the KON delay) is reproduced exactly so that
//! the output matches the reference bit for bit.

#[cfg(test)]
mod tests;

/// Decoded sample ring buffer: four samples are decoded at a time and the
/// interpolator needs up to three samples behind the read position.
const BRR_BUF_SIZE: usize = 12;
/// Bytes per BRR block.
const BRR_BLOCK_SIZE: u16 = 9;
/// Counter period of the envelope and noise clocks.
const COUNTER_RANGE: i32 = 2048 * 5 * 3;
/// Stereo frames the output buffer holds before dropping samples.
const OUTPUT_FRAMES: usize = 2048;

const R_MVOLL: usize = 0x0C;
const R_EVOLL: usize = 0x2C;
const R_KON: usize = 0x4C;
const R_KOFF: usize = 0x5C;
const R_FLG: usize = 0x6C;
const R_ENDX: usize = 0x7C;
const R_EFB: usize = 0x0D;
const R_PMON: usize = 0x2D;
const R_NON: usize = 0x3D;
const R_EON: usize = 0x4D;
const R_DIR: usize = 0x5D;
const R_ESA: usize = 0x6D;
const R_EDL: usize = 0x7D;
const R_FIR: usize = 0x0F;

const V_VOLL: usize = 0x00;
const V_VOLR: usize = 0x01;
const V_PITCHL: usize = 0x02;
const V_PITCHH: usize = 0x03;
const V_SRCN: usize = 0x04;
const V_ADSR0: usize = 0x05;
const V_ADSR1: usize = 0x06;
const V_GAIN: usize = 0x07;
const V_ENVX: usize = 0x08;
const V_OUTX: usize = 0x09;

/// Gaussian interpolation coefficients (12-bit fixed point).
static GAUSS: [i16; 512] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2,
    2, 2, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10,
    10, 11, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 15, 16, 16, 17, 17, 18, 19, 19, 20, 20, 21, 21,
    22, 23, 23, 24, 24, 25, 26, 27, 27, 28, 29, 29, 30, 31, 32, 32, 33, 34, 35, 36, 36, 37, 38, 39,
    40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 58, 59, 60, 61, 62, 64, 65,
    66, 67, 69, 70, 71, 73, 74, 76, 77, 78, 80, 81, 83, 84, 86, 87, 89, 90, 92, 94, 95, 97, 99,
    100, 102, 104, 106, 107, 109, 111, 113, 115, 117, 118, 120, 122, 124, 126, 128, 130, 132, 134,
    137, 139, 141, 143, 145, 147, 150, 152, 154, 156, 159, 161, 163, 166, 168, 171, 173, 175, 178,
    180, 183, 186, 188, 191, 193, 196, 199, 201, 204, 207, 210, 212, 215, 218, 221, 224, 227, 230,
    233, 236, 239, 242, 245, 248, 251, 254, 257, 260, 263, 267, 270, 273, 276, 280, 283, 286, 290,
    293, 297, 300, 304, 307, 311, 314, 318, 321, 325, 328, 332, 336, 339, 343, 347, 351, 354, 358,
    362, 366, 370, 374, 378, 381, 385, 389, 393, 397, 401, 405, 410, 414, 418, 422, 426, 430, 434,
    439, 443, 447, 451, 456, 460, 464, 469, 473, 477, 482, 486, 491, 495, 499, 504, 508, 513, 517,
    522, 527, 531, 536, 540, 545, 550, 554, 559, 563, 568, 573, 577, 582, 587, 592, 596, 601, 606,
    611, 615, 620, 625, 630, 635, 640, 644, 649, 654, 659, 664, 669, 674, 678, 683, 688, 693, 698,
    703, 708, 713, 718, 723, 728, 732, 737, 742, 747, 752, 757, 762, 767, 772, 777, 782, 787, 792,
    797, 802, 806, 811, 816, 821, 826, 831, 836, 841, 846, 851, 855, 860, 865, 870, 875, 880, 884,
    889, 894, 899, 904, 908, 913, 918, 923, 927, 932, 937, 941, 946, 951, 955, 960, 965, 969, 974,
    978, 983, 988, 992, 997, 1001, 1005, 1010, 1014, 1019, 1023, 1027, 1032, 1036, 1040, 1045,
    1049, 1053, 1057, 1061, 1066, 1070, 1074, 1078, 1082, 1086, 1090, 1094, 1098, 1102, 1106, 1109,
    1113, 1117, 1121, 1125, 1128, 1132, 1136, 1139, 1143, 1146, 1150, 1153, 1157, 1160, 1164, 1167,
    1170, 1174, 1177, 1180, 1183, 1186, 1190, 1193, 1196, 1199, 1202, 1205, 1207, 1210, 1213, 1216,
    1219, 1221, 1224, 1227, 1229, 1232, 1234, 1237, 1239, 1241, 1244, 1246, 1248, 1251, 1253, 1255,
    1257, 1259, 1261, 1263, 1265, 1267, 1269, 1270, 1272, 1274, 1275, 1277, 1279, 1280, 1282, 1283,
    1284, 1286, 1287, 1288, 1290, 1291, 1292, 1293, 1294, 1295, 1296, 1297, 1297, 1298, 1299, 1300,
    1300, 1301, 1302, 1302, 1303, 1303, 1303, 1304, 1304, 1304, 1304, 1304, 1305, 1305,
];

/// Signed BRR nibbles scaled by each possible header range. Ranges
/// above 12 produce only -2048 and 0.
static BRR_SAMPLES: [[i16; 16]; 16] = {
    let mut table = [[0; 16]; 16];
    let mut range = 0;
    while range < 16 {
        let mut nibble = 0;
        while nibble < 16 {
            let value = (nibble as i16) << 12 >> 12;
            table[range][nibble] = if range <= 12 {
                (value << range) >> 1
            } else {
                value & !0x7ff
            };
            nibble += 1;
        }
        range += 1;
    }
    table
};

/// Envelope rate periods in sample clocks; rate 0 never fires.
static COUNTER_RATES: [i32; 32] = [
    COUNTER_RANGE + 1,
    2048,
    1536,
    1280,
    1024,
    768,
    640,
    512,
    384,
    320,
    256,
    192,
    160,
    128,
    96,
    80,
    64,
    48,
    40,
    32,
    24,
    20,
    16,
    12,
    10,
    8,
    6,
    5,
    4,
    3,
    2,
    1,
];

/// Envelope rate phase offsets.
static COUNTER_OFFSETS: [i32; 32] = [
    1, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040,
    536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 0, 0,
];

/// Register contents at power-on (observed on hardware).
static INITIAL_REGS: [u8; 128] = [
    0x45, 0x8B, 0x5A, 0x9A, 0xE4, 0x82, 0x1B, 0x78, 0x00, 0x00, 0xAA, 0x96, 0x89, 0x0E, 0xE0, 0x80,
    0x2A, 0x49, 0x3D, 0xBA, 0x14, 0xA0, 0xAC, 0xC5, 0x00, 0x00, 0x51, 0xBB, 0x9C, 0x4E, 0x7B, 0xFF,
    0xF4, 0xFD, 0x57, 0x32, 0x37, 0xD9, 0x42, 0x22, 0x00, 0x00, 0x5B, 0x3C, 0x9F, 0x1B, 0x87, 0x9A,
    0x6F, 0x27, 0xAF, 0x7B, 0xE5, 0x68, 0x0A, 0xD9, 0x00, 0x00, 0x9A, 0xC5, 0x9C, 0x4E, 0x7B, 0xFF,
    0xEA, 0x21, 0x78, 0x4F, 0xDD, 0xED, 0x24, 0x14, 0x00, 0x00, 0x77, 0xB1, 0xD1, 0x36, 0xC1, 0x67,
    0x52, 0x57, 0x46, 0x3D, 0x59, 0xF4, 0x87, 0xA4, 0x00, 0x00, 0x7E, 0x44, 0x00, 0x4E, 0x7B, 0xFF,
    0x75, 0xF5, 0x06, 0x97, 0x10, 0xC3, 0x24, 0xBB, 0x00, 0x00, 0x7B, 0x7A, 0xE0, 0x60, 0x12, 0x0F,
    0xF7, 0x74, 0x1C, 0xE5, 0x39, 0x3D, 0x73, 0xC1, 0x00, 0x00, 0x7A, 0xB3, 0xFF, 0x4E, 0x7B, 0xFF,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EnvMode {
    Release,
    Attack,
    Decay,
    Sustain,
}

/// Per-voice state.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq, Eq))]
struct Voice {
    /// Decoded samples, duplicated so the interpolator can read past the end.
    buf: [i32; BRR_BUF_SIZE * 2],
    buf_pos: usize,
    /// Fractional position in the sample buffer (0x1000 = one sample).
    interp_pos: i32,
    brr_addr: i32,
    brr_offset: i32,
    kon_delay: i32,
    env_mode: EnvMode,
    env: i32,
    /// Envelope level that ignores clamping (GAIN mode 7 quirk).
    hidden_env: i32,
    t_envx_out: u8,
}

impl Voice {
    fn valid(&self) -> bool {
        matches!(self.buf_pos, 0 | 4 | 8)
            && self.buf[..BRR_BUF_SIZE] == self.buf[BRR_BUF_SIZE..]
            && self.buf.iter().all(|&s| i16::try_from(s).is_ok())
            && (0..=0x7fff).contains(&self.interp_pos)
            && (0..=0xffff).contains(&self.brr_addr)
            && matches!(self.brr_offset, 1 | 3 | 5 | 7)
            && (0..=5).contains(&self.kon_delay)
            && (0..=0x7ff).contains(&self.env)
            && (-32..=0xbff).contains(&self.hidden_env)
            && self.t_envx_out < 128
    }

    const fn new() -> Self {
        Self {
            buf: [0; BRR_BUF_SIZE * 2],
            buf_pos: 0,
            interp_pos: 0,
            brr_addr: 0,
            brr_offset: 1,
            kon_delay: 0,
            env_mode: EnvMode::Release,
            env: 0,
            hidden_env: 0,
            t_envx_out: 0,
        }
    }
}

/// Clamp to a signed 16-bit value.
fn clamp16(value: i32) -> i32 {
    value.clamp(-32768, 32767)
}

/// The sound DSP.
#[cfg_attr(test, derive(Clone, Debug, PartialEq, Eq))]
pub(crate) struct Dsp {
    /// Registers as the DSP sees them.
    regs: [u8; 128],
    /// Registers as the processor reads them.
    external: [u8; 128],
    voices: [Voice; 8],
    /// The last eight echo input samples per channel (duplicated for wrap).
    echo_hist: [[i32; 2]; 16],
    echo_hist_pos: usize,
    every_other_sample: bool,
    kon: u8,
    noise: i32,
    counter: i32,
    echo_offset: i32,
    echo_length: i32,
    phase: u8,
    kon_check: bool,
    new_kon: u8,
    endx_buf: u8,
    envx_buf: u8,
    outx_buf: u8,
    t_pmon: u8,
    t_non: u8,
    t_eon: u8,
    t_dir: u8,
    t_koff: u8,
    t_brr_next_addr: i32,
    t_adsr0: u8,
    t_brr_header: u8,
    t_brr_byte: u8,
    t_srcn: u8,
    t_esa: u8,
    t_echo_enabled: u8,
    t_dir_addr: i32,
    t_pitch: i32,
    t_output: i32,
    t_looped: u8,
    t_echo_ptr: i32,
    t_main_out: [i32; 2],
    t_echo_out: [i32; 2],
    t_echo_in: [i32; 2],
    /// Stereo output waiting to be handed to the frontend.
    out: Vec<i16>,
}

crate::state::tags!(EnvMode { Release = 0, Attack = 1, Decay = 2, Sustain = 3 });

crate::state::record!(Voice {
    buf,
    buf_pos,
    interp_pos,
    brr_addr,
    brr_offset,
    kon_delay,
    env_mode,
    env,
    hidden_env,
    t_envx_out,
});

// Machine::write_audio drains `out` at every successful step boundary.
crate::state::record!(Dsp {
    regs, external, voices, echo_hist, echo_hist_pos, every_other_sample, kon, noise,
    counter, echo_offset, echo_length, phase, kon_check, new_kon, endx_buf, envx_buf,
    outx_buf, t_pmon, t_non, t_eon, t_dir, t_koff, t_brr_next_addr, t_adsr0, t_brr_header,
    t_brr_byte, t_srcn, t_esa, t_echo_enabled, t_dir_addr, t_pitch, t_output, t_looped,
    t_echo_ptr, t_main_out, t_echo_out, t_echo_in,
} skip {
    out,
});

impl Dsp {
    pub(super) fn valid(&self) -> bool {
        self.phase < 32
            && self.voices.iter().all(Voice::valid)
            && (0..COUNTER_RANGE).contains(&self.counter)
            && (0..=0x7fff).contains(&self.noise)
            && (0..=0xffff).contains(&self.t_brr_next_addr)
            && (0..=0xffff).contains(&self.t_dir_addr)
            && (0..=0x7fff).contains(&self.t_pitch)
            && i16::try_from(self.t_output).is_ok()
            && self
                .t_main_out
                .iter()
                .chain(&self.t_echo_out)
                .all(|&s| i16::try_from(s).is_ok())
            && self.valid_echo()
    }

    fn valid_echo(&self) -> bool {
        // Six signed FIR products can be in flight before clipping.
        const MAX_SUM: i32 = 6 * ((0x4000 * 128) >> 6);
        self.echo_hist_pos < 8
            && self.echo_hist[..8] == self.echo_hist[8..]
            && self
                .echo_hist
                .iter()
                .flatten()
                .all(|s| (-0x4000..0x4000).contains(s))
            && (0..=0xffff).contains(&self.t_echo_ptr)
            && (0..=0x7800).contains(&self.echo_length)
            && self.echo_length & 0x7ff == 0
            && (0..self.echo_length.max(4)).contains(&self.echo_offset)
            && self.echo_offset & 3 == 0
            && self
                .t_echo_in
                .iter()
                .all(|s| (-MAX_SUM..=MAX_SUM).contains(s))
    }

    /// Power-on state.
    pub(crate) fn new() -> Self {
        let mut dsp = Self {
            regs: [0; 128],
            external: [0; 128],
            voices: [
                Voice::new(),
                Voice::new(),
                Voice::new(),
                Voice::new(),
                Voice::new(),
                Voice::new(),
                Voice::new(),
                Voice::new(),
            ],
            echo_hist: [[0; 2]; 16],
            echo_hist_pos: 0,
            every_other_sample: true,
            kon: 0,
            noise: 0x4000,
            counter: 0,
            echo_offset: 0,
            echo_length: 0,
            phase: 0,
            kon_check: false,
            new_kon: 0,
            endx_buf: 0,
            envx_buf: 0,
            outx_buf: 0,
            t_pmon: 0,
            t_non: 0,
            t_eon: 0,
            t_dir: 0,
            t_koff: 0,
            t_brr_next_addr: 0,
            t_adsr0: 0,
            t_brr_header: 0,
            t_brr_byte: 0,
            t_srcn: 0,
            t_esa: 0,
            t_echo_enabled: 0,
            t_dir_addr: 0,
            t_pitch: 0,
            t_output: 0,
            t_looped: 0,
            t_echo_ptr: 0,
            t_main_out: [0; 2],
            t_echo_out: [0; 2],
            t_echo_in: [0; 2],
            out: Vec::new(),
        };
        dsp.power();
        dsp
    }

    /// Power-on: register pattern, voices idle, noise seed set.
    pub(crate) fn power(&mut self) {
        self.external.copy_from_slice(&INITIAL_REGS);
        self.regs = [0; 128];
        self.regs[66] = 0x01;
        self.regs[82] = 0x01;
        self.regs[R_FLG] = 0xE0;
        self.new_kon = self.regs[R_KON];
        self.t_dir = self.regs[R_DIR];
        self.t_esa = self.regs[R_ESA];
        for voice in &mut self.voices {
            voice.brr_offset = 1;
        }
        self.soft_reset_common();
    }

    /// Reset switch: mute everything.
    pub(crate) fn soft_reset(&mut self) {
        self.regs[R_FLG] = 0xE0;
        self.soft_reset_common();
    }

    fn soft_reset_common(&mut self) {
        self.noise = 0x4000;
        self.echo_hist_pos = 0;
        self.every_other_sample = true;
        self.echo_offset = 0;
        self.phase = 0;
        self.counter = 0;
        self.out.clear();
    }

    /// Read a register as the processor does.
    pub(crate) fn read(&self, addr: u8) -> u8 {
        self.external[usize::from(addr & 0x7f)]
    }

    /// Write a register.
    pub(crate) fn write(&mut self, addr: u8, data: u8) {
        let addr = usize::from(addr & 0x7f);
        self.regs[addr] = data;
        self.external[addr] = data;
        match addr & 0x0F {
            V_ENVX => self.envx_buf = data,
            V_OUTX => self.outx_buf = data,
            0x0C => {
                if addr == R_KON {
                    self.new_kon = data;
                }
                if addr == R_ENDX {
                    self.endx_buf = 0;
                    self.regs[R_ENDX] = 0;
                }
            }
            _ => {}
        }
    }

    /// Current register value (tests and traces).
    /// Stereo samples produced since the last drain (traces).
    #[cfg(feature = "trace")]
    pub(crate) fn sample_count(&self) -> usize {
        self.out.len()
    }

    /// Stereo samples produced since the last drain, interleaved left/right.
    /// Hand the samples out and start a fresh buffer.
    pub(crate) fn take_samples(&mut self) -> Vec<i16> {
        std::mem::take(&mut self.out)
    }

    /// Advance `clocks` clocks, reading and writing the shared RAM.
    pub(crate) fn run(&mut self, clocks: u32, ram: &mut [u8; 0x10000]) {
        #[cfg(feature = "profile")]
        {
            use crate::profile::{self, DspSyncLarge, DspSyncMedium, DspSyncSmall, DspSyncZero};
            let bucket = match clocks {
                0 => DspSyncZero,
                1..=3 => DspSyncSmall,
                4..=31 => DspSyncMedium,
                _ => DspSyncLarge,
            };
            profile::add(bucket, 1);
        }
        let mut remaining = clocks;
        let mut phase = self.phase;
        while remaining != 0 {
            if phase & 7 == 0 && remaining >= 8 {
                match phase {
                    0 => self.run_group::<0>(ram),
                    8 => self.run_group::<8>(ram),
                    16 => self.run_group::<16>(ram),
                    24 => self.run_group::<24>(ram),
                    _ => unreachable!(),
                }
                remaining -= 8;
                phase = (phase + 8) & 31;
            } else {
                self.run_phase(phase, ram);
                phase = (phase + 1) & 31;
                remaining -= 1;
            }
        }
        self.phase = phase;
    }

    /// A scanline usually spans two samples but starts at an arbitrary phase.
    /// Use constant phases to compile each quarter into straight-line code,
    /// keeping the single-clock schedule for unaligned edges and short syncs.
    fn run_group<const START: u8>(&mut self, ram: &mut [u8; 0x10000]) {
        self.run_phase(START, ram);
        self.run_phase(START + 1, ram);
        self.run_phase(START + 2, ram);
        self.run_phase(START + 3, ram);
        self.run_phase(START + 4, ram);
        self.run_phase(START + 5, ram);
        self.run_phase(START + 6, ram);
        self.run_phase(START + 7, ram);
    }

    fn reg_signed(&self, addr: usize) -> i32 {
        i32::from(self.regs[addr] as i8)
    }

    fn vreg(&self, voice: usize, addr: usize) -> u8 {
        self.regs[voice * 0x10 + addr]
    }

    fn read_counter(&self, rate: u8) -> i32 {
        let rate = i32::from(rate & 0x1f);
        (self.counter + COUNTER_OFFSETS[rate as usize]).rem_euclid(COUNTER_RATES[rate as usize])
    }

    /// One clock of the 32-phase schedule.
    #[inline(always)]
    fn run_phase(&mut self, phase: u8, ram: &mut [u8; 0x10000]) {
        if phase < 22 {
            self.run_voice_phase(phase, ram);
        } else {
            self.run_tail_phase(phase, ram);
        }
    }

    /// Phases 0-21: the eight voices' sample, pitch, BRR, output and
    /// envelope work in the reference's interleaving.
    #[inline(always)]
    fn run_voice_phase(&mut self, phase: u8, ram: &mut [u8; 0x10000]) {
        match phase {
            0 => {
                self.voice_v5(0);
                self.voice_v2(1, ram);
            }
            1 => {
                self.voice_v6();
                self.voice_v3(1, ram);
            }
            2 => {
                self.voice_v7(0);
                self.voice_v1(3);
                self.voice_v4(1, ram);
            }
            3 => {
                self.voice_v8(0);
                self.voice_v5(1);
                self.voice_v2(2, ram);
            }
            4 => {
                self.voice_v9(0);
                self.voice_v6();
                self.voice_v3(2, ram);
            }
            5 => {
                self.voice_v7(1);
                self.voice_v1(4);
                self.voice_v4(2, ram);
            }
            6 => {
                self.voice_v8(1);
                self.voice_v5(2);
                self.voice_v2(3, ram);
            }
            7 => {
                self.voice_v9(1);
                self.voice_v6();
                self.voice_v3(3, ram);
            }
            8 => {
                self.voice_v7(2);
                self.voice_v1(5);
                self.voice_v4(3, ram);
            }
            9 => {
                self.voice_v8(2);
                self.voice_v5(3);
                self.voice_v2(4, ram);
            }
            10 => {
                self.voice_v9(2);
                self.voice_v6();
                self.voice_v3(4, ram);
            }
            11 => {
                self.voice_v7(3);
                self.voice_v1(6);
                self.voice_v4(4, ram);
            }
            12 => {
                self.voice_v8(3);
                self.voice_v5(4);
                self.voice_v2(5, ram);
            }
            13 => {
                self.voice_v9(3);
                self.voice_v6();
                self.voice_v3(5, ram);
            }
            14 => {
                self.voice_v7(4);
                self.voice_v1(7);
                self.voice_v4(5, ram);
            }
            15 => {
                self.voice_v8(4);
                self.voice_v5(5);
                self.voice_v2(6, ram);
            }
            16 => {
                self.voice_v9(4);
                self.voice_v6();
                self.voice_v3(6, ram);
            }
            17 => {
                self.voice_v1(0);
                self.voice_v7(5);
                self.voice_v4(6, ram);
            }
            18 => {
                self.voice_v8(5);
                self.voice_v5(6);
                self.voice_v2(7, ram);
            }
            19 => {
                self.voice_v9(5);
                self.voice_v6();
                self.voice_v3(7, ram);
            }
            20 => {
                self.voice_v1(1);
                self.voice_v7(6);
                self.voice_v4(7, ram);
            }
            21 => {
                self.voice_v8(6);
                self.voice_v5(7);
                self.voice_v2(0, ram);
            }
            _ => {}
        }
    }

    /// Phases 22-31: voice 0's pitch split, the echo stages and the
    /// per-sample housekeeping.
    #[inline(always)]
    fn run_tail_phase(&mut self, phase: u8, ram: &mut [u8; 0x10000]) {
        match phase {
            22 => {
                self.voice_v3a(0);
                self.voice_v9(6);
                self.voice_v6();
                self.echo_22(ram);
            }
            23 => {
                self.voice_v7(7);
                self.echo_23(ram);
            }
            24 => {
                self.voice_v8(7);
                self.echo_24();
            }
            25 => {
                self.voice_v3b(0, ram);
                self.voice_v9(7);
                self.echo_25();
            }
            26 => self.echo_26(),
            27 => {
                self.t_pmon = self.regs[R_PMON] & 0xFE;
                self.echo_27();
            }
            28 => {
                self.t_non = self.regs[R_NON];
                self.t_eon = self.regs[R_EON];
                self.t_dir = self.regs[R_DIR];
                self.t_echo_enabled = self.regs[R_FLG];
            }
            29 => {
                self.every_other_sample = !self.every_other_sample;
                if self.every_other_sample {
                    self.new_kon &= !self.kon;
                }
                self.echo_29(ram);
            }
            30 => {
                if self.every_other_sample {
                    self.kon = self.new_kon;
                    self.t_koff = self.regs[R_KOFF];
                }
                self.counter -= 1;
                if self.counter < 0 {
                    self.counter = COUNTER_RANGE - 1;
                }
                let rate = self.regs[R_FLG] & 0x1F;
                if self.read_counter(rate) == 0 {
                    let feedback = (self.noise << 13) ^ (self.noise << 14);
                    self.noise = (feedback & 0x4000) ^ (self.noise >> 1);
                }
                self.voice_v3c(0);
                self.echo_30(ram);
            }
            31 => {
                self.voice_v4(0, ram);
                self.voice_v1(2);
            }
            _ => {}
        }
    }

    /// Directory entry for the voice whose sample pointer is read two
    /// clocks later: the entry uses the source number latched by the
    /// previous invocation and then latches this voice's number.
    fn voice_v1(&mut self, voice: usize) {
        self.t_dir_addr = (i32::from(self.t_dir) * 0x100 + i32::from(self.t_srcn) * 4) & 0xffff;
        self.t_srcn = self.vreg(voice, V_SRCN);
    }

    /// Sample pointer, ADSR and the low pitch bits.
    fn voice_v2(&mut self, voice: usize, ram: &[u8; 0x10000]) {
        let mut entry = self.t_dir_addr as usize;
        if self.voices[voice].kon_delay == 0 {
            entry += 2;
        }
        let entry = entry & 0xffff;
        self.t_brr_next_addr = i32::from(ram[entry]) | i32::from(ram[(entry + 1) & 0xffff]) << 8;
        self.t_adsr0 = self.vreg(voice, V_ADSR0);
        self.t_pitch = i32::from(self.vreg(voice, V_PITCHL));
    }

    fn voice_v3a(&mut self, voice: usize) {
        self.t_pitch += i32::from(self.vreg(voice, V_PITCHH) & 0x3F) << 8;
    }

    fn voice_v3b(&mut self, voice: usize, ram: &[u8; 0x10000]) {
        let v = &self.voices[voice];
        self.t_brr_byte = ram[(v.brr_addr + v.brr_offset) as usize & 0xffff];
        self.t_brr_header = ram[v.brr_addr as usize & 0xffff];
    }

    fn voice_v3(&mut self, voice: usize, ram: &[u8; 0x10000]) {
        self.voice_v3a(voice);
        self.voice_v3b(voice, ram);
        self.voice_v3c(voice);
    }

    /// Pitch modulation, key-on setup, interpolation and envelope.
    fn voice_v3c(&mut self, voice: usize) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::Voices, 1);
        let vbit = 1 << voice;
        if self.t_pmon & vbit != 0 {
            self.t_pitch += ((self.t_output >> 5) * self.t_pitch) >> 10;
        }
        let v = &mut self.voices[voice];
        if v.kon_delay != 0 {
            if v.kon_delay == 5 {
                v.brr_addr = self.t_brr_next_addr;
                v.brr_offset = 1;
                v.buf_pos = 0;
                self.t_brr_header = 0;
                self.kon_check = true;
            }
            v.env = 0;
            v.hidden_env = 0;
            v.interp_pos = 0;
            v.kon_delay -= 1;
            if v.kon_delay & 3 != 0 {
                v.interp_pos = 0x4000;
            }
            self.t_pitch = 0;
        }

        self.t_output = if v.env == 0 {
            #[cfg(feature = "profile")]
            crate::profile::add(crate::profile::DspVoiceZero, 1);
            0
        } else {
            let output = if self.t_non & vbit != 0 {
                #[cfg(feature = "profile")]
                crate::profile::add(crate::profile::DspVoiceNoise, 1);
                (self.noise * 2) as i16 as i32
            } else {
                #[cfg(feature = "profile")]
                crate::profile::add(crate::profile::DspVoiceGaussian, 1);
                Self::interpolate(v)
            };
            (output * v.env) >> 11 & !1
        };
        #[cfg(feature = "profile")]
        {
            use crate::profile::{self, DspOutputNonzero, DspOutputSilent};
            let output = if self.t_output == 0 {
                DspOutputSilent
            } else {
                DspOutputNonzero
            };
            profile::add(output, 1);
        }
        v.t_envx_out = (v.env >> 4) as u8;

        if self.regs[R_FLG] & 0x80 != 0 || self.t_brr_header & 3 == 1 {
            v.env_mode = EnvMode::Release;
            v.env = 0;
        }
        if self.every_other_sample {
            if self.t_koff & vbit != 0 {
                v.env_mode = EnvMode::Release;
            }
            if self.kon & vbit != 0 {
                v.kon_delay = 5;
                v.env_mode = EnvMode::Attack;
            }
        }
        if v.kon_delay == 0 {
            self.run_envelope(voice);
        }
    }

    /// Gaussian interpolation between the decoded samples.
    fn interpolate(v: &Voice) -> i32 {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::Interpolations, 1);
        let start = (v.interp_pos >> 12) as usize + v.buf_pos;
        let input = &v.buf[start..start + 4];
        let offset = (v.interp_pos >> 4 & 0xFF) as usize;
        let fwd = &GAUSS[255 - offset..];
        let rev = &GAUSS[offset..];
        let mut out = (i32::from(fwd[0]) * input[0]) >> 11;
        out += (i32::from(fwd[256]) * input[1]) >> 11;
        out += (i32::from(rev[256]) * input[2]) >> 11;
        out = out as i16 as i32;
        out += (i32::from(rev[0]) * input[3]) >> 11;
        clamp16(out) & !1
    }

    /// Decode the next four BRR samples.
    #[inline(never)]
    fn decode_brr(&mut self, voice: usize, ram: &[u8; 0x10000]) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::BrrDecodes, 1);
        let v = &mut self.voices[voice];
        let bytes = u16::from_be_bytes([
            self.t_brr_byte,
            ram[(v.brr_addr + v.brr_offset + 1) as usize & 0xffff],
        ]);
        let header = self.t_brr_header;
        let pos = v.buf_pos;
        v.buf_pos = if pos + 4 == BRR_BUF_SIZE { 0 } else { pos + 4 };

        // Each decoded sample feeds the next two. Carry those samples locally
        // and copy the group to both halves of the ring only once.
        let mut p1 = v.buf[pos + BRR_BUF_SIZE - 1];
        let mut p2 = v.buf[pos + BRR_BUF_SIZE - 2];
        let scaled = &BRR_SAMPLES[usize::from(header >> 4)];
        let mut samples =
            [12, 8, 4, 0].map(|shift| i32::from(scaled[(bytes as usize >> shift) & 15]));
        let mut filter = |predict: fn(i32, i32) -> i32| {
            for sample in &mut samples {
                let s = *sample + predict(p1, p2 >> 1);
                p2 = p1;
                p1 = i32::from((clamp16(s) * 2) as i16);
                *sample = p1;
            }
        };
        match header & 0x0c {
            4 => filter(|x, _| (x >> 1) + ((-x) >> 5)),
            8 => filter(|x, y| x - y + (y >> 4) + ((x * -3) >> 6)),
            12 => filter(|x, y| x - y + ((x * -13) >> 7) + ((y * 3) >> 4)),
            _ => samples = samples.map(|s| s * 2),
        }
        v.buf[pos..pos + 4].copy_from_slice(&samples);
        v.buf[pos + BRR_BUF_SIZE..pos + BRR_BUF_SIZE + 4].copy_from_slice(&samples);
    }

    /// Pitch advance, BRR decode and left output.
    fn voice_v4(&mut self, voice: usize, ram: &mut [u8; 0x10000]) {
        self.t_looped = 0;
        if self.voices[voice].interp_pos >= 0x4000 {
            self.decode_brr(voice, ram);
            let looped = self.t_brr_header & 1 != 0;
            let next_addr = self.t_brr_next_addr;
            let v = &mut self.voices[voice];
            v.brr_offset += 2;
            if v.brr_offset >= i32::from(BRR_BLOCK_SIZE) {
                v.brr_addr = (v.brr_addr + i32::from(BRR_BLOCK_SIZE)) & 0xFFFF;
                if looped {
                    v.brr_addr = next_addr;
                    self.t_looped = 1 << voice;
                }
                v.brr_offset = 1;
            }
        }
        let pitch = self.t_pitch;
        let v = &mut self.voices[voice];
        v.interp_pos = (v.interp_pos & 0x3FFF) + pitch;
        if v.interp_pos > 0x7FFF {
            v.interp_pos = 0x7FFF;
        }
        self.voice_output(voice, 0);
    }

    /// Right output and the ENDX flags.
    fn voice_v5(&mut self, voice: usize) {
        self.voice_output(voice, 1);
        let mut endx = self.regs[R_ENDX] | self.t_looped;
        if self.voices[voice].kon_delay == 5 {
            endx &= !(1 << voice);
        }
        self.endx_buf = endx;
    }

    fn voice_v6(&mut self) {
        self.outx_buf = (self.t_output >> 8) as u8;
    }

    fn voice_v7(&mut self, voice: usize) {
        self.regs[R_ENDX] = self.endx_buf;
        self.external[R_ENDX] = self.endx_buf;
        self.envx_buf = self.voices[voice].t_envx_out;
    }

    fn voice_v8(&mut self, voice: usize) {
        let index = voice * 0x10 + V_OUTX;
        self.regs[index] = self.outx_buf;
        self.external[index] = self.outx_buf;
    }

    fn voice_v9(&mut self, voice: usize) {
        let index = voice * 0x10 + V_ENVX;
        self.regs[index] = self.envx_buf;
        self.external[index] = self.envx_buf;
    }

    /// Apply the channel volume and add to the main (and echo) totals.
    fn voice_output(&mut self, voice: usize, ch: usize) {
        let vbit = 1 << voice;
        let vol = self.reg_signed(voice * 0x10 + [V_VOLL, V_VOLR][ch]);
        let amp = (self.t_output * vol) >> 7;
        self.t_main_out[ch] += amp;
        self.t_main_out[ch] = clamp16(self.t_main_out[ch]);
        if self.t_eon & vbit != 0 {
            self.t_echo_out[ch] += amp;
            self.t_echo_out[ch] = clamp16(self.t_echo_out[ch]);
        }
    }

    fn run_envelope(&mut self, voice: usize) {
        let v = &self.voices[voice];
        let mut env = v.env;
        let mode = v.env_mode;
        if mode == EnvMode::Release {
            self.voices[voice].env = (env - 8).max(0);
            return;
        }
        let hidden_env = v.hidden_env;
        let mut new_mode = mode;
        let mut rate;
        let mut env_data = i32::from(self.vreg(voice, V_ADSR1));
        if self.t_adsr0 & 0x80 != 0 {
            if mode >= EnvMode::Decay {
                env -= 1;
                env -= env >> 8;
                rate = env_data & 0x1F;
                if mode == EnvMode::Decay {
                    rate = i32::from(self.t_adsr0 >> 3 & 0x0E) + 0x10;
                }
            } else {
                let r = i32::from(self.t_adsr0 & 0x0F) * 2 + 1;
                env += if r < 31 { 0x20 } else { 0x400 };
                rate = r;
            }
        } else {
            env_data = i32::from(self.vreg(voice, V_GAIN));
            let gain_mode = env_data >> 5;
            if gain_mode < 4 {
                env = env_data * 0x10;
                rate = 31;
            } else {
                let r = env_data & 0x1F;
                if gain_mode == 4 {
                    env -= 0x20;
                } else if gain_mode < 6 {
                    env -= 1;
                    env -= env >> 8;
                } else {
                    env += 0x20;
                    if gain_mode > 6 && hidden_env >= 0x600 {
                        env += 0x8 - 0x20;
                    }
                }
                rate = r;
            }
        }

        // Sustain level.
        if env >> 8 == env_data >> 5 && mode == EnvMode::Decay {
            new_mode = EnvMode::Sustain;
        }
        let hidden = env;

        // Unsigned compare: linear decrease going negative also triggers this.
        if env as u32 > 0x7FF {
            env = if env < 0 { 0 } else { 0x7FF };
            if mode == EnvMode::Attack {
                new_mode = EnvMode::Decay;
            }
        }
        let tick = self.read_counter(rate as u8) == 0;
        let v = &mut self.voices[voice];
        v.env_mode = new_mode;
        v.hidden_env = hidden;
        if tick {
            v.env = env;
        }
    }

    /// Signed 16-bit little-endian sample at the echo pointer.
    fn echo_ptr(&self, ch: usize) -> usize {
        (self.t_echo_ptr as usize + ch * 2) & 0xffff
    }

    fn echo_read(&mut self, ch: usize, ram: &[u8; 0x10000]) {
        let address = self.echo_ptr(ch);
        let s = i32::from(i16::from_le_bytes([
            ram[address],
            ram[(address + 1) & 0xffff],
        ]));
        self.echo_hist[self.echo_hist_pos][ch] = s >> 1;
        self.echo_hist[self.echo_hist_pos + 8][ch] = s >> 1;
    }

    fn calc_fir(&self, i: usize, ch: usize) -> i32 {
        let coefficient = i32::from(self.regs[R_FIR + i * 0x10] as i8);
        (self.echo_hist[self.echo_hist_pos + i + 1][ch] * coefficient) >> 6
    }

    fn echo_22(&mut self, ram: &[u8; 0x10000]) {
        self.echo_hist_pos += 1;
        if self.echo_hist_pos >= 8 {
            self.echo_hist_pos = 0;
        }
        self.t_echo_ptr = (i32::from(self.t_esa) * 0x100 + self.echo_offset) & 0xFFFF;
        self.echo_read(0, ram);
        self.t_echo_in[0] = self.calc_fir(0, 0);
        self.t_echo_in[1] = self.calc_fir(0, 1);
    }

    fn echo_23(&mut self, ram: &[u8; 0x10000]) {
        self.t_echo_in[0] += self.calc_fir(1, 0) + self.calc_fir(2, 0);
        self.t_echo_in[1] += self.calc_fir(1, 1) + self.calc_fir(2, 1);
        self.echo_read(1, ram);
    }

    fn echo_24(&mut self) {
        self.t_echo_in[0] += self.calc_fir(3, 0) + self.calc_fir(4, 0) + self.calc_fir(5, 0);
        self.t_echo_in[1] += self.calc_fir(3, 1) + self.calc_fir(4, 1) + self.calc_fir(5, 1);
    }

    fn echo_25(&mut self) {
        for ch in 0..2 {
            let mut value = self.t_echo_in[ch] + self.calc_fir(6, ch);
            value = value as i16 as i32;
            value += self.calc_fir(7, ch) as i16 as i32;
            self.t_echo_in[ch] = clamp16(value) & !1;
        }
        #[cfg(feature = "profile")]
        {
            use crate::profile::{self, DspEchoSignal, DspEchoSilent};
            // Both FIR results are final, before either channel applies echo volume.
            let input = if self.t_echo_in == [0, 0] {
                DspEchoSilent
            } else {
                DspEchoSignal
            };
            profile::add(input, 1);
        }
    }

    fn echo_output(&self, ch: usize) -> i32 {
        let main = (self.t_main_out[ch] * self.reg_signed(R_MVOLL + ch * 0x10)) >> 7;
        let echo = (self.t_echo_in[ch] * self.reg_signed(R_EVOLL + ch * 0x10)) >> 7;
        clamp16(main as i16 as i32 + echo as i16 as i32)
    }

    fn echo_26(&mut self) {
        self.t_main_out[0] = self.echo_output(0);
        for ch in 0..2 {
            let feedback = (self.t_echo_in[ch] * self.reg_signed(R_EFB)) >> 7;
            let value = self.t_echo_out[ch] + feedback as i16 as i32;
            self.t_echo_out[ch] = clamp16(value) & !1;
        }
    }

    #[cfg(feature = "trace")]
    fn trace_sample(&self) {
        static IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static WINDOW: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
        if std::env::var_os("RETROFLUX_DSPTRACE").is_none() {
            return;
        }
        let window = *WINDOW.get_or_init(|| {
            let env = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(usize::MAX)
            };
            (env("RETROFLUX_DSPTRACE_LO"), env("RETROFLUX_DSPTRACE_HI"))
        });
        let idx = IDX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let detailed = (window.0..=window.1).contains(&idx);
        let mut line = format!(
            "S {idx} pre l={} mo0={} mo1={} ei0={} ei1={}",
            self.t_main_out[0],
            self.t_main_out[0],
            self.t_main_out[1],
            self.t_echo_in[0],
            self.t_echo_in[1],
        );
        if !detailed {
            for voice in &self.voices {
                use std::fmt::Write as _;
                let _ = write!(
                    line,
                    " {:x}:{:x}:{:x}",
                    voice.brr_addr, voice.env, voice.interp_pos
                );
            }
            println!("{line}");
            return;
        }
        use std::fmt::Write as _;
        let _ = write!(
            line,
            " eo0={} eo1={} ehp={}",
            self.t_echo_out[0], self.t_echo_out[1], self.echo_hist_pos
        );
        for (v, voice) in self.voices.iter().enumerate() {
            use std::fmt::Write as _;
            let _ = write!(
                line,
                " | v{v} env={:x} hid={:x} mode={} pos={:x} bp={} ba={:x} bo={} kd={} sr={:x}",
                voice.env,
                voice.hidden_env,
                voice.env_mode as u8,
                voice.interp_pos,
                voice.buf_pos,
                voice.brr_addr,
                voice.brr_offset,
                voice.kon_delay,
                voice.buf[(voice.interp_pos >> 12) as usize + voice.buf_pos]
            );
        }
        println!("{line}");
    }

    fn echo_27(&mut self) {
        #[cfg(feature = "profile")]
        crate::profile::add(crate::profile::Samples, 1);
        #[cfg(feature = "trace")]
        self.trace_sample();
        let left = self.t_main_out[0];
        let right = self.echo_output(1);
        self.t_main_out = [0; 2];
        let (left, right) = if self.regs[R_FLG] & 0x40 != 0 {
            (0, 0)
        } else {
            (left, right)
        };
        if self.out.len() < OUTPUT_FRAMES * 2 {
            self.out.push(left as i16);
            self.out.push(right as i16);
        }
    }

    fn echo_write(&mut self, ch: usize, ram: &mut [u8; 0x10000]) {
        if self.t_echo_enabled & 0x20 == 0 {
            let address = self.echo_ptr(ch);
            let bytes = (self.t_echo_out[ch] as i16).to_le_bytes();
            ram[address] = bytes[0];
            ram[(address + 1) & 0xffff] = bytes[1];
        }
        self.t_echo_out[ch] = 0;
    }

    fn echo_29(&mut self, ram: &mut [u8; 0x10000]) {
        self.t_esa = self.regs[R_ESA];
        if self.echo_offset == 0 {
            self.echo_length = i32::from(self.regs[R_EDL] & 0x0F) * 0x800;
        }
        self.echo_offset += 4;
        if self.echo_offset >= self.echo_length {
            self.echo_offset = 0;
        }
        self.echo_write(0, ram);
        self.t_echo_enabled = self.regs[R_FLG];
    }

    fn echo_30(&mut self, ram: &mut [u8; 0x10000]) {
        self.echo_write(1, ram);
    }
}
