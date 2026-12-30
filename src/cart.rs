//! Cartridge image: header validation, memory layout and battery RAM.
//!
//! Unsupported coprocessors are rejected rather than silently mis-mapped.

mod c4;
mod device;
mod dsp1;
mod dsp2;
mod dsp4;
mod gsu;
mod quirks;
mod sdd1;
mod seta;
mod spc7110;
mod srtc;

use device::Device;
use quirks::Quirks;

use std::fmt;
use std::sync::Arc;

/// Maximum supported ROM image size (6 MiB, the addressable extent).
pub(crate) const MAX_ROM_SIZE: usize = 0x60_0000;

/// Cartridge memory layout seen by the CPU bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// 32 KiB banks visible at `$8000-$FFFF` of every bank.
    LoRom,
    /// 64 KiB banks visible across the whole bank.
    HiRom,
}

/// Why an image was refused.
#[derive(Debug)]
pub(crate) enum CartError {
    /// The image is empty, too small to hold a header, or implausibly large.
    Size(usize),
    /// The image declares a board this machine does not implement.
    UnsupportedBoard(String),
}

impl fmt::Display for CartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(size) => write!(f, "unsupported ROM image size {size:#x}"),
            Self::UnsupportedBoard(name) => write!(f, "unsupported cartridge board: {name}"),
        }
    }
}

impl std::error::Error for CartError {}

/// An immutable program image plus its decoded mapping.
#[derive(Clone)]
pub(crate) struct Cartridge {
    // Restore candidates share the immutable image, not the writable RAM.
    rom: Arc<[u8]>,
    pub(crate) device: Device,
    pub(crate) image_hash: [u8; 32],
    layout: Layout,
    /// Mirrored ROM block base for each CPU bank.
    rom_banks: [u32; 256],
    /// Host-owned prefix of the board RAM.
    battery: usize,
    pub(crate) sa1: bool,
    pub(crate) broadcast: bool,
    /// Mapped RAM, with a one-byte read placeholder for boards without RAM.
    sram: Vec<u8>,
    /// Mask applied to battery RAM addresses.
    sram_mask: usize,
    /// True when the header sizes allow battery RAM to also appear at
    /// `$8000-$FFFF` of banks `$70-$7D`.
    sram_full_half: bool,
    /// Slotted 24 Mbit boards leave the full-bank ROM windows disconnected.
    slotted: bool,
    /// True when the header's region code selects the PAL video system.
    pal: bool,
    quirks: Quirks,
    /// Bytes of the image that exist (rounded up to 8 KiB units).
    size: usize,
}

impl Cartridge {
    /// Decode a raw `.sfc`/`.smc` image previously stripped of archives.
    pub(crate) fn load(image: &[u8]) -> Result<Self, CartError> {
        if image.is_empty() || image.len() > MAX_ROM_SIZE {
            return Err(CartError::Size(image.len()));
        }
        let rom = strip_copier_header(image);
        if rom.len() < 0x8000 {
            return Err(CartError::Size(image.len()));
        }
        // Standard big-first ExHiROM places the reset bank and header in
        // the second chip. Inspect its board type before accepting the image.
        let extended = rom.len() >= 0x41_0000
            && !matches!(&rom[0xffd5..=0xffd6], [0x3a, 0xf5 | 0xf9])
            && rom[0x40_ffd5] == 0x35
            && rom[0x40_ffd7] == 13
            && rom[0x40_fffd] & 0x80 != 0;
        let (layout, header) = if extended {
            (
                Layout::HiRom,
                Header::parse(&rom[0x40_0000..], Layout::HiRom),
            )
        } else {
            let layout = detect_layout(rom);
            (layout, Header::parse(rom, layout))
        };
        let sa1 = layout == Layout::LoRom
            && header.map_mode == 0x23
            && matches!(header.chip, 0x34 | 0x35);
        let broadcast = layout == Layout::LoRom
            && header.map_mode == 0x30
            && header.chip == 0xe5
            && rom.len() == 0x10_0000
            && header.sram_size == 5;
        let mut device = header.device(layout, rom.len())?;
        // Format signatures, independent of the internal SNES title. This
        // is a supplied stand-alone base cassette, not a slot cartridge.
        let adx = layout == Layout::LoRom
            && header.chip == 0
            && rom.len() == 0x4_0000
            && rom.starts_with(b"BANDAI SFC-ADX")
            && rom[0x10..].starts_with(b"SFC-ADX BACKUP");
        if adx {
            device = Device::Adx(crate::util::boxed_array(crate::system::SRAM_FILL));
        }
        let size = (rom.len() + 0x1fff) & !0x1fff;
        let gsu = matches!(device, Device::Gsu(_));
        let sram_len = if gsu {
            0x20000
        } else if device.is_seta() {
            4096
        } else if adx {
            0x8000
        } else if header.sram_size == 0 {
            0
        } else {
            (1usize << (header.sram_size + 3)) * 128
        };
        // The extended product code's Z class identifies a memory-pack slot.
        // With no pack, the 24 Mbit board still has three 1 MiB ROM windows.
        let slotted = layout == Layout::LoRom
            && rom.len() == 0x30_0000
            && header.map_mode == 0x30
            && header.chip == 2
            && rom[0x7fda] == 0x33
            && rom[0x7fb2] == b'Z';
        let battery = if gsu {
            // The expansion RAM exponent describes the backed portion,
            // not the two 64 KiB work banks. Older headers imply 32 KiB.
            let exponent = if header.maker == 0x33 { rom[0x7fbd] } else { 5 };
            if header.chip >= 0x15 && (1..=7).contains(&exponent) {
                1024 << exponent
            } else {
                0
            }
        } else if device.is_seta()
            || broadcast
            || (sa1 && header.chip == 0x35)
            || matches!(device, Device::Spc7110(_))
            || adx
            || header.chip == 2
            || (!matches!(device, Device::None) && header.chip & 15 == 5)
        {
            sram_len
        } else {
            0
        };
        let sram_full_half = header.rom_size <= 11 && (device.is_seta() || header.sram_size <= 5);
        // The reference reads a fixed-size ROM buffer: bytes beyond the
        // file are zero up to the calculated size.
        let mut rom = rom.to_vec();
        rom.resize(size, 0);
        Ok(Self {
            rom: rom.into(),
            device,
            image_hash: *blake3::hash(image).as_bytes(),
            layout,
            slotted,
            rom_banks: std::array::from_fn(|bank| {
                let base = match layout {
                    Layout::LoRom if slotted && (0x80..0xa0).contains(&bank) => {
                        0x20_0000 + (bank - 0x80) * 0x8000
                    }
                    Layout::LoRom => mirror(size, (bank & 0x7f) * 0x8000),
                    Layout::HiRom if extended => {
                        let offset = (bank & 0x3f) * 0x1_0000;
                        if bank < 0x80 {
                            0x40_0000 + mirror(size - 0x40_0000, offset)
                        } else {
                            offset
                        }
                    }
                    Layout::HiRom => mirror(size, bank * 0x1_0000),
                };
                base as u32
            }),
            battery,
            sa1,
            broadcast,
            // Boards without RAM expose a single read-only placeholder byte.
            sram: vec![0; sram_len.max(1)],
            sram_mask: sram_len.saturating_sub(1),
            sram_full_half,
            pal: header.pal,
            quirks: header.quirks,
            size,
        })
    }

