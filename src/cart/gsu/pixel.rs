use super::{Gsu, SCBR, SCMR};

impl Gsu {
    pub(super) fn set_color(&mut self, mut color: u8) {
        if self.plot_mode & 4 != 0 {
            color = (color >> 4) * 17;
        }
        self.color = if self.plot_mode & 8 != 0 {
            self.color & 0xf0 | color & 15
        } else {
            color
        };
    }

    /// The normal bitmap is tiled in columns. OBJ layout instead uses
    /// four 128x128 quadrants of row-major tiles.
    pub(super) fn pixel(&mut self, ram: &mut [u8], read: bool) -> u16 {
        let x = usize::from(self.r[1] & 255);
        let y = usize::from(self.r[2] & 255);
        let mode = self.ports[SCMR];
        let planes = match mode & 3 {
            0 => 2,
            3 => 8,
            _ => 4,
        };
        let rows = match mode & 0x24 {
            0 => 16,
            4 => 20,
            0x20 => 24,
            _ => 32,
        };
        let mut color = self.color;
        if !read {
            self.r[1] = self.r[1].wrapping_add(1);
            let mask = if planes == 8 && self.plot_mode & 8 == 0 {
                255
            } else {
                15
            };
            if self.plot_mode & 1 == 0 && color & mask == 0 {
                return 0;
            }
            if self.plot_mode & 2 != 0 && planes != 8 && (x ^ y) & 1 != 0 {
                color >>= 4;
            }
        }
        let tile = if rows == 32 || self.plot_mode & 16 != 0 {
            (y / 128) * 512 + (x / 128) * 256 + (y / 8 % 16) * 16 + x / 8 % 16
        } else {
            x / 8 * rows + y / 8
        };
        let size = if rows == 32 {
            32768
        } else {
            32 * rows * 8 * planes
        };
        let base = (usize::from(self.ports[SCBR]) * 1024).min(ram.len() - size);
        let row = base + tile * 8 * planes + y % 8 * 2;
        let bit = 0x80 >> (x % 8);
        let mut result = 0;
        for plane in 0..planes {
            let byte = &mut ram[(row + plane / 2 * 16 + plane % 2) & 0x1ffff];
            if read {
                result |= u16::from(*byte & bit != 0) << plane;
            } else if color & (1 << plane) != 0 {
                *byte |= bit;
            } else {
                *byte &= !bit;
            }
        }
        result
    }
}
