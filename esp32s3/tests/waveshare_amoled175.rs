//! Waveshare ESP32-S3-Touch-AMOLED-1.75 board: panel window, CST9217 over I2C0 as SensorLib 0.3.1
//! reads it (two contacts), TP_INT on GPIO11, the PCF85063A as SensorLib's `SensorPCF85063`
//! starts, sets and reads it, and the AXP2101 as XPowersLib 0.2.6 reads it (`XPowersAXP2101.tpp`
//! in waveshareteam/ESP32-S3-Touch-AMOLED-1.75 at 54816190), with the PWR key and the chip's IRQ
//! on the TCA9554. GPIO addresses are ESP-IDF v5.5.4
//! `components/soc/esp32s3/register/soc/gpio_reg.h` (GPIO_IN_REG 0x3c, GPIO_STATUS_REG 0x44,
//! GPIO_STATUS_W1TC_REG 0x4c, GPIO_PIN11_REG 0x74 + 4 * 11) and `interrupt_core0_reg.h`
//! (INTERRUPT_CORE0_GPIO_INTERRUPT_PRO_MAP_REG 0x40).
use emu_core::Bus;
use esp_periph::i2c::I2cDevice;
use esp_soc::soc::SocBus as _;
use esp_soc::board::PowerInput;
use esp32s3::board::{make_board, BoardEdge, BoardModel, WaveshareAmoled175};

type Devices = Vec<(u8, u8, Box<dyn I2cDevice>)>;
/// A report an interrupt-driven reader read: (millisecond, event, raw x, raw y, count).
type Report = (u64, u8, u16, u16, u8);

const TOUCH: u8 = 0x5a;
const RTC: u8 = 0x51;
const TP_INT: u8 = 11;
const CPU_HZ: u64 = esp32s3::periph::CPU_HZ;
const PMIC: u8 = 0x34;
const EXPANDER: u8 = 0x20;
const MS: u64 = esp32s3::periph::CPU_HZ / 1000;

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

fn write8(devices: &mut Devices, address: u8, reg: u8, value: u8) {
    let dev = device(devices, address);
    assert!(dev.start(false));
    assert!(dev.write(reg));
    assert!(dev.write(value));
    dev.stop();
}

/// `setRegisterBit` and `clrRegisterBit` of XPowersLib: read the register, write it back changed.
fn pmic_bits(devices: &mut Devices, reg: u8, clear: u8, set: u8) {
    let value = read8(devices, PMIC, reg, 1)[0];
    write8(devices, PMIC, reg, value & !clear | set);
}

/// What XPowersLib's getters return, each from the single-byte reads the library makes.
#[derive(Debug, PartialEq)]
struct Power { battery: bool, vbus_in: bool, charging: bool, discharging: bool, charger: u8, battery_mv: u16, vbus_mv: u16, system_mv: u16, percent: i32 }

fn xpowers(devices: &mut Devices) -> Power {
    let reg = |devices: &mut Devices, reg: u8| read8(devices, PMIC, reg, 1)[0];
    // `readRegisterH5L8` and `readRegisterH6L8`.
    let high_low = |devices: &mut Devices, high: u8, mask: u8| u16::from(reg(devices, high) & mask) << 8 | u16::from(reg(devices, high + 1));
    let battery = reg(devices, 0x00) & 0x08 != 0;                                  // isBatteryConnect
    let vbus_in = reg(devices, 0x01) & 0x08 == 0 && reg(devices, 0x00) & 0x20 != 0; // isVbusIn: not in VINDPM, and isVbusGood
    Power {
        battery, vbus_in,
        charging: reg(devices, 0x01) >> 5 == 1,                                    // isCharging
        discharging: reg(devices, 0x01) >> 5 == 2,                                 // isDischarge
        charger: reg(devices, 0x01) & 0x07,                                        // getChargerStatus
        battery_mv: if battery { high_low(devices, 0x34, 0x1f) } else { 0 },       // getBattVoltage
        vbus_mv: if vbus_in { high_low(devices, 0x38, 0x3f) } else { 0 },          // getVbusVoltage
        system_mv: high_low(devices, 0x3a, 0x3f),                                  // getSystemVoltage
        percent: if battery { i32::from(reg(devices, 0xa4)) } else { -1 },         // getBatteryPercent
    }
}

/// `getIrqStatus` reads REG 48, 49 and 4A; the key and the supply events are in REG 49.
fn irq_status(devices: &mut Devices) -> [u8; 3] { [0x48, 0x49, 0x4a].map(|reg| read8(devices, PMIC, reg, 1)[0]) }
/// `clearIrqStatus` writes 0xFF to each of the three.
fn clear_irq_status(devices: &mut Devices) { for reg in 0x48..=0x4a { write8(devices, PMIC, reg, 0xff); } }
/// The TCA9554's input port: EXIO4 is SYS_OUT (the PWR key), EXIO5 the AXP2101's IRQ.
fn exio(devices: &mut Devices) -> (bool, bool) { let port = read8(devices, EXPANDER, 0, 1)[0]; (port & 0x10 != 0, port & 0x20 != 0) }

fn command(board: &mut dyn BoardModel, command: u8, data: &[u8]) {
    let mut tx = vec![0x02, 0, command, 0];
    tx.extend_from_slice(data);
    assert_eq!(board.spi_transfer(2, &tx, 1), [0xff]);
}

/// Sleep out and display on, which a firmware sends after reset before the glass shows frame memory.
fn wake(board: &mut dyn BoardModel) {
    command(board, 0x11, &[]);
    command(board, 0x29, &[]);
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
    wake(&mut board);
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
    assert_eq!(version, 466 * 466 + 1, "every pixel, and the wake that turned the glass to frame memory");
    assert_eq!(board.display_frames(), 1);
    assert_eq!(board.gram().unwrap().0, frame, "the debug PNG is the same panel RAM");
    board.spi_transfer(3, &[0x02, 0, 0x2c, 0, 0x12, 0x34], 0);
    assert_eq!(board.display_version(), version, "only SPI2 reaches the panel");
}

