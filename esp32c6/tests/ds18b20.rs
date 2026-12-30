//! A DS18B20 on `--board custom`, read over the C6's RMT: one channel drives the line, another listens.
use emu_core::Bus;
use esp32c6::{bus::SocBus, periph::CPU_HZ};
use esp_soc::board::{ConfigurableBoard, DeviceSpec};

const RMT: u32 = 0x6000_6000;
const GPIO: u32 = 0x6009_1000;
const PIN: u32 = 2;
/// 1 us ticks (80 MHz / 80), one block.
const TX_CONF: u32 = 1 << 16 | 80 << 8 | 1 << 6;
const TX_END: u32 = 1;
const RX_END: u32 = 1 << 2;

/// Channel 0 drives PIN, an open-drain pad, through an inverted output: a high symbol pulls the line
/// low. Channel 2 receives the inverse of the line, with an idle threshold of 1 ms.
fn bus(spec: &str) -> SocBus {
    let mut b = SocBus::new(1024, [0; 6]);
    b.board = Box::new(ConfigurableBoard::new(vec![DeviceSpec::parse(spec).unwrap()], CPU_HZ));
    b.attach_board_devices();
    for (addr, v) in [
        (0x6009_0004 + 4 * PIN, 1 << 12 | 1 << 9), (GPIO + 0x74 + 4 * PIN, 1 << 2), (GPIO + 0x24, 1 << PIN),
        (GPIO + 0x554 + 4 * PIN, 71 | 1 << 8), (GPIO + 0x154 + 4 * 71, 0x80 | PIN | 1 << 6),
        (RMT + 0x10, TX_CONF), (RMT + 0x18, 1 << 23 | 1000 << 8 | 80), (RMT + 0x60, 48),
    ] { b.write32(addr, v).unwrap(); }
    b
}
fn low_high(low: u32, high: u32) -> u32 { 0x8000 | low | high << 16 }
fn send(b: &mut SocBus, slots: &[u32], done: u32) {
    for (i, &w) in slots.iter().chain(&[0]).enumerate() { b.write32(RMT + 0x400 + 4 * i as u32, w).unwrap(); }
    b.write32(RMT + 0x44, u32::MAX).unwrap();
    b.write32(RMT + 0x10, TX_CONF | 1).unwrap();
    for _ in 0..10_000 {
        if b.read32(RMT + 0x38).unwrap() & done != 0 { return; }
        b.tick(64);
    }
    panic!("no end of the transfer");
}
/// Send `slots` while channel 2 receives: how long each stayed low, in us.
fn exchange(b: &mut SocBus, slots: &[u32]) -> Vec<u32> {
    b.write32(RMT + 0x1c, 1 << 15 | 1 << 3 | 1 << 1).unwrap();
    b.write32(RMT + 0x1c, 1 << 15 | 1 << 3 | 1).unwrap();
    send(b, slots, RX_END);
    let end = b.read32(RMT + 0x30).unwrap() & 0x1ff;
    (96..end).map(|w| b.read32(RMT + 0x400 + 4 * w).unwrap() & 0x7fff).collect()
}
fn reset(b: &mut SocBus) -> Vec<u32> { exchange(b, &[low_high(500, 500)]) }
/// No receiver runs meanwhile.
fn write(b: &mut SocBus, byte: u8) {
    let slots = [0, 1, 2, 3, 4, 5, 6, 7].map(|bit| if byte >> bit & 1 != 0 { low_high(3, 70) } else { low_high(70, 3) });
    send(b, &slots, TX_END);
}
fn read(b: &mut SocBus) -> u8 {
    exchange(b, &[low_high(3, 70); 8]).iter().enumerate().fold(0, |byte, (bit, &low)| byte | u8::from(low < 15) << bit)
}

#[test]
fn a_temperature_is_read_over_the_rmt() {
    let mut b = bus("2:-10.125:ds18b20");
    assert_eq!(reset(&mut b), [500, 124], "the reset pulse, then the slave's presence pulse");
    for byte in [0xcc, 0x44] { write(&mut b, byte); }
    for _ in 0..750 { b.tick(CPU_HZ as u32 / 1000); }   // the conversion
    reset(&mut b);
    for byte in [0xcc, 0xbe] { write(&mut b, byte); }
    let temperature = [read(&mut b), read(&mut b)];
    assert_eq!(i16::from_le_bytes(temperature), -162);
}

#[test]
fn a_slave_on_another_pin_stays_silent() {
    let mut b = bus("3:ds18b20");
    assert_eq!(reset(&mut b), [500]);
}

#[test]
fn the_other_transmitter_is_not_on_the_line() {
    let mut b = bus("2:ds18b20");
    // Channel 1, not routed to any pin, sends what would be a reset pulse.
    b.write32(RMT + 0x400 + 4 * 48, low_high(500, 0)).unwrap();
    b.write32(RMT + 0x14, TX_CONF | 1).unwrap();
    for _ in 0..510 { b.tick(CPU_HZ as u32 / 1_000_000); }
    assert_eq!(b.read32(RMT + 0x38).unwrap(), TX_END << 1);
    assert_eq!(b.board.next_deadline(), None);
}
