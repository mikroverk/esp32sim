//! Board GPIO input delivery shared by the chip buses.
use crate::board::BoardModel;
use esp_periph::Gpio;

#[inline(always)]
pub fn release_and_report(gpio: &mut Gpio, events: &mut Option<Vec<(u64, u8, bool)>>, cycle: u64, pin: u8) -> bool {
    let changed = gpio.release_input(pin);
    if changed {
        if let Some(events) = events { events.push((cycle, pin, gpio.level(pin))); }
    }
    changed
}

#[inline(always)]
pub fn deliver_board_inputs(board: &mut dyn BoardModel, gpio: &mut Gpio, events: &mut Option<Vec<(u64, u8, bool)>>, cycle: u64) -> bool {
    board.advance_to(cycle);
    drain_board_inputs(board, gpio, events, cycle)
}

/// Deliver the edges and releases of a board already advanced to `cycle`.
#[inline(always)]
pub fn drain_board_inputs(board: &mut dyn BoardModel, gpio: &mut Gpio, events: &mut Option<Vec<(u64, u8, bool)>>, cycle: u64) -> bool {
    drain_board_inputs_with(board, gpio, events, cycle, |_, _, _| {})
}

/// `drain_board_inputs`, which also reports each change of the board's drive: (cycle, pin, level),
/// or no level for a release.
#[inline(always)]
pub fn drain_board_inputs_with(board: &mut dyn BoardModel, gpio: &mut Gpio, events: &mut Option<Vec<(u64, u8, bool)>>, cycle: u64, mut drive: impl FnMut(u64, u8, Option<bool>)) -> bool {
    let mut changed = false;
    for edge in board.take_edges() {
        drive(edge.cycle, edge.pin, Some(edge.level));
        changed |= gpio.set_input(edge.pin, edge.level);
        if let Some(events) = events { events.push((edge.cycle, edge.pin, edge.level)); }
    }
    for pin in board.released_inputs() { drive(cycle, pin, None); changed |= release_and_report(gpio, events, cycle, pin); }
    changed
}