#[test]
fn lcd_reset_low_clears_the_panel() {
    let mut board = WaveshareAmoled175::new();
    wake(&mut board);
    command(&mut board, 0x2a, &[0, 6, 0, 6]);
    command(&mut board, 0x2b, &[0, 0, 0, 0]);
    command(&mut board, 0x2c, &[0x12, 0x34]);
    assert_eq!(board.display().unwrap().2[0], 0x1234);
    board.gpio_changes(&[(39, true)]);
    assert_eq!(board.display().unwrap().2[0], 0x1234, "releasing reset changes nothing");
    board.gpio_changes(&[(39, false)]);
    assert!(board.gram().unwrap().0.iter().all(|&pixel| pixel == 0), "frame memory is cleared");
    assert!(board.display().unwrap().2.iter().all(|&pixel| pixel == 0));
}

#[test]
fn display_off_and_sleep_in_blank_the_display_and_gram_keeps_the_picture() {
    let mut board = WaveshareAmoled175::new();
    command(&mut board, 0x2a, &[0, 6, 0, 6]);
    command(&mut board, 0x2b, &[0, 0, 0, 0]);
    command(&mut board, 0x2c, &[0x12, 0x34]);
    let blank = |board: &WaveshareAmoled175| board.display().unwrap().2.iter().all(|&pixel| pixel == 0);
    assert!(blank(&board), "after power-on the panel is asleep with the display off");
    assert_eq!(board.gram().unwrap().0[0], 0x1234, "frame memory takes writes in any state");
    wake(&mut board);
    assert_eq!(board.display().unwrap().2[0], 0x1234);
    for (off, on) in [(0x28, 0x29), (0x10, 0x11)] {
        let version = board.display_version();
        command(&mut board, off, &[]);
        assert!(blank(&board), "{off:#04x} blanks the display");
        assert_eq!(board.gram().unwrap().0[0], 0x1234, "{off:#04x} keeps frame memory");
        assert_ne!(board.display_version(), version, "{off:#04x} moves the page's counter without a drawing");
        let version = board.display_version();
        command(&mut board, on, &[]);
        assert_eq!(board.display().unwrap().2[0], 0x1234, "{on:#04x} brings the picture back");
        assert_ne!(board.display_version(), version, "and so does {on:#04x}");
        assert_eq!(board.display().unwrap().3, board.display_version());
    }
    // Arduino_CO5300's displayOff() sends DISPOFF then SLPIN, and displayOn() DISPON then SLPOUT.
    command(&mut board, 0x28, &[]);
    command(&mut board, 0x10, &[]);
    assert!(blank(&board));
    command(&mut board, 0x29, &[]);
    assert!(blank(&board), "on, but still asleep");
    assert_eq!(board.display_state(), Some((true, true, 0)), "(display on, asleep, brightness)");
    command(&mut board, 0x11, &[]);
    assert_eq!(board.display().unwrap().2[0], 0x1234);
    assert!(board.display().unwrap().2 == board.gram().unwrap().0);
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
    assert_eq!(board.report(), "[amoled175] size=466x466 frames=0 pixels=0 touch_contact_reports=10\n[amoled175] display_on=false sleeping=true brightness=0\n[amoled175] power_off_requested=false");
}

/// The report's second line follows the CO5300's display state. Arduino_CO5300's `setBrightness()`
/// (`0x51`) and `displayOff()` (`0x28`, then `0x10`) change it and leave the picture alone, and
/// LCD reset (GPIO 39 low) returns it to the chip's power-on state.
#[test]
fn the_report_follows_the_panel_display_state_and_lcd_reset_returns_it_to_power_on() {
    let state = |board: &WaveshareAmoled175| board.report().lines().nth(1).unwrap().to_string();
    let send = |board: &mut WaveshareAmoled175, command: u8, data: &[u8]| {
        let mut tx = vec![0x02, 0, command, 0];
        tx.extend_from_slice(data);
        board.spi_transfer(2, &tx, 0);
    };
    let mut board = WaveshareAmoled175::new();
    assert_eq!(state(&board), "[amoled175] display_on=false sleeping=true brightness=0");
    send(&mut board, 0x11, &[]);
    send(&mut board, 0x29, &[]);
    send(&mut board, 0x51, &[0x80]);
    send(&mut board, 0x2c, &[0x12, 0x34]);
    assert_eq!(state(&board), "[amoled175] display_on=true sleeping=false brightness=128");
    assert_eq!(board.display().unwrap().2[0], 0x1234, "brightness is not drawn");

    send(&mut board, 0x51, &[0]);
    send(&mut board, 0x28, &[]);
    send(&mut board, 0x10, &[]);
    assert_eq!(state(&board), "[amoled175] display_on=false sleeping=true brightness=0");
    let (_, _, frame, version) = board.display().unwrap();
    assert_eq!((frame[0], board.gram().unwrap().0[0]), (0, 0x1234), "black on the glass, kept in frame memory");
    assert_eq!(version, 3, "the page's counter: the pixel, the wake that showed it and DISPOFF");
    assert!(board.report().starts_with("[amoled175] size=466x466 frames=1 pixels=1 touch_contact_reports=0\n"), "{}", board.report());

    send(&mut board, 0x29, &[]);
    send(&mut board, 0x11, &[]);
    send(&mut board, 0x51, &[0xff]);
    assert_eq!(state(&board), "[amoled175] display_on=true sleeping=false brightness=255");
    board.gpio_changes(&[(39, false)]);
    assert_eq!(state(&board), "[amoled175] display_on=false sleeping=true brightness=0");
    assert_eq!(board.gram().unwrap().0[0], 0, "reset low clears frame memory, as before");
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
    assert_eq!(read8(&mut devices, 0x6b, 0x4d, 1), [0x80], "soft reset result");
    assert_eq!(read8(&mut devices, 0x6b, 0x00, 1), [0x05], "QMI8658 WHO_AM_I");
    write(&mut devices, 0x0a, 0x10);
    assert_eq!(read8(&mut devices, 0x6b, 0x2d, 1), [0x00], "CTRL8 bit 7 clear: the handshake is on INT1, not STATUSINT");
    write(&mut devices, 0x0a, 0x00);
    write(&mut devices, 0x09, 0x80);
    // SensorLib's `writeCommand` waits for STATUSINT bit 7 after every CTRL9 command: COPY_USID
    // (`begin`), RST_FIFO, REQ_FIFO, WRITE_WOM_SETTING, the host delta offsets, CONFIGURE_TAP,
    // CONFIGURE_PEDOMETER, CONFIGURE_MOTION, RESET_PEDOMETER, ON_DEMAND_CALIBRATION, APPLY_GYRO_GAINS.
    for cmd in [0x10, 0x04, 0x05, 0x08, 0x09, 0x0a, 0x0c, 0x0d, 0x0e, 0x0f, 0xa2, 0xaa] {
        write(&mut devices, 0x0a, cmd);
        assert_eq!(read8(&mut devices, 0x6b, 0x2d, 1), [0x80], "command {cmd:#04x} done");
        write(&mut devices, 0x0a, 0x00);
        assert_eq!(read8(&mut devices, 0x6b, 0x2d, 1), [0x00], "command {cmd:#04x} acknowledged");
    }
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
    // A reset in the release pulse of an unread tap ends the pulses with it.
    board.touch(10, 20, true);
    board.touch(10, 20, false);
    board.advance_to(4);
    assert_eq!(board.take_edges(), [BoardEdge { cycle: 3, pin: TP_INT, level: false }]);
    board.gpio_changes(&[(40, false)]);
    board.advance_to(5);
    assert_eq!(board.take_edges(), [BoardEdge { cycle: 5, pin: TP_INT, level: true }]);
    assert_eq!((board.next_deadline(), get_point(&mut devices)), (None, Vec::new()));
}

