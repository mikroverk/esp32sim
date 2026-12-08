//! The I2C bus devices the boards hang on the controller (`esp_periph::i2c::I2c`).
pub use esp_periph::i2c::*;

pub struct Ch32v003 { pub regs: [u8; 8], ptr: u8, first: bool, pub writes: u64 }
impl Default for Ch32v003 { fn default() -> Self { Self::new() } }

impl Ch32v003 {
    pub fn new() -> Self { let mut r = [0u8; 8]; r[2] = 0xff; r[4] = 0xff; Ch32v003 { regs: r, ptr: 0, first: true, writes: 0 } }
}
impl I2cDevice for Ch32v003 {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool { if self.first { self.ptr = b & 7; self.first = false; } else { self.regs[self.ptr as usize] = b; self.writes += 1; } true }
    fn read(&mut self) -> u8 { self.regs[self.ptr as usize] }
}

// Preserve the existing sensor import path for board users.
pub use esp_soc::camera::{Ov5640, SensorState};

/// State of an ST7701S panel controller as seen through its 9-bit init SPI (D/C bit + 8 data bits).
#[derive(Default, Debug)]
pub struct St7701State { pub words: u64, pub last_cmd: u8, pub sleep_out: bool, pub display_on: bool, pub cmds: Vec<u8> }

/// TCA9554 / PCA9554 8-bit IO expander (regs: 0 input, 1 output, 2 polarity, 3 config). On the
/// Waveshare Touch-LCD-4B the panel's init SPI hangs off EXIO0 (CS), EXIO1 (MOSI), EXIO2 (CLK); the
/// device decodes that bit-banged stream into `St7701State`.
pub struct Tca9554 { pub regs: [u8; 4], ptr: u8, first: bool, panel: Option<std::sync::Arc<std::sync::Mutex<St7701State>>>, shift: u16, nbits: u8, pins: Option<Box<dyn Fn() -> u8>> }
impl Tca9554 {
    pub fn new(panel: std::sync::Arc<std::sync::Mutex<St7701State>>) -> Self { Tca9554 { regs: [0xff, 0xff, 0x00, 0xff], ptr: 0, first: true, panel: Some(panel), shift: 0, nbits: 0, pins: None } }
    /// Disconnected register-RAM initialization stub. External output effects are not modeled.
    pub fn register_ram_stub() -> Self { Tca9554 { regs: [0xff, 0xff, 0x00, 0xff], ptr: 0, first: true, panel: None, shift: 0, nbits: 0, pins: None } }
    /// What the board drives onto the pins (bit n = pin n), asked at each read of the input port
    /// and seen on the pins configured as inputs. Without it those pins read high.
    pub fn with_pin_levels(mut self, pins: impl Fn() -> u8 + 'static) -> Self { self.pins = Some(Box::new(pins)); self }
    fn input_port(&self) -> u8 {
        let pins = self.pins.as_ref().map_or(0xff, |pins| pins());
        ((self.regs[1] & !self.regs[3]) | (pins & self.regs[3])) ^ self.regs[2]
    }
    fn output(&mut self, old: u8, new: u8) {
        let Some(panel) = self.panel.as_ref() else { return };
        let cs = new & 1 != 0; let mosi = (new >> 1) & 1; let clk_rise = new & 4 != 0 && old & 4 == 0;
        if cs { self.nbits = 0; self.shift = 0; return; }
        if clk_rise {
            self.shift = (self.shift << 1) | mosi as u16; self.nbits += 1;
            if self.nbits == 9 {
                let dc = self.shift & 0x100 != 0; let b = self.shift as u8; self.nbits = 0; self.shift = 0;
                let mut st = panel.lock().expect("ST7701 panel state mutex poisoned"); st.words += 1;
                if !dc { st.last_cmd = b; st.cmds.push(b); match b { 0x11 => st.sleep_out = true, 0x10 => st.sleep_out = false, 0x29 => st.display_on = true, 0x28 => st.display_on = false, _ => {} } }
            }
        }
    }
}
impl I2cDevice for Tca9554 {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b & 3; self.first = false; }
        else if self.ptr != 0 { let old = self.regs[1]; self.regs[self.ptr as usize] = b; if self.ptr == 1 { self.output(old, b); } }
        true
    }
    fn read(&mut self) -> u8 { if self.ptr == 0 { self.input_port() } else { self.regs[self.ptr as usize] } }
}

