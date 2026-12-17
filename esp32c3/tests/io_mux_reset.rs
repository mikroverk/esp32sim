// IO_MUX after a reset: U0RXD is GPIO 20 (ESP32-C3 TRM v1.4 Table 5.12-1).
const U0RXD: u8 = 20;
const U0RXD_MUX: u32 = 0x6000_9054;
macro_rules! machine {
    () => {
        esp32c3::machine([0; 6], 4 << 20)
    };
}
include!("../../tests/io_mux_reset.rs");