#[test]
fn a_press_and_its_release_each_drive_a_falling_edge_interrupt_on_gpio11() {
    let mut bus = esp32s3::bus::SocBus::new(1024, 1024, [0; 6]);
    let board = WaveshareAmoled175::new();
    let contacts = board.touch_state.clone();
    bus.board = Box::new(board);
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
    contacts.lock().unwrap()[0].observe(); // the driver reads the press, as `Cst92xx` does at a report
    bus.touch_input(120, 340, false);
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "low again for the release report");
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 1 << 11, "the release report is a falling edge of its own");
    bus.write32(0x6000_404c, 1 << 11).unwrap();
    for _ in 0..241 { bus.tick(1000); }
    assert_ne!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "high 1 ms later");
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 0, "the press was read before the lift: one pulse");
    let events = bus.gpio_events.as_deref().unwrap();
    assert_eq!(events.iter().map(|&(_, pin, level)| (pin, level)).collect::<Vec<_>>(), [(TP_INT, false), (TP_INT, true), (TP_INT, false), (TP_INT, true)]);
    assert_eq!(events[3].0 - events[2].0, esp32s3::periph::CPU_HZ / 1000, "the release report holds TP_INT low for 1 ms");
}

/// A driver that reads the controller once per falling edge of TP_INT, as Waveshare's ESP-IDF BSP
/// sets the touch up (`.int_gpio_num = BSP_LCD_TOUCH_INT`), here 30 ms late at most. A 5 ms tap is
/// over before its press is read: the release must still reach the driver, and so must the next
/// press. Returns each report read and the edges of the run.
fn int_driven_reads(board: &mut WaveshareAmoled175, touches: &[(u64, u16, u16, bool)], until_ms: u64) -> (Vec<Report>, Vec<BoardEdge>) {
    let ms_cycles = esp32s3::periph::CPU_HZ / 1000;
    let mut devices = board.i2c_devices();
    let (mut fell, mut reports, mut edges) = (false, Vec::new(), Vec::new());
    for ms in 0..=until_ms {
        board.advance_to(ms * ms_cycles);
        for &(_, x, y, down) in touches.iter().filter(|(at, ..)| *at == ms) { board.touch(x, y, down); }
        let new = board.take_edges();
        fell |= new.iter().any(|edge| edge.pin == TP_INT && !edge.level);
        edges.extend(new);
        if ms % 30 == 0 && fell {
            fell = false;
            let r = read16(&mut devices, 0xd000, 15);
            write16(&mut devices, 0xd000, &[0xab]);
            reports.push((ms, r[0] & 15, u16::from(r[1]) << 4 | u16::from(r[3] >> 4), u16::from(r[2]) << 4 | u16::from(r[3] & 15), r[5]));
        }
    }
    (reports, edges)
}

#[test]
fn an_int_driven_reader_gets_a_5_ms_tap_its_release_and_the_next_press() {
    let mut board = WaveshareAmoled175::new();
    let touches = [(100, 120, 340, true), (105, 120, 340, false), (800, 400, 60, true), (1100, 400, 60, false)];
    let (reports, edges) = int_driven_reads(&mut board, &touches, 1200);
    assert_eq!(reports, [
        (120, 6, 345, 125, 1),  // the tap's press, read 15 ms after the finger lifted
        (150, 0, 345, 125, 1),  // its release, because TP_INT fell again after that read
        (810, 6, 65, 405, 1),   // the next press is a press, not a move of a finger still down
        (1110, 0, 65, 405, 1),
    ]);
    // TP_INT fell at the lift and again a cycle after each 1 ms pulse, 44 times, until the release
    // was read at 150 ms. Then it stopped.
    let falls = |from: u64, to: u64| edges.iter().filter(|edge| !edge.level && (from..to).contains(&(edge.cycle / (esp32s3::periph::CPU_HZ / 1000)))).count();
    assert_eq!((falls(100, 105), falls(105, 151), falls(151, 800), falls(800, 1100), falls(1100, 1201)), (1, 45, 0, 1, 1));
    assert_eq!(board.next_deadline(), None);
    assert_eq!(board.input_levels(), [(0, true), (TP_INT, true)]);
}

