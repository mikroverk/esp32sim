//! IDF's recovery from an I2C timeout on the S3: SYSTEM_PERIP_RST_EN0.I2C_EXT0_RST / I2C_EXT1_RST
//! (bits 7 and 18) end a transaction a device is holding, so the retry runs.
use emu_core::Bus;
use esp_periph::i2c::I2cDevice;

const PERIP_RST_EN0: u32 = 0x600c_0020;

/// Holds SCL low for 30 ms after its first address byte.
struct Slow(bool);
impl I2cDevice for Slow {
    fn write(&mut self, _: u8) -> bool { true }
    fn read(&mut self) -> u8 { 0x5a }
    fn stretch_ns(&mut self) -> u64 { if std::mem::take(&mut self.0) { 30_000_000 } else { 0 } }
}

/// START, address+R with ack check, one byte read, STOP; 0.5 ms at 240 MHz.
fn read_byte(bus: &mut esp32s3::bus::SocBus, base: u32) {
    for (off, value) in [(0x24, u32::MAX), (0x0c, 1 << 5 | 20), (0x1c, 0x85), (0x58, 6 << 11), (0x5c, 1 << 11 | 1 << 8 | 1), (0x60, 3 << 11 | 1), (0x64, 2 << 11), (0x04, 1 << 5)] {
        bus.write32(base + off, value).unwrap();
    }
    bus.tick(120_000);
}

#[test]
fn peripheral_reset_ends_a_held_transaction_and_the_retry_completes() {
    for (controller, base, bit) in [(0, 0x6001_3000, 7), (1, 0x6002_7000, 18)] {
        let mut m = esp32s3::machine([0; 6]);
        let bus = &mut m.bus;
        bus.periph.i2c[controller].attach(0x42, Box::new(Slow(true)));
        read_byte(bus, base);
        assert_eq!(bus.read32(base + 0x08).unwrap() >> 4 & 1, 1, "controller {controller}: held, BUS_BUSY");
        bus.write32(PERIP_RST_EN0, 1 << bit).unwrap();
        bus.write32(PERIP_RST_EN0, 0).unwrap();
        assert_eq!(bus.read32(base + 0x08).unwrap(), 1, "controller {controller}: idle, FIFOs empty");
        read_byte(bus, base);
        assert_eq!(bus.read32(base + 0x20).unwrap(), 1 << 7, "controller {controller}: the retry completed");
        assert_eq!(bus.read32(base + 0x1c).unwrap(), 0x5a);
        bus.tick(10_000_000);
        assert_eq!(bus.read32(base + 0x08).unwrap(), 1, "controller {controller}: nothing left in the FIFOs");
    }
}
