//! One RMT receive channel of the compact register map (C3, C5, C6): turns the edges of its input
//! into symbols in the channel's RAM. Registers: components/soc/esp32c6/register/soc/rmt_reg.h,
//! IDF v5.5.4. Derived from that header and the drivers of IDF v5.5.4 and esp-hal 1.3.0, not
//! compared with silicon.
//!
//! Not modelled: carrier removal, FIFO reads of the RAM, MEM_OWNER (stored, never an error) and the
//! STATE field of CHmSTATUS.
use crate::rmt::RMT_MEM_WORDS;

const RX_EN: u32 = 1 << 0;
const MEM_WR_RST: u32 = 1 << 1;
const APB_MEM_RST: u32 = 1 << 2;
const RX_FILTER_EN: u32 = 1 << 4;
const MEM_RX_WRAP_EN: u32 = 1 << 13;
const AFIFO_RST: u32 = 1 << 14;
const CONF_UPDATE: u32 = 1 << 15;
/// The longest half of a symbol: 15 bits.
const MAX_TICKS: u64 = 0x7fff;
/// The RMT RAM of a chip with this map: four channels' blocks.
const RAM_WORDS: usize = 4 * RMT_MEM_WORDS;

/// What a step of the receiver did, as the channel's interrupts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RxEvents { pub end: bool, pub error: bool, pub threshold: bool }

pub struct RmtRx {
    /// The first word of the channel's own block.
    base: usize,
    /// Group clock in CPU cycles: APB, as `Rmt` takes it for the transmitters.
    cycles_per_apb: u64,
    pub conf0: u32, pub conf1: u32, pub limit: u32,
    /// RX_EN as the last CONF_UPDATE applied it.
    enabled: bool,
    /// Enabled, and the frame has not ended.
    receiving: bool,
    /// The input's level, without the filter; none until it is first seen after a start.
    level: Option<bool>,
    /// The last edge that passed the filter, and the level since.
    last: Option<(u64, bool)>,
    /// An edge the filter still holds, and the level since.
    held: Option<(u64, bool)>,
    /// The first half of the symbol being received.
    half: Option<u32>,
    /// Words written since MEM_WR_RST, or since the last wrap.
    wr: usize,
    since_limit: u32,
    mem_full: bool,
}

impl RmtRx {
    /// Channel `n` of the RMT, 2 or 3, with the registers' reset values.
    pub fn new(n: usize, cycles_per_apb: u64) -> Self {
        RmtRx {
            base: n * RMT_MEM_WORDS, cycles_per_apb, conf0: 1 << 29 | 1 << 28 | 1 << 23 | 0x7fff << 8 | 2, conf1: 0xf << 5 | 1 << 3, limit: 128,
            enabled: false, receiving: false, level: None, last: None, held: None, half: None, wr: 0, since_limit: 0, mem_full: false,
        }
    }
    pub fn receiving(&self) -> bool { self.receiving }
    /// Blocks past the last channel's do not exist.
    fn mem_words(&self) -> usize { (((self.conf0 >> 23) & 7).max(1) as usize * RMT_MEM_WORDS).min(RAM_WORDS - self.base) }
    /// Divider 0 divides by 256 (`rmt_ll_rx_set_channel_clock_div`, components/hal/esp32c6/include/hal/rmt_ll.h, IDF v5.5.4).
    fn cycles_per_tick(&self) -> u64 { self.cycles_per_apb * match self.conf0 & 0xff { 0 => 256, div => div.into() } }
    fn idle_cycles(&self) -> u64 { (u64::from(self.conf0 >> 8 & 0x7fff) + 1) * self.cycles_per_tick() }
    /// RX_FILTER_THRES counts group clocks, not the channel's ticks.
    fn filter_cycles(&self) -> u64 { if self.conf1 & RX_FILTER_EN != 0 { u64::from(self.conf1 >> 5 & 0xff) * self.cycles_per_apb } else { 0 } }