    #[cfg(test)]
    pub(crate) fn layout(&self) -> Layout {
        self.layout
    }

    pub(crate) fn pal(&self) -> bool {
        self.pal
    }

    /// H-count at which this title's lines are rendered.
    pub(crate) fn render_start(&self) -> i32 {
        self.quirks.render_start
    }

    pub(crate) fn sram_fill(&self) -> u8 {
        if let Some(fill) = self.quirks.sram_fill {
            fill
        } else if self.broadcast || self.device.is_seta() {
            0
        } else {
            crate::system::SRAM_FILL
        }
    }

    pub(crate) fn clear_sram(&mut self) {
        let fill = self.sram_fill();
        self.sram.fill(fill);
    }

    pub(crate) fn battery_bytes(&self) -> usize {
        self.battery
    }

    /// Only volatile board RAM is part of a machine snapshot. The no-RAM
    /// placeholder is constant and the host owns the battery region.
    pub(crate) fn volatile_bytes(&self) -> usize {
        if self.has_sram() {
            self.sram.len() - self.battery
        } else {
            0
        }
    }

    /// Cartridge RAM, initially filled with the power-on pattern.
    pub(crate) fn sram(&self) -> &[u8] {
        &self.sram
    }

    pub(crate) fn sram_mut(&mut self) -> &mut [u8] {
        &mut self.sram
    }

    /// Whether the cartridge carries save or work RAM.
    pub(crate) fn has_sram(&self) -> bool {
        self.sram_mask != 0
    }

    /// Mask applied to battery RAM offsets.
    pub(crate) fn sram_mask(&self) -> usize {
        self.sram_mask
    }

    /// Super FX RAM uses direct bank windows rather than the normal
    /// LoROM SRAM address transform. CPU fetch and HDMA share this path.
    pub(crate) fn direct_ram(&self) -> bool {
        self.is_gsu() || self.sram_mask & 0x0fff != 0x0fff
    }

