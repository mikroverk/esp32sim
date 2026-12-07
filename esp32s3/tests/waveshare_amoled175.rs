//! Waveshare ESP32-S3-Touch-AMOLED-1.75 board: panel window, CST9217 over I2C0 as SensorLib 0.3.1
//! reads it (two contacts), and TP_INT on GPIO11. GPIO addresses are ESP-IDF v5.5.4
//! `components/soc/esp32s3/register/soc/gpio_reg.h` (GPIO_IN_REG 0x3c, GPIO_STATUS_REG 0x44,
//! GPIO_STATUS_W1TC_REG 0x4c, GPIO_PIN11_REG 0x74 + 4 * 11) and `interrupt_core0_reg.h`
//! (INTERRUPT_CORE0_GPIO_INTERRUPT_PRO_MAP_REG 0x40).
use emu_core::Bus;
use esp_periph::i2c::I2cDevice;
use esp_soc::soc::SocBus as _;
use esp32s3::board::{make_board, BoardEdge, BoardModel, WaveshareAmoled175};

type Devices = Vec<(u8, u8, Box<dyn I2cDevice>)>;

const TOUCH: u8 = 0x5a;
const TP_INT: u8 = 11;

fn device(devices: &mut Devices, address: u8) -> &mut dyn I2cDevice {
    &mut *devices.iter_mut().find(|(bus, addr, _)| *bus == 0 && *addr == address).unwrap().2
}

/// `writeThenRead` of SensorLib: a two-byte register address, a repeated start, `count` bytes.
fn read16(devices: &mut Devices, reg: u16, count: usize) -> Vec<u8> {
    let dev = device(devices, TOUCH);
    assert!(dev.start(false));
    for byte in reg.to_be_bytes() { assert!(dev.write(byte)); }
    assert!(dev.start(true));
    let bytes = (0..count).map(|_| dev.read()).collect();
    dev.stop();
    bytes
}

fn write16(devices: &mut Devices, reg: u16, data: &[u8]) {
    let dev = device(devices, TOUCH);
    assert!(dev.start(false));
    for byte in reg.to_be_bytes().iter().chain(data) { assert!(dev.write(*byte)); }
    dev.stop();
}

/// `TouchDrvCST92xx::getPoint`: 15 bytes from 0xD000, the acknowledgement, then the decode. Each
/// contact is (number, x, y).
fn get_contacts(devices: &mut Devices) -> Vec<(u8, u16, u16)> {
    let report = read16(devices, 0xd000, 15);
    write16(devices, 0xd000, &[0xab]);
    if report[6] != 0xab { return Vec::new(); }
    let count = usize::from(report[5] & 0x7f);
    if count == 0 || count > 2 { return Vec::new(); }
    let mut points = Vec::with_capacity(count);
    for i in 0..count {
        let data = &report[i * 5 + if i == 0 { 0 } else { 2 }..];
        if data[0] & 0x0f != 6 { return Vec::new(); }
        points.push((data[0] >> 4, u16::from(data[1]) << 4 | u16::from(data[3] >> 4), u16::from(data[2]) << 4 | u16::from(data[3] & 15)));
    }
    points
}

fn get_point(devices: &mut Devices) -> Vec<(u16, u16)> {
    get_contacts(devices).into_iter().map(|(_, x, y)| (x, y)).collect()
}

fn edges(board: &mut WaveshareAmoled175, cycle: u64) -> Vec<(u64, bool)> {
    board.advance_to(cycle);
    board.take_edges().into_iter().map(|edge| { assert_eq!(edge.pin, TP_INT); (edge.cycle, edge.level) }).collect()
}

fn read8(devices: &mut Devices, address: u8, reg: u8, count: usize) -> Vec<u8> {
    let dev = device(devices, address);
    assert!(dev.start(false));
    assert!(dev.write(reg));
    assert!(dev.start(true));
    let bytes = (0..count).map(|_| dev.read()).collect();
    dev.stop();
    bytes
}

fn command(board: &mut dyn BoardModel, command: u8, data: &[u8]) {
    let mut tx = vec![0x02, 0, command, 0];
    tx.extend_from_slice(data);
    assert_eq!(board.spi_transfer(2, &tx, 1), [0xff]);
}

