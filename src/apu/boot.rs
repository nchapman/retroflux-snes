//! High-level SPC upload service. Supports reset and two warm entries;
//! the reset vector points there and other reads see RAM. Timing is in SPC cycles
//! between port events, measured with synthetic uploads on this core.

use super::{bus::SpcBus, smp::Spc700};

pub(super) const ENTRY: u16 = 0xffc0;
const TOKEN: u16 = 0xf4;
const DATA: u16 = 0xf5;
const STARTUP: u16 = 2397;

// The service suspends in place of an instruction. Reserve the high half
// of the existing snapshot step byte for its events, with the otherwise
// unused address scratch register counting down to the next transaction.
const START: u8 = 0;
pub(super) const READY: u8 = 128;
const READY_DATA: u8 = 129;
const CONNECT: u8 = 130;
const ADDRESS: u8 = 131;
const ADDRESS_HIGH: u8 = 132;
const COMMAND: u8 = 133;
const MODE: u8 = 134;
const ACCEPT: u8 = 135;
const WAIT_ZERO: u8 = 136;
const POLL: u8 = 137;
const PAYLOAD: u8 = 138;
const ECHO: u8 = 139;
const STORE: u8 = 140;
const CONFIRM: u8 = 141;
const LAUNCH: u8 = 142;
const ACK: u8 = 143;
const READY_WRITE: u8 = 144;
const DATA_WRITE: u8 = 145;
const ECHO_WRITE: u8 = 146;

impl Spc700 {
    /// A driver can restart the uploader with its own stack top, or go
    /// directly to the ready signal without disturbing RAM or the stack.
    /// Only accelerate clears confined to ordinary low-page RAM.
    pub(super) fn boot_entry(&self) -> bool {
        match self.pc {
            ENTRY | 0xffc9 => true,
            0xffc2 => (1..=0xef).contains(&self.x) && self.psw & 0x20 == 0,
            _ => false,
        }
    }

    fn boot_start(&mut self, bus: &mut SpcBus) -> u16 {
        let wait = match self.pc {
            ENTRY => STARTUP,
            0xffc2 => 5 + 10 * u16::from(self.x),
            0xffc9 => 3,
            _ => unreachable!("checked boot entry"),
        };
        if self.pc != 0xffc9 {
            self.sp = if self.pc == ENTRY { 0xef } else { self.x };
            bus.ram[1..=usize::from(self.sp)].fill(0);
        }
        // All three entries share the same resumable service state.
        self.pc = ENTRY;
        wait
    }

    pub(super) fn boot_valid(&self) -> bool {
        self.pc == ENTRY
            && (READY..=ECHO_WRITE).contains(&self.step)
            && self.addr
                <= match self.step {
                    READY => STARTUP,
                    POLL => 19,
                    _ => 10,
                }
    }

