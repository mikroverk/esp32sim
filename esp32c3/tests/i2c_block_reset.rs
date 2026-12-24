//! IDF's recovery from an I2C timeout on the C3: SYSTEM_PERIP_RST_EN0.I2C_EXT0_RST
//! (bit 7) ends a transaction a device is holding, so the retry runs.
use emu_core::Bus;
use esp_periph::i2c::I2cDevice;

const BASE: u32 = 0x6001_3000;
const PERIP_RST_EN0: u32 = 0x600c_0018;

/// Holds SCL low for 30 ms after its first address byte.
struct Slow(bool);
impl I2cDevice for Slow {
    fn write(&mut self, _: u8) -> bool { true }
    fn read(&mut self) -> u8 { 0x5a }
    fn stretch_ns(&mut self) -> u64 { if std::mem::take(&mut self.0) { 30_000_000 } else { 0 } }
}

/// START, address+R with ack check, one byte read, STOP; 0.75 ms at 160 MHz.
fn read_byte(bus: &mut esp32c3::bus::SocBus) {
    for (off, value) in [(0x24, u32::MAX), (0x0c, 1 << 5 | 20), (0x1c, 0x85), (0x58, 6 << 11), (0x5c, 1 << 11 | 1 << 8 | 1), (0x60, 3 << 11 | 1), (0x64, 2 << 11), (0x04, 1 << 5)] {
        bus.write32(BASE + off, value).unwrap();
    }
    bus.tick(120_000);
}

#[test]
fn peripheral_reset_ends_a_held_transaction_and_the_retry_completes() {
    let mut m = esp32c3::machine([0; 6], 4 * 1024 * 1024);
    let bus = &mut m.bus;
    bus.periph.i2c.attach(0x42, Box::new(Slow(true)));
    read_byte(bus);
    assert_eq!(bus.read32(BASE + 0x08).unwrap() >> 4 & 1, 1, "held, BUS_BUSY");
    bus.write32(PERIP_RST_EN0, 1 << 7).unwrap();
    bus.write32(PERIP_RST_EN0, 0).unwrap();
    assert_eq!(bus.read32(BASE + 0x08).unwrap(), 1, "idle, FIFOs empty");
    read_byte(bus);
    assert_eq!(bus.read32(BASE + 0x20).unwrap(), 1 << 7, "the retry completed");
    assert_eq!(bus.read32(BASE + 0x1c).unwrap(), 0x5a);
    bus.tick(10_000_000);
    assert_eq!(bus.read32(BASE + 0x08).unwrap(), 1, "nothing left in the FIFOs");
}
