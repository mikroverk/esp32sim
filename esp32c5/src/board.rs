//! Boards around the ESP32-C5. Only the bare module so far.
use esp_soc::{Board, NoBoard};

/// The board named by `--board`, or `None` if this chip has no such board.
pub fn make_board(name: &str) -> Option<Board> {
    match name {
        "none" | "bare" => Some(Box::new(NoBoard)),
        _ => None,
    }
}