#[test]
fn factory_devices_display_size_and_inputs() {
    for name in ["waveshare-amoled175", "amoled175"] {
        let mut board = make_board(name).unwrap();
        assert_eq!(board.name(), "waveshare-amoled175");
        assert_eq!(board.i2c_devices().iter().map(|(bus, addr, _)| (*bus, *addr)).collect::<Vec<_>>(),
            [(0, 0x18), (0, 0x20), (0, 0x34), (0, 0x40), (0, 0x51), (0, 0x5a), (0, 0x6b)]);
        assert_eq!(board.named_pin("boot"), Some(0));
        assert_eq!(board.named_pin("missing"), None);
        assert_eq!(board.input_levels(), [(0, true), (TP_INT, true)]);
        assert_eq!(board.display().map(|(w, h, frame, _)| (w, h, frame.len())), Some((466, 466, 466 * 466)));
        assert_eq!(board.gram().map(|(frame, cols, rows)| (frame.len(), cols, rows)), Some((466 * 466, 466, 466)));
    }
}

#[test]
fn full_window_with_column_offset_6_keeps_all_four_corners() {
    let mut board = WaveshareAmoled175::new();
    // Arduino_CO5300 with col_offset1 = 6: CASET 6..471, RASET 0..465.
    command(&mut board, 0x2a, &[0, 6, 1, 0xd7]);
    command(&mut board, 0x2b, &[0, 0, 1, 0xd1]);
    let mut pixels = vec![0u8; 466 * 466 * 2];
    for (index, colour) in [(0, 0xf800u16), (465, 0x07e0), (466 * 465, 0x001f), (466 * 466 - 1, 0xffff)] {
        pixels[2 * index..2 * index + 2].copy_from_slice(&colour.to_be_bytes());
    }
    board.spi_transfer(2, &[0x32, 0, 0x2c, 0], 0);
    board.spi_transfer(2, &pixels, 0);
    let (_, _, frame, version) = board.display().unwrap();
    assert_eq!([frame[0], frame[465], frame[466 * 465], frame[466 * 466 - 1]], [0xf800, 0x07e0, 0x001f, 0xffff]);
    assert_eq!(version, 466 * 466);
    assert_eq!(board.display_frames(), 1);
    assert_eq!(board.gram().unwrap().0, frame, "the debug PNG is the same panel RAM");
    board.spi_transfer(3, &[0x02, 0, 0x2c, 0, 0x12, 0x34], 0);
    assert_eq!(board.display_version(), version, "only SPI2 reaches the panel");
}

#[test]
fn lcd_reset_low_clears_the_panel() {
    let mut board = WaveshareAmoled175::new();
    command(&mut board, 0x2a, &[0, 6, 0, 6]);
    command(&mut board, 0x2b, &[0, 0, 0, 0]);
    command(&mut board, 0x2c, &[0x12, 0x34]);
    assert_eq!(board.display().unwrap().2[0], 0x1234);
    board.gpio_changes(&[(39, true)]);
    assert_eq!(board.display().unwrap().2[0], 0x1234, "releasing reset changes nothing");
    board.gpio_changes(&[(39, false)]);
    assert!(board.display().unwrap().2.iter().all(|&pixel| pixel == 0));
}

#[test]
fn sensorlib_begin_sequence_finds_a_cst9217() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.gpio_changes(&[(40, false)]);
    board.gpio_changes(&[(40, true)]);
    write16(&mut devices, 0xd101, &[]);
    let check = u32::from_le_bytes(read16(&mut devices, 0xd1fc, 4).try_into().unwrap());
    assert_eq!(check & 0xffff_0000, 0xcaca_0000);
    let resolution = read16(&mut devices, 0xd1f8, 4);
    assert_eq!((u16::from_le_bytes([resolution[0], resolution[1]]), u16::from_le_bytes([resolution[2], resolution[3]])), (466, 466));
    let kind = read16(&mut devices, 0xd204, 4);
    assert_eq!(u16::from_le_bytes([kind[2], kind[3]]), 0x9217);
    let version = read16(&mut devices, 0xd208, 8);
    assert_ne!(u32::from_le_bytes(version[..4].try_into().unwrap()), 0xa5a5_a5a5);
}

