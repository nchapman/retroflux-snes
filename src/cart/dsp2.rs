//! DSP-2 byte stream. Each write extends a packet; a completed packet
//! makes its reply available immediately, including across port mirrors.

use crate::util::boxed_array;

#[derive(Clone)]
pub(crate) struct Dsp2 {
    // Largest packet: overlay opcode, length and two 255-byte bitmaps.
    packet: Box<[u8; 512]>,
    used: u16,
    transparent: u8,
    reply: Box<[u8; 255]>,
    next: u8,
    end: u8,
}

crate::state::record!(Dsp2 {
    packet,
    used,
    transparent,
    reply,
    next,
    end
});

impl Dsp2 {
    pub(super) fn new() -> Self {
        Self {
            packet: boxed_array(0),
            used: 0,
            transparent: 0,
            reply: boxed_array(0),
            next: 0,
            end: 0,
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.next <= self.end && self.transparent < 16 && self.used < self.packet_size()
    }

    fn packet_size(&self) -> u16 {
        let length = u16::from(self.packet[1]);
        match self.packet[0] {
            1 => 33,
            3 => 2,
            5 => 2 + length * 2,
            6 => 2 + length,
            9 => 5,
            13 => 3 + length.div_ceil(2),
            _ => 1,
        }
    }

    pub(super) fn read(&mut self) -> u8 {
        if self.next == self.end {
            return 0xff;
        }
        let value = self.reply[usize::from(self.next)];
        self.next += 1;
        value
    }

    pub(super) fn write(&mut self, byte: u8) {
        self.packet[usize::from(self.used)] = byte;
        self.used += 1;
        if self.used == self.packet_size() {
            self.next = 0;
            self.end = self.execute();
            self.used = 0;
        }
    }

    fn execute(&mut self) -> u8 {
        let data = &self.packet[1..usize::from(self.used)];
        match self.packet[0] {
            1 => {
                // Only planes 0 and 1 vary; the upper pair selects palette 4..7.
                for (row, pixels) in data.as_chunks::<4>().0.iter().enumerate() {
                    for plane in 0..2 {
                        self.reply[row * 2 + plane] =
                            (0..8).fold(0, |bits, x| bits << 1 | ((pixel(pixels, x) >> plane) & 1));
                    }
                    self.reply[16 + row * 2..18 + row * 2].copy_from_slice(&[0xff, 0]);
                }
                32
            }
            3 => {
                self.transparent = data[0] & 15;
                0
            }
            5 => {
                let (back, front) = data[1..].split_at(usize::from(data[0]));
                for (i, (&bg, &fg)) in back.iter().zip(front).enumerate() {
                    let mut mask = 0;
                    if fg >> 4 == self.transparent {
                        mask |= 0xf0;
                    }
                    if fg & 15 == self.transparent {
                        mask |= 15;
                    }
                    self.reply[i] = bg & mask | fg & !mask;
                }
                data[0]
            }
            6 => {
                for (i, byte) in data[1..].iter().rev().enumerate() {
                    self.reply[i] = byte.rotate_left(4);
                }
                data[0]
            }
            9 => {
                let a = u16::from_le_bytes([data[0], data[1]]);
                let b = u16::from_le_bytes([data[2], data[3]]);
                self.reply[..4].copy_from_slice(&(u32::from(a) * u32::from(b)).to_le_bytes());
                4
            }
            13 => {
                // The input width counts pixels, the output width counts bytes.
                // Sample in 16.16, including the extra half-byte in the divisor.
                let width = usize::from(data[0]);
                let bytes = usize::from(data[1]);
                let step = if width <= bytes {
                    1 << 16
                } else {
                    (width << 17) / (2 * bytes + 1)
                };
                let sample = |x| pixel(&data[2..], (x * step) >> 16);
                for i in 0..bytes {
                    self.reply[i] = sample(2 * i) << 4 | sample(2 * i + 1);
                }
                data[1]
            }
            _ => 0, // no reply, including the $0f sync command
        }
    }
}

fn pixel(bytes: &[u8], x: usize) -> u8 {
    let pair = bytes.get(x / 2).copied().unwrap_or(0);
    if x & 1 == 0 { pair >> 4 } else { pair & 15 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exchange(dsp: &mut Dsp2, request: &[u8], expected: &[u8]) {
        for &byte in request {
            dsp.write(byte);
        }
        for &byte in expected {
            assert_eq!(dsp.read(), byte);
        }
        assert_eq!(dsp.read(), 0xff);
    }

    #[test]
    fn overlay_selects_each_nibble_independently_and_reverse_swaps_pixels() {
        let mut dsp = Dsp2::new();
        exchange(&mut dsp, &[3, 0xfa], &[]);
        exchange(&mut dsp, &[5, 2, 0x12, 0x34, 0xa7, 0x8a], &[0x17, 0x84]);
        exchange(&mut dsp, &[6, 2, 0x12, 0x34], &[0x43, 0x21]);
        exchange(&mut dsp, &[9, 255, 255, 255, 255], &[1, 0, 254, 255]);
    }

    #[test]
    fn tile_planes_and_fractional_sampling_are_msb_first() {
        let mut dsp = Dsp2::new();
        let mut request = [0; 33];
        request[..5].copy_from_slice(&[1, 0x12, 0x30, 0x04, 0x01]);
        let mut tile = [0; 32];
        tile[..2].copy_from_slice(&[0xa1, 0x60]);
        tile[16..].copy_from_slice(&[0xff, 0].repeat(8));
        exchange(&mut dsp, &request, &tile);
        exchange(&mut dsp, &[13, 7, 2, 0x12, 0x34, 0x56, 0x78], &[0x13, 0x60]);
    }

    #[test]
    fn empty_and_maximum_packets_leave_the_parser_synchronized() {
        let mut dsp = Dsp2::new();
        exchange(&mut dsp, &[5, 0, 6, 0, 13, 0, 0, 15], &[]);
        let mut packet = [255; 512];
        packet[0] = 5;
        exchange(&mut dsp, &packet, &[255; 255]);
        exchange(&mut dsp, &[6, 1, 0x12], &[0x21]);
    }
}