    /// Unmasked battery RAM offset for a bus address, or `None` when the
    /// address is not mapped to battery RAM.
    pub(crate) fn sram_index(&self, address: u32) -> Option<usize> {
        let bank = (address >> 16) as u8;
        let offset = address & 0xffff;
        if self.is_gsu() {
            return match bank & 0x7f {
                0..=0x3f if (0x6000..0x8000).contains(&offset) => Some((offset - 0x6000) as usize),
                0x70 | 0x71 => Some(address as usize & 0x1ffff),
                _ => None,
            };
        }
        if self.broadcast {
            return ((0x10..=0x17).contains(&bank) && offset & 0xf000 == 0x5000)
                .then(|| (usize::from(bank - 0x10) << 12) | (offset as usize & 0xfff));
        }
        if matches!(self.device, Device::Sdd1(_)) {
            let mapped = match bank {
                0x70..=0x7d => offset < 0x8000,
                0xa0..=0xbf => (0x6000..0x8000).contains(&offset),
                _ => false,
            };
            return mapped.then(|| ((u32::from(bank) << 15) | offset) as usize);
        }
        if self.is_spc7110() {
            return (matches!(bank, 0 | 0x30) && (0x6000..0x8000).contains(&offset))
                .then_some((offset & 0x1fff) as usize);
        }
        if self.is_adx() {
            return match bank & 0x7f {
                0x60..=0x63 if offset >= 0x8000 => Some(offset as usize - 0x8000),
                0x70..=0x73 if (0x8000..0xc000).contains(&offset) => Some(offset as usize - 0x4000),
                _ => None,
            };
        }
        match self.layout {
            Layout::LoRom => {
                let hi = if self.sram_full_half { 0xffff } else { 0x7fff };
                let mapped = match bank {
                    0x70..=0x7d => offset <= hi,
                    0xf0..=0xff => self.has_sram() && offset <= hi,
                    _ => false,
                };
                mapped.then(|| ((u32::from(bank) << 15) | offset & 0x7fff) as usize)
            }
            Layout::HiRom => {
                let mapped = matches!(bank, 0x20..=0x3f | 0xa0..=0xbf)
                    && (0x6000..=0x7fff).contains(&offset);
                mapped
                    .then(|| ((offset & 0x7fff) - 0x6000 + (u32::from(bank & 0x1f) << 13)) as usize)
            }
        }
    }

    /// Read battery RAM at an unmasked offset.
    pub(crate) fn sram_read(&self, index: usize) -> u8 {
        self.sram[index & self.sram_mask]
    }

    /// Whether battery RAM accepts writes.
    pub(crate) fn sram_writable(&self) -> bool {
        self.sram_mask != 0
    }

    /// Write battery RAM at an unmasked offset.
    pub(crate) fn sram_write(&mut self, index: usize, value: u8) {
        if self.sram_writable() {
            self.sram[index & self.sram_mask] = value;
        }
    }

    /// Read two consecutive battery RAM bytes starting at an unmasked
    /// offset, as a direct word access does: the second byte follows the
    /// first in the buffer for large chips and wraps through the mask for
    /// small ones.
    pub(crate) fn sram_read_word(&self, index: usize) -> u16 {
        let mask = self.sram_mask;
        let low = self.sram[index & mask];
        let high = if mask >= 0x0fff {
            self.sram.get((index & mask) + 1).copied().unwrap_or(0)
        } else {
            self.sram[(index & mask).wrapping_add(1) & mask]
        };
        u16::from(low) | u16::from(high) << 8
    }

    pub(crate) fn write_device(&mut self, offset: u16, value: u8) -> bool {
        self.device.write(offset, value, &self.rom, &mut self.sram)
    }

    /// The ROM image.
    pub(crate) fn rom(&self) -> &[u8] {
        &self.rom
    }

    /// Size rounded up to 8 KiB units, which bounds the mirrored image.
    #[cfg(any(test, not(any(feature = "trace", feature = "registers"))))]
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// Read two consecutive ROM bytes at an unmasked offset, zero beyond
    /// the image.
    pub(crate) fn rom_read_word(&self, index: usize) -> u16 {
        u16::from(self.rom.get(index).copied().unwrap_or(0))
            | u16::from(self.rom.get(index + 1).copied().unwrap_or(0)) << 8
    }

    pub(crate) fn is_gsu(&self) -> bool {
        matches!(self.device, Device::Gsu(_))
    }

    pub(crate) fn end_scanline(&mut self) {
        if let Device::Gsu(gsu) = &mut self.device {
            gsu.end_scanline(&self.rom, &mut self.sram);
        }
    }

    pub(crate) fn is_spc7110(&self) -> bool {
        matches!(self.device, Device::Spc7110(_))
    }

    pub(crate) fn device_read(&mut self, port: u16, open: u8) -> u8 {
        self.device.read(port, &self.sram, &self.rom, open)
    }

    pub(crate) fn mapped_rom(&self, address: u32) -> Option<usize> {
        if let Device::Spc7110(chip) = &self.device {
            return chip.map(address, self.size);
        }
        Some(self.rom_index(address))
    }

    pub(crate) fn is_adx(&self) -> bool {
        matches!(self.device, Device::Adx(_))
    }

    pub(crate) fn rom_connected(&self, bank: u8, offset: u16) -> bool {
        match self.device {
            Device::Adx(_) => false,
            Device::Sdd1(_) => matches!(bank, 0x60..=0x7d | 0xc0..=0xff),
            _ => !self.slotted && (offset >= 0x8000 || !self.device.is_seta_dsp()),
        }
    }

