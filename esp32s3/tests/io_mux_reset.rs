// IO_MUX after a reset: U0RXD is GPIO 44 (ESP32-S3 TRM v1.8 Table 6.12-1).
const U0RXD: u8 = 44;
const U0RXD_MUX: u32 = 0x6000_90b4;
macro_rules! machine {
    () => {
        esp32s3::machine([0; 6])
    };
}
include!("../../tests/io_mux_reset.rs");
