use crate::rmt_rx::{RmtRx, RxEvents};
use crate::{Device, RegRam, Rmt, WriteEffect};
use emu_core::ClockDomain;

/// The C3/C6 RMT: the S3's transmitter IP with two TX and two RX channels on a compacted register
/// map. The TX channels' CONF0 bits and the interrupt bits the model raises (TX_END n, TX_THR
/// 8+n) are the same, so this only maps offsets onto the shared model. The RX channels, 2 and 3,
/// work on a chip whose bus shows them their pins (`with_receivers`); elsewhere they read back what
/// was written.
pub struct RmtCompact {
    pub rmt: Rmt,
    ram: RegRam,
    receivers: Option<Box<Receivers>>,
}

/// The RX channels, and the TX channels' output for as long as one of them receives or the board follows it.
struct Receivers {
    rx: [RmtRx; 2],
    /// The board follows the output too (`watch_output`).
    watched: bool,
    /// CPU cycles this RMT has run: the clock of every time below.
    now: u64,
    /// The TX channels' levels, up to the changes `take_output` returned.
    level: [bool; 2],
    /// Changes of the TX channels' levels, in order for each channel, the last ones still to come.
    /// When recording starts in the middle of a transmission, its first change is that of its next symbol.
    output: Vec<OutputChange>,
}

