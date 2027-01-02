//! The RMT's receivers on the C6's pins, driven through the registers as IDF and esp-hal do.
use emu_core::Bus;
use esp32c6::bus::SocBus;
use esp_soc::board::{BoardEdge, BoardModel};
use esp_soc::SocBus as _;

const RMT: u32 = 0x6000_6000;
const GPIO: u32 = 0x6009_1000;
const PIN: u32 = 2;
const US: u64 = 160;
/// 1 us ticks (80 MHz / 80), one block.
const TX_CONF: u32 = 1 << 16 | 80 << 8 | 1 << 6;
const RX_START: u32 = 1 << 15 | 1 << 3 | 1 << 1 | 1;
const RX_END: u32 = 1 << 2;
const INVERT_OUT: u32 = 1 << 8;
const INVERT_IN: u32 = 1 << 6;

/// Pushes and releases of the pin at their cycles.
struct Board { plan: Vec<(u64, Option<bool>)>, edges: Vec<BoardEdge>, released: Vec<u8> }
impl BoardModel for Board {
    fn name(&self) -> &'static str { "rmt-rx-test" }
    fn next_deadline(&self) -> Option<u64> { self.plan.first().map(|p| p.0) }
    fn advance_to(&mut self, cycle: u64) {
        while self.plan.first().is_some_and(|p| p.0 <= cycle) {
            match self.plan.remove(0) {
                (cycle, Some(level)) => self.edges.push(BoardEdge { cycle, pin: PIN as u8, level }),
                _ => self.released.push(PIN as u8),
            }
        }
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn released_inputs(&mut self) -> Vec<u8> { std::mem::take(&mut self.released) }
}

/// Channel 0 transmits on PIN, an open-drain pad, and channel 2 receives from it with an idle threshold of 200 us.
fn bus(plan: Vec<(u64, Option<bool>)>, out: u32, inverted_in: u32) -> SocBus {
    let mut b = SocBus::new(1024, [0; 6]);
    b.board = Box::new(Board { plan, edges: Vec::new(), released: Vec::new() });
    b.attach_board_devices();
    for (addr, v) in [
        (0x6009_0004 + 4 * PIN, 1 << 12 | 1 << 9), (GPIO + 0x74 + 4 * PIN, 1 << 2), (GPIO + 0x24, 1 << PIN),
        (GPIO + 0x554 + 4 * PIN, 71 | out), (GPIO + 0x154 + 4 * 71, 0x80 | PIN | inverted_in),
        (RMT + 0x10, TX_CONF), (RMT + 0x18, 1 << 23 | 200 << 8 | 80), (RMT + 0x60, 48), (RMT + 0x40, RX_END),
    ] { b.write32(addr, v).unwrap(); }
    b
}
fn send(b: &mut SocBus, words: &[u32]) {
    for (i, &w) in words.iter().enumerate() { b.write32(RMT + 0x400 + 4 * i as u32, w).unwrap(); }
    b.write32(RMT + 0x10, TX_CONF | 1).unwrap();
}
fn high_low(high: u32, low: u32) -> u32 { 0x8000 | high | low << 16 }
fn received(b: &mut SocBus) -> Vec<u32> {
    let end = b.read32(RMT + 0x30).unwrap() & 0x1ff;
    (96..end).map(|w| b.read32(RMT + 0x400 + 4 * w).unwrap()).collect()
}
fn run(b: &mut SocBus, us: u64) { for _ in 0..us * US / 64 { b.tick(64); } }

#[test]
fn a_receiver_hears_the_transmitter_on_its_pin() {
    // Through both inversions, as a 1-Wire master drives an open-drain pad.
    let mut b = bus(Vec::new(), INVERT_OUT, INVERT_IN);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[high_low(3, 70), high_low(70, 3), high_low(9, 0)]);
    run(&mut b, 300);
    assert_eq!(b.read32(RMT + 0x38).unwrap() & RX_END, 0, "the threshold counts from the last edge");
    run(&mut b, 70);
    assert_eq!(received(&mut b), [high_low(3, 70), high_low(70, 3), high_low(9, 0)]);
    assert_eq!(b.read32(RMT + 0x3c).unwrap(), RX_END);
    assert_ne!(b.periph.source_status()[1] & 1 << (49 - 32), 0, "RMT_INTR");
}

