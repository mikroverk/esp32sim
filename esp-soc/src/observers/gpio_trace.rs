//! The page's GPIO trace: a fixed-size ring of the newest GPIO edges, its drop count, and a VCD.
//!
//! The page turns it on and off (`gpio_trace` on the WebSocket, `docs/web-ui.md`); only while it
//! is on is an observer attached, so a run with the trace off schedules exactly as one without it.
//!
//! Reports do not reach observers in time order: a board's input edge carries its own time and is
//! reported when the bus next advances the board, after output changes stamped later. So a report
//! waits until it is `SETTLE_NS` old (`settle`), and the waiting reports are then placed in time
//! order. Placing is append-only: an edge's place in the ring, its sequence number for the page
//! and its time order are one order, and a level repeat is judged against the pin's level just
//! before it in time. A chip reset sets outputs low without a report, so it clears the levels
//! repeats are judged against (`chip_reset`), and the VCD writes `x` at it for every pin whose
//! level it had written: from the reset to the pin's next edge the trace does not know it.
//!
//! The cutoff (`cutoff`) is the cycle up to which reports have been placed: `SETTLE_NS` before the
//! bus's cycle at the last `settle`, or the last report at `finish`. Every held edge is at or
//! before it, so a report older than the retained window (the oldest held edge) is always at or
//! before it too. A report at or before the cutoff is late: it is counted in `late` and changes
//! nothing else, not the held edges, their sequence numbers, the pins' levels (the pin's next
//! report is judged against its last placed edge, so each pin's edges still alternate) or the
//! VCD's start values.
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
/// GPIO numbers a trace can name: those of the chip with the most (the P4's 57).
pub const PINS: usize = esp_periph::gpio::GPIO_MAX_PINS;
const _: () = assert!(PINS <= 64, "pin masks are u64");
/// How old a report must be before it is placed: far more than a board's input edge can trail the
/// bus. The page's live view trails the run by this much; the VCD includes what still waits.
pub const SETTLE_NS: u64 = 10_000_000;
/// Most reports waiting to be placed; past this the oldest half is placed early.
const PENDING_MAX: usize = 1 << 16;
/// The `pin` of a waiting chip reset.
const RESET: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge { pub cycle: u64, pub pin: u8, pub level: bool }

/// A report waiting to be placed, ordered by time and then by arrival.
#[derive(Clone, Copy)]
struct Report { cycle: u64, pin: u8, level: bool }

/// A fixed-size ring of GPIO edges. When it is full the oldest edge goes, and `dropped` counts it.
#[derive(Clone)]
pub struct GpioTrace {
    cpu_hz: u64,
    capacity: usize,
    settle: u64,
    /// pins traced, bit n = GPIO n; `None` traces every pin
    pins: Option<u64>,
    /// the placed edges, oldest first; the first has sequence number `total - len`
    ring: VecDeque<Edge>,
    /// reports not yet placed, in (cycle, arrival) order
    pending: VecDeque<Report>,
    /// the cutoff: every report at or before this cycle has been placed
    placed_to: Option<u64>,
    /// each pin's level after the placed reports (0 unknown, 1 low, 2 high)
    level: [u8; PINS],
    /// level of each pin before the oldest edge still held, as the newest dropped edge (or a
    /// chip reset after it: unknown) left it
    base: [u8; PINS],
    /// the chip resets placed after the newest dropped edge, oldest first: (sequence number of
    /// the edge placed next, cycle). One with no edge since the last is not kept, so there are
    /// at most `capacity + 1`.
    resets: VecDeque<(u64, u64)>,
    /// pins with an edge since the start
    seen: u64,
    total: u64,
    dropped: u64,
    late: u64,
}

fn bit(pin: u8) -> u64 { if (pin as usize) < PINS { 1u64 << pin } else { 0 } }