    /// A holds the token or payload, X the mode and Y the expected sequence.
    pub(super) fn boot_step(&mut self, bus: &mut SpcBus) {
        if self.step != START && self.addr != 0 {
            self.boot_wait(bus);
            return;
        }
        // A port transaction can straddle the scheduler deadline. Charge
        // its sampling window together, but timestamp each access separately.
        let (phase, wait) = match self.step {
            START => (READY, self.boot_start(bus)),
            READY | READY_DATA => {
                self.tick(bus, 1);
                if self.step == READY {
                    bus.read(TOKEN);
                    (READY_WRITE, 0)
                } else {
                    bus.read(DATA);
                    (DATA_WRITE, 0)
                }
            }
            READY_WRITE => {
                self.tick(bus, 1);
                bus.write(TOKEN, 0xaa);
                (READY_DATA, 3)
            }
            DATA_WRITE => {
                self.tick(bus, 1);
                bus.write(DATA, 0xbb);
                (CONNECT, 0)
            }
            CONNECT => {
                self.tick(bus, 4);
                let connected = bus.read(TOKEN) == 0xcc;
                self.tick(bus, 1);
                if connected {
                    self.psw |= 1;
                    (ADDRESS, 8)
                } else {
                    (CONNECT, 4)
                }
            }
            ADDRESS | COMMAND => {
                self.tick(bus, 1);
                let address = self.step == ADDRESS;
                self.a = bus.read(if address { 0xf6 } else { TOKEN });
                self.tick(bus, 1);
                if address {
                    (ADDRESS_HIGH, 0)
                } else {
                    (MODE, 0)
                }
            }
            ADDRESS_HIGH => {
                self.tick(bus, 1);
                bus.ram[0] = self.a;
                bus.ram[1] = bus.read(0xf7);
                (COMMAND, 7)
            }
            MODE => {
                self.tick(bus, 1);
                self.x = bus.read(DATA);
                self.y = 0;
                (ACCEPT, 2)
            }
            ACCEPT | ECHO => {
                self.tick(bus, 1);
                bus.read(TOKEN);
                (if self.step == ECHO { ECHO_WRITE } else { ACK }, 0)
            }
            ACK => {
                self.tick(bus, 1);
                bus.write(TOKEN, self.a);
                if self.x == 0 {
                    (LAUNCH, 6)
                } else {
                    (WAIT_ZERO, 10)
                }
            }
            ECHO_WRITE => {
                self.tick(bus, 1);
                bus.write(TOKEN, self.y);
                (STORE, 6)
            }
            WAIT_ZERO => {
                self.tick(bus, 1);
                if bus.read(TOKEN) == 0 {
                    (POLL, 4)
                } else {
                    (WAIT_ZERO, 6)
                }
            }
            POLL => self.boot_poll(bus),
            PAYLOAD => {
                self.tick(bus, 1);
                self.a = bus.read(DATA);
                (ECHO, 2)
            }
            STORE => self.boot_store(bus),
            CONFIRM => {
                self.tick(bus, 1);
                let token = bus.read(TOKEN);
                self.psw = (self.psw & !1) | u8::from(self.y >= token);
                (ADDRESS, 4)
            }
            LAUNCH => {
                self.tick(bus, 6);
                self.pc = u16::from_le_bytes([bus.ram[0], bus.ram[1]]);
                self.a = 0;
                self.psw = (self.psw & !0x80) | 2;
                (START, 0)
            }
            _ => unreachable!("validated boot phase"),
        };
        self.step = phase;
        self.addr = wait;
    }

    fn boot_poll(&mut self, bus: &mut SpcBus) -> (u8, u16) {
        self.tick(bus, 1);
        let token = bus.read(TOKEN);
        // Old tokens mean the host is still preparing a byte. A forward
        // skip in the modular sequence requests a new block.
        match self.y.wrapping_sub(token) as i8 {
            0 => (PAYLOAD, 4),
            1.. => (POLL, 10),
            _ => (CONFIRM, 8),
        }
    }

    fn boot_store(&mut self, bus: &mut SpcBus) -> (u8, u16) {
        self.tick(bus, 1);
        let base = u16::from_le_bytes([bus.ram[0], bus.ram[1]]);
        bus.write(base.wrapping_add(u16::from(self.y)), self.a);
        self.y = self.y.wrapping_add(1);
        if self.y == 0 {
            bus.ram[1] = bus.ram[1].wrapping_add(1);
            // A continuous upload takes five extra cycles to reach the
            // next token poll when the new page is in the upper half of RAM.
            (POLL, if bus.ram[1] >= 0x80 { 19 } else { 14 })
        } else {
            (POLL, 8)
        }
    }

    // Preserve scheduler overshoot during repeated port polls and byte
    // transfers: the DSP consumes all elapsed cycles at a scanline boundary.
    fn boot_wait(&mut self, bus: &mut SpcBus) {
        let elapsed: u8 = match (self.step, self.addr) {
            // The odd countdown marks an upper-page wrap. The last six
            // cycles share the ordinary polling cadence.
            (POLL, 7) => 1,
            (CONNECT, 4) | (POLL, 15 | 10 | 6) | (WAIT_ZERO, 6) | (CONFIRM, 8) | (ADDRESS, 6) => 4,
            (READY_DATA, 3) => 3,
            (COMMAND, 7 | 2) | (STORE, 6 | 3) => 2,
            (POLL | WAIT_ZERO | PAYLOAD | ECHO | ACCEPT | LAUNCH | CONFIRM | ADDRESS, _) => 2,
            (READY, 3) => 3,
            // During startup the scheduler repeats a ten-cycle window until
            // the final ready announcement. No host port is sampled yet.
            (READY, remaining) => match (STARTUP - remaining) % 10 {
                2 if remaining > 5 && remaining < STARTUP - 6 => 4,
                8 | 9 => 1,
                _ => 2,
            },
            _ => 1,
        };
        let elapsed = u16::from(elapsed).min(self.addr) as u8;
        self.tick(bus, elapsed);
        self.addr -= u16::from(elapsed);
    }
}