#[test]
fn a_tap_read_before_it_lifts_gets_one_release_pulse() {
    let mut board = WaveshareAmoled175::new();
    let (reports, edges) = int_driven_reads(&mut board, &[(100, 120, 340, true), (400, 120, 340, false)], 500);
    assert_eq!(reports, [(120, 6, 345, 125, 1), (420, 0, 345, 125, 1)]);
    let c = |ms: u64, plus: u64| ms * (esp32s3::periph::CPU_HZ / 1000) + plus;
    assert_eq!(edges, [
        BoardEdge { cycle: c(100, 1), pin: TP_INT, level: false },
        BoardEdge { cycle: c(400, 1), pin: TP_INT, level: true },
        BoardEdge { cycle: c(400, 2), pin: TP_INT, level: false },
        BoardEdge { cycle: c(401, 2), pin: TP_INT, level: true },
    ]);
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
    assert_eq!(board.report().lines().next(), Some("[amoled175] size=466x466 frames=0 pixels=0 touch_contact_reports=7"));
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
    let after_the_release_pulse = esp32s3::periph::CPU_HZ / 1000 + 10;
    edges(&mut board, after_the_release_pulse);
    board.touch_contact(after_the_release_pulse, 2, 10, 20, true);
    assert_eq!(get_contacts(&mut devices), [], "the controller has two contacts");
    assert_eq!(board.next_deadline(), None);
}

#[test]
fn tp_int_falls_again_for_each_changed_report_and_pulses_for_the_last_lift() {
    let pulse = esp32s3::periph::CPU_HZ / 1000;
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.touch_contact(10, 0, 183, 233, true);
    assert_eq!(edges(&mut board, 20), [(11, false)]);
    board.touch_contact(30, 1, 283, 233, true);
    assert_eq!(edges(&mut board, 40), [(31, true), (32, false)], "a second contact");
    board.touch_contact(50, 0, 133, 233, true);
    assert_eq!(edges(&mut board, 60), [(51, true), (52, false)], "a move");
    board.touch_contact(70, 0, 133, 233, true);
    assert_eq!(edges(&mut board, 80), [], "the same report");
    assert_eq!(get_contacts(&mut devices), [(0, 332, 232), (1, 182, 232)], "the driver reads both presses");
    board.touch_contact(90, 1, 283, 233, false);
    assert_eq!(edges(&mut board, 100), [(91, true), (92, false)], "one of two lifts");
    board.touch_contact(110, 1, 283, 233, false);
    assert_eq!(edges(&mut board, 120), [], "it had already lifted");
    assert_eq!(board.next_deadline(), None, "its press was read: nothing to report again");
    board.touch_contact(130, 0, 133, 233, false);
    assert_eq!(edges(&mut board, 140), [(131, true), (132, false)], "the last lift is a report of its own");
    assert_eq!(board.input_levels(), [(0, true), (TP_INT, false)]);
    assert_eq!(edges(&mut board, 132 + pulse), [(132 + pulse, true)], "low for 1 ms");
    assert_eq!((board.next_deadline(), board.input_levels()), (None, vec![(0, true), (TP_INT, true)]));
    // Two contacts before the first edge is out are one falling edge, and a burst is at most two.
    let t = 200 + pulse;
    board.touch_contact(t, 0, 1, 1, true);
    board.touch_contact(t, 1, 2, 2, true);
    assert_eq!(edges(&mut board, t + 10), [(t + 1, false)]);
    for step in 0..100 { board.touch_contact(t + 20, 0, step, 1, true); }
    assert_eq!(edges(&mut board, t + 30), [(t + 21, true), (t + 22, false)]);
    board.gpio_changes(&[(40, false)]);
    assert_eq!(edges(&mut board, t + 40), [(t + 31, true)], "touch reset drops both");
    assert_eq!((board.next_deadline(), get_contacts(&mut devices)), (None, Vec::new()));
}

/// One finger is held and a second taps for 5 ms, between two reads. Its press is kept, so the
/// next read still shows both and the one after it the first alone. A driver that reads once per
/// falling edge needs an edge for each: TP_INT falls again 1 ms after the lift's report, and
/// every 1 ms until the lift has been read.
#[test]
fn a_5_ms_tap_of_a_second_finger_is_reported_again_until_its_lift_is_read() {
    let pulse = esp32s3::periph::CPU_HZ / 1000;
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    board.touch_contact(10, 0, 183, 233, true);
    assert_eq!(edges(&mut board, 20), [(11, false)]);
    assert_eq!(get_contacts(&mut devices), [(0, 282, 232)]);
    board.touch_contact(1000, 1, 283, 233, true);
    assert_eq!(edges(&mut board, 1010), [(1001, true), (1002, false)]);
    let lift = 1000 + 5 * pulse;
    edges(&mut board, lift);
    board.touch_contact(lift, 1, 283, 233, false);
    assert_eq!(edges(&mut board, lift + 10), [(lift + 1, true), (lift + 2, false)], "one of two lifts");
    // Not read yet: the report is made again 1 ms later. The read then shows the tap's press.
    assert_eq!(edges(&mut board, lift + 3 + pulse), [(lift + 2 + pulse, true), (lift + 3 + pulse, false)]);
    assert_eq!(get_contacts(&mut devices), [(0, 282, 232), (1, 182, 232)]);
    // The lift is still to be read: once more, and the read shows the held finger alone.
    assert_eq!(edges(&mut board, lift + 4 + 2 * pulse), [(lift + 3 + 2 * pulse, true), (lift + 4 + 2 * pulse, false)]);
    assert_eq!(get_contacts(&mut devices), [(0, 282, 232)]);
    // Nothing is left to report: TP_INT stays low under the held finger.
    assert_eq!(edges(&mut board, lift + 10 * pulse), []);
    assert_eq!((board.next_deadline(), board.input_levels()), (None, vec![(0, true), (TP_INT, false)]));
}