impl GpioTrace {
    /// `capacity` is clamped to 1..=`MAX_CAPACITY`; `pins` lists GPIO numbers, empty for all
    /// (numbers past `PINS` are no pins: a list of only those traces nothing).
    pub fn new(capacity: usize, pins: &[u8], cpu_hz: u64) -> Self {
        let capacity = capacity.clamp(1, MAX_CAPACITY);
        let cpu_hz = cpu_hz.max(1);
        let settle = (SETTLE_NS as u128 * cpu_hz as u128 / 1_000_000_000).min(u64::MAX as u128) as u64;
        GpioTrace { cpu_hz, capacity, settle, pins: (!pins.is_empty()).then(|| pins.iter().fold(0, |m, &p| m | bit(p))), ring: VecDeque::with_capacity(capacity.min(DEFAULT_CAPACITY)),
                    pending: VecDeque::new(), placed_to: None, level: [0; PINS], base: [0; PINS], resets: VecDeque::new(), seen: 0, total: 0, dropped: 0, late: 0 }
    }
    pub fn capacity(&self) -> usize { self.capacity }
    /// Edges placed since the start, held or dropped; the next placed edge gets this sequence number.
    pub fn total(&self) -> u64 { self.total }
    /// Edges the ring dropped (the oldest first) to make room.
    pub fn dropped(&self) -> u64 { self.dropped }
    /// Reports that came at or before the cutoff, so were not placed.
    pub fn late(&self) -> u64 { self.late }
    /// The cycle up to which reports have been placed (`None` before the first `settle`): a report
    /// at or before it is late.
    pub fn cutoff(&self) -> Option<u64> { self.placed_to }
    /// Reports waiting to be placed.
    pub fn waiting(&self) -> usize { self.pending.len() }
    pub fn len(&self) -> usize { self.ring.len() }
    pub fn is_empty(&self) -> bool { self.ring.is_empty() }
    pub fn edges(&self) -> impl Iterator<Item = &Edge> { self.ring.iter() }
    /// Whole nanoseconds since power-on, as `--board socket:` counts them.
    pub fn ns(&self, cycle: u64) -> u64 { (cycle as u128 * 1_000_000_000 / self.cpu_hz as u128).min(u64::MAX as u128) as u64 }
    fn ps(&self, cycle: u64) -> u64 { (cycle as u128 * 1_000_000_000_000 / self.cpu_hz as u128).min(u64::MAX as u128) as u64 }
    pub fn traces(&self, pin: u8) -> bool { (pin as usize) < PINS && self.pins.is_none_or(|m| m & bit(pin) != 0) }

    /// A pin reported at `level` at `cycle`. It waits until `settle` places it; one at or before
    /// the cutoff is late: counted, and nothing else.
    pub fn record(&mut self, cycle: u64, pin: u8, level: bool) {
        if self.traces(pin) { self.report(Report { cycle, pin, level }); }
    }

    /// A chip reset at `cycle`: outputs go low unreported, so each pin's level is unknown after it
    /// and the next report of every pin is an edge, whatever level it repeats. It waits and is
    /// placed in time order like a pin's report, and like one it is late at or before the cutoff
    /// (`Machine::reboot` passes the bus's cycle, which the cutoff trails).
    pub fn chip_reset(&mut self, cycle: u64) { self.report(Report { cycle, pin: RESET, level: false }); }

    fn report(&mut self, r: Report) {
        if self.placed_to.is_some_and(|to| r.cycle <= to) { self.late += 1; return; }
        self.wait(r);
    }

    fn wait(&mut self, r: Report) {
        let at = self.pending.iter().rposition(|w| w.cycle <= r.cycle).map_or(0, |i| i + 1);
        self.pending.insert(at, r);
        if self.pending.len() > PENDING_MAX {
            let to = self.pending[self.pending.len() - PENDING_MAX / 2 - 1].cycle;
            self.place_to(to);
        }
    }

    /// Place the reports at least `SETTLE_NS` older than `now`, the bus's cycle.
    pub fn settle(&mut self, now: u64) { if let Some(to) = now.checked_sub(self.settle) { self.place_to(to); } }