#[test]
fn one_contact_is_reported_half_a_turn_from_the_panel_and_released() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    assert_eq!(get_point(&mut devices), []);
    for (panel, raw) in [((120, 340), (345, 125)), ((400, 60), (65, 405)), ((0, 0), (465, 465)), ((465, 465), (0, 0)), ((999, 999), (0, 0))] {
        board.touch(panel.0, panel.1, true);
        assert_eq!(get_point(&mut devices), [raw], "panel {panel:?}");
        assert_eq!(get_point(&mut devices), [raw], "still down");
        board.touch(panel.0, panel.1, false);
        assert_eq!(get_point(&mut devices), [], "event-0 release record decodes as 0 points");
        assert_eq!(read16(&mut devices, 0xd000, 7), [0, 0, 0, 0, 0, 0, 0xab], "followed by count 0");
    }
    assert_eq!(board.report(), "[amoled175] size=466x466 frames=0 pixels=0 touch_contact_reports=10");
}

#[test]
fn codecs_and_qmi8658_answer_probes_and_follow_imu_motion() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    assert_eq!(read8(&mut devices, 0x18, 0xfd, 2), [0x83, 0x11], "ES8311 chip ID");
    assert_eq!(read8(&mut devices, 0x40, 0x3d, 2), [0x72, 0x10], "ES7210 chip ID");
    let write = |devices: &mut Devices, reg: u8, val: u8| {
        let imu = device(devices, 0x6b);
        assert!(imu.start(false)); assert!(imu.write(reg)); assert!(imu.write(val)); imu.stop();
    };
    assert_eq!(read8(&mut devices, 0x6b, 0x4d, 1), [0x00]);
    write(&mut devices, 0x60, 0xb0);
    assert_eq!(read8(&mut devices, 0x6b, 0x4d, 1), [0x80], "SensorLib reset result");
    assert_eq!(read8(&mut devices, 0x6b, 0x00, 1), [0x05], "QMI8658 WHO_AM_I");
    write(&mut devices, 0x09, 0x80);
    write(&mut devices, 0x0a, 0x10);
    assert_eq!(read8(&mut devices, 0x6b, 0x2d, 1), [0x80], "copy USID completed");
    write(&mut devices, 0x0a, 0x00);
    assert_eq!(read8(&mut devices, 0x6b, 0x2d, 1), [0x00], "command acknowledged");
    assert_eq!(read8(&mut devices, 0x6b, 0x2e, 1), [0x00], "still by default");
    write(&mut devices, 0x03, 0x23);
    write(&mut devices, 0x04, 0x43);
    assert!(board.set_imu_motion(1));
    assert_eq!(board.imu_motion(), 1);
    board.advance_to(0);
    assert_eq!(read8(&mut devices, 0x6b, 0x2e, 1), [0x03]);
    let at_rest = read8(&mut devices, 0x6b, 0x35, 12);
    assert_eq!(i16::from_le_bytes([at_rest[0], at_rest[1]]), 4096);
    board.advance_to((6.5 * esp32s3::periph::CPU_HZ as f64) as u64);
    let tilted = read8(&mut devices, 0x6b, 0x35, 12);
    assert_ne!(tilted[..2], at_rest[..2], "board clock advances scripted motion");
}

#[test]
fn a_tap_shorter_than_one_poll_is_still_read_once() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.touch(10, 20, true);
    board.touch(10, 20, false);
    assert_eq!(get_point(&mut devices), [(455, 445)]);
    assert_eq!(get_point(&mut devices), []);
}

#[test]
fn touch_reset_low_drops_the_contact_and_releases_the_interrupt_line() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.touch(10, 20, true);
    board.advance_to(1);
    assert_eq!(board.take_edges(), [BoardEdge { cycle: 1, pin: TP_INT, level: false }]);
    board.gpio_changes(&[(40, false)]);
    assert_eq!(get_point(&mut devices), []);
    board.advance_to(2);
    assert_eq!(board.take_edges(), [BoardEdge { cycle: 2, pin: TP_INT, level: true }]);
    assert_eq!(board.input_levels(), [(0, true), (TP_INT, true)]);
}

#[test]
fn a_press_drives_a_falling_edge_interrupt_on_gpio11() {
    let mut bus = esp32s3::bus::SocBus::new(1024, 1024, [0; 6]);
    bus.board = Box::new(WaveshareAmoled175::new());
    bus.attach_board_devices();
    bus.gpio_events = Some(Vec::new());
    bus.write32(0x6000_40a0, (2 << 7) | (1 << 13)).unwrap(); // GPIO_PIN11: falling edge, PRO CPU interrupt
    bus.write32(0x600c_2040, 9).unwrap();                    // GPIO source to CPU interrupt 9
    bus.tick(1000);
    assert_ne!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "TP_INT idles high");
    assert_eq!(bus.read32(0x6000_4044).unwrap() & (1 << 11), 0);
    bus.touch_input(120, 340, true);
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "low while the contact is down");
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 1 << 11);
    assert_eq!(bus.periph.cpu_lines(0), 1 << 9);
    bus.write32(0x6000_404c, 1 << 11).unwrap();
    bus.touch_input(120, 340, false);
    bus.tick(1000);
    assert_ne!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0);
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 0, "the release is a rising edge: no second interrupt");
    let events = bus.gpio_events.as_deref().unwrap();
    assert_eq!(events.iter().map(|&(_, pin, level)| (pin, level)).collect::<Vec<_>>(), [(TP_INT, false), (TP_INT, true)]);
}