    /// ROM position for a bus address in the ROM area. Both layouts of a
    /// cartridge of non power-of-two size are mirrored a block at a time
    /// (32 KiB for LoROM, 64 KiB for HiROM), the way the address decoder
    /// wires the chip enables, so the mirror wraps before the offset
    /// within the block is added.
    #[inline]
    pub(crate) fn rom_index(&self, address: u32) -> usize {
        let bank = (address >> 16) as u8;
        if self.is_gsu() && bank & 0x40 != 0 {
            return mirror(self.size, address as usize & 0x1fffff);
        }
        if let Device::Sdd1(regs) = &self.device
            && matches!(bank, 0x60..=0x7d | 0xc0..=0xff)
        {
            // $60-$7D expose a fixed linear ROM window; $C0-$FF use four
            // independently selected 1 MiB pages instead of LoROM halves.
            let base = if bank >= 0xc0 {
                let page = regs[4 + usize::from((bank >> 4) & 3)] & 7;
                (usize::from(page) << 20) | (usize::from(bank & 15) << 16)
            } else {
                usize::from(bank - 0x60) << 16
            };
            return mirror(self.size, base) + usize::from(address as u16);
        }
        let mask = match self.layout {
            Layout::LoRom => 0x7fff,
            Layout::HiRom => 0xffff,
        };
        self.rom_banks[usize::from(bank)] as usize + (address & mask) as usize
    }

    /// The pin consumes $4801 on general DMA, even when the channel does
    /// not use a fixed ROM source. $4800 is a separate persistent latch.
    pub(crate) fn start_sdd1_dma(&mut self, source: Option<usize>) -> Option<sdd1::Decoder> {
        let Device::Sdd1(regs) = &mut self.device else {
            return None;
        };
        if std::mem::take(&mut regs[1]) == 0 {
            return None;
        }
        Some(sdd1::Decoder::new(&self.rom, source?))
    }

    /// Read a byte from ROM. `offset` is the unmapped linear image position,
    /// which may exceed `size`; mirroring follows the board's address lines.
    pub(crate) fn read(&self, offset: usize) -> u8 {
        // The expanded SPC7110 program socket is outside the loaded image.
        // It reads zero, not a mirror of a populated data page.
        if offset >= self.size && self.is_spc7110() {
            return 0;
        }
        self.rom[mirror(self.size, offset)]
    }
}

/// Reflect an address beyond the image back into it the way the cartridge's
/// address decoder does for non power-of-two ROM sizes.
pub(crate) fn mirror(size: usize, pos: usize) -> usize {
    if size == 0 {
        return 0;
    }
    if pos < size {
        return pos;
    }
    let mut mask = 1usize << (usize::BITS - 1 - pos.leading_zeros());
    while pos & mask == 0 {
        mask >>= 1;
    }
    if size <= (pos & mask) {
        mirror(size, pos - mask)
    } else {
        mask + mirror(size - mask, pos - mask)
    }
}

fn strip_copier_header(image: &[u8]) -> &[u8] {
    // Only images whose size is off by exactly 512 bytes from an 8 KiB
    // multiple can carry a copier header.
    if image.len() % 0x2000 != 512 {
        return image;
    }
    let body = &image[512..];
    let plain = max_score(image, 0).max(0);
    let zeros = image[..512].iter().filter(|&&b| b == 0).count();
    let headered = max_score(body, 0)
        + if (image.len() - 512) & 0xffff == 0 {
            2
        } else {
            -2
        }
        + if zeros >= 0x1e0 { 2 } else { -2 };
    if headered > plain { body } else { image }
}

/// Highest of the HiROM and LoROM header plausibility scores. The image
/// behaves like the reference's fixed-size ROM buffer: bytes beyond the
/// file read as zero.
fn max_score(rom: &[u8], size: usize) -> i32 {
    let rom = padded(rom);
    score_hi(&rom, size, 0).max(score_lo(&rom, size, 0))
}

/// The image followed by zeros up to the largest header position read.
fn padded(rom: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; MAX_ROM_SIZE];
    buf[..rom.len()].copy_from_slice(rom);
    buf
}

fn detect_layout(rom: &[u8]) -> Layout {
    let size = (rom.len() + 0x1fff) & !0x1fff;
    let rom = padded(rom);
    if score_lo(&rom, size, 0) >= score_hi(&rom, size, 0) {
        Layout::LoRom
    } else {
        Layout::HiRom
    }
}

fn all_ascii(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| (0x20..=0x7f).contains(&b))
}