/// Touch state shared between a board (UI) and its touch controller (now in esp-soc,
/// shared with `Cst92xx`).
pub use esp_soc::devices::TouchState;

/// Goodix GT911 capacitive touch controller: 16-bit register addresses; product ID at 0x8140,
/// config at 0x8047.., status + up to 5 points at 0x814E...
pub struct Gt911 { addr: u16, phase: u8, touch: std::sync::Arc<std::sync::Mutex<TouchState>>, pub reads: u64, w: u16, h: u16 }
impl Gt911 {
    pub fn new(touch: std::sync::Arc<std::sync::Mutex<TouchState>>, w: u16, h: u16) -> Self { Gt911 { addr: 0, phase: 0, touch, reads: 0, w, h } }
    fn reg(&self, a: u16) -> u8 {
        let mut tl = self.touch.lock().unwrap();
        if a == 0x814e { tl.observe(); }
        let t = *tl;
        match a {
            0x8140 => b'9', 0x8141 => b'1', 0x8142 => b'1', 0x8143 => 0, 0x8144 => 0x60, 0x8145 => 0x10,      // "911", firmware 0x1060
            0x8047 => 0x41,                                                                                     // config version
            0x8048 => self.w as u8, 0x8049 => (self.w >> 8) as u8, 0x804a => self.h as u8, 0x804b => (self.h >> 8) as u8,
            0x804c => 5,                                                                                        // touch number
            0x814e => 0x80 | t.down as u8,                                                                      // buffer ready + count
            0x814f => 0, 0x8150 => t.x as u8, 0x8151 => (t.x >> 8) as u8, 0x8152 => t.y as u8, 0x8153 => (t.y >> 8) as u8, 0x8154 => 20, 0x8155 => 0, 0x8156 => 0,
            _ => 0,
        }
    }
}
impl I2cDevice for Gt911 {
    fn start(&mut self, read: bool) -> bool { if !read { self.phase = 0; } true }
    fn write(&mut self, b: u8) -> bool { match self.phase { 0 => { self.addr = (b as u16) << 8; self.phase = 1; } 1 => { self.addr |= b as u16; self.phase = 2; } _ => { self.addr = self.addr.wrapping_add(1); } } true }
    fn read(&mut self) -> u8 { let v = self.reg(self.addr); self.addr = self.addr.wrapping_add(1); self.reads += 1; v }
}

