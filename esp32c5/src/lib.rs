//! ESP32-C5: one RV32IMAC core at 240 MHz with the RISC-V CLIC, 384 KB of unified HP SRAM, 16 KB
//! of LP SRAM, a 32 MB cache window shared by flash and PSRAM.
//!
//! The C6's closest relative: UART, USB-Serial/JTAG, systimer, timer groups, the SPI flash
//! controller, SHA/RSA and the LP blocks keep their register offsets, so their models come from
//! `esp-periph` and the C6 crate. What is new is the interrupt path — an 84-source matrix onto the
//! standard CLIC (as on the P4 rev >= 3 and the S31) instead of the C6's PLIC — the GPIO matrix's
//! register layout, PCR's, the efuse BLK1 layout and the 512-entry MMU.
pub mod board;
pub mod bus;
pub mod periph;
pub mod soc;

pub use esp_soc::Stop;
pub use soc::{machine, Machine, C5};