/// Header plausibility for a HiROM image whose header lies at
/// `offset + 0xFFC0` (`offset` is zero except for extended formats).
/// `size` is the calculated ROM size, which is zero while the presence of
/// a copier header is still being decided.
fn score_hi(rom: &[u8], size: usize, offset: usize) -> i32 {
    let b = &rom[offset + 0xff00..];
    let mut score = 0;
    if b[0xd7] == 13 && size > 0x40_0000 {
        score += 3;
    }
    if b[0xd5] & 1 != 0 {
        score += 2;
    }
    if b[0xd5] == 0x23 {
        score -= 2;
    }
    if b[0xd4] == 0x20 {
        score += 2;
    }
    score += checksum_score(&b[0xdc..0xe0]);
    if b[0xda] == 0x33 {
        score += 2;
    }
    if b[0xd5] & 0xf < 4 {
        score += 2;
    }
    if b[0xfd] & 0x80 == 0 {
        score -= 6;
    }
    if u16::from_le_bytes([b[0xfc], b[0xfd]]) > 0xffb0 {
        score -= 2;
    }
    if size > 0x30_0000 {
        score += 4;
    }
    if b[0xd7] > 12 {
        score -= 1;
    }
    if !all_ascii(&b[0xb0..0xb6]) {
        score -= 1;
    }
    if !all_ascii(&b[0xc0..0xdb]) {
        score -= 1;
    }
    score
}

/// Header plausibility for a LoROM image whose header lies at
/// `offset + 0x7FC0`.
fn score_lo(rom: &[u8], size: usize, offset: usize) -> i32 {
    let b = &rom[offset + 0x7f00..];
    let mut score = 0;
    if b[0xd5] & 1 == 0 {
        score += 3;
    }
    if b[0xd5] == 0x23 {
        score += 2;
    }
    score += checksum_score(&b[0xdc..0xe0]);
    if b[0xda] == 0x33 {
        score += 2;
    }
    if b[0xd5] & 0xf < 4 {
        score += 2;
    }
    if b[0xfd] & 0x80 == 0 {
        score -= 6;
    }
    if u16::from_le_bytes([b[0xfc], b[0xfd]]) > 0xffb0 {
        score -= 2;
    }
    if size <= 0x100_0000 {
        score += 2;
    }
    if !(7..=12).contains(&b[0xd7]) {
        score -= 1;
    }
    if !all_ascii(&b[0xb0..0xb6]) {
        score -= 1;
    }
    if !all_ascii(&b[0xc0..0xdb]) {
        score -= 1;
    }
    score
}

fn checksum_score(bytes: &[u8]) -> i32 {
    let sum = u16::from_le_bytes([bytes[0], bytes[1]])
        .wrapping_add(u16::from_le_bytes([bytes[2], bytes[3]]));
    if sum == 0xffff {
        2 + i32::from(u16::from_le_bytes([bytes[2], bytes[3]]) != 0)
    } else {
        0
    }
}

struct Header {
    map_mode: u8,
    chip: u8,
    maker: u8,
    rom_size: u8,
    sram_size: u8,
    pal: bool,
    quirks: Quirks,
}

impl Header {
    fn parse(rom: &[u8], layout: Layout) -> Self {
        let base = match layout {
            Layout::LoRom => 0x7fc0,
            Layout::HiRom => 0xffc0,
        };
        if rom.len() < base + 0x40 {
            return Self {
                map_mode: 0,
                chip: 0,
                maker: 0,
                rom_size: 0,
                sram_size: 0,
                pal: false,
                quirks: Quirks::default(),
            };
        }
        let h = &rom[base..];
        let map_mode = h[0x15];
        let chip = h[0x16];
        let region = h[0x19];
        let title = std::array::from_fn(|i| h[i]);
        Self {
            map_mode,
            chip,
            maker: h[0x1a],
            rom_size: h[0x17],
            sram_size: h[0x18].min(9),
            pal: (2..=12).contains(&region) || region == 18,
            quirks: Quirks::find(&title, &rom[base - 14..base - 10]),
        }
    }