    /// Place every waiting report: nothing will report again (the trace has stopped).
    pub fn finish(&mut self) { if let Some(last) = self.pending.back() { let to = last.cycle; self.place_to(to); } }

    /// A copy with every waiting report placed: what the trace holds once it settles.
    pub fn settled(&self) -> std::borrow::Cow<'_, GpioTrace> {
        if self.pending.is_empty() { return std::borrow::Cow::Borrowed(self); }
        let mut t = self.clone();
        t.finish();
        std::borrow::Cow::Owned(t)
    }

    fn place_to(&mut self, to: u64) {
        if self.placed_to.is_some_and(|placed| placed >= to) { return; }
        while self.pending.front().is_some_and(|r| r.cycle <= to) {
            let Some(r) = self.pending.pop_front() else { break };
            self.place(r);
        }
        self.placed_to = Some(to);
    }

    fn place(&mut self, r: Report) {
        if r.pin == RESET {
            self.level = [0; PINS];
            if self.resets.back().is_none_or(|&(next, _)| next < self.total) { self.resets.push_back((self.total, r.cycle)); }
            return;
        }
        let p = r.pin as usize;
        let l = 1 + r.level as u8;
        if self.level[p] == l { return; }
        self.level[p] = l;
        self.seen |= bit(r.pin);
        self.total += 1;
        if self.ring.len() == self.capacity {
            if let Some(old) = self.ring.pop_front() {
                // the oldest edge's number (`total` counts the new one); the resets before it go too
                let seq = self.total - 1 - self.capacity as u64;
                while self.resets.front().is_some_and(|&(next, _)| next <= seq) { self.resets.pop_front(); self.base = [0; PINS]; }
                self.base[old.pin as usize] = 1 + old.level as u8;
            }
            self.dropped += 1;
        }
        self.ring.push_back(Edge { cycle: r.cycle, pin: r.pin, level: r.level });
    }

    /// The held edges with sequence numbers at or above `from` (an edge's sequence number is its
    /// place among every edge placed, from 0); the first returned number says where it starts.
    pub fn since(&self, from: u64) -> (u64, impl Iterator<Item = &Edge>) {
        let first = self.total - self.ring.len() as u64;
        let start = from.clamp(first, self.total);
        (start, self.ring.iter().skip((start - first) as usize))
    }

    /// The trace as a VCD once it settles: a `$comment` with what was captured, dropped and late,
    /// one 1-bit wire per pin that had an edge, its level before the first edge held (`x` where no
    /// dropped edge said, or a chip reset came after it), then the edges in time order, at 1 ps,
    /// with an `x` at each chip reset for every wire whose level was written.
    pub fn to_vcd(&self) -> String {
        let t = self.settled();
        let mut s = String::with_capacity(256 + t.ring.len() * 16);
        let _ = writeln!(s, "$comment esp32sim gpio trace: {} edges held of {} recorded, {} dropped (oldest first), {} late, capacity {}; time since power-on $end",
                         t.ring.len(), t.total, t.dropped, t.late, t.capacity);
        s.push_str("$timescale 1ps $end\n$scope module esp32sim $end\n");
        let pins = (0..PINS as u8).filter(|&p| t.seen & bit(p) != 0);
        for p in pins.clone() { let _ = writeln!(s, "$var wire 1 g{p} gpio{p} $end"); }
        s.push_str("$upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n");
        for p in pins { let _ = writeln!(s, "{}g{p}", ['x', '0', '1'][t.base[p as usize] as usize]); }
        s.push_str("$end\n");
        // time 0 is already open: an edge at power-on goes after the initial values, under it
        let mut last = Some(0);
        let mut at = |s: &mut String, cycle: u64| { let ps = t.ps(cycle); if last != Some(ps) { let _ = writeln!(s, "#{ps}"); last = Some(ps); } };
        // each wire's value as written (0 x, 1 low, 2 high), and the resets between the edges
        let mut value = t.base;
        let mut resets = t.resets.iter().peekable();
        let first = t.total - t.ring.len() as u64;
        for (seq, e) in (first..).zip(t.ring.iter().map(Some).chain([None])) {
            if let Some(&(_, cycle)) = resets.next_if(|&&(next, _)| next == seq) {
                if value.iter().any(|&v| v != 0) { at(&mut s, cycle); }
                for (p, v) in value.iter_mut().enumerate().filter(|(_, v)| **v != 0) { let _ = writeln!(s, "xg{p}"); *v = 0; }
            }
            let Some(e) = e else { break };
            at(&mut s, e.cycle);
            let _ = writeln!(s, "{}g{}", e.level as u8, e.pin);
            value[e.pin as usize] = 1 + e.level as u8;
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

    fn held(t: &GpioTrace) -> Vec<(u64, u8, bool)> { t.edges().map(|e| (e.cycle, e.pin, e.level)).collect() }

    #[test]
    fn repeated_levels_are_no_edges_and_untraced_pins_are_ignored() {
        let mut t = GpioTrace::new(8, &[0, 11], 240_000_000);
        t.record(10, 0, true); t.record(11, 0, true); t.record(12, 5, false); t.record(13, 11, false); t.record(14, 0, false);
        t.record(15, 200, true); t.record(16, PINS as u8, true);
        t.finish();
        assert_eq!(held(&t), [(10, 0, true), (13, 11, false), (14, 0, false)]);
        assert_eq!((t.total(), t.dropped(), t.late()), (3, 0, 0));
        let t = GpioTrace::new(8, &[200], 240_000_000);
        assert!((0..=255).all(|p| !t.traces(p)), "a list of no pins is not every pin");
    }

    #[test]
    fn reports_out_of_order_are_placed_in_time_order() {
        let mut t = GpioTrace::new(8, &[], 1_000_000_000);
        t.record(100, 1, true); t.record(50, 2, true); t.record(100, 3, true);
        assert!(t.is_empty() && t.waiting() == 3, "nothing is placed before it settles");
        t.finish();
        assert_eq!(t.edges().map(|e| e.pin).collect::<Vec<_>>(), [2, 1, 3]);
    }

    /// One pin reported out of order: a repeat is judged in time order, not in arrival order.
    /// In arrival order, 200 high, 100 low, 300 low would make 300 a repeat of 100 and lose it.
    #[test]
    fn one_pin_out_of_order_keeps_every_change() {
        let mut t = GpioTrace::new(8, &[], 1_000_000_000);
        t.record(200, 4, true); t.record(100, 4, false); t.record(300, 4, false); t.record(250, 4, true);
        t.finish();
        assert_eq!(held(&t), [(100, 4, false), (200, 4, true), (300, 4, false)], "250 repeats 200");
        assert_eq!(t.total(), 3);
    }

    /// A full ring keeps the newest edges in time, not the latest to arrive, and each pin's VCD
    /// start is the level the newest dropped edge of that pin left.
    #[test]
    fn a_full_ring_keeps_the_newest_in_time() {
        let mut t = GpioTrace::new(2, &[], 1_000_000_000);
        t.record(30, 1, true); t.record(20, 2, true); t.record(10, 1, false); t.record(5, 2, false);
        t.finish();
        assert_eq!(held(&t), [(20, 2, true), (30, 1, true)]);
        assert_eq!((t.total(), t.dropped()), (4, 2));
        let vcd = t.to_vcd();
        assert!(vcd.contains("$dumpvars\n0g1\n0g2\n$end"), "{vcd}");
    }

    /// The live stream numbers edges in their place: what one push sent is never sent again, and
    /// a report that arrives after its time was placed is counted, not slipped in behind it.
    #[test]
    fn sequence_numbers_survive_reports_across_pushes() {
        let mut t = GpioTrace::new(16, &[], 1000);   // 1 cycle = 1 ms: a report settles 10 cycles on
        t.record(1, 1, true); t.record(3, 2, true); t.record(2, 3, true);
        t.settle(13);
        assert_eq!(t.cutoff(), Some(3));
        let (first, sent) = t.since(0);
        assert_eq!((first, sent.map(|e| e.pin).collect::<Vec<_>>()), (0, vec![1, 3, 2]));
        let cursor = t.total();
        t.record(14, 4, true);
        t.record(2, 5, true);    // its time was placed at the last push
        t.record(3, 2, false);   // nor is this one placed
        t.settle(30);
        let (first, sent) = t.since(cursor);
        assert_eq!((first, sent.map(|e| e.pin).collect::<Vec<_>>()), (cursor, vec![4]), "the new edge, once");
        assert_eq!((t.total(), t.late()), (4, 2));
        t.record(31, 2, false);
        t.finish();
        assert_eq!(held(&t).last(), Some(&(31, 2, false)), "pin 2's last placed edge was high: its next low is an edge");
    }

    /// A late report, whether inside the retained window or older than its oldest edge, is counted
    /// and changes nothing else: the held edges and their numbers, the levels the next reports are
    /// judged against (each pin's edges alternate) and the VCD's start values stay as they were.
    #[test]
    fn a_late_report_changes_nothing_but_the_count() {
        let mut t = GpioTrace::new(2, &[], 1000);
        for (c, p, l) in [(1, 1, true), (2, 1, false), (3, 2, true), (4, 1, true)] { t.record(c, p, l); }
        t.settle(15);   // cutoff 5: holds (3, 2, high) and (4, 1, high); pin 1's start is low
        let before = (held(&t), t.total(), t.dropped(), t.to_vcd());
        t.record(0, 1, true);    // older than the retained window
        t.record(2, 2, false);   // older than the oldest held edge too
        t.record(5, 2, false);   // at the cutoff, inside the window
        assert_eq!(t.late(), 3);
        assert_eq!((held(&t), t.total(), t.dropped()), (before.0.clone(), before.1, before.2));
        assert_eq!(t.to_vcd().replace(" 3 late", " 0 late"), before.3, "the same VCD but for the count");
        t.record(6, 2, true);    // pin 2's last placed edge is high: a repeat
        t.record(7, 2, false);
        t.finish();
        assert_eq!(held(&t), [(4, 1, true), (7, 2, false)]);
    }

    #[test]
    fn a_chip_reset_forgets_the_levels() {
        let mut t = GpioTrace::new(8, &[], 1_000_000_000);
        t.record(10, 7, true);
        t.chip_reset(20);
        t.record(30, 7, true);   // the guest drives it high again after the reset set it low
        t.record(40, 7, true);
        t.finish();
        assert_eq!(held(&t), [(10, 7, true), (30, 7, true)]);
        // a report before the reset is still judged against the levels before it
        let mut t = GpioTrace::new(8, &[], 1_000_000_000);
        t.record(10, 7, true); t.chip_reset(20); t.record(15, 7, true);
        t.finish();
        assert_eq!(held(&t), [(10, 7, true)]);
    }

    /// A reset takes the path a pin's report takes: at or before the cutoff it is late, counted
    /// and nothing else, so the levels stay (`Machine::reboot` never gives one: its cycle is the
    /// bus's, which the cutoff trails).
    #[test]
    fn a_chip_reset_at_or_before_the_cutoff_is_late_like_a_report() {
        let mut t = GpioTrace::new(8, &[], 1000);
        t.record(1, 7, true);
        t.settle(15);   // cutoff 5
        t.chip_reset(5);
        assert_eq!((t.late(), t.waiting()), (1, 0));
        t.record(20, 7, true);   // a repeat: the late reset forgot no level
        t.chip_reset(21);
        t.record(22, 7, true);   // after a reset in time, an edge
        t.finish();
        assert_eq!(held(&t), [(1, 7, true), (22, 7, true)]);
        assert_eq!((t.total(), t.late()), (2, 1));
    }

    /// The VCD shows a chip reset: `x` at it for every wire with a level, until the pin's next
    /// edge, also where the edge before the reset was dropped (cap 1: high at 10, reset at 20,
    /// high at 30 read as high throughout).
    #[test]
    fn the_vcd_marks_a_chip_reset() {
        let vcd = |cap: usize, reports: &[(u64, Option<(u8, bool)>)]| {
            let mut t = GpioTrace::new(cap, &[], 1_000_000_000);
            for &(c, r) in reports { match r { Some((p, l)) => t.record(c, p, l), None => t.chip_reset(c) } }
            t.finish();
            let v = t.to_vcd();
            v[v.find("$dumpvars").unwrap()..].replace('\n', " ")
        };
        assert_eq!(vcd(1, &[(10, Some((7, true))), (20, None), (30, Some((7, true)))]), "$dumpvars 1g7 $end #20000 xg7 #30000 1g7 ");
        // after the newest held edge, and only wires with a level: none for a second reset
        assert_eq!(vcd(8, &[(10, Some((7, true))), (12, Some((8, false))), (20, None), (21, None)]),
                   "$dumpvars xg7 xg8 $end #10000 1g7 #12000 0g8 #20000 xg7 xg8 ");
        // dropped with the edges after it: the start is unknown for pin 7, pin 8's dropped edge after it
        assert_eq!(vcd(1, &[(10, Some((7, true))), (20, None), (25, Some((8, true))), (30, Some((7, true)))]),
                   "$dumpvars xg7 1g8 $end #30000 1g7 ");
        // a reset at power-on, before any level, writes nothing
        assert_eq!(vcd(8, &[(0, None), (5, Some((7, true)))]), "$dumpvars xg7 $end #5000 1g7 ");
    }

    /// A boot loop with an edge between resets keeps at most one reset per held edge.
    #[test]
    fn the_resets_kept_are_bounded() {
        let mut t = GpioTrace::new(4, &[], 1_000_000_000);
        for i in 0..1000u64 { t.chip_reset(3 * i); t.chip_reset(3 * i + 1); t.record(3 * i + 2, 7, true); }
        t.finish();
        assert_eq!((t.total(), t.len(), t.resets.len()), (1000, 4, 4), "every report is an edge after a reset");
        assert!(t.to_vcd().ends_with("#2997000\nxg7\n#2999000\n1g7\n"));
    }

    #[test]
    fn an_edge_at_power_on_opens_no_second_time_zero() {
        let mut t = GpioTrace::new(8, &[], 240_000_000);
        t.record(0, 3, true); t.record(0, 4, false); t.record(1, 3, false);
        let vcd = t.to_vcd();
        assert_eq!(vcd.lines().filter(|l| *l == "#0").count(), 1, "{vcd}");
        assert!(vcd.ends_with("$end\n1g3\n0g4\n#4166\n0g3\n"), "{vcd}");
    }

    #[test]
    fn the_waiting_reports_go_into_the_vcd() {
        let mut t = GpioTrace::new(8, &[], 240_000_000);
        t.record(100, 3, true);
        assert_eq!(t.len(), 0);
        assert!(t.to_vcd().ends_with("#416666\n1g3\n"));
        assert_eq!((t.total(), t.waiting()), (0, 1), "saving places nothing");
    }

    #[test]
    fn waiting_is_bounded() {
        let mut t = GpioTrace::new(4, &[], 1_000_000_000);
        for c in 0..(PENDING_MAX as u64 + 1) { t.record(c, 1, c % 2 == 0); }
        assert_eq!(t.waiting(), PENDING_MAX / 2);
        assert_eq!((t.total(), t.len()), (PENDING_MAX as u64 / 2 + 1, 4));
    }

    #[test]
    fn nanoseconds_match_the_socket_board() {
        let t = GpioTrace::new(1, &[], 240_000_000);
        assert_eq!(t.ns(240_000_000), 1_000_000_000);
        assert_eq!(t.ns(1), 4, "floor, as ns_of_cycle");
    }
}
