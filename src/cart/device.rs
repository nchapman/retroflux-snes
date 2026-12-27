//! Cartridge ports are byte-wide even on word and DMA transfers. Their
//! volatile state belongs to the machine, not to the frontend save buffer.

use super::c4::C4;
use super::dsp1::{Dsp1, Mapping};
use super::dsp2::Dsp2;
use super::dsp4::Dsp4;
use super::gsu::Gsu;
use super::sdd1;
use super::seta::{St010, St011};
use super::spc7110::Spc7110;
use super::srtc::Clock;
use crate::state::Field;
use retroflux_state::{Error, Kind, Reader, Result, Writer};

#[derive(Clone)]
pub(crate) enum Device {
    None,
    // The two 32 KiB ADX slot RAM windows overlap by 16 KiB. Only the
    // first 32 KiB are exported; keep the remaining tail in snapshots.
    Adx(Box<[u8; 16384]>),
    C4(C4),
    St010(St010),
    St011(St011),
    St018,
    Clock(Clock),
    Gsu(Box<Gsu>),
    Sdd1([u8; 8]),
    Spc7110(Box<Spc7110>),
    Dsp1(Mapping, Box<Dsp1>),
    Dsp2(Dsp2),
    Dsp4(Box<Dsp4>),
    Obc1(Box<[u8; 8192]>),
}

impl Device {
    pub(crate) fn irq(&self) -> bool {
        matches!(self, Self::Gsu(gsu) if gsu.irq())
    }

    pub(super) fn is_seta_dsp(&self) -> bool {
        matches!(self, Self::St010(_) | Self::St011(_))
    }

    pub(super) fn is_seta(&self) -> bool {
        self.is_seta_dsp() || matches!(self, Self::St018)
    }