#[test]
fn a_second_contact_interrupts_again_on_gpio11() {
    let mut bus = esp32s3::bus::SocBus::new(1024, 1024, [0; 6]);
    let board = WaveshareAmoled175::new();
    let contacts = board.touch_state.clone();
    bus.board = Box::new(board);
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
    for contact in contacts.lock().unwrap().iter_mut() { contact.observe(); } // the driver reads both, as `Cst92xx` does at a report
    bus.touch_contact_input(1, 283, 233, false);
    bus.touch_contact_input(0, 183, 233, false);
    bus.tick(1000);
    assert_eq!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "low for the release report once both have lifted");
    assert_eq!(bus.read32(0x6000_4044).unwrap(), 1 << 11, "the release report is a falling edge too");
    for _ in 0..241 { bus.tick(1000); }
    assert_ne!(bus.read32(0x6000_403c).unwrap() & (1 << 11), 0, "high 1 ms later");
    let events = bus.gpio_events.as_deref().unwrap();
    assert_eq!(events.iter().map(|&(_, pin, level)| (pin, level)).collect::<Vec<_>>(),
        [(TP_INT, false), (TP_INT, true), (TP_INT, false), (TP_INT, true), (TP_INT, false), (TP_INT, true)]);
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

/// `SensorCommI2C::readRegister` of SensorLib 0.3.1 (`SensorCommArduino_I2C.hpp`, `sendStopFlag`
/// true): the register address in a write of its own, a STOP, then `requestFrom`.
fn rtc_read(rtc: &mut dyn I2cDevice, reg: u8, count: usize) -> Vec<u8> {
    rtc_write(rtc, reg, &[]);
    assert!(rtc.start(true));
    let bytes = (0..count).map(|_| rtc.read()).collect();
    rtc.stop();
    bytes
}

/// `SensorCommI2C::writeRegister`: the register address and the data in one write.
fn rtc_write(rtc: &mut dyn I2cDevice, reg: u8, data: &[u8]) {
    assert!(rtc.start(false));
    assert!(rtc.write(reg));
    for byte in data { assert!(rtc.write(*byte)); }
    rtc.stop();
}

/// `SensorPCF85063::setDateTime`: seven BCD registers from Seconds (04h), bit 7 of Seconds clear.
/// `weekday` is what its `getDayOfWeek` computes, 0 for Sunday.
fn set_date_time(rtc: &mut dyn I2cDevice, (year, month, day, hour, minute, second): (u16, u8, u8, u8, u8, u8), weekday: u8) {
    let bcd = |v: u8| ((v / 10) << 4) | (v % 10);
    rtc_write(rtc, 0x04, &[bcd(second) & 0x7f, bcd(minute), bcd(hour), bcd(day), weekday, bcd(month), bcd((year % 100) as u8)]);
}

/// `SensorPCF85063::getDateTime` in 24-hour mode: seven registers from 04h, decoded with the
/// driver's masks. Returns ((year, month, day, hour, minute, second), weekday).
fn get_date_time(rtc: &mut dyn I2cDevice) -> ((u16, u8, u8, u8, u8, u8), u8) {
    let dec = |v: u8| (v >> 4) * 10 + (v & 0x0f);
    let r = rtc_read(rtc, 0x04, 7);
    ((2000 + u16::from(dec(r[6])), dec(r[5] & 0x1f), dec(r[3] & 0x3f), dec(r[2] & 0x3f), dec(r[1] & 0x7f), dec(r[0] & 0x7f)), dec(r[4] & 0x07))
}

#[test]
fn rtc_epoch_starts_the_clock_set_with_the_oscillator_stop_flag_clear() {
    let mut board = WaveshareAmoled175::new();
    // 2024-09-24 11:09:41 UTC, a Tuesday (2).
    assert!(board.set_rtc_epoch(1_727_176_181));
    let mut devices = board.i2c_devices();
    let rtc = device(&mut devices, RTC);
    assert_eq!(rtc_read(rtc, 0x04, 1)[0] & 0x80, 0, "OS clear, as on a board that kept its battery");
    assert_eq!(get_date_time(rtc), ((2024, 9, 24, 11, 9, 41), 2));
    board.advance_to(CPU_HZ);
    assert_eq!(get_date_time(rtc), ((2024, 9, 24, 11, 9, 42), 2), "the first second takes a second");
    assert!(!board.set_rtc_epoch(946_684_799), "1999 is outside the calendar");
    assert_eq!(get_date_time(rtc), ((2024, 9, 24, 11, 9, 42), 2), "a refused time changes nothing");
}