#[test]
fn two_contacts_are_reported_and_the_survivor_keeps_its_number() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    // Contact 1 lifts first.
    board.touch_contact(0, 0, 183, 233, true);
    assert_eq!(get_contacts(&mut devices), [(0, 282, 232)]);
    board.touch_contact(0, 1, 283, 233, true);
    assert_eq!(get_contacts(&mut devices), [(0, 282, 232), (1, 182, 232)]);
    board.touch_contact(0, 0, 133, 233, true);
    board.touch_contact(0, 1, 333, 233, true);
    assert_eq!(get_contacts(&mut devices), [(0, 332, 232), (1, 132, 232)]);
    board.touch_contact(0, 1, 333, 233, false);
    assert_eq!(get_contacts(&mut devices), [(0, 332, 232)]);
    board.touch_contact(0, 0, 133, 233, false);
    assert_eq!(read16(&mut devices, 0xd000, 15), [0x00, 0x14, 0x0e, 0xc8, 0, 1, 0xab, 0, 0, 0, 0, 0, 0, 0, 0], "one-shot event-0 release record for contact 0");
    assert_eq!(read16(&mut devices, 0xd000, 15), [0, 0, 0, 0, 0, 0, 0xab, 0, 0, 0, 0, 0, 0, 0, 0], "no contact after release");
    // Contact 0 lifts first: contact 1 moves to the first record and is still contact 1.
    board.touch_contact(0, 0, 100, 100, true);
    board.touch_contact(0, 1, 300, 300, true);
    assert_eq!(get_contacts(&mut devices), [(0, 365, 365), (1, 165, 165)]);
    board.touch_contact(0, 0, 100, 100, false);
    assert_eq!(get_contacts(&mut devices), [(1, 165, 165)]);
    assert_eq!(get_contacts(&mut devices), [(1, 165, 165)], "still down");
    board.touch_contact(0, 1, 300, 300, false);
    assert_eq!(read16(&mut devices, 0xd000, 15), [0x10, 0x0a, 0x0a, 0x55, 0, 1, 0xab, 0, 0, 0, 0, 0, 0, 0, 0], "one-shot event-0 release record for contact 1");
    assert_eq!(read16(&mut devices, 0xd000, 15), [0, 0, 0, 0, 0, 0, 0xab, 0, 0, 0, 0, 0, 0, 0, 0], "no contact after release");
    assert_eq!(get_contacts(&mut devices), []);
    assert_eq!(board.report(), "[amoled175] size=466x466 frames=0 pixels=0 touch_contact_reports=7");
}

#[test]
fn a_second_contact_alone_and_a_short_two_finger_tap_are_read() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.touch_contact(0, 1, 10, 20, true);
    assert_eq!(get_contacts(&mut devices), [(1, 455, 445)]);
    board.touch_contact(0, 1, 10, 20, false);
    assert_eq!(get_contacts(&mut devices), []);
    board.touch_contact(0, 0, 10, 20, true);
    board.touch_contact(0, 1, 30, 40, true);
    board.touch_contact(0, 0, 10, 20, false);
    board.touch_contact(0, 1, 30, 40, false);
    assert_eq!(get_contacts(&mut devices), [(0, 455, 445), (1, 435, 425)], "both lifted before the first read");
    assert_eq!(get_contacts(&mut devices), []);
    // A move and a lift at one instant, as a page sends them: no report is owed, and the contact
    // does not come back with the next one.
    board.touch_contact(0, 0, 10, 20, true);
    assert_eq!(get_contacts(&mut devices), [(0, 455, 445)]);
    board.touch_contact(0, 0, 50, 60, true);
    board.touch_contact(0, 0, 50, 60, false);
    board.touch_contact(0, 1, 30, 40, true);
    assert_eq!(get_contacts(&mut devices), [(1, 435, 425)]);
    board.touch_contact(0, 1, 30, 40, false);
    assert_eq!(get_contacts(&mut devices), []);
    edges(&mut board, 10);
    board.touch_contact(10, 2, 10, 20, true);
    assert_eq!(get_contacts(&mut devices), [], "the controller has two contacts");
    assert_eq!(board.next_deadline(), None);
}

