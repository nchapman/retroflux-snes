//! Master-clock scheduler. The unit of time is one master clock (four per
//! dot, 1364 per scanline); each scanline is divided into six events that
//! fire in a fixed order, and every bus access checks whether one is due.

/// Master clocks in a full scanline.
pub(crate) const H_MAX: i32 = 1364;
/// Master clocks in the short scanline (V=240 on odd frames when not interlaced).
pub(crate) const H_MAX_SHORT: i32 = 1360;
/// H-count of the horizontal blank start event.
pub(crate) const HBLANK_START: i32 = 1096;
/// H-count of the per-line HDMA transfer event.
pub(crate) const HDMA_START: i32 = 1106;
/// H-count of the HDMA init event (start of the line).
pub(crate) const HDMA_INIT: i32 = 20;
/// H-count of the line render event, unless the cartridge overrides it.
pub(crate) const RENDER_START: i32 = 512;
/// H-count of the WRAM refresh stall.
pub(crate) const WRAM_REFRESH: i32 = 538;
/// H-count of the WRAM refresh stall on alternate lines.
pub(crate) const WRAM_REFRESH_ALT: i32 = 534;
/// Master clocks the CPU is stalled by the WRAM refresh.
pub(crate) const WRAM_REFRESH_CYCLES: i32 = 40;
/// Base field length, before the extra line on long interlaced fields.
pub(crate) const fn field_lines(pal: bool) -> u32 {
    if pal { 312 } else { 262 }
}
/// First visible scanline.
pub(crate) const FIRST_VISIBLE_LINE: u32 = 1;
/// H-count the CPU starts with after reset (just after the reset vector jump).
pub(crate) const RESET_CYCLES: i32 = 182;
/// Sentinel for "no NMI pending" in [`Clock::nmi_trigger_pos`].
pub(crate) const NO_NMI: i32 = 0xffff;
/// Sentinel for "no IRQ timer scheduled" in [`Clock::next_irq_timer`].
pub(crate) const NO_IRQ: i32 = 0x0fff_ffff;

/// Scheduler events in the order they occur within a scanline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Event {
    /// Lines are rendered lazily from the captured registers.
    Render,
    /// The CPU is stalled while the WRAM is refreshed.
    WramRefresh,
    /// Horizontal blank begins.
    HBlankStart,
    /// Active HDMA channels transfer one unit.
    HdmaStart,
    /// End of the scanline: counters roll over and the frame may end.
    HMax,
    /// HDMA channels are initialized at the start of the frame.
    HdmaInit,
}

impl Event {
    /// Name of the event for the trace.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Event::Render => "render",
            Event::WramRefresh => "wram-refresh",
            Event::HBlankStart => "hblank",
            Event::HdmaStart => "hdma",
            Event::HMax => "hmax",
            Event::HdmaInit => "hdma-init",
        }
    }

    /// H-count at which this event fires within the scanline.
    fn position(self, clock: &Clock) -> i32 {
        match self {
            Event::Render => clock.render_start,
            Event::WramRefresh => clock.wram_refresh_pos,
            Event::HBlankStart => HBLANK_START,
            Event::HdmaStart => HDMA_START,
            Event::HMax => clock.h_max,
            Event::HdmaInit => HDMA_INIT,
        }
    }

    /// The event that follows this one in the scanline cycle.
    fn next(self) -> Event {
        match self {
            Event::Render => Event::WramRefresh,
            Event::WramRefresh => Event::HBlankStart,
            Event::HBlankStart => Event::HdmaStart,
            Event::HdmaStart => Event::HMax,
            Event::HMax => Event::HdmaInit,
            Event::HdmaInit => Event::Render,
        }
    }
}

/// Scheduler state.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) struct Clock {
    /// Master clocks since the start of the current scanline (signed: the
    /// scanline rollover subtracts the line length after the access that
    /// crossed it).
    pub cycles: i32,
    /// Master clocks since power-on.
    pub absolute: u64,
    /// Event the scheduler is waiting for.
    pub event: Event,
    /// H-count at which [`Clock::event`] fires.
    pub next_event: i32,
    /// Current scanline (0..v_max).
    pub v: u32,
    /// Scanlines in the current frame: the region baseline, or one more for the long
    /// interlaced field.
    pub v_max: u32,
    /// Length of the current scanline.
    pub h_max: i32,
    /// H-count of the WRAM refresh stall on the current scanline.
    pub wram_refresh_pos: i32,
    /// H-count at which a pending NMI is recognised.
    pub nmi_trigger_pos: i32,
    /// Cycles until the next timer IRQ is raised.
    pub next_irq_timer: i32,
    /// Set when the vertical blank NMI has been requested and not yet
    /// taken by the CPU.
    pub nmi_pending: bool,
    /// Current level of the timer IRQ line.
    pub irq_line: bool,
    /// Set when the frame boundary event has been processed; the CPU
    /// finishes its current instruction and yields.
    pub frame_end: bool,
    /// Frames completed since power-on.
    pub frame: u32,
    /// H-count of the render event, fixed by the cartridge.
    render_start: i32,
}