#[test]
fn the_board_lengthens_a_low_pulse() {
    // The 3 us pulse of the second slot starts at 73 us; the board holds the line low to 103 us.
    let mut b = bus(vec![(74 * US, Some(false)), (103 * US, None)], INVERT_OUT, INVERT_IN);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[high_low(3, 70), high_low(3, 70), high_low(3, 70), 0]);
    run(&mut b, 600);
    let symbols = received(&mut b);
    assert_eq!((symbols[0], symbols[1] & 0x7fff, symbols[2]), (high_low(3, 70), 30, high_low(3, 0)));
}

#[test]
fn a_receiver_takes_edges_from_the_board_and_from_the_gpio_latch() {
    let mut b = bus(vec![(10 * US, Some(false)), (15 * US, Some(true)), (27 * US, Some(false)), (40 * US, None)], 0, 0);
    b.write32(GPIO + 0x554 + 4 * PIN, 128).unwrap();   // the GPIO latch, high: released
    b.write32(GPIO + 0x8, 1 << PIN).unwrap();
    b.write32(RMT + 0x1c, RX_START).unwrap();
    run(&mut b, 50);
    b.write32(GPIO + 0xc, 1 << PIN).unwrap();
    run(&mut b, 20);
    b.write32(GPIO + 0x8, 1 << PIN).unwrap();
    run(&mut b, 300);
    let symbols = received(&mut b);
    assert_eq!(symbols[0], 5 | (0x8000 | 12) << 16, "low 5 us, high 12 us, at the board's own cycles");
    assert_eq!(symbols.len(), 3);
    let ticks = |half: u32| half & 0x7fff;
    assert!(ticks(symbols[1]).abs_diff(13) <= 1 && ticks(symbols[2]).abs_diff(20) <= 1, "{symbols:x?}: a release and a write show at the end of the round");
}

#[test]
fn an_idle_machine_wakes_for_the_end_of_a_frame() {
    let mut b = bus(vec![(10 * US, Some(false)), (15 * US, Some(true))], 0, 0);
    b.write32(GPIO + 0x554 + 4 * PIN, 128).unwrap();
    b.write32(RMT + 0x1c, RX_START).unwrap();
    let mut steps = 0;
    while b.read32(RMT + 0x38).unwrap() & RX_END == 0 {
        let skip = b.next_deadline().expect("a deadline until the frame ends");
        b.tick(skip as u32);
        steps += 1;
        assert!(steps < 20);
    }
    assert!((216 * US..=217 * US).contains(&b.cycles), "15 us, then more than 200 us: {}", b.cycles);
}

#[test]
fn a_receiver_without_an_input_waits() {
    let mut b = bus(Vec::new(), INVERT_OUT, INVERT_IN);
    b.write32(GPIO + 0x154 + 4 * 71, 0).unwrap();   // not routed
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[high_low(3, 70), 0]);
    run(&mut b, 1000);
    assert_eq!((b.read32(RMT + 0x38).unwrap(), received(&mut b)), (1, Vec::new()), "only TX_END");
    b.write32(RMT + 0x1c, 1 << 15).unwrap();
    assert!(!b.periph.rmt.receiving());
}

#[test]
fn a_pad_with_its_input_disabled_is_no_input() {
    let mut b = bus(Vec::new(), INVERT_OUT, INVERT_IN);
    b.write32(0x6009_0004 + 4 * PIN, 1 << 12).unwrap();   // FUN_IE off
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[high_low(3, 70), 0]);
    run(&mut b, 1000);
    assert_eq!(received(&mut b), Vec::new());
}