#[test]
fn sensorlib_starts_sets_and_reads_a_clock_that_runs_on_board_time() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    let rtc = device(&mut devices, RTC);
    // `SensorPCF85063::initImpl`: bit 7 of RAM_byte (03h) can be set and cleared, which tells the
    // part from a PCF8563; the byte is put back; 24-hour mode (Control_1 bit 1 clear) and running
    // (STOP, bit 5, clear), which `start` and `isRunning` write and read.
    let ram = rtc_read(rtc, 0x03, 1)[0];
    rtc_write(rtc, 0x03, &[ram | 0x80]);
    let set = rtc_read(rtc, 0x03, 1)[0];
    assert_ne!(set & 0x80, 0);
    rtc_write(rtc, 0x03, &[set & 0x7f]);
    assert_eq!(rtc_read(rtc, 0x03, 1)[0] & 0x80, 0);
    rtc_write(rtc, 0x03, &[ram]);
    let control_1 = rtc_read(rtc, 0x00, 1)[0];
    assert_eq!(control_1 & 0x02, 0, "24-hour mode at power-on");
    rtc_write(rtc, 0x00, &[control_1 & !0x20]);
    assert_eq!(rtc_read(rtc, 0x00, 1)[0] & 0x20, 0, "isRunning");

    // Power-on: the oscillator-stop flag is set (`isClockIntegrityGuaranteed` is false) and the
    // time counts from 2000-01-01, a Saturday.
    board.advance_to(3 * CPU_HZ);
    assert_ne!(rtc_read(rtc, 0x04, 1)[0] & 0x80, 0);
    assert_eq!(get_date_time(rtc), ((2000, 1, 1, 0, 0, 3), 6));

    // Waveshare's `03_LVGL_PCF85063_simpleTime.ino` sets 2024-09-24 11:09:41, a Tuesday.
    set_date_time(rtc, (2024, 9, 24, 11, 9, 41), 2);
    assert_eq!(rtc_read(rtc, 0x04, 1)[0] & 0x80, 0, "isClockIntegrityGuaranteed");
    assert_eq!(get_date_time(rtc), ((2024, 9, 24, 11, 9, 41), 2));
    board.advance_to(22 * CPU_HZ);
    assert_eq!(get_date_time(rtc), ((2024, 9, 24, 11, 10, 0), 2), "19 s of board time");
    board.advance_to((22 + 12 * 3600 + 50 * 60) * CPU_HZ);
    assert_eq!(get_date_time(rtc), ((2024, 9, 25, 0, 0, 0), 3));

    // `stop` sets STOP and the time stands; after `start` the first second is 0.507813 s away.
    rtc_write(rtc, 0x00, &[0x20]);
    board.advance_to((22 + 13 * 3600) * CPU_HZ);
    assert_eq!(get_date_time(rtc), ((2024, 9, 25, 0, 0, 0), 3));
    rtc_write(rtc, 0x00, &[0x00]);
    let released = (22 + 13 * 3600) * CPU_HZ;
    board.advance_to(released + CPU_HZ * 65 / 128 - 1);
    assert_eq!(get_date_time(rtc), ((2024, 9, 25, 0, 0, 0), 3));
    board.advance_to(released + CPU_HZ * 65 / 128);
    assert_eq!(get_date_time(rtc), ((2024, 9, 25, 0, 0, 1), 3));
}

/// The clock is fed by the bus, and a chip reset of the ESP32-S3 is not a reset of the PCF85063A:
/// the device the reset attaches reads the time that was set before it, counted on.
#[test]
fn the_rtc_counts_bus_time_and_keeps_its_time_through_a_chip_reset() {
    let mut bus = esp32s3::bus::SocBus::new(1024, 1024, [0; 6]);
    bus.board = Box::new(WaveshareAmoled175::new());
    bus.attach_board_devices();
    let mut rtc = bus.periph.i2c[0].detach(RTC).expect("the PCF85063A on I2C0");
    set_date_time(&mut *rtc, (2026, 12, 31, 23, 59, 55), 4);
    rtc_write(&mut *rtc, 0x03, &[0xa5]);
    bus.periph.i2c[0].attach(RTC, rtc);
    for _ in 0..45 { bus.tick((CPU_HZ / 10) as u32); }  // 4.5 s
    bus.reboot([0; 6]);
    for _ in 0..30 { bus.tick((CPU_HZ / 10) as u32); }  // 3 s
    let mut rtc = bus.periph.i2c[0].detach(RTC).expect("the reset attached the PCF85063A again");
    assert_eq!(get_date_time(&mut *rtc), ((2027, 1, 1, 0, 0, 2), 5));
    assert_eq!(rtc_read(&mut *rtc, 0x03, 2), [0xa5, 0x02], "RAM_byte is kept, and so is the clear OS flag");
}

#[test]
fn xpowerslib_reads_the_default_battery_and_follows_the_battery_and_usb_inputs() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    // `initImpl`: the chip ID, then `disableTSPinMeasure` clears REG 30 bit 1.
    assert_eq!(read8(&mut devices, PMIC, 0x03, 1), [0x4a]);
    pmic_bits(&mut devices, 0x30, 0x02, 0);
    let on_battery = Power { battery: true, vbus_in: false, charging: false, discharging: true, charger: 5, battery_mv: 3900, vbus_mv: 0, system_mv: 0, percent: 60 };
    assert_eq!(xpowers(&mut devices), on_battery, "3900 mV at 60 %, not charging; the system channel is off at reset");
    // The Waveshare sketch's `enableVbusVoltageMeasure`, `enableSystemVoltageMeasure`: REG 30 bits 2, 3.
    pmic_bits(&mut devices, 0x30, 0, 0x0c);
    assert_eq!(xpowers(&mut devices), Power { system_mv: 3900, ..on_battery });

    assert!(board.power_input(0, PowerInput::Usb(true)));
    assert_eq!(xpowers(&mut devices), Power { battery: true, vbus_in: true, charging: true, discharging: false, charger: 2, battery_mv: 3900, vbus_mv: 5000, system_mv: 5000, percent: 60 });
    assert!(board.power_input(0, PowerInput::Battery(Some((4180, 100)))));
    assert_eq!(xpowers(&mut devices), Power { battery: true, vbus_in: true, charging: false, discharging: false, charger: 4, battery_mv: 4180, vbus_mv: 5000, system_mv: 5000, percent: 100 }, "full: charge done");
    assert!(board.power_input(0, PowerInput::Battery(None)));
    let no_battery = Power { battery: false, vbus_in: true, charging: false, discharging: false, charger: 5, battery_mv: 0, vbus_mv: 5000, system_mv: 5000, percent: -1 };
    assert_eq!(xpowers(&mut devices), no_battery);
    // `disableBattDetection` clears REG 68 bit 0: the chip takes the battery to be present, so
    // the library reads the voltage and the percentage, of nothing. `enableBattDetection` sets it.
    pmic_bits(&mut devices, 0x68, 0x01, 0);
    assert_eq!(xpowers(&mut devices), Power { battery: true, percent: 0, ..no_battery });
    pmic_bits(&mut devices, 0x68, 0, 0x01);
    assert_eq!(xpowers(&mut devices), no_battery);
    assert!(board.power_input(0, PowerInput::Battery(Some((3500, 12)))));
    assert!(board.power_input(0, PowerInput::Usb(false)));
    assert_eq!(xpowers(&mut devices), Power { battery_mv: 3500, system_mv: 3500, percent: 12, ..on_battery });
    // The chip keeps its state across a chip reset: the devices a reboot attaches read the same.
    assert_eq!(xpowers(&mut board.i2c_devices()), Power { battery_mv: 3500, system_mv: 3500, percent: 12, ..on_battery });
    assert!(!esp32s3::board::NoBoard.power_input(0, PowerInput::Usb(true)), "a board without the chip takes no power input");
}