/// A TX channel's output takes `level` at `cycle` of the RMT's clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputChange {
    pub cycle: u64,
    pub channel: usize,
    pub level: bool,
}
impl RmtCompact {
    pub fn new(cpu_hz: u64) -> Self {
        RmtCompact {
            rmt: Rmt::new(cpu_hz),
            ram: RegRam::new(),
            receivers: None,
        }
    }
    /// Model the RX channels, whose inputs the bus reports after each tick (`input`, `advance_receivers`).
    pub fn with_receivers(mut self) -> Self {
        let rx = [2, 3].map(|n| RmtRx::new(n, self.rmt.cpu_per_apb()));
        self.receivers = Some(Box::new(Receivers { rx, watched: false, now: 0, level: [false; 2], output: Vec::new() }));
        self
    }
    /// A receiver waits for a frame or is in one.
    pub fn receiving(&self) -> bool {
        self.receivers.as_ref().is_some_and(|r| r.receiving())
    }
    /// Keep the TX channels' output for `take_output` whether or not a receiver runs, from reset on.
    pub fn watch_output(&mut self) {
        if let Some(r) = self.receivers.as_deref_mut() { r.watched = true; }
    }
    /// Whether a receiver runs or `take_output` may have changes to return.
    pub fn active(&self) -> bool {
        self.receivers.as_ref().is_some_and(|r| r.receiving() || !r.output.is_empty())
    }
    /// The RMT's clock: CPU cycles since it was built. Always 0 without `with_receivers`.
    pub fn now(&self) -> u64 {
        self.receivers.as_ref().map_or(0, |r| r.now)
    }
    /// The TX channels' levels after the last changes that `take_output` returned.
    pub fn output_levels(&self) -> [bool; 2] {
        self.receivers.as_ref().map_or([false; 2], |r| r.level)
    }
    /// The changes of the TX channels' output up to now, in order for each channel.
    pub fn take_output(&mut self) -> Vec<OutputChange> {
        let Some(r) = self.receivers.as_deref_mut() else { return Vec::new() };
        let due: Vec<_> = r.output.extract_if(.., |change| change.cycle <= r.now).collect();
        for change in &due {
            r.level[change.channel] = change.level;
        }
        due
    }
    /// Receiver `n` (0 is channel 2) sees `level` from `cycle` on. Calls come in order of time.
    pub fn input(&mut self, n: usize, cycle: u64, level: bool) {
        self.receive(n, |rx, mem, events| rx.input(cycle, level, mem, events));
    }
    /// Advance the receivers to now, for the filter and the idle threshold. Call it after reporting
    /// every input up to now.
    pub fn advance_receivers(&mut self) {
        let now = self.now();
        for n in 0..2 {
            self.receive(n, |rx, mem, events| rx.advance(now, mem, events));
        }
    }
    fn receive(&mut self, n: usize, step: impl FnOnce(&mut RmtRx, &mut [u32], &mut RxEvents)) {
        let Some(r) = self.receivers.as_deref_mut() else { return };
        let mut events = RxEvents::default();
        step(&mut r.rx[n], &mut self.rmt.mem, &mut events);
        // CHm_RX_END 2 + n, CHm_ERR 6 + n, CHm_RX_THR_EVENT 10 + n (rmt_reg.h, IDF v5.5.4)
        self.rmt.int_raw |= (u32::from(events.end) << 2 | u32::from(events.error) << 6 | u32::from(events.threshold) << 10) << n;
    }
    fn map(off: u32) -> Option<u32> {
        Some(match off {
            0x00..=0x0c => off,                 // CHnDATA
            0x10 | 0x14 => 0x20 + (off - 0x10), // CH0/1 CONF0 (TX)
            0x28 | 0x2c => 0x50 + (off - 0x28), // CH0/1 STATUS
            0x38 => 0x70,
            0x3c => 0x74,
            0x40 => 0x78,
            0x44 => 0x7c,                       // INT_RAW / ST / ENA / CLR
            0x48 | 0x4c => 0x80 + (off - 0x48), // CH0/1 CARRIER_DUTY
            0x58 | 0x5c => 0xa0 + (off - 0x58), // CH0/1 TX_LIM
            0x68 => 0xc0,
            0x6c => 0xc4,
            0x70 => 0xc8,                           // SYS_CONF, TX_SIM, REF_CNT_RST
            0x400..=0x6fc => 0x800 + (off - 0x400), // symbol memory, 48 words per channel
            _ => return None,
        })
    }
}
impl Receivers {
    fn receiving(&self) -> bool {
        self.rx.iter().any(RmtRx::receiving)
    }
    fn captures_output(&self) -> bool {
        self.watched || self.receiving()
    }
    /// The RX channels' registers; `None` for any other.
    fn read(&self, off: u32) -> Option<u32> {
        Some(match off {
            0x18 | 0x20 => self.rx[(off as usize - 0x18) / 8].conf0,
            0x1c | 0x24 => self.rx[(off as usize - 0x1c) / 8].conf1,
            0x30 | 0x34 => self.rx[(off as usize - 0x30) / 4].status(),
            0x60 | 0x64 => self.rx[(off as usize - 0x60) / 4].limit,
            _ => return None,
        })
    }
    fn write(&mut self, off: u32, v: u32) -> bool {
        match off {
            0x18 | 0x20 => self.rx[(off as usize - 0x18) / 8].conf0 = v,
            0x1c | 0x24 => self.rx[(off as usize - 0x1c) / 8].write_conf1(v),
            0x30 | 0x34 => {} // STATUS is read-only
            0x60 | 0x64 => self.rx[(off as usize - 0x60) / 4].limit = v,
            _ => return false,
        }
        true
    }
}
impl Device for RmtCompact {
    fn read(&mut self, off: u32) -> u32 {
        match Self::map(off) {
            Some(o) => self.rmt.read(o),
            None => self.receivers.as_ref().and_then(|r| r.read(off)).unwrap_or_else(|| self.ram.read(off)),
        }
    }
    fn write(&mut self, off: u32, v: u32) -> WriteEffect {
        let Some(o) = Self::map(off) else {
            let Some(r) = self.receivers.as_deref_mut() else {
                self.ram.write(off, v);
                return WriteEffect::NONE;
            };
            let captured = r.captures_output();
            if !r.write(off, v) {
                self.ram.write(off, v);
            }
            if !captured && r.captures_output() {
                r.level = [0, 1].map(|n| self.rmt.idle_level(n));
                r.output.clear();
            }
            return WriteEffect::NONE;
        };
        self.rmt.write(o, v);
        // CONF0 may stop a channel, or set the level of an idle one.
        if let (0x10 | 0x14, Some(r)) = (off, self.receivers.as_deref_mut()) {
            let channel = (off as usize - 0x10) / 4;
            if r.captures_output() && !self.rmt.ch[channel].running {
                r.output.retain(|change| change.channel != channel || change.cycle <= r.now);
                r.output.push(OutputChange { cycle: r.now, channel, level: self.rmt.idle_level(channel) });
            }
        }
        WriteEffect::NONE
    }
    fn irq_sources(&self) -> u64 {
        self.rmt.irq() as u64
    }
    fn clock(&self) -> Option<ClockDomain> {
        Some(ClockDomain::Cpu)
    }
    fn tick(&mut self, cycles: u64) {
        let Some(r) = self.receivers.as_deref_mut() else { return self.rmt.tick(cycles) };
        r.now += cycles;
        if !r.captures_output() {
            return self.rmt.tick(cycles);
        }
        let (now, output) = (r.now, &mut r.output);
        self.rmt.tick_with_output(cycles, |channel, ago, level| {
            output.push(OutputChange { cycle: now.saturating_add_signed(-ago), channel, level });
        });
    }
    /// A channel mid-transmission raises TX_END/TX_THR from its own symbol clock: while one
    /// runs, time may only be skipped one symbol at a time (the shortest WS2812 symbol is
    /// 0.4 µs; 32 cycles is under that at any RMT divider the led_strip driver uses).
    fn has_deadline(&self) -> bool {
        true
    }
    /// A receiver's own deadlines are the filter and the idle threshold; an edge comes from a
    /// transmitter or from the board, which has deadlines of its own.
    fn next_deadline(&self) -> Option<u64> {
        if self.rmt.is_running() {
            return Some(32);
        }
        let due = self.receivers.as_ref().and_then(|r| Some(r.rx.iter().filter_map(RmtRx::deadline).min()?.saturating_sub(r.now)));
        Some(due.unwrap_or(u64::MAX))
    }
}