/// Hynitron CST820 touch controller used on the Waveshare Touch AMOLED 1.8 V2.
/// The register report matches the CST816S-compatible driver used by its board support package.
pub struct Cst820 { ptr: u8, first: bool, touch: std::sync::Arc<std::sync::Mutex<TouchState>>, pub reads: u64 }
impl Cst820 {
    pub fn new(touch: std::sync::Arc<std::sync::Mutex<TouchState>>) -> Self { Cst820 { ptr: 0, first: true, touch, reads: 0 } }
    fn reg(&self, addr: u8) -> u8 {
        let mut touch = self.touch.lock().expect("CST820 touch state mutex poisoned");
        if addr == 0x02 { touch.observe(); }
        let touch = *touch;
        match addr {
            0x01 => 0,
            0x02 => u8::from(touch.down),
            0x03 => ((touch.x >> 8) as u8) & 0x0f,
            0x04 => touch.x as u8,
            0x05 => ((touch.y >> 8) as u8) & 0x0f,
            0x06 => touch.y as u8,
            0xa7 => 0xb7,
            0xa8 => 0x41,
            0xa9 => 0x02,
            _ => 0,
        }
    }
}
impl I2cDevice for Cst820 {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, byte: u8) -> bool {
        if self.first { self.ptr = byte; self.first = false; } else { self.ptr = self.ptr.wrapping_add(1); }
        true
    }
    fn read(&mut self) -> u8 { let value = self.reg(self.ptr); self.ptr = self.ptr.wrapping_add(1); self.reads += 1; value }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_registers(device: &mut Cst820, first: u8, count: usize) -> Vec<u8> {
        assert!(device.start(false));
        assert!(device.write(first));
        assert!(device.start(true));
        (0..count).map(|_| device.read()).collect()
    }

    #[test]
    fn cst820_reports_board_identity() {
        let mut device = Cst820::new(Default::default());
        assert_eq!(read_registers(&mut device, 0xa7, 3), [0xb7, 0x41, 0x02]);
    }

    #[test]
    fn cst820_reports_touch_coordinates() {
        let touch = std::sync::Arc::new(std::sync::Mutex::new(TouchState { down: true, x: 0x167, y: 0x1bf, ..Default::default() }));
        let mut device = Cst820::new(touch);
        assert_eq!(read_registers(&mut device, 0x02, 5), [1, 0x01, 0x67, 0x01, 0xbf]);
    }

    #[test]
    fn tca9554_register_stub_keeps_written_outputs() {
        let mut device = Tca9554::register_ram_stub();
        assert!(device.start(false));
        assert!(device.write(1));
        assert!(device.write(0xa5));
        assert!(device.start(false));
        assert!(device.write(1));
        assert!(device.start(true));
        assert_eq!(device.read(), 0xa5);
    }

    #[test]
    fn tca9554_input_port_is_read_only_and_reflects_pin_levels() {
        let mut device = Tca9554::register_ram_stub();
        assert!(device.start(false));
        assert!(device.write(0));
        assert!(device.write(0));
        assert_eq!(device.regs[0], 0xff);

        assert!(device.start(false));
        assert!(device.write(3));
        assert!(device.write(0xf0));
        assert!(device.start(false));
        assert!(device.write(1));
        assert!(device.write(0x05));
        assert!(device.start(false));
        assert!(device.write(0));
        assert!(device.start(true));
        assert_eq!(device.read(), 0xf5);
    }

    #[test]
    fn tca9554_input_pins_read_the_board_and_output_pins_their_latch() {
        use std::sync::atomic::{AtomicU8, Ordering};
        let levels = std::sync::Arc::new(AtomicU8::new(0x5a));
        let mut device = Tca9554::register_ram_stub().with_pin_levels({ let levels = levels.clone(); move || levels.load(Ordering::Relaxed) });
        let input = |device: &mut Tca9554| { device.start(false); device.write(0); device.start(true); device.read() };
        let write = |device: &mut Tca9554, reg: u8, value: u8| { device.start(false); device.write(reg); device.write(value); };
        assert_eq!(input(&mut device), 0x5a, "every pin is an input after reset");
        // Pins 0..3 become outputs that hold 0b0011: they read their latch, the rest the board.
        write(&mut device, 3, 0xf0); write(&mut device, 1, 0xf3);
        assert_eq!(input(&mut device), 0x53);
        levels.store(0xa5, Ordering::Relaxed);
        assert_eq!(input(&mut device), 0xa3);
        // The polarity register inverts what is read, and a write to the input port changes nothing.
        write(&mut device, 2, 0x80); write(&mut device, 0, 0);
        assert_eq!(input(&mut device), 0x23);
    }
}

/// Board clock and motion selection shared between a board and its QMI8658 (now in esp-soc,
/// shared with the BMI270).
pub use esp_soc::devices::imu_motion::ImuMotion;

/// QMI8658 IMU. Mode 0 is the register stub every existing workload was pinned against
/// (WHO_AM_I only, data never ready). Mode 1 plays a fixed 30 s handling script as a
/// function of guest time, so a benchmark that tilts and shakes the board stays exact.
/// The script produces one sample every 4 ms (250 Hz, the rate fluidbox configures; other ODR
/// settings are not modeled): timestamp and data come from the same sample, and STATUS0 reports
/// new data until a read of the sensor outputs consumes that sample.
pub struct Qmi8658 { regs: [u8; 256], ptr: u8, first: bool, consumed: Option<u32>, motion: std::sync::Arc<ImuMotion>, reset_and_ctrl9: bool }
impl Qmi8658 {
    pub fn new(motion: std::sync::Arc<ImuMotion>) -> Self {
        let mut regs = [0; 256];
        regs[0x00] = 0x05;
        Qmi8658 { regs, ptr: 0, first: true, consumed: None, motion, reset_and_ctrl9: false }
    }
    /// Model the soft reset and the CTRL9 command handshake as well. RESET (0x60) = 0xB0 restores
    /// the registers and RST_RESULT (0x4D) reads 0x80 at once. With CTRL8 (0x09) bit 7 set, which
    /// selects STATUSINT for the handshake, every CTRL9 (0x0A) command sets STATUSINT (0x2D) bit 7
    /// (command done) at once, and the acknowledgement 0x00 clears it. No command does anything
    /// else: the FIFO, tap, pedometer, wake on motion and calibration are not modelled.
    ///
    /// The AMOLED 1.75 turns this on: SensorLib's `begin` waits for the reset result and for
    /// `COPY_USID`, and its `writeCommand` waits a second for the bit after any command. The
    /// AMOLED 1.8 V2 leaves it off, so that the firmware run on it against the plain register
    /// stub (fluidbox, pocket-tank) sees the registers it saw before.
    pub fn with_reset_and_ctrl9(mut self) -> Self { self.reset_and_ctrl9 = true; self }