#[test]
fn a_pwr_key_press_sets_interrupt_status_that_only_writing_one_clears() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    // The Waveshare sketch: disableIRQ(ALL), clearIrqStatus, enableIRQ(PKEY_SHORT_IRQ) (REG 41 bit 3).
    for reg in 0x40..=0x42 { write8(&mut devices, PMIC, reg, 0); }
    clear_irq_status(&mut devices);
    write8(&mut devices, PMIC, 0x41, 0x08);
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (false, true)), "SYS_OUT low, IRQ high");

    assert!(board.power_input(10 * MS, PowerInput::Key(true)));
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (true, true)), "held: SYS_OUT high, and no event that is enabled");
    board.advance_to(200 * MS);
    assert!(board.power_input(200 * MS, PowerInput::Key(false)));
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0, 0x08, 0], (false, false)), "isPekeyShortPressIrq; IRQ is low");
    // Reading does not clear it, nor does writing 0 or a 1 to any other bit or register.
    assert_eq!(irq_status(&mut devices), [0, 0x08, 0]);
    for (reg, value) in [(0x49, 0x00), (0x49, 0xf7), (0x48, 0xff), (0x4a, 0xff)] {
        write8(&mut devices, PMIC, reg, value);
        assert_eq!((irq_status(&mut devices), exio(&mut devices).1), ([0, 0x08, 0], false), "REG {reg:#04x} = {value:#04x}");
    }
    write8(&mut devices, PMIC, 0x49, 0x08);
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (false, true)));
    // The expander's inputs are the board's, whatever is written to its output latch.
    write8(&mut devices, EXPANDER, 1, 0xff);
    assert_eq!(exio(&mut devices), (false, true));
}

/// EXIO5 follows REG 4A as it follows REG 49: here a charge that starts is the only event pending.
#[test]
fn a_charge_start_alone_pulls_exio5_low_until_its_status_is_cleared() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    // USB power in and the battery full, then `clearIrqStatus`: nothing is pending, at the reset enables.
    assert!(board.power_input(0, PowerInput::Usb(true)));
    assert!(board.power_input(0, PowerInput::Battery(Some((4200, 100)))));
    clear_irq_status(&mut devices);
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (false, true)));
    // `power battery 4100 50`: charge done becomes constant current. The battery was in and stays
    // in, so REG 49 has no event; charge start is REG 4A bit 3, enabled at reset (REG 42 = 0x5F).
    assert!(board.power_input(0, PowerInput::Battery(Some((4100, 50)))));
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0, 0, 0x08], (false, false)), "isBatChargeStartIrq alone; IRQ is low");
    // The same bit written to REG 48 or 49, or the other bits to REG 4A, leave it pending.
    for (reg, value) in [(0x48, 0x08), (0x49, 0x08), (0x4a, 0xf7)] {
        write8(&mut devices, PMIC, reg, value);
        assert_eq!((irq_status(&mut devices), exio(&mut devices).1), ([0, 0, 0x08], false), "REG {reg:#04x} = {value:#04x}");
    }
    write8(&mut devices, PMIC, 0x4a, 0x08);
    assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (false, true)), "cleared: IRQ is high again");
}

#[test]
fn clearing_interrupts_never_produces_a_key_press() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    // A firmware that enables the key's edges and short press (REG 41 = 0x0B), then polls REG 49
    // and writes back what it enabled, for five seconds, with the key never touched.
    write8(&mut devices, PMIC, 0x41, 0x0b);
    write8(&mut devices, PMIC, 0x49, 0x0b);
    for ms in (0..5000).step_by(20) {
        board.advance_to(ms * MS);
        assert_eq!((irq_status(&mut devices), exio(&mut devices)), ([0; 3], (false, true)), "at {ms} ms");
        write8(&mut devices, PMIC, 0x49, 0x0b);
        clear_irq_status(&mut devices);
    }
    assert_eq!(board.next_deadline(), None);
    // One press is one of each event, and acknowledging them leaves nothing behind.
    board.power_input(5000 * MS, PowerInput::Key(true));
    assert_eq!(irq_status(&mut devices), [0, 0x02, 0], "falling edge of PWRON");
    board.power_input(5100 * MS, PowerInput::Key(false));
    assert_eq!(irq_status(&mut devices), [0, 0x0b, 0], "rising edge and short press");
    write8(&mut devices, PMIC, 0x49, 0x0b);
    for _ in 0..3 { assert_eq!(irq_status(&mut devices), [0; 3]); write8(&mut devices, PMIC, 0x49, 0x0b); }
}

#[test]
fn a_held_pwr_key_becomes_a_long_press_at_the_boards_deadline() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    write8(&mut devices, PMIC, 0x41, 0x0c);   // PKEY_LONG_IRQ | PKEY_SHORT_IRQ
    board.advance_to(100 * MS);
    board.power_input(100 * MS, PowerInput::Key(true));
    assert_eq!(board.next_deadline(), Some(1600 * MS), "IRQLEVEL resets to 1.5 s (REG 27 = 0x14)");
    // A touch report is due first, then the key again.
    board.touch(10, 20, true);
    assert_eq!(board.next_deadline(), Some(100 * MS + 1));
    board.advance_to(1600 * MS - 1);
    assert_eq!((board.next_deadline(), irq_status(&mut devices)), (Some(1600 * MS), [0; 3]));
    board.advance_to(1600 * MS);
    assert_eq!((board.next_deadline(), irq_status(&mut devices), exio(&mut devices)), (None, [0, 0x04, 0], (true, false)), "isPekeyLongPressIrq, key still held");
    board.power_input(2000 * MS, PowerInput::Key(false));
    assert_eq!(irq_status(&mut devices), [0, 0x04, 0], "the release of a long press is not a short press");
    // setIrqLevelTime(XPOWERS_AXP2101_IRQ_TIME_2S5): REG 27 bits 5:4 = 3.
    write8(&mut devices, PMIC, 0x27, 0x34);
    board.advance_to(3000 * MS);
    board.power_input(3000 * MS, PowerInput::Key(true));
    assert_eq!(board.next_deadline(), Some(5500 * MS));
    board.power_input(3200 * MS, PowerInput::Key(false));
    assert_eq!((board.next_deadline(), irq_status(&mut devices)), (None, [0, 0x0c, 0]), "released early: a short press, and no deadline left");
}