    /// CHmCONF1. RX_EN takes effect at CONF_UPDATE. After a frame ends, the driver must clear RX_EN and set
    /// it again to receive another.
    pub fn write_conf1(&mut self, v: u32) {
        self.conf1 = v & !(MEM_WR_RST | APB_MEM_RST | AFIFO_RST | CONF_UPDATE);   // commands read as 0
        if v & MEM_WR_RST != 0 { self.wr = 0; self.mem_full = false; }
        if v & CONF_UPDATE == 0 { return; }
        let enable = v & RX_EN != 0;
        if enable && !self.enabled { (self.level, self.last, self.held, self.half, self.since_limit) = (None, None, None, None, 0); }
        self.receiving = enable && (self.receiving || !self.enabled);
        self.enabled = enable;
    }
    /// CHmSTATUS: MEM_WADDR_EX (8:0) and APB_MEM_RADDR (20:12) count from the start of the RMT RAM.
    pub fn status(&self) -> u32 { (self.base + self.wr) as u32 | (self.base as u32) << 12 | u32::from(self.mem_full) << 26 }

    /// The input is at `level` from cycle `at` on: an edge if it was not before, except for the first
    /// level after a start. Calls should come in order of time; an edge earlier than the one before it
    /// gets that one's time.
    pub fn input(&mut self, at: u64, level: bool, mem: &mut [u32], events: &mut RxEvents) {
        if !self.receiving || self.level.replace(level).is_none_or(|was| was == level) { return; }
        let at = self.held.or(self.last).map_or(at, |(before, _)| at.max(before));
        self.advance(at, mem, events);
        // The filter still held the edge before this one: that pulse was too short, and both go.
        if self.held.take().is_none() && self.receiving { self.held = Some((at, level)); }
        self.advance(at, mem, events);
    }
    /// Advance to `now`: accept an edge that the filter has held for long enough, and end the frame if
    /// the input has been idle for long enough.
    pub fn advance(&mut self, now: u64, mem: &mut [u32], events: &mut RxEvents) {
        if !self.receiving { return; }
        if let Some((at, level)) = self.held {
            if now - at < self.filter_cycles() { return; }
            self.held = None;
            // Durations are differences of tick counts, so rounding does not add up over a frame. A
            // pulse shorter than a tick counts as one: 0 would read as the end of the frame.
            let tick = self.cycles_per_tick();
            if let Some((last, was)) = self.last { self.push((at / tick - last / tick).clamp(1, MAX_TICKS) as u32, was, mem, events); }
            self.last = Some((at, level));
        }
        if self.last.is_some_and(|(last, _)| now - last >= self.idle_cycles()) { self.end(mem, events); }
    }
    /// The cycle at which `advance` next has something to do, unless an edge comes first.
    pub fn deadline(&self) -> Option<u64> {
        if !self.receiving { return None; }
        let idle = self.last.map(|(last, _)| last + self.idle_cycles());
        self.held.map(|(at, _)| at + self.filter_cycles()).into_iter().chain(idle).min()
    }