    fn device(&self, layout: Layout, size: usize) -> Result<Device, CartError> {
        let id = (u16::from(self.chip) << 8) | u16::from(self.map_mode);
        let name = match id {
            0x0530 if self.maker == 0xb2 => "DSP-3",
            0x0330 if layout == Layout::LoRom => return Ok(Device::Dsp4(Box::default())),
            0x0320 | 0x0530 if layout == Layout::LoRom => {
                let mapping = if size > 0x10_0000 {
                    dsp1::Mapping::Large
                } else {
                    dsp1::Mapping::Small
                };
                return Ok(Device::Dsp1(mapping, Box::default()));
            }
            0x0321 | 0x0331 | 0x0521 | 0x0531 if layout == Layout::HiRom => {
                return Ok(Device::Dsp1(dsp1::Mapping::Hi, Box::default()));
            }
            0x0520 if layout == Layout::LoRom => return Ok(Device::Dsp2(dsp2::Dsp2::new())),
            0x2530 if layout == Layout::LoRom => {
                return Ok(Device::Obc1(crate::util::boxed_array(0xff)));
            }
            0x0300..=0x03ff | 0x0500..=0x05ff => "DSP",
            0x5535 if layout == Layout::HiRom => return Ok(Device::Clock(srtc::Clock::new())),
            0x5535 => "S-RTC",
            0xf53a | 0xf93a if layout == Layout::HiRom && size > 0x10_0000 => {
                return Ok(Device::Spc7110(Box::new(spc7110::Spc7110::new(
                    self.chip == 0xf9,
                    self.rom_size >= 13,
                ))));
            }
            0xf53a | 0xf93a => "SPC7110",
            0x2530 => "OBC1",
            0x3423 | 0x3523 if layout == Layout::LoRom => return Ok(Device::None),
            0x3423 | 0x3523 => "SA-1",
            0x1320 | 0x1420 | 0x1520 | 0x1a20 | 0x1330 | 0x1430 | 0x1530 | 0x1a30 => {
                if layout == Layout::LoRom && size <= 0x200000 {
                    return Ok(Device::Gsu(Box::default()));
                }
                "SuperFX"
            }
            0x4332 | 0x4532 if layout == Layout::LoRom => return Ok(Device::Sdd1(sdd1::RESET)),
            0x4332 | 0x4532 => "S-DD1",
            0xf530 if layout == Layout::LoRom => return Ok(Device::St018),
            0xf630 if layout == Layout::LoRom => {
                return Ok(if self.rom_size == 9 {
                    Device::St011(seta::St011::new())
                } else {
                    Device::St010(seta::St010::default())
                });
            }
            0xf530 => "ST018",
            0xf630 => "ST010/ST011",
            0xf320 if layout == Layout::LoRom => return Ok(Device::C4(c4::C4::new())),
            0xf320 => "C4",
            0xe320 | 0x3220 | 0x3020 | 0x2020 | 0x3530 => "DSP",
            0x2820 | 0x2a20 => "DSP",
            _ => return Ok(Device::None),
        };
        Err(CartError::UnsupportedBoard(name.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(size: usize) -> Vec<u8> {
        vec![0u8; size]
    }

    #[test]
    fn mirror_wraps_non_power_of_two_images_like_address_lines() {
        // A 1.5 MiB image: banks 48-63 repeat banks 16-31.
        assert_eq!(mirror(0x18_0000, 0x17_ffff), 0x17_ffff);
        assert_eq!(mirror(0x18_0000, 0x18_0000), 0x10_0000);
        assert_eq!(mirror(0x18_0000, 0x2f_ffff), 0x0f_ffff);
        assert_eq!(mirror(0x10_0000, 0x10_0000), 0);
        assert_eq!(mirror(0, 0x1234), 0);
    }

    #[test]
    fn tiny_images_are_refused() {
        assert!(matches!(Cartridge::load(&[]), Err(CartError::Size(0))));
        assert!(matches!(
            Cartridge::load(&image(0x100)),
            Err(CartError::Size(0x100))
        ));
    }

    #[test]
    fn duplicated_small_lorom_header_does_not_get_a_large_image_bonus() {
        let mut rom = image(0x8_0000);
        for base in [0x7fc0, 0xffc0] {
            let h = &mut rom[base..];
            h[..21].fill(b' ');
            h[0x15] = 0x20;
            h[0x17] = 9;
            h[0x1e..0x20].fill(0xff);
            h[0x3d] = 0x80;
        }
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.layout(), Layout::LoRom);
        assert_eq!(cart.rom_index(0x008000), 0);
    }

    #[test]
    fn broadcast_base_cartridge_maps_eight_battery_pages_below_rom() {
        let mut rom = image(0x10_0000);
        rom[0x7fb0..0x7fd5].fill(b' ');
        rom[0x7fd5..0x7fd9].copy_from_slice(&[0x30, 0xe5, 10, 5]);
        rom[0x7ffd] = 0x80;
        let mut sys = crate::System::new(Cartridge::load(&rom).unwrap());
        assert_eq!(sys.cart.battery_bytes(), 0x8000);
        for page in 0..8 {
            let address = 0x105000 + (page << 16);
            assert_eq!(sys.peek(address), 0);
            sys.poke(0x80 + page as u8, address);
            assert_eq!(sys.cart.sram()[page as usize * 4096], 0x80 + page as u8);
        }
        // Ordinary LoROM RAM aliases must not overwrite the base cassette.
        sys.poke(0xff, 0x700000);
        sys.soft_reset();
        assert_eq!(sys.peek(0x105000), 0x80);
        assert_eq!(sys.peek(0x175000), 0x87);
    }

    #[test]
    fn standalone_adx_base_does_not_mirror_its_program_into_empty_slots() {
        let mut rom = image(0x4_0000);
        rom[..14].copy_from_slice(b"BANDAI SFC-ADX");
        rom[0x10..0x1e].copy_from_slice(b"SFC-ADX BACKUP");
        rom[0x7fd5] = 0x30;
        rom[0x7ffd] = 0x80;
        let mut sys = crate::system::System::new(Cartridge::load(&rom).unwrap());
        assert_eq!(sys.peek(0x988000), b'B');
        assert_eq!(sys.peek(0x208000), 0);
        assert_eq!(sys.peek(0xc08000), 0);
        sys.open_bus = 0x88;
        assert_eq!(sys.peek(0x400000), 0x88);
        assert_eq!(sys.peek(0x740000), 0x88);
        assert_eq!(sys.cart.battery_bytes(), 32768);
        sys.poke(0x42, 0xe08000);
        sys.poke(0x83, 0x708000);
        sys.poke(0x22, 0x70c000);
        assert_eq!(sys.peek(0x638000), 0x42);
        assert_eq!(sys.peek(0xe3c000), 0x83);
        assert_eq!(sys.peek(0xf3c000), 0x22);
        rom[0x10] = 0;
        let ordinary = Cartridge::load(&rom).unwrap();
        assert_eq!(ordinary.battery_bytes(), 0);
        assert_eq!(ordinary.rom_index(0x208000), 0);
    }

    #[test]
    fn slotted_24_mbit_lorom_selects_its_third_chip_in_fast_banks() {
        let mut rom = image(0x30_0000);
        rom[0x7fb2..0x7fb6].copy_from_slice(b"Z00J");
        rom[0x7fd5..=0x7fda].copy_from_slice(&[0x30, 2, 12, 5, 0, 0x33]);
        rom[0x7ffd] = 0x80;
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.rom_index(0x80_8000), 0x20_0000);
        assert_eq!(cart.rom_index(0x9f_ffff), 0x2f_ffff);
        assert_eq!(cart.rom_index(0xa0_8000), 0x10_0000);
        assert_eq!(cart.rom_index(0x20_8000), 0x10_0000);
        assert_eq!(cart.rom_index(0x00_8000), 0);
        let sys = crate::system::System::new(cart);
        assert_eq!(sys.target(0x40_8000), crate::system::Target::Open);
        assert_eq!(sys.target(0x80_8000), crate::system::Target::Rom(0x20_0000));
        assert!(matches!(
            sys.target(0x70_0000),
            crate::system::Target::Sram(_)
        ));
        rom[0x7fb2] = b'A';
        let plain = Cartridge::load(&rom).unwrap();
        assert_eq!(plain.rom_index(0x80_8000), 0);
    }

    #[test]
    fn stray_map_byte_in_large_coprocessor_image_does_not_override_header() {
        let mut rom = image(0x60_0000);
        rom[0x7fd5..=0x7fd7].copy_from_slice(&[0x32, 0x43, 13]);
        rom[0x7ffd] = 0x80;
        rom[0x40_ffd5] = 0x35;
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.layout(), Layout::LoRom);
        assert!(matches!(cart.device, Device::Sdd1(_)));
    }

