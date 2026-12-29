//! Normal transfers run to completion on the final destination write. In
//! character mode either a BW-RAM read or four pixel blocks supply a tile.

use super::{Board, Cartridge};

impl Board {
    pub(super) fn dma_trigger(&mut self, port: usize, cart: &mut Cartridge) {
        let control = self.regs[0x30];
        if control & 0x80 == 0 {
            return;
        }
        match (control & 0x30, port) {
            (0x30, 0x36) => {
                self.character_block = 1;
                self.request_main(0x20);
            }
            (0x20, 0x4f) => self.push_pixels(),
            (0 | 0x10, 0x36) if control & 4 == 0 => self.transfer(cart, false),
            (0 | 0x10, 0x37) if control & 4 != 0 => self.transfer(cart, true),
            _ => {}
        }
    }

    fn transfer(&mut self, cart: &mut Cartridge, to_bw: bool) {
        let source = self.address(0x32);
        let destination = self.address(0x35);
        let kind = self.regs[0x30] & 3;
        // Normal DMA has narrower I-RAM address and count registers than
        // the character converters. Mask once, not after every byte.
        let src_mask = match kind {
            0 => 0xff_ffff,
            1 => cart.sram_mask(),
            _ => 0x3ff,
        };
        let dst_mask = if to_bw { cart.sram_mask() } else { 0x3ff };
        let length = usize::from(self.word(0x38)) & src_mask & dst_mask;
        let src = source & src_mask;
        let dst = destination & dst_mask;
        // Snapshot the input before writing: same-memory transfers may
        // overlap. Resolve the starting ROM window only once per transfer.
        let data: Vec<u8> = match kind {
            0 => self.mapped_dma(src, length, cart),
            1 => (src..src + length).map(|i| self.bw_read(i, cart)).collect(),
            _ => self.iram[src..src + length].to_vec(),
        };
        if to_bw {
            for (i, value) in data.into_iter().enumerate() {
                self.bw_write(dst + i, value, cart);
            }
        } else {
            self.iram[dst..dst + length].copy_from_slice(&data);
        }
        self.request_secondary(0x20);
    }

    fn depth(&self) -> usize {
        8 >> (self.regs[0x31] & 3).min(2)
    }

    fn push_pixels(&mut self) {
        let block = usize::from(self.character_block & 7);
        self.pixels[block * 16..block * 16 + 16].copy_from_slice(&self.regs[0x40..0x50]);
        self.character_block = ((block + 1) % 8) as u8;
        if block % 4 == 3 {
            let tile = block / 4;
            let depth = self.depth();
            let dst = usize::from(self.word(0x35)) + tile * depth * 8;
            let pixels = &self.pixels[tile * 64..][..64];
            draw_tile(&mut self.iram, dst, depth, |x, y| pixels[8 * y + x]);
        }
    }

    pub(super) fn character_read(&mut self, index: usize, cart: &Cartridge) -> u8 {
        let depth = self.depth();
        let bytes = depth * 8;
        let within = index % bytes;
        let dst = usize::from(self.word(0x35));
        if within == 0 {
            let columns = 1 << ((self.regs[0x31] >> 2) & 7).min(5);
            let origin = self.address(0x32);
            let tile = (index.wrapping_sub(origin) & cart.sram_mask()) / bytes;
            let first = origin + tile / columns * columns * bytes + tile % columns * depth;
            draw_tile(&mut self.iram, dst, depth, |x, y| {
                let bit = x * depth;
                cart.sram_read(first + y * columns * depth + bit / 8) >> (bit % 8)
            });
        }
        self.iram[(dst + within) & 0x7ff]
    }
}

// Each pair of bit planes occupies 16 bytes, interleaved by row. The
// leftmost pixel contributes the most significant bit of every plane.
fn draw_tile(iram: &mut [u8; 2048], dst: usize, depth: usize, pixel: impl Fn(usize, usize) -> u8) {
    for y in 0..8 {
        let row: [u8; 8] = std::array::from_fn(|x| pixel(x, y));
        for plane in 0..depth {
            let offset = (plane / 2) * 16 + y * 2 + plane % 2;
            iram[(dst + offset) & 0x7ff] = row
                .iter()
                .fold(0, |bits, p| (bits << 1) | ((p >> plane) & 1));
        }
    }
}
