// IO_MUX after a reset: U0RXD is GPIO 44 (ESP32-S3 TRM v1.8 Table 6.12-1).
const U0RXD: u8 = 44;
const U0RXD_MUX: u32 = 0x6000_90b4;
macro_rules! machine {
    () => {
        esp32s3::machine([0; 6])
    };
}
include!("../../tests/io_mux_reset.rs");

// GPIO 45 and 46 reset with their pull-downs (0xa80, TRM Table 6.12-1), so GPIO_IN1 (IDF v5.5.5
// esp32s3 gpio_reg.h, 0x6000_4040) reads them low and every other input-enabled pad high. A
// reboot brings the pull-down back after the guest has cleared it.
#[test]
fn the_reset_pull_downs_hold_gpio_45_and_46_low() {
    const GPIO_IN1: u32 = 0x6000_4040;
    const GPIO45_MUX: u32 = 0x6000_9000 + 4 + 4 * 45;
    let mut m = machine!();
    for boot in 0..2 {
        if boot != 0 { m.reboot(); }
        let b = &mut m.bus;
        assert_eq!(b.read32(GPIO_IN1).unwrap(), 0x1_9fff, "GPIO 45 and 46 low (boot {boot})");
        b.write32(GPIO45_MUX, 0xa00).unwrap();
        assert_eq!(b.read32(GPIO_IN1).unwrap(), 0x1_bfff, "GPIO 45 floats high without its pull-down (boot {boot})");
    }
}
