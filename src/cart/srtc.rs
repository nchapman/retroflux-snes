//! Sharp real-time clock. Only the serial transaction and prescaler rewind;
//! the frontend owns the 20-byte battery-backed calendar image.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Idle,
    Command,
    Read,
    Write,
}
crate::state::tags!(Mode { Idle=0, Command=1, Read=2, Write=3 });

#[derive(Clone)]
pub(crate) struct Clock {
    pub(crate) storage: [u8; 20],
    mode: Mode,
    cursor: u8,
    frames: u8,
}
crate::state::record!(Clock {mode,cursor,frames} skip {storage});

impl Clock {
    pub(super) fn new() -> Self {
        // Reproducible power-on date: Saturday 2000-01-01. Never sample a
        // host clock inside the machine. A frontend restore replaces this.
        let mut storage = [0; 20];
        storage[6] = 1;
        storage[8] = 1;
        storage[11] = 10;
        storage[12] = 6;
        Self {
            storage,
            mode: Mode::Read,
            cursor: 0,
            frames: 0,
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.frames < 60
            && match self.mode {
                Mode::Read => self.cursor <= 14,
                Mode::Write => self.cursor < 12,
                Mode::Idle | Mode::Command => self.cursor == 0,
            }
    }

    pub(super) fn reset(&mut self) {
        self.mode = Mode::Read;
        self.cursor = 0;
    }

    pub(crate) fn read(&mut self) -> u8 {
        if self.mode != Mode::Read {
            return 0;
        }
        let digit = match self.cursor {
            0 | 14 => 0xf,
            n => self.storage[usize::from(n - 1)] & 15,
        };
        self.cursor = (self.cursor + 1) % 15;
        digit
    }

    pub(crate) fn write(&mut self, value: u8) {
        match value & 15 {
            15 => (),
            14 => {
                self.mode = Mode::Command;
                self.cursor = 0;
            }
            13 => self.reset(),
            command if self.mode == Mode::Command => {
                self.mode = if command == 0 {
                    Mode::Write
                } else {
                    Mode::Idle
                };
                if command == 4 {
                    self.storage[..13].fill(0);
                }
            }
            digit if self.mode == Mode::Write => {
                self.storage[usize::from(self.cursor)] = digit;
                self.cursor += 1;
                if self.cursor == 12 {
                    let (year, month, day) = self.date();
                    self.storage[12] = weekday(year, month, day);
                    self.mode = Mode::Idle;
                    self.cursor = 0;
                }
            }
            _ => (),
        }
    }

    fn pair(&self, i: usize) -> u8 {
        (self.storage[i] & 15) + 10 * (self.storage[i + 1] & 15)
    }

    fn date(&self) -> (u32, u8, u8) {
        let year = 1000 + 100 * u32::from(self.storage[11] & 15) + u32::from(self.pair(9));
        (
            year,
            self.storage[8].clamp(1, 12),
            self.pair(6).clamp(1, 31),
        )
    }

    pub(crate) fn frame(&mut self, pal: bool) {
        self.frames += 1;
        if self.frames < if pal { 50 } else { 60 } {
            return;
        }
        self.frames = 0;
        for (index, limit) in [(0, 60), (2, 60), (4, 24)] {
            let n = self.pair(index) + 1;
            let value = if n >= limit { 0 } else { n };
            self.storage[index] = value % 10;
            self.storage[index + 1] = value / 10;
            if value != 0 {
                return;
            }
        }
        let (mut year, mut month, mut day) = self.date();
        day += 1;
        if day > days(year, month) {
            day = 1;
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
        self.storage[6..13].copy_from_slice(&[
            day % 10,
            day / 10,
            month,
            (year % 10) as u8,
            (year / 10 % 10) as u8,
            ((year - 1000) / 100) as u8 & 15,
            weekday(year, month, day),
        ]);
    }
}

pub(super) fn days(year: u32, month: u8) -> u8 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || year.is_multiple_of(4) && !year.is_multiple_of(100) => 29,
        2 => 28,
        _ => 31,
    }
}

fn weekday(year: u32, month: u8, day: u8) -> u8 {
    // January 1, AD 1 was Monday. Count elapsed days modulo seven.
    let y = year - 1;
    let prior: u32 = (1..month).map(|m| u32::from(days(year, m))).sum();
    ((y + y / 4 - y / 100 + y / 400 + prior + u32::from(day)) % 7) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_day_and_century_rollover_follow_emulated_frames() {
        let mut rtc = Clock::new();
        for (century, day, month) in [(10, 9, 2), (11, 1, 3)] {
            for digit in [14, 0, 9, 5, 9, 5, 3, 2, 8, 2, 2, 0, 0, century] {
                rtc.write(digit);
            }
            for _ in 0..59 {
                rtc.frame(false);
            }
            assert_eq!(rtc.storage[0], 9);
            rtc.frame(false);
            assert_eq!(rtc.storage[0..6], [0; 6]);
            assert_eq!((rtc.storage[6], rtc.storage[8]), (day, month));
        }
        rtc.write(14);
        rtc.write(4);
        assert_eq!(rtc.storage[..13], [0; 13]);
    }
}
