// IO_MUX after a reset: U0RXD is GPIO 3 (ESP32 TRM v5.9 Table 6.10-1), its pad register at 0x84
// (IDF v5.5.5 components/soc/esp32/register/soc/io_mux_reg.h:132).
const U0RXD: u8 = 3;
const U0RXD_MUX: u32 = 0x3ff4_9084;
macro_rules! machine {
    () => {
        esp32::machine([0; 6], 4 << 20)
    };
}
include!("../../tests/io_mux_reset.rs");
