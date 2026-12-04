//! The page's GPIO trace: a fixed-size ring of the newest GPIO edges, its drop count, and a VCD.
//!
//! The page turns it on and off (`gpio_trace` on the WebSocket, `docs/web-ui.md`); only while it
//! is on is an observer attached, so a run with the trace off schedules exactly as one without it.
//!
//! Times are those of `--board socket:` (`docs/socket-board.md`, "Time"): emulated time since
//! power-on from the bus's cycle counter, which a chip reset does not restart; the page gets whole
//! nanoseconds, the VCD picoseconds (as `--vcd` writes them), so edges one cycle apart stay apart.
//! Pins are GPIO numbers, `gpioN` in the VCD as in `--vcd`.
use crate::observe::{Ctx, Observer, Wants};
use crate::soc::Soc;
use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

/// Most edges a trace may hold; a VCD of a full ring is a few MB.
pub const MAX_CAPACITY: usize = 1 << 18;
/// What the page gets unless it asks for another size.
pub const DEFAULT_CAPACITY: usize = 4096;
const PINS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge { pub cycle: u64, pub pin: u8, pub level: bool }

/// A fixed-size ring of GPIO edges. When it is full the oldest edge goes, and `dropped` counts it.
pub struct GpioTrace {
    cpu_hz: u64,
    capacity: usize,
    ring: VecDeque<Edge>,
    /// pins traced, bit n = GPIO n; 0 traces every pin
    pins: u128,
    /// last level seen per pin (0 unknown, 1 low, 2 high): a report that does not change it is no edge
    last: [u8; PINS],
    /// level of each pin before the oldest edge still held, as far as a dropped edge told it
    base: [u8; PINS],
    /// pins with an edge since the start
    seen: u128,
    total: u64,
    dropped: u64,
}

fn bit(pin: u8) -> u128 { if (pin as usize) < PINS { 1u128 << pin } else { 0 } }

impl GpioTrace {
    /// `capacity` is clamped to 1..=`MAX_CAPACITY`; `pins` lists GPIO numbers, empty for all.
    pub fn new(capacity: usize, pins: &[u8], cpu_hz: u64) -> Self {
        let capacity = capacity.clamp(1, MAX_CAPACITY);
        GpioTrace { cpu_hz: cpu_hz.max(1), capacity, ring: VecDeque::with_capacity(capacity), pins: pins.iter().fold(0, |m, &p| m | bit(p)),
                    last: [0; PINS], base: [0; PINS], seen: 0, total: 0, dropped: 0 }
    }
    pub fn capacity(&self) -> usize { self.capacity }
    /// Edges recorded since the start, held or dropped.
    pub fn total(&self) -> u64 { self.total }
    /// Edges the ring dropped (the oldest first) to make room.
    pub fn dropped(&self) -> u64 { self.dropped }
    pub fn len(&self) -> usize { self.ring.len() }
    pub fn is_empty(&self) -> bool { self.ring.is_empty() }
    pub fn edges(&self) -> impl Iterator<Item = &Edge> { self.ring.iter() }
    /// Whole nanoseconds since power-on, as `--board socket:` counts them.
    pub fn ns(&self, cycle: u64) -> u64 { (cycle as u128 * 1_000_000_000 / self.cpu_hz as u128).min(u64::MAX as u128) as u64 }
    fn ps(&self, cycle: u64) -> u64 { (cycle as u128 * 1_000_000_000_000 / self.cpu_hz as u128).min(u64::MAX as u128) as u64 }
    pub fn traces(&self, pin: u8) -> bool { self.pins == 0 || self.pins & bit(pin) != 0 }