crate::state::tags!(Event {
    Render = 0, WramRefresh = 1, HBlankStart = 2, HdmaStart = 3, HMax = 4, HdmaInit = 5,
});

crate::state::record!(Clock {
    cycles,
    absolute,
    event,
    next_event,
    v,
    v_max,
    h_max,
    wram_refresh_pos,
    nmi_trigger_pos,
    next_irq_timer,
    nmi_pending,
    irq_line,
    frame_end,
    frame,
} skip { render_start });

impl Clock {
    pub(crate) fn valid(&self, pal: bool) -> bool {
        let lines = field_lines(pal);
        // A windowed STP fetch can leave one access due. Timers may be
        // overdue while DMA or an interrupt entry finishes.
        // Allow even a full eight-channel transfer (8 x 64 KiB x 8 clocks)
        // with HDMA and refresh stalls, but never values near i32::MIN.
        const MAX_OVERDUE: i32 = 16_000_000;
        let earliest = match self.event {
            Event::HdmaInit => 0,
            Event::Render => HDMA_INIT,
            Event::WramRefresh => self.render_start,
            Event::HBlankStart => self.wram_refresh_pos.saturating_add(WRAM_REFRESH_CYCLES),
            Event::HdmaStart => HBLANK_START,
            Event::HMax => HDMA_START,
        };
        (lines..=lines + 1).contains(&self.v_max)
            && self.v < self.v_max
            && matches!(self.h_max, H_MAX | H_MAX_SHORT)
            && (self.h_max == H_MAX || self.v == 240)
            && matches!(self.wram_refresh_pos, WRAM_REFRESH | WRAM_REFRESH_ALT)
            && self.next_event == self.event.position(self)
            && (earliest..self.next_event + crate::bus::TWO).contains(&self.cycles)
            && (self.nmi_trigger_pos != NO_NMI) == self.nmi_pending
            && (-MAX_OVERDUE..=NO_NMI).contains(&self.nmi_trigger_pos)
            && (-MAX_OVERDUE..=NO_IRQ).contains(&self.next_irq_timer)
            && self.absolute <= i64::MAX as u64
            && (u64::from(self.frame) * u64::from(lines) + u64::from(self.v)) * H_MAX_SHORT as u64
                + self.cycles as u64
                <= self.absolute
    }

    /// Power-on state.
    pub(crate) fn new(pal: bool, render_start: i32) -> Self {
        Self {
            cycles: RESET_CYCLES,
            absolute: u64::try_from(RESET_CYCLES).unwrap_or(0),
            event: Event::Render,
            next_event: render_start,
            v: 0,
            v_max: field_lines(pal),
            h_max: H_MAX,
            wram_refresh_pos: WRAM_REFRESH,
            nmi_trigger_pos: NO_NMI,
            next_irq_timer: NO_IRQ,
            nmi_pending: false,
            irq_line: false,
            frame_end: false,
            frame: 0,
            render_start,
        }
    }

    /// Advance to the next event of the scanline cycle.
    pub(crate) fn reschedule(&mut self) {
        self.event = self.event.next();
        self.next_event = self.event.position(self);
    }

    /// Whether an event is due and must be processed before continuing.
    pub(crate) fn event_due(&self) -> bool {
        self.cycles >= self.next_event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_follow_scanline_order() {
        let mut clock = Clock::new(false, RENDER_START);
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push((clock.event, clock.next_event));
            clock.reschedule();
        }
        let positions: Vec<_> = seen.iter().map(|(e, _)| *e).collect();
        let counts: Vec<_> = (0..6).map(|i| seen[i].1).collect();
        assert_eq!(
            counts,
            [
                RENDER_START,
                WRAM_REFRESH,
                HBLANK_START,
                HDMA_START,
                H_MAX,
                HDMA_INIT
            ]
        );
        assert_eq!(positions[0], positions[6]);
        assert!(positions.windows(2).all(|w| w[0] != w[1]));
    }
}