    fn write_register(&mut self, value: u8) {
        self.regs[self.ptr as usize] = value;
        if !self.reset_and_ctrl9 { return; }
        // Waveshare's bundled SensorLib 0.3.1 (54816190): QMI8658Constants.h and
        // SensorQMI8658.hpp, reset(), initImpl() (CTRL8 = 0x80) and writeCommand().
        match (self.ptr, value) {
            (0x60, 0xb0) => {
                self.regs = [0; 256];
                self.regs[0x00] = 0x05;
                self.regs[0x4d] = 0x80; // Reset completes immediately in this model.
                self.consumed = None;
            }
            (0x0a, 0x00) => self.regs[0x2d] &= !0x80,
            (0x0a, _) if self.regs[0x09] & 0x80 != 0 => self.regs[0x2d] |= 0x80,
            _ => {}
        }
    }
    /// Latch one sample into STATUS0 and the timestamp/temperature/accel/gyro registers.
    fn latch(&mut self, cycle: u64) {
        let stamp = (cycle / (crate::periph::CPU_HZ / 250)) as u32;
        let (accel, gyro) = motion_script(f64::from(stamp) / 250.0);
        // Scales follow the configured ranges: CTRL2[6:4] accel 2..16 g, CTRL3[6:4] gyro 16..2048 dps.
        let accel_lsb = f64::from(16384u32 >> ((self.regs[0x03] >> 4) & 3));
        let gyro_lsb = f64::from(2048u32 >> ((self.regs[0x04] >> 4) & 7));
        let quantize = |v: f64| {
            let r = if v < 0.0 { v - 0.5 } else { v + 0.5 };
            (r.clamp(-32768.0, 32767.0) as i32 as i16).to_le_bytes()
        };
        self.regs[0x2e] = if self.consumed == Some(stamp) { 0 } else { 0x03 };
        // A read of the sensor outputs consumes this sample.
        if (0x35..=0x40).contains(&self.ptr) { self.consumed = Some(stamp); }
        self.regs[0x30..0x33].copy_from_slice(&stamp.to_le_bytes()[..3]);
        self.regs[0x33..0x35].copy_from_slice(&(25i16 * 256).to_le_bytes());
        for axis in 0..3 {
            self.regs[0x35 + 2 * axis..0x37 + 2 * axis].copy_from_slice(&quantize(accel[axis] * accel_lsb));
            self.regs[0x3b + 2 * axis..0x3d + 2 * axis].copy_from_slice(&quantize(gyro[axis] * gyro_lsb));
        }
    }
}
impl I2cDevice for Qmi8658 {
    fn start(&mut self, read: bool) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if !read { self.first = true; } else if self.motion.mode.load(Relaxed) != 0 { self.latch(self.motion.cycle.load(Relaxed)); }
        true
    }
    fn write(&mut self, b: u8) -> bool { if self.first { self.ptr = b; self.first = false; } else { self.write_register(b); self.ptr = self.ptr.wrapping_add(1); } true }
    fn read(&mut self) -> u8 { let v = self.regs[self.ptr as usize]; self.ptr = self.ptr.wrapping_add(1); v }
}

/// The shared handling script (esp_soc::devices::imu_motion) in QMI8658 axes, as the AMOLED 1.8
/// mounts it. Returns (accelerometer g, gyro dps).
fn motion_script(t: f64) -> ([f64; 3], [f64; 3]) {
    let (a, w) = esp_soc::devices::imu_motion::motion_script_screen(t);
    // Screen frame to QMI8658 axes (inverse of fluidbox's IMU_MAP): imu = (-y, x, z).
    ([-a[1], a[0], a[2]], [-w[1], w[0], w[2]])
}