#[test]
fn tp_int_falls_again_for_each_changed_report_and_rises_with_the_last_contact() {
    let mut board = WaveshareAmoled175::new();
    board.touch_contact(10, 0, 183, 233, true);
    assert_eq!(edges(&mut board, 20), [(11, false)]);
    board.touch_contact(30, 1, 283, 233, true);
    assert_eq!(edges(&mut board, 40), [(31, true), (32, false)], "a second contact");
    board.touch_contact(50, 0, 133, 233, true);
    assert_eq!(edges(&mut board, 60), [(51, true), (52, false)], "a move");
    board.touch_contact(70, 0, 133, 233, true);
    assert_eq!(edges(&mut board, 80), [], "the same report");
    board.touch_contact(90, 1, 283, 233, false);
    assert_eq!(edges(&mut board, 100), [(91, true), (92, false)], "one of two lifts");
    board.touch_contact(110, 1, 283, 233, false);
    assert_eq!(edges(&mut board, 120), [], "it had already lifted");
    board.touch_contact(130, 0, 133, 233, false);
    assert_eq!(edges(&mut board, 140), [(131, true)]);
    assert_eq!(board.input_levels(), [(0, true), (TP_INT, true)]);
    // Two contacts before the first edge is out are one falling edge, and a burst is at most two.
    board.touch_contact(150, 0, 1, 1, true);
    board.touch_contact(150, 1, 2, 2, true);
    assert_eq!(edges(&mut board, 160), [(151, false)]);
    for step in 0..100 { board.touch_contact(170, 0, step, 1, true); }
    assert_eq!(edges(&mut board, 180), [(171, true), (172, false)]);
    board.gpio_changes(&[(40, false)]);
    assert_eq!(edges(&mut board, 190), [(181, true)], "touch reset drops both");
    assert_eq!(get_contacts(&mut board.i2c_devices()), []);
}

#[test]
fn a_second_contact_interrupts_again_on_gpio11() {
    let mut bus = esp32s3::bus::SocBus::new(1024, 1024, [0; 6]);
    bus.board = Box::new(WaveshareAmoled175::new());
    bus.attach_board_devices();
    bus.gpio_events = Some(Vec::new());
    bus.write32(0x6000_40a0, (2 << 7) | (1 << 13)).unwrap(); // GPIO_PIN11: falling edge, PRO CPU interrupt
    bus.write32(0x600c_2040, 9).unwrap();                    // GPIO source to CPU interrupt 9
    bus.tick(1000);
    bus.touch_contact_input(0, 183, 233, true);
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 1 << 11);
    bus.write32(0x6000_404c, 1 << 11).unwrap();
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 0);
    assert_eq!(bus.periph.cpu_lines(0), 0);
    bus.touch_contact_input(1, 283, 233, true);
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "low again");
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 1 << 11, "the second contact is a second falling edge");
    assert_eq!(bus.periph.cpu_lines(0), 1 << 9);
    bus.write32(0x6000_404c, 1 << 11).unwrap();
    bus.touch_contact_input(1, 283, 233, false);
    bus.touch_contact_input(0, 183, 233, false);
    bus.tick(1000);
    assert_ne!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "high once both have lifted");
    let events = bus.gpio_events.as_deref().unwrap();
    assert_eq!(events.iter().map(|&(_, pin, level)| (pin, level)).collect::<Vec<_>>(),
        [(TP_INT, false), (TP_INT, true), (TP_INT, false), (TP_INT, true)]);
}

#[test]
fn a_single_contact_board_ignores_a_second_contact() {
    let mut board = make_board("waveshare-amoled18-v2").unwrap();
    let falls = |board: &mut dyn BoardModel, cycle| { board.advance_to(cycle); board.take_edges().iter().filter(|edge| !edge.level).count() };
    board.touch_contact(0, 1, 100, 100, true);
    assert_eq!(falls(&mut *board, 10), 0);
    board.touch_contact(10, 0, 100, 100, true);
    assert_eq!(falls(&mut *board, 20), 1, "contact 0 is the ordinary touch");
}