#[test]
fn soft_power_off_is_reported_and_runs_on() {
    let mut board = WaveshareAmoled175::new();
    let mut devices = board.i2c_devices();
    assert_eq!(board.report().lines().nth(2), Some("[amoled175] power_off_requested=false"));
    // `shutdown`: setRegisterBit(REG 10, 0).
    pmic_bits(&mut devices, 0x10, 0, 0x01);
    assert_eq!(board.report().lines().nth(2), Some("[amoled175] power_off_requested=true"));
    assert_eq!(xpowers(&mut devices).battery_mv, 3900, "the chip still answers: nothing was switched off");
}

/// `waiti 0 ; j .` at the start of IRAM, with the board attached: an idle core, so that time
/// passes at the bus's deadlines.
fn idle_machine() -> (esp32s3::Machine, esp_soc::devices::Axp2101Shared) {
    let mut m = esp32s3::machine([0; 6]);
    m.console.capture = true;
    let board = WaveshareAmoled175::new();
    let power = board.power.clone();
    m.bus.board = Box::new(board);
    m.bus.attach_board_devices();
    esp_soc::SocBus::load_bytes(&mut m.bus, 0x4037_0000, &[0x00, 0x70, 0x00, 0x06, 0xff, 0xff]).unwrap();
    m.cores[0].pc = 0x4037_0000;
    m.cores[0].ps = 0;
    (m, power)
}

#[test]
fn the_power_script_word_reaches_the_chip_on_the_bus_clock() {
    let (mut m, power) = idle_machine();
    let mut devices: Devices = vec![(0, PMIC, Box::new(esp_soc::devices::Axp2101::new(power.clone())))];
    write8(&mut devices, PMIC, 0x41, 0xcc);   // VBUS in and out, key long and short
    m.load_script("0.001 power usb 1\n0.002 power battery 4100 90  # nearly full\n0.003 power key 1\n0.004 power key 0\n0.010 power key 1\n").unwrap();
    m.max_cycles = 5 * MS;
    m.run(u64::MAX);
    assert_eq!(xpowers(&mut devices), Power { battery: true, vbus_in: true, charging: true, discharging: false, charger: 2, battery_mv: 4100, vbus_mv: 0, system_mv: 0, percent: 90 }, "the VBUS and system channels are off at reset");
    assert_eq!(irq_status(&mut devices), [0, 0x88, 0x08], "VBUS insert, a short press, and the charge start that reset enables (REG 42 = 0x5F)");
    clear_irq_status(&mut devices);
    // The second press is held: a long press 1.5 s of bus time after it, not before.
    m.max_cycles = 11 * MS;
    m.run(u64::MAX);
    let deadline = power.lock().unwrap().next_deadline().unwrap();
    assert!((1510 * MS..1511 * MS).contains(&deadline), "{deadline}");
    m.max_cycles = deadline - 1;
    m.run(u64::MAX);
    assert_eq!(irq_status(&mut devices), [0; 3]);
    // The bus read the board's deadline at a tick after the press and ticks the board at it, not
    // at its next periodic tick (32768 cycles).
    m.max_cycles = deadline + 64;
    m.run(u64::MAX);
    assert_eq!(irq_status(&mut devices), [0, 0x04, 0]);

    for line in ["power", "power battery", "power battery 3900", "power battery 3900 101", "power battery lots 50", "power battery none 3", "power usb", "power usb 2", "power usb 1 0", "power key", "power key down", "power fuel 1"] {
        assert!(m.load_script(&format!("0 {line}")).unwrap_err().starts_with("line 1: power takes"), "{line}");
    }
    assert_eq!("battery none # out".parse(), Ok(PowerInput::Battery(None)));
    assert_eq!("battery 8191 0".parse(), Ok(PowerInput::Battery(Some((8191, 0)))));
    // The example's scripts for Waveshare's 05_LVGL_AXP2101_ADC_Data load.
    for script in [include_str!("../../examples/waveshare-amoled175/power.txt"), include_str!("../../examples/waveshare-amoled175/power-key.txt")] {
        idle_machine().0.load_script(script).unwrap();
    }
    // A board without the chip: the line parses, and does nothing when it is due.
    let mut bare = esp32s3::machine([0; 6]);
    bare.bus.board = Box::new(esp32s3::board::NoBoard);
    bare.load_script("0 power usb 1\n0 stop").unwrap();
    assert!(!esp_soc::SocBus::power_input(&mut bare.bus, PowerInput::Usb(true)));
}

#[test]
fn the_pages_power_message_carries_the_script_words() {
    let (mut m, power) = idle_machine();
    let mut devices: Devices = vec![(0, PMIC, Box::new(esp_soc::devices::Axp2101::new(power)))];
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    for message in [r#"{"t":"power","input":"battery 3650 31"}"#, r#"{"t":"power","input":"key 1"}"#, r#"{"t":"power","input":"key 0"}"#,
        r#"{"t":"power","input":"usb"}"#, r#"{"t":"power","input":"battery 1 999"}"#, r#"{"t":"power"}"#] {
        web.push_incoming(message.into());
    }
    m.run(0);
    let power = xpowers(&mut devices);
    assert_eq!((power.battery_mv, power.percent, power.vbus_in), (3650, 31, false), "the malformed messages changed nothing");
    assert_eq!(irq_status(&mut devices), [0, 0x08, 0], "the short press; its edges are not enabled at reset (REG 41 = 0xFC)");
}