#[cfg(test)]
mod qmi8658_tests {
    use super::*;
    use std::sync::{atomic::Ordering::Relaxed, Arc};

    fn read(imu: &mut Qmi8658, reg: u8, n: usize) -> Vec<u8> {
        imu.start(false); imu.write(reg); imu.start(true);
        (0..n).map(|_| imu.read()).collect()
    }
    fn configure(imu: &mut Qmi8658) {
        for (reg, value) in [(0x03u8, 0x23u8), (0x04, 0x43)] { imu.start(false); imu.write(reg); imu.write(value); }
    }

    #[test]
    fn still_mode_is_the_old_register_stub() {
        let mut imu = Qmi8658::new(Arc::default());
        configure(&mut imu);
        assert_eq!(read(&mut imu, 0x00, 1), [0x05]);
        assert_eq!(read(&mut imu, 0x2e, 1), [0x00]);
        assert_eq!(read(&mut imu, 0x35, 12), [0; 12]);
    }

    #[test]
    fn scripted_motion_is_a_function_of_guest_time() {
        let motion = Arc::new(ImuMotion::default());
        motion.mode.store(1, Relaxed);
        let mut imu = Qmi8658::new(motion.clone());
        configure(&mut imu);
        // Upright at reset: +1 g on the QMI8658 x axis (fluidbox: "upright, port right -> (+g, 0, 0)").
        assert_eq!(read(&mut imu, 0x2e, 1), [0x03]);
        let sample = read(&mut imu, 0x35, 12);
        assert_eq!(i16::from_le_bytes([sample[0], sample[1]]), 4096);
        assert_eq!(&sample[2..], &[0; 10]);
        // Later samples tilt, keep 1 g outside shakes, and repeat bit for bit.
        let at = |imu: &mut Qmi8658, seconds: f64| {
            motion.cycle.store((seconds * crate::periph::CPU_HZ as f64) as u64, Relaxed);
            read(imu, 0x35, 12)
        };
        let tilted = at(&mut imu, 6.5);
        let g = |s: &[u8]| (0..3).map(|i| f64::from(i16::from_le_bytes([s[2 * i], s[2 * i + 1]])) / 4096.0).map(|v| v * v).sum::<f64>().sqrt();
        assert!((g(&tilted) - 1.0).abs() < 0.01 && tilted[0..2] != sample[0..2]);
        assert_eq!(at(&mut imu, 6.5), tilted);
        assert!(g(&at(&mut imu, 10.3)) > 1.5, "a shake adds linear acceleration");
        let sin = esp_soc::devices::imu_motion::sin;
        assert!((sin(1.0) - 1f64.sin()).abs() < 1e-7 && (sin(-4.0) - (-4f64).sin()).abs() < 1e-7);
    }

    #[test]
    fn one_timestamp_is_one_sample_and_is_consumed_once() {
        let motion = Arc::new(ImuMotion::default());
        motion.mode.store(1, Relaxed);
        let mut imu = Qmi8658::new(motion.clone());
        configure(&mut imu);
        let at = |imu: &mut Qmi8658, seconds: f64, reg: u8, n: usize| {
            motion.cycle.store((seconds * crate::periph::CPU_HZ as f64) as u64, Relaxed);
            read(imu, reg, n)
        };
        // Reviewer case: two reads inside one 4 ms sample during a shake see the same stamp and data.
        let (a, b) = (at(&mut imu, 10.3001, 0x30, 15), at(&mut imu, 10.3011, 0x30, 15));
        assert_eq!(a, b);
        let c = at(&mut imu, 10.3041, 0x30, 15);
        assert_ne!(a[..3], c[..3]);
        assert_ne!(a[5..], c[5..]);
        // STATUS0: new until the outputs of that sample are read, then new again at the next sample.
        assert_eq!(at(&mut imu, 12.0001, 0x2e, 1), [0x03]);
        at(&mut imu, 12.0002, 0x35, 12);
        assert_eq!(at(&mut imu, 12.0003, 0x2e, 1), [0x00]);
        assert_eq!(at(&mut imu, 12.0041, 0x2e, 1), [0x03]);
    }
}
