// IO_MUX after a reset: U0RXD is GPIO 17 (ESP32-C6 TRM v1.2 Table 7.12-1).
const U0RXD: u8 = 17;
const U0RXD_MUX: u32 = 0x6009_0048;
macro_rules! machine {
    () => {
        esp32c6::machine([0; 6], 4 << 20)
    };
}
include!("../../tests/io_mux_reset.rs");
