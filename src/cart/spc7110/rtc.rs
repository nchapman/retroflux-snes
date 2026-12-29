//! RTC-4513. Only the port protocol and prescaler belong to a snapshot.
use super::Spc7110;

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Off,
    Command,
    Index,
    Indexed,
    Linear,
}
crate::state::tags!(Phase {Off=0,Command=1,Index=2,Indexed=3,Linear=4});

#[derive(Clone, Default)]
pub(super) struct Serial {
    phase: Phase,
    index: u8,
    pub(super) frames: u8,
}
crate::state::record!(Serial {
    phase,
    index,
    frames
});

impl Serial {
    pub(super) fn valid(&self) -> bool {
        self.index < 16 && self.frames < 60
    }

    fn take(&mut self) -> usize {
        let index = self.index;
        self.index = (index + 1) & 15;
        usize::from(index)
    }
}

pub(super) fn initial() -> [u8; 20] {
    // Same deterministic Saturday 2000-01-01 as the S-RTC, two-digit year.
    let mut storage = [0; 20];
    storage[6] = 1;
    storage[8] = 1;
    storage[12] = 6;
    storage
}

impl Spc7110 {
    pub(crate) fn frame(&mut self, pal: bool) {
        let Some(storage) = &mut self.rtc else {
            return;
        };
        self.serial.frames += 1;
        if self.serial.frames >= if pal { 50 } else { 60 } {
            self.serial.frames = 0;
            if storage[13] & 1 == 0 && storage[15] & 3 == 0 {
                advance(storage, 1);
            }
        }
    }

    pub(super) fn select_clock(&mut self, value: u8) {
        self.serial.phase = if value & 1 == 0 {
            Phase::Off
        } else {
            self.regs[0x42] = 128;
            Phase::Command
        };
    }

    pub(super) fn clock_read(&mut self) -> u8 {
        let Some(storage) = &self.rtc else {
            return 0;
        };
        if matches!(self.serial.phase, Phase::Off | Phase::Command) {
            return 0;
        }
        self.regs[0x42] = 128;
        storage[self.serial.take()]
    }

    pub(super) fn clock_write(&mut self, value: u8) {
        let Some(storage) = &mut self.rtc else {
            return;
        };
        let digit = value & 15;
        match self.serial.phase {
            Phase::Off => return,
            Phase::Command => {
                self.serial.phase = match value {
                    3 => Phase::Index,
                    12 => Phase::Indexed,
                    _ => return,
                };
                self.serial.index = 0;
            }
            Phase::Index | Phase::Indexed => {
                self.serial.index = digit;
                if matches!(self.serial.phase, Phase::Index) {
                    self.serial.phase = Phase::Linear;
                }
            }
            Phase::Linear => {
                let index = self.serial.take();
                if index == 13 {
                    if digit & 2 != 0 {
                        advance(storage, 1);
                    }
                    if digit & 8 != 0 {
                        let round = pair(storage, 0) >= 30;
                        storage[..2].fill(0);
                        if round {
                            advance(storage, 60);
                        }
                    }
                }
                if index == 15 && digit & 1 != 0 && storage[15] & 1 == 0 {
                    storage[..2].fill(0);
                }
                storage[index] = digit;
            }
        }
        self.regs[0x42] = 128;
    }
}

fn pair(storage: &[u8], index: usize) -> u8 {
    (storage[index] & 15) + 10 * (storage[index + 1] & 15)
}

fn advance(storage: &mut [u8], mut carry: u8) {
    let month = pair(storage, 8).clamp(1, 12);
    let year = u32::from(pair(storage, 10));
    let days = super::super::srtc::days(2000 + year, month);
    for (index, limit) in [(0, 60), (2, 60), (4, 24), (6, days), (8, 12), (10, 100)] {
        let base = u8::from(index == 6 || index == 8);
        let n = pair(storage, index).saturating_sub(base) + carry;
        let digit = n % limit + base;
        storage[index] = digit % 10;
        storage[index + 1] = digit / 10;
        carry = n / limit;
        if carry == 0 {
            break;
        }
        if index == 4 {
            storage[12] = (storage[12] % 7 + carry) % 7;
        }
    }
}