#[test]
fn a_frame_starts_from_the_transmitters_idle_level() {
    let mut b = bus(Vec::new(), 0, 0);
    const IDLE_HIGH: u32 = 3 << 5;
    b.write32(RMT + 0x10, TX_CONF | IDLE_HIGH).unwrap();
    b.write32(RMT + 0x1c, RX_START).unwrap();
    b.write32(RMT + 0x400, 5 | (0x8000 | 9) << 16).unwrap();
    b.write32(RMT + 0x404, 7).unwrap();
    b.write32(RMT + 0x10, TX_CONF | IDLE_HIGH | 1).unwrap();
    run(&mut b, 300);
    assert_eq!(received(&mut b), [5 | (0x8000 | 9) << 16, 7 | 0x8000 << 16]);
}

#[test]
fn conf0_moves_an_idle_output_and_stops_a_running_one() {
    let mut b = bus(Vec::new(), 0, 0);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    b.write32(RMT + 0x10, TX_CONF | 3 << 5).unwrap();   // idle high
    run(&mut b, 20);
    b.write32(RMT + 0x10, TX_CONF).unwrap();
    run(&mut b, 20);
    send(&mut b, &[high_low(100, 0x8000 | 50), 0]);
    run(&mut b, 30);
    b.write32(RMT + 0x10, TX_CONF | 1 << 7).unwrap();   // TX_STOP: the second half, high too, never comes
    run(&mut b, 300);
    let ticks: Vec<u32> = received(&mut b).iter().flat_map(|s| [s & 0x7fff, s >> 16 & 0x7fff]).collect();
    for (tick, expected) in ticks.iter().zip([20, 20, 30, 0]) { assert!(tick.abs_diff(expected) <= 1, "{ticks:?}"); }
    assert_eq!(ticks.len(), 4, "{ticks:?}");
}

#[test]
fn a_new_receiver_hears_nothing_from_before_it_started() {
    let mut b = bus(Vec::new(), INVERT_OUT, INVERT_IN);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[10 | (0x8000 | 50) << 16, 0]);   // the pulse comes after the receiver stopped
    run(&mut b, 5);
    b.write32(RMT + 0x1c, 1 << 15).unwrap();
    run(&mut b, 300);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    run(&mut b, 300);
    assert_eq!(received(&mut b), Vec::new());
    send(&mut b, &[high_low(8, 0)]);
    run(&mut b, 300);
    assert_eq!(received(&mut b), [high_low(8, 0)]);
}

#[test]
fn a_second_receiver_leaves_the_first_ones_frame_alone() {
    let mut b = bus(Vec::new(), INVERT_OUT, INVERT_IN);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[high_low(10, 50), high_low(20, 0)]);
    run(&mut b, 5);
    b.write32(RMT + 0x24, RX_START).unwrap();
    run(&mut b, 400);
    assert_eq!(received(&mut b), [high_low(10, 50), high_low(20, 0)]);
}

#[test]
fn changes_within_a_round_keep_their_order() {
    // The board pulls the line low for good before the transmitter's pulse.
    let mut b = bus(vec![(5 * US, Some(false))], INVERT_OUT, INVERT_IN);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    send(&mut b, &[0x8000 << 16 | 20 | 10 << 16, 0]);
    b.tick(100 * US as u32);
    run(&mut b, 300);
    assert_eq!(received(&mut b), [0x8000_8000], "one edge, no pulse");
}

#[test]
fn the_end_of_a_frame_refreshes_the_interrupts() {
    let mut b = bus(vec![(10 * US, Some(false)), (15 * US, Some(true))], 0, 0);
    b.write32(RMT + 0x1c, RX_START).unwrap();
    run(&mut b, 100);
    while b.read32(RMT + 0x38).unwrap() & RX_END == 0 {
        *b.irq_dirty() = false;
        b.tick(64);
    }
    assert!(*b.irq_dirty());
}