    pub(crate) fn rtc(&self) -> Option<&[u8; 20]> {
        match self {
            Self::Clock(clock) => Some(&clock.storage),
            Self::Spc7110(chip) => chip.rtc.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn rtc_mut(&mut self) -> Option<&mut [u8; 20]> {
        match self {
            Self::Clock(clock) => Some(&mut clock.storage),
            Self::Spc7110(chip) => chip.rtc.as_mut(),
            _ => None,
        }
    }

    pub(crate) fn frame(&mut self, pal: bool) {
        match self {
            Self::Clock(clock) => clock.frame(pal),
            Self::Spc7110(chip) => chip.frame(pal),
            _ => (),
        }
    }

    pub(crate) fn clock_mut(&mut self) -> Option<&mut Clock> {
        if let Self::Clock(clock) = self {
            Some(clock)
        } else {
            None
        }
    }

    pub(crate) fn needs_data_rom(&self) -> bool {
        matches!(self, Self::Dsp1(_, dsp) if dsp.rom_requested)
    }

    pub(crate) fn port(&self, bank: u8, offset: u16) -> Option<u16> {
        let mapped = match self {
            Self::Gsu(_) => bank & 0x40 == 0 && (0x3000..=0x32ff).contains(&offset),
            Self::Sdd1(_) => bank & 0x40 == 0 && (0x4800..=0x4807).contains(&offset),
            Self::St010(_) | Self::St011(_) => match bank {
                // The two DSP windows do not mirror at $E0-$EF. Use bit
                // 15 of the port to distinguish the ST010 enable window.
                0x60..=0x67 if offset < 0x4000 && matches!(self, Self::St010(_)) => {
                    return Some(0x8000);
                }
                0x60..=0x67 => offset < 0x4000,
                0x68..=0x6f => offset < 0x8000,
                _ => false,
            },
            Self::St018 => bank & 0x40 == 0 && (0x3000..0x4000).contains(&offset),
            Self::Adx(_) => match bank & 0x7f {
                // Disconnected slot ROM reads zero in the standalone map.
                0x20..=0x5f => offset >= 0x8000,
                0x70..=0x73 if offset >= 0xc000 => return Some(offset & 0x3fff),
                _ => false,
            },
            Self::Spc7110(chip) => {
                if bank == 0x50 {
                    return Some(0x4800);
                }
                bank & 0x40 == 0
                    && (0x4800..=0x4842).contains(&offset)
                    && (offset < 0x4840 || chip.rtc.is_some())
            }
            Self::Dsp1(mapping, _) => mapping.mapped(bank, offset),
            Self::None | Self::Clock(_) => false,
            Self::Dsp2(_) => {
                bank & 0x60 == 0x20 && matches!(offset, 0x6000..=0x6fff | 0x8000..=0xbfff)
            }
            Self::Dsp4(_) => bank & 0x70 == 0x30 && offset >= 0x8000,
            Self::C4(_) | Self::Obc1(_) => bank & 0x40 == 0 && (0x6000..=0x7fff).contains(&offset),
        };
        mapped.then_some(offset)
    }

    pub(crate) fn reset(&mut self) {
        match self {
            Self::Clock(clock) => clock.reset(),
            Self::Sdd1(regs) => *regs = sdd1::RESET,
            // The front-panel reset does not clear SETA command latches.
            Self::None | Self::Adx(_) | Self::St010(_) | Self::St011(_) | Self::St018 => (),
            Self::Spc7110(chip) => chip.reset(),
            Self::Gsu(gsu) => **gsu = Gsu::default(),
            Self::Dsp1(_, dsp) => **dsp = Dsp1::default(),
            Self::Dsp2(dsp) => *dsp = Dsp2::new(),
            Self::Dsp4(dsp) => **dsp = Dsp4::default(),
            Self::C4(chip) => chip.ram.fill(0),
            Self::Obc1(ram) => ram.fill(0xff),
        }
    }

    pub(super) fn read(&mut self, offset: u16, ram: &[u8], rom: &[u8], open: u8) -> u8 {
        match self {
            Self::Gsu(gsu) => gsu.read(offset),
            Self::Sdd1(regs) => regs[usize::from(offset & 7)],
            Self::St010(dsp) => dsp.read(offset, ram),
            Self::St011(dsp) => dsp.read(offset, ram),
            // ST018: both known replies and empty reads give the same
            // byte. Status and the rest of the RISC window read zero.
            Self::St018 => {
                if offset == 0x3804 {
                    0x81
                } else {
                    0
                }
            }
            Self::Spc7110(chip) => chip.read(offset, &rom[0x10_0000..], open),
            Self::Adx(tail) => tail.get(usize::from(offset)).copied().unwrap_or(0),
            Self::None | Self::Clock(_) => 0xff,
            Self::Dsp1(mapping, dsp) => {
                if mapping.data(offset) {
                    dsp.read()
                } else {
                    0x80
                }
            }
            Self::Dsp2(dsp) => dsp.read(),
            Self::Dsp4(dsp) => {
                if offset < 0xc000 {
                    dsp.read()
                } else {
                    0x80
                }
            }
            Self::C4(chip) => chip.read(offset),
            Self::Obc1(ram) => ram[object_index(ram, offset)],
        }
    }

    /// Returns true if a program ROM window was remapped.
    pub(crate) fn write(&mut self, offset: u16, value: u8, rom: &[u8], ram: &mut [u8]) -> bool {
        match self {
            Self::Gsu(gsu) => gsu.write(offset, value, rom, ram),
            Self::Sdd1(regs) => {
                regs[usize::from(offset & 7)] = value;
                return offset >= 0x4804;
            }
            Self::St010(dsp) => dsp.write(offset, value, ram),
            Self::St011(dsp) => dsp.write(offset, value, ram),
            Self::St018 => (),
            Self::Spc7110(chip) => {
                chip.write(offset, value, &rom[0x10_0000..]);
                return (0x4831..=0x4833).contains(&offset);
            }
            Self::Adx(tail) => {
                if let Some(slot) = tail.get_mut(usize::from(offset)) {
                    *slot = value;
                }
            }
            Self::None | Self::Clock(_) => (),
            Self::Dsp1(mapping, dsp) => {
                if mapping.data(offset) {
                    dsp.write(value)
                }
            }
            Self::Dsp2(dsp) => dsp.write(value),
            Self::Dsp4(dsp) => {
                if offset < 0xc000 {
                    dsp.write(value);
                }
            }
            Self::C4(chip) => chip.write(offset, value, rom),
            Self::Obc1(ram) => {
                let index = object_index(ram, offset);
                if offset == 0x7ff4 {
                    let shift = (ram[0x1ff6] & 3) * 2;
                    ram[index] = ram[index] & !(3 << shift) | ((value & 3) << shift);
                } else {
                    ram[index] = value;
                }
                ram[usize::from(offset & 0x1fff)] = value;
            }
        }
        false
    }

    pub(crate) fn state_size(&self) -> usize {
        match self {
            Self::Sdd1(regs) => regs.len(),
            Self::None | Self::St018 => 0,
            Self::St010(_) => St010::SIZE,
            Self::St011(_) => St011::SIZE,
            Self::Gsu(_) => Gsu::SIZE,
            Self::Adx(tail) => tail.len(),
            Self::Clock(_) => Clock::SIZE,
            Self::Spc7110(_) => Spc7110::SIZE,
            Self::Dsp1(_, _) => Dsp1::SIZE,
            Self::Dsp2(_) => Dsp2::SIZE,
            Self::Dsp4(_) => Dsp4::SIZE,
            Self::C4(chip) => chip.ram.len(),
            Self::Obc1(ram) => ram.len(),
        }
    }

    pub(crate) fn save(&self, out: &mut Writer<'_>) -> Result<()> {
        match self {
            Self::None | Self::St018 => Ok(()),
            Self::St010(dsp) => dsp.save(out),
            Self::St011(dsp) => dsp.save(out),
            Self::Clock(clock) => clock.save(out),
            Self::Gsu(gsu) => gsu.save(out),
            Self::Sdd1(regs) => regs.save(out),
            Self::Spc7110(chip) => chip.save(out),
            Self::Adx(tail) => tail.save(out),
            Self::Dsp1(_, dsp) => dsp.save(out),
            Self::Dsp2(dsp) => dsp.save(out),
            Self::Dsp4(dsp) => dsp.save(out),
            Self::C4(chip) => chip.ram.save(out),
            Self::Obc1(ram) => ram.save(out),
        }
    }

    pub(crate) fn load(&mut self, input: &mut Reader<'_>) -> Result<()> {
        match self {
            Self::Sdd1(regs) => regs.load(input),
            Self::None | Self::St018 => Ok(()),
            Self::St010(dsp) => {
                dsp.load(input)?;
                if !dsp.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid ST010 latches"),
                    ));
                }
                Ok(())
            }
            Self::St011(dsp) => {
                dsp.load(input)?;
                if !dsp.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid ST011 packet"),
                    ));
                }
                Ok(())
            }
            Self::Spc7110(chip) => {
                chip.load(input)?;
                if !chip.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid SPC7110 stream"),
                    ));
                }
                Ok(())
            }
            Self::Gsu(gsu) => {
                gsu.load(input)?;
                if !gsu.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid GSU register"),
                    ));
                }
                Ok(())
            }
            Self::Clock(clock) => {
                clock.load(input)?;
                if !clock.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid S-RTC cursor"),
                    ));
                }
                Ok(())
            }
            Self::Dsp1(_, dsp) => {
                dsp.load(input)?;
                if !dsp.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid DSP-1 stream"),
                    ));
                }
                Ok(())
            }
            Self::Dsp2(dsp) => {
                dsp.load(input)?;
                if !dsp.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid DSP-2 stream"),
                    ));
                }
                Ok(())
            }
            Self::Dsp4(dsp) => {
                dsp.load(input)?;
                if !dsp.valid() {
                    return Err(Error::new(
                        input.position(),
                        Kind::Invariant("invalid DSP-4 stream"),
                    ));
                }
                Ok(())
            }
            Self::C4(chip) => chip.ram.load(input),
            Self::Obc1(ram) => ram.load(input),
            Self::Adx(tail) => tail.load(input),
        }
    }
}

// The selector bytes are themselves readable RAM. Each page holds 128
// four-byte sprites followed by one packed pair of attribute bits per sprite.
fn object_index(ram: &[u8; 8192], offset: u16) -> usize {
    let page = if ram[0x1ff5] & 1 == 0 { 0x1c00 } else { 0x1800 };
    let sprite = usize::from(ram[0x1ff6] & 127);
    match offset {
        0x7ff0..=0x7ff3 => page + 4 * sprite + usize::from(offset & 3),
        0x7ff4 => page + 512 + sprite / 4,
        _ => usize::from(offset & 0x1fff),
    }
}