    /// A pin reported at `level`: an edge if the pin is traced and the level is new (or the
    /// first seen). Edges stay in time order; one reported late goes in its place.
    pub fn record(&mut self, cycle: u64, pin: u8, level: bool) {
        if (pin as usize) >= PINS || !self.traces(pin) { return; }
        let l = 1 + level as u8;
        if self.last[pin as usize] == l { return; }
        self.last[pin as usize] = l;
        self.seen |= bit(pin);
        self.total += 1;
        if self.ring.len() == self.capacity {
            if let Some(old) = self.ring.pop_front() { self.base[old.pin as usize] = 1 + old.level as u8; }
            self.dropped += 1;
        }
        let at = self.ring.iter().rposition(|e| e.cycle <= cycle).map_or(0, |i| i + 1);
        self.ring.insert(at, Edge { cycle, pin, level });
    }

    /// The held edges with sequence numbers at or above `from` (an edge's sequence number is its
    /// place among every edge recorded, from 0); the first returned number says where it starts.
    pub fn since(&self, from: u64) -> (u64, impl Iterator<Item = &Edge>) {
        let first = self.total - self.ring.len() as u64;
        let start = from.max(first);
        (start, self.ring.iter().skip((start - first) as usize))
    }

    /// The ring as a VCD: a `$comment` with what was captured and dropped, one 1-bit wire per pin
    /// that had an edge, its level before the first edge held (`x` where no dropped edge said),
    /// then the edges in time order, at 1 ps.
    pub fn to_vcd(&self) -> String {
        let mut s = String::with_capacity(256 + self.ring.len() * 16);
        let _ = writeln!(s, "$comment esp32sim gpio trace: {} edges held of {} recorded, {} dropped (oldest first), capacity {}; time since power-on $end",
                         self.ring.len(), self.total, self.dropped, self.capacity);
        s.push_str("$timescale 1ps $end\n$scope module esp32sim $end\n");
        let pins = (0..PINS as u8).filter(|&p| self.seen & bit(p) != 0);
        for p in pins.clone() { let _ = writeln!(s, "$var wire 1 g{p} gpio{p} $end"); }
        s.push_str("$upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n");
        for p in pins { let _ = writeln!(s, "{}g{p}", ['x', '0', '1'][self.base[p as usize] as usize]); }
        s.push_str("$end\n");
        let mut last = None;
        for e in &self.ring {
            let t = self.ps(e.cycle);
            if last != Some(t) { let _ = writeln!(s, "#{t}"); last = Some(t); }
            let _ = writeln!(s, "{}g{}", e.level as u8, e.pin);
        }
        s
    }
}

/// The observer that feeds a shared `GpioTrace`; the web layer reads the same ring.
pub struct GpioTraceObserver(pub Arc<Mutex<GpioTrace>>);
impl<S: Soc> Observer<S> for GpioTraceObserver {
    fn name(&self) -> &'static str { "gpio-trace" }
    fn wants(&self) -> Wants { Wants::GPIO }
    fn on_gpio(&mut self, cycle: u64, pin: u8, level: bool) { if let Ok(mut t) = self.0.lock() { t.record(cycle, pin, level); } }
    fn report(&mut self, _cx: &Ctx) -> String { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_levels_are_no_edges_and_untraced_pins_are_ignored() {
        let mut t = GpioTrace::new(8, &[0, 11], 240_000_000);
        t.record(10, 0, true); t.record(11, 0, true); t.record(12, 5, false); t.record(13, 11, false); t.record(14, 0, false);
        assert_eq!(t.edges().map(|e| (e.cycle, e.pin, e.level)).collect::<Vec<_>>(), [(10, 0, true), (13, 11, false), (14, 0, false)]);
        assert_eq!((t.total(), t.dropped()), (3, 0));
    }

    #[test]
    fn a_late_report_goes_in_its_place() {
        let mut t = GpioTrace::new(8, &[], 1_000_000_000);
        t.record(100, 1, true); t.record(50, 2, true); t.record(100, 3, true);
        assert_eq!(t.edges().map(|e| e.pin).collect::<Vec<_>>(), [2, 1, 3]);
    }

    #[test]
    fn nanoseconds_match_the_socket_board() {
        let t = GpioTrace::new(1, &[], 240_000_000);
        assert_eq!(t.ns(240_000_000), 1_000_000_000);
        assert_eq!(t.ns(1), 4, "floor, as ns_of_cycle");
    }
}