    /// The idle time ran out: a half of duration 0 marks the end.
    fn end(&mut self, mem: &mut [u32], events: &mut RxEvents) {
        let Some((_, level)) = self.last else { return };
        if self.half.is_none() { self.push(0, level, mem, events); }
        self.push(0, level, mem, events);
        // The RAM was full: the frame ended with that error instead.
        if self.receiving { self.receiving = false; events.end = true; }
    }
    /// Add one half of a symbol. The second half completes a word: write it to the RAM and move the write
    /// address, or end the frame with an error if the RAM is full.
    fn push(&mut self, ticks: u32, level: bool, mem: &mut [u32], events: &mut RxEvents) {
        let half = ticks | u32::from(level) << 15;
        let Some(first) = self.half.take() else { self.half = Some(half); return };
        let words = self.mem_words();
        if self.wr >= words { self.mem_full = true; self.receiving = false; events.error = true; return; }
        mem[self.base + self.wr] = first | half << 16;
        self.wr += 1;
        if self.wr == words && self.conf1 & MEM_RX_WRAP_EN != 0 { self.wr = 0; }
        self.since_limit += 1;
        if self.limit & 0x1ff != 0 && self.since_limit >= self.limit & 0x1ff { self.since_limit = 0; events.threshold = true; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TICK: u64 = 160;   // 1 us at 160 MHz: APB is 80 MHz, divider 80

    /// A channel 2 with 1 us ticks and an idle threshold of `idle` of them, receiving.
    fn receiver(idle: u32, conf1: u32) -> RmtRx {
        let mut rx = RmtRx::new(2, 2);
        rx.conf0 = 1 << 23 | idle << 8 | 80;
        rx.write_conf1(conf1 | RX_EN | MEM_WR_RST | CONF_UPDATE);
        rx.input(0, false, &mut [], &mut RxEvents::default());
        rx
    }
    /// Pulses of `us` microseconds from cycle 0, high first, then the time to go idle.
    fn play(rx: &mut RmtRx, us: &[u64], idle: u64) -> (Vec<u32>, RxEvents) {
        let (mut mem, mut events, mut at) = (vec![0u32; RAM_WORDS], RxEvents::default(), 0);
        for (i, &us) in us.iter().enumerate() { rx.input(at, i % 2 == 0, &mut mem, &mut events); at += us * TICK; }
        rx.input(at, us.len() % 2 == 0, &mut mem, &mut events);
        rx.advance(at + idle * TICK, &mut mem, &mut events);
        (mem, events)
    }
    fn symbol(high: u32, low: u32) -> u32 { 0x8000 | high | low << 16 }

    #[test]
    fn a_frame_ends_with_a_zero_half_once_the_input_is_idle() {
        let mut rx = receiver(100, 0);
        let (mem, events) = play(&mut rx, &[3, 70, 30], 100);
        assert_eq!((mem[96], mem[97], events), (symbol(3, 70), 0, RxEvents::default()), "100 us are not longer than the threshold");
        let (mem, events) = play(&mut receiver(100, 0), &[3, 70, 30], 101);
        assert_eq!(mem[96..98], [symbol(3, 70), symbol(30, 0)]);
        assert_eq!(events, RxEvents { end: true, ..Default::default() });
    }
    #[test]
    fn a_frame_of_whole_symbols_ends_with_a_word_of_its_own() {
        let mut rx = receiver(100, 0);
        // The last low time is what the threshold measures.
        let (mut mem, mut events) = (vec![u32::MAX; RAM_WORDS], RxEvents::default());
        for (at, level) in [(0, true), (5, false), (12, true)] { rx.input(at * TICK, level, &mut mem, &mut events); }
        rx.advance(200 * TICK, &mut mem, &mut events);
        assert_eq!(mem[96..98], [symbol(5, 7), 0x8000_8000], "both halves 0");
        assert_eq!(rx.status() & 0x1ff, 98, "counted from the start of the RMT RAM");
        assert!(events.end && !rx.receiving());
    }
    #[test]
    fn nothing_ends_before_the_first_edge() {
        let mut rx = receiver(100, 0);
        let (mut mem, mut events) = (vec![0; RAM_WORDS], RxEvents::default());
        rx.advance(1_000_000 * TICK, &mut mem, &mut events);
        assert!(rx.receiving() && rx.deadline().is_none());
        assert_eq!(events, RxEvents::default());
    }
    #[test]
    fn the_filter_drops_pulses_shorter_than_its_threshold() {
        // 40 group clocks of 2 cycles: 80 cycles
        for (width, words) in [(79, [symbol(50, 0), 0]), (80, [symbol(10, 1), symbol(40, 0)])] {
            let mut rx = receiver(100, RX_FILTER_EN | 40 << 5);
            let (mut mem, mut events) = (vec![0; RAM_WORDS], RxEvents::default());
            for (at, level) in [(0, true), (10 * TICK, false), (10 * TICK + width, true), (50 * TICK, false)] { rx.input(at, level, &mut mem, &mut events); }
            rx.advance(1000 * TICK, &mut mem, &mut events);
            assert_eq!(mem[96..98], words, "a low of {width} cycles");
        }
    }
    #[test]
    fn a_full_ram_is_an_error_unless_it_wraps() {
        let pulses = [1u64; 2 * RMT_MEM_WORDS + 3];
        let mut rx = receiver(100, 0);
        let (_, events) = play(&mut rx, &pulses, 200);
        assert!(events.error && !events.end && !rx.receiving());
        assert_eq!(rx.status() & (1 << 26 | 0x1ff), 1 << 26 | 144);
        let mut rx = receiver(100, MEM_RX_WRAP_EN);
        rx.limit = 24;
        let (mem, events) = play(&mut rx, &pulses, 200);
        assert_eq!(events, RxEvents { end: true, error: false, threshold: true });
        assert_eq!((mem[97], mem[98], rx.status() & 0x1ff), (symbol(1, 0), symbol(1, 1), 98), "the frame's end over its start");
        assert_eq!(mem[144], 0, "the next channel's block is untouched");
    }
    #[test]
    fn divider_0_divides_by_256() {
        let mut rx = receiver(100, 0);
        rx.conf0 &= !0xff;
        let (mem, _) = play(&mut rx, &[16], 1000);
        assert_eq!(mem[96], symbol(5, 0), "16 us are 2560 cycles, 5 ticks of 512");
    }
    #[test]
    fn a_new_frame_starts_with_an_empty_ram() {
        let mut rx = receiver(100, 0);
        play(&mut rx, &[1; 2 * RMT_MEM_WORDS + 3], 200);
        rx.write_conf1(MEM_WR_RST | CONF_UPDATE);
        assert_eq!(rx.status(), 96 << 12 | 96, "no MEM_FULL");
    }
    #[test]
    fn the_limit_counts_again_from_each_event() {
        let mut rx = receiver(100, 0);
        rx.limit = 2;
        let mut mem = vec![0; RAM_WORDS];
        let after: Vec<bool> = (1..=9).map(|edge| {
            let mut events = RxEvents::default();
            rx.input(edge * TICK, edge % 2 != 0, &mut mem, &mut events);
            events.threshold
        }).collect();
        assert_eq!(after, [false, false, false, false, true, false, false, false, true], "two symbols end with edges 5 and 9");
    }
    #[test]
    fn a_half_never_overflows_its_15_bits() {
        let mut rx = receiver(0x7fff, 0);
        let (mut mem, mut events) = (vec![0; RAM_WORDS], RxEvents::default());
        // Just inside the idle time, but over 0x8000 tick boundaries.
        for (at, level) in [(TICK - 1, true), (TICK - 1 + 0x8000 * TICK - 1, false)] { rx.input(at, level, &mut mem, &mut events); }
        rx.advance(0x20000 * TICK, &mut mem, &mut events);
        assert_eq!(mem[96], symbol(0x7fff, 0));
    }
    #[test]
    fn a_filtered_edge_is_due_when_the_filter_lets_it_through() {
        let mut rx = receiver(100, RX_FILTER_EN | 40 << 5);
        rx.input(1000, true, &mut [], &mut RxEvents::default());
        assert_eq!(rx.deadline(), Some(1080));
    }
    #[test]
    fn an_edge_that_comes_late_counts_as_simultaneous() {
        let mut rx = receiver(100, 0);
        let (mut mem, mut events) = (vec![0; RAM_WORDS], RxEvents::default());
        for (at, level) in [(10 * TICK, true), (5 * TICK, false), (20 * TICK, true)] { rx.input(at, level, &mut mem, &mut events); }
        assert_eq!(mem[96], symbol(1, 10));
    }
    #[test]
    fn a_receiver_that_ended_needs_rx_en_cleared_and_set() {
        let mut rx = receiver(100, 0);
        play(&mut rx, &[3], 200);
        rx.write_conf1(RX_EN | CONF_UPDATE);
        assert!(!rx.receiving());
        rx.write_conf1(CONF_UPDATE);
        rx.write_conf1(RX_EN);
        assert!(!rx.receiving(), "not before CONF_UPDATE");
        rx.write_conf1(RX_EN | CONF_UPDATE);
        assert!(rx.receiving());
    }
    /// Three blocks on channel 3, of which only its own exists, and every field at its maximum.
    #[test]
    fn guest_values_stay_inside_the_ram() {
        let mut rx = RmtRx::new(3, 2);
        rx.conf0 = !0xff | 1;
        rx.write_conf1(!RX_FILTER_EN);
        rx.input(0, false, &mut [], &mut RxEvents::default());
        let (mem, events) = play(&mut rx, &[1; 200], 0x8000);
        assert_eq!(mem.len(), RAM_WORDS);
        assert!(events.threshold || events.end || rx.receiving());
    }
}