    #[test]
    fn extended_hirom_resets_from_the_tail_and_mirrors_each_chip_separately() {
        let mut rom = image(0x60_0000);
        let h = &mut rom[0x40_ffc0..];
        h[0x15..=0x18].copy_from_slice(&[0x35, 2, 13, 3]);
        h[0x1e..0x20].fill(0xff);
        h[0x3d] = 0x80;
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.battery_bytes(), 8192);
        assert_eq!(cart.rom_index(0x00_fffc), 0x40_fffc);
        assert_eq!(cart.rom_index(0x60_1234), 0x40_1234);
        assert_eq!(cart.rom_index(0x3f_8000), 0x5f_8000);
        assert_eq!(cart.rom_index(0x80_fffc), 0xfffc);
        assert_eq!(cart.rom_index(0xff_1234), 0x3f_1234);
        rom[0x40_ffd6] = 0x55;
        let clock_cart = Cartridge::load(&rom).unwrap();
        assert!(clock_cart.device.rtc().is_some());
        assert_eq!(clock_cart.rom_index(0x00_fffc), 0x40_fffc);
    }

    #[test]
    fn a_lorom_header_selects_lorom_and_pal_region() {
        let mut rom = image(0x2_0000);
        let h = &mut rom[0x7fc0..];
        h[0x15] = 0x20;
        h[0x16] = 0x21;
        h[0x18] = 3; // 8 KiB of battery RAM
        h[0x19] = 2; // Europe
        rom[0x7fdc..0x7fe0].copy_from_slice(&[0x00, 0x00, 0xff, 0xff]);
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.layout(), Layout::LoRom);
        assert!(cart.pal());
        assert_eq!(cart.sram().len(), 8 * 1024);
    }

    #[test]
    fn a_hirom_image_is_detected_from_the_header_checksum() {
        let mut rom = image(0x4_0000);
        rom[0xffd5] = 0x21;
        rom[0xffd6] = 0x33;
        rom[0xffdc..0xffe0].copy_from_slice(&[0x11, 0x22, 0xee, 0xdd]);
        rom[0xfffd] = 0xc0;
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.layout(), Layout::HiRom);
        assert!(!cart.pal());
    }

    #[test]
    fn dsp1_windows_keep_status_separate_and_leave_other_banks_connected() {
        use crate::system::System;
        for (size, base, mode, data, status, rom_address) in [
            (0x10_0000, 0x7fc0, 0x20, 0x208000, 0xbfc000, 0x408000),
            (0x18_0000, 0x7fc0, 0x30, 0xe00000, 0x6f4000, 0x608000),
            (0x10_0000, 0xffc0, 0x31, 0x806000, 0x1f7000, 0x008000),
            (0x10_0000, 0xffc0, 0x21, 0x006000, 0x9f7000, 0x008000),
        ] {
            let mut rom = image(size);
            rom[base + 0x15..base + 0x19].copy_from_slice(&[
                mode,
                if mode == 0x30 { 5 } else { 3 },
                11,
                3,
            ]);
            rom[base + 0x3d] = 0x80;
            rom[base + 0x1e..base + 0x20].fill(0xff);
            let mut sys = System::new(Cartridge::load(&rom).unwrap());
            sys.poke(0x2f, data);
            sys.poke(0, data);
            sys.poke(0, data);
            assert_eq!(sys.peek(status), 0x80);
            assert_eq!(sys.peek(data), 0);
            assert_eq!(sys.peek(data), 1);
            assert_eq!(sys.peek(rom_address), 0);
        }
    }

    #[test]
    fn dsp3_is_not_confused_with_dsp1() {
        let mut rom = image(0x2_0000);
        rom[0x7fd5..0x7fdb].copy_from_slice(&[0x30, 5, 7, 0, 0, 0xb2]);
        rom[0x7ffd] = 0x80;
        assert!(
            matches!(Cartridge::load(&rom), Err(CartError::UnsupportedBoard(name)) if name == "DSP-3")
        );
    }

    #[test]
    fn dsp4_word_stream_crosses_bank_mirrors_but_not_status_or_rom() {
        let mut rom = image(0x2_0000);
        rom[0x7fd5..0x7fdb].copy_from_slice(&[0x30, 3, 7, 0, 0, 0]);
        rom[0x7ffd] = 0x80;
        let mut sys = crate::system::System::new(Cartridge::load(&rom).unwrap());
        assert_eq!(sys.peek(0x2f8000), 0);
        assert_eq!(sys.peek(0x308000), 0xff);
        for byte in [0, 0, 0xfd, 0xff, 4, 0] {
            sys.poke(byte, 0x308000);
            sys.poke(1, 0xbfc000);
        }
        assert_eq!(sys.peek(0x3fffff), 0x80);
        assert_eq!(sys.peek(0xbfbfff), 0xf4);
        assert_eq!(sys.peek(0x308001), 0xff);
    }

    #[test]
    fn sa1_released_at_programmed_vector_can_answer_the_main_cpu() {
        let mut rom = image(0x10_0000);
        rom[0x7fb0..0x7fd5].fill(b' ');
        rom[0x7fd5..0x7fd9].copy_from_slice(&[0x23, 0x35, 10, 5]);
        rom[0x7fdc..0x7fe0].copy_from_slice(&[0, 0, 0xff, 0xff]);
        rom[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
        rom[..2].copy_from_slice(&[0x80, 0xfe]); // BRA $
        // LDA #$0b; STA $2209; WAI
        rom[0x100..0x106].copy_from_slice(&[0xa9, 0x0b, 0x8d, 0x09, 0x22, 0xcb]);
        let cart = Cartridge::load(&rom).unwrap();
        assert_eq!(cart.battery_bytes(), 32768);
        let mut sys = crate::System::new(cart);
        let mut cpu = crate::Cpu::new();
        cpu.power_on(&mut sys);
        sys.poke(0, 0x2203);
        sys.poke(0x81, 0x2204);
        assert_eq!(sys.peek(0x2300) & 15, 0);
        sys.poke(0, 0x2200);
        cpu.run(&mut sys, 512);
        assert_eq!(sys.peek(0x2300) & 15, 11);
    }

    #[test]
    fn oversized_superfx_images_are_named_when_refused() {
        let mut rom = image(0x30_0000);
        rom[0x7fb0..0x7fd5].fill(b' ');
        rom[0x7fd5] = 0x20;
        rom[0x7fd6] = 0x13;
        rom[0x7fd7] = 0x0a;
        rom[0x7fdc..0x7fe0].copy_from_slice(&[0x00, 0x00, 0xff, 0xff]);
        rom[0x7ffc..0x7ffe].copy_from_slice(&[0x00, 0x80]);
        match Cartridge::load(&rom) {
            Err(err) => assert_eq!(err.to_string(), "unsupported cartridge board: SuperFX"),
            Ok(_) => panic!("SuperFX image accepted"),
        }
    }

    #[test]
    fn copier_headers_are_stripped_when_the_body_scores_better() {
        let mut body = image(0x2_0000);
        let h = &mut body[0x7fc0..];
        h[0x15] = 0x20;
        h[0x16] = 0x21;
        h[0x19] = 1;
        body[0x7fdc..0x7fe0].copy_from_slice(&[0x00, 0x00, 0xff, 0xff]);
        let mut with_header = vec![0u8; 512];
        with_header.extend_from_slice(&body);
        let cart = Cartridge::load(&with_header).unwrap();
        assert_eq!(cart.size(), 0x2_0000);
        assert_eq!(cart.read(0x7fc0 + 0x15), 0x20);
    }
}
