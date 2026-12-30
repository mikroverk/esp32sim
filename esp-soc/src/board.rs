//! Boards around the SoC. The SoC model emits generic events (GPIO edges, RMT symbol streams,
//! SPI bytes, LCD frames, camera requests); a `BoardModel` interprets them as the devices wired to
//! the pins and offers what the UI and the scripts need back.
use esp_periph::i2c::I2cDevice;

pub type VirtualCycle = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoardEdge {
    pub cycle: VirtualCycle,
    pub pin: u8,
    pub level: bool,
}

/// Physical routes for a single-lane SPI transaction. Output masks allow mirrored routes.
/// `cs` contains asserted active-low hardware selects and low, enabled software GPIO selects.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SpiPins {
    pub sclk: u64,
    pub mosi: u64,
    pub miso: Option<u8>,
    pub cs: u64,
}

/// A change to what powers a board, from a script (`power ...`) or the page. `FromStr` reads the
/// script's words: `battery <mV> <percent>`, `battery none`, `usb <0|1>`, `key <0|1>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerInput {
    /// A battery of this voltage (millivolts) and charge (percent, 0 to 100), or none.
    Battery(Option<(u16, u8)>),
    /// USB power is plugged in.
    Usb(bool),
    /// The power key is held down.
    Key(bool),
}

impl std::str::FromStr for PowerInput {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let usage = || "power takes battery <mV> <percent>, battery none, usb <0|1> or key <0|1>".to_string();
        let mut words = text.split_whitespace().take_while(|word| !word.starts_with('#'));
        let switch = |word: Option<&str>| match word { Some("0") => Ok(false), Some("1") => Ok(true), _ => Err(usage()) };
        let input = match (words.next(), words.next()) {
            (Some("battery"), Some("none")) => Self::Battery(None),
            (Some("battery"), Some(mv)) => {
                let percent = words.next().and_then(|word| word.parse().ok()).filter(|percent| *percent <= 100).ok_or_else(usage)?;
                Self::Battery(Some((mv.parse().map_err(|_| usage())?, percent)))
            }
            (Some("usb"), on) => Self::Usb(switch(on)?),
            (Some("key"), down) => Self::Key(switch(down)?),
            _ => return Err(usage()),
        };
        if words.next().is_some() { return Err(usage()); }
        Ok(input)
    }
}

/// What a board does with the SoC's pin-level activity.
///
/// Callbacks have no bus access and cannot end a run themselves. A board that must hand an event
/// to its host before the guest runs much further holds a clone of `Machine::stop_request` and
/// calls [`StopRequest::request`](crate::StopRequest::request) in the callback: `run` returns
/// `Stop::Requested` at the end of that scheduling round, and the cycle the callback was given is
/// unchanged.
pub trait BoardModel {
    fn name(&self) -> &'static str;
    /// GPIO output level changes, in order.
    fn gpio_changes(&mut self, _changes: &[(u8, bool)]) {}
    /// Output changes at the SoC bus cycle. The drive masks also expose output-enable
    /// transitions (including releasing a low pin), needed by open-drain pulse protocols.
    /// Called immediately after a GPIO output/enable write on chips with pin transport.
    fn gpio_output_at(&mut self, _cycle: VirtualCycle, changes: &[(u8, bool)], _enabled: u64, _output: u64) {
        if !changes.is_empty() { self.gpio_changes(changes); }
    }
    /// A completed RMT transmission, decoded to bits by the peripheral model, with the pin the
    /// GPIO matrix has that channel routed to. Drivers that take a fresh channel per refresh
    /// (the Arduino NeoPixel one does) make the channel meaningless; the pin names the strip.
    fn rmt_frame(&mut self, _pin: u8, _bits: &[bool]) {}
    /// Bytes a GP-SPI master (`host` = 2 or 3) shifted out on MOSI.
    fn spi_tx(&mut self, _host: u8, _data: &[u8]) {}
    /// One complete GP-SPI transaction. The default preserves transmit-only boards and models an
    /// unattached MISO line.
    fn spi_transfer(&mut self, host: u8, tx: &[u8], rx_len: usize) -> Vec<u8> {
        self.spi_tx(host, tx);
        vec![0xff; rx_len]
    }
    /// Opt in to physical SPI routes. Fixed boards avoid route decoding.
    fn uses_spi_pins(&self) -> bool { false }
    /// Pin-aware boards select their devices using these routes and return MISO bytes.
    /// The default preserves the controller-based callback.
    fn spi_transfer_pins(&mut self, host: u8, _pins: SpiPins, tx: &[u8], rx_len: usize) -> Vec<u8> {
        self.spi_transfer(host, tx, rx_len)
    }
    /// Opt in to UART route decoding and receive polling. Cached by `attach_board_devices`.
    fn uses_uart_pins(&self) -> bool { false }
    /// A completed UART byte, with the routing and baud at the FIFO write. Console output is
    /// independent. Inverted signals and bit-level serial timing are not modelled here.
    fn uart_tx(&mut self, _cycle: VirtualCycle, _route: crate::uart::UartRoute, _byte: u8) {}
    /// Completed device-to-chip bytes to deliver at the next device tick. Pin numbers name
    /// chip GPIOs. The callback receives the current bus cycle for pacing. Unrouted input is dropped; a baud mismatch raises UART FRM_ERR.
    /// A board that names a `next_deadline` must count the replies it holds back in it: an idle machine
    /// skips to that cycle, and asks for no input before.
    fn uart_rx(&mut self, _cycle: VirtualCycle) -> Vec<crate::uart::UartInput> { Vec::new() }
    fn gpio_events(&self) -> u64 { 0 }
    /// Devices on the I2C buses: (bus, 7-bit address, device).
    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn I2cDevice>)> { Vec::new() }
    /// Give the board's camera a picture to look at (RGB888).
    fn set_camera_picture(&mut self, _p: crate::picture::Picture) -> Result<(), &'static str> { Err("no camera on this board") }
    /// Next camera frame in the sensor's register-selected wire format, with its size.
    /// Boards requiring an external clock use `camera_frame_with_clock` instead.
    fn camera_frame(&mut self) -> Option<(u32, u32, std::sync::Arc<Vec<u8>>)> { None }

    /// Small RGB preview of what the camera is looking at (for the UI), if a picture is loaded.
    fn camera_preview(&self, _w: u32, _h: u32) -> Option<Vec<u8>> { None }
    /// A complete frame from the LCD_CAM RGB interface (RGB565 little-endian, `w`x`h`).
    fn lcd_frame(&mut self, _w: u32, _h: u32, _rgb565: &[u8]) {}
    /// The board's display for the UI/PNG: (width, height, RGB565 pixels, change counter).
    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> { None }
    /// Panels besides `display()`: a bare board can carry several at once and the page lays them
    /// out side by side. Preset boards, whose peripherals are fixed, keep the default of none.
    fn extra_displays(&self) -> usize { 0 }
    /// The `i`-th extra panel (0 = the first one after `display()`), skipped when its change
    /// counter already equals `since` so an idle panel costs nothing but the counter read.
    fn extra_display(&self, _i: usize, _since: u64) -> Option<(u32, u32, Vec<u16>, u64)> { None }
    /// Caption for display slot `i` (0 = `display()`, then the extra panels in order).
    fn display_label(&self, _i: usize) -> &'static str { self.name() }
    /// Completed display frames (for the UI's statistics line).
    fn display_frames(&self) -> u64 { 0 }
    /// Cheap change counter of the display (`display().3` without building the frame).
    fn display_version(&self) -> u64 { 0 }
    /// Prefer waiting one push interval for a quiet pixel stream. The UI still publishes on
    /// the next opportunity during continuous changes so animation cannot starve.
    fn display_quiet_push(&self) -> bool { false }
    /// Page pushes (display, audio, input poll) per emulated second. A panel that is drawn on
    /// interactively wants more than the default; one that rescans a large frame does not.
    fn display_push_hz(&self) -> u64 { 50 }
    /// Opt in to interactive host publication before execution. Returns false if unsupported.
    fn set_smooth_display(&mut self, _on: bool) -> bool { false }
    /// Select a scripted IMU motion (0 = still) before execution. Returns false if unsupported.
    fn set_imu_motion(&mut self, _mode: u32) -> bool { false }
    /// The scripted IMU motion selected by `set_imu_motion` (0 when unsupported).
    fn imu_motion(&self) -> u32 { 0 }
    /// Set the board's real-time clock to a UTC Unix time before execution, as a board whose clock
    /// was set earlier and kept its battery. Returns false if the board has no clock model, or the
    /// time is outside what the clock can hold.
    fn set_rtc_epoch(&mut self, _seconds: u64) -> bool { false }
    /// Raw display memory for a debug PNG: (pixels, columns, rows).
    fn gram(&self) -> Option<(Vec<u16>, usize, usize)> { None }
    /// LED ring / strip: colours and a change counter.
    fn leds(&self) -> Option<(&[[u8; 3]], u64)> { None }
    /// Addressable LED modules besides `leds()`, each with the port it sits in and a change
    /// counter: (id, colours, updates). The UI draws one square grid per entry.
    fn led_grids(&self) -> Vec<(&'static str, &[[u8; 3]], u64)> { Vec::new() }
    /// Resolve a physical keypad name to this board's key index.
    fn keypad_key(&self, _name: &str) -> Option<u8> { None }
    /// Deliver a press or release for a key index obtained from keypad_key.
    fn keypad_at(&mut self, _cycle: VirtualCycle, _key: u8, _down: bool) {}
    /// Touch input from the UI (panel coordinates).
    fn touch(&mut self, _x: u16, _y: u16, _down: bool) {}
    /// Touch input observed at a specific bus horizon. Untimed boards use the ordinary input path.
    fn touch_at(&mut self, _cycle: VirtualCycle, x: u16, y: u16, down: bool) { self.touch(x, y, down); }
    /// One of several simultaneous contacts, numbered from 0. Contact 0 is the ordinary touch; a
    /// board whose controller reports one contact ignores the others.
    fn touch_contact(&mut self, cycle: VirtualCycle, id: u8, x: u16, y: u16, down: bool) { if id == 0 { self.touch_at(cycle, x, y, down); } }
    /// The (pin, level) a touch controller's interrupt line takes after the last `touch` call, for
    /// boards whose controller pulls an input low while touched (CYD: XPT2046 T_IRQ on GPIO 36).
    fn touch_irq(&self) -> Option<(u8, bool)> { None }
    /// Current board-driven GPIO input levels, used to reconnect a persistent board after reset.
    fn input_levels(&self) -> Vec<(u8, bool)> { Vec::new() }
    /// GPIO pins the board pulls low (bit n = GPIO n), so an undriven pad reads low there rather
    /// than high: a motor or LED driver whose gate has a pull-down. Chips that resolve undriven
    /// pads for the board (the S31) use it.
    fn pull_downs(&self) -> u64 { 0 }
    /// Whether GPIO edge polling is needed. Cached by `attach_board_devices`.
    fn uses_gpio_edges(&self) -> bool { true }
    /// Use instruction-sized, unmodeled quanta for GPIO pulse decoding, overriding timing models.
    fn uses_gpio_waveform(&self) -> bool { false }
    /// Earliest autonomous transition strictly after the board's current cycle.
    fn next_deadline(&self) -> Option<VirtualCycle> { None }
    /// Advance monotonically through every board transition due by `cycle`.
    fn advance_to(&mut self, _cycle: VirtualCycle) {}
    /// Host GPIO drives to release after advancing the board.
    fn released_inputs(&mut self) -> Vec<u8> { Vec::new() }
    /// GPIO edges due by the last advance, including synchronous output responses.
    /// GPIO reads drain these even without elapsed cycles; retain future edges until due.
    fn take_edges(&mut self) -> Vec<BoardEdge> { Vec::new() }
    /// A pin by the name scripts and the UI use (`btn1`, `sw`, ...).
    fn named_pin(&self, _name: &str) -> Option<u8> { None }
    /// The rotary encoder's (CLK, DT) pins, if there is one.
    fn encoder(&self) -> Option<(u8, u8)> { None }
    /// Lines for the end-of-run report.
    fn report(&self) -> String { String::new() }
    /// Opt-in software drive after GPIO/IO_MUX writes and board attachment (including reset).
    /// Unlike raw latch changes, this observes route, mux and enable-only transitions.
    /// `uses_gpio_waveform` enables this callback as well as instruction-sized scheduling.
    /// Peripheral-generated waveforms remain on their existing callbacks.
    fn gpio_waveform_at(&mut self, _cycle: VirtualCycle, _routes: crate::pins::PinRoutes<'_>) {}
    /// Lazy physical clock query; called by the capture adapter, never polled per tick.
    /// The callback returns routed PWM frequency and duty (0..=65535) at a GPIO.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn camera_frame_with_clock(&mut self, _clock: &dyn Fn(u8) -> Option<(f64, u32)>) -> Option<(u32, u32, std::sync::Arc<Vec<u8>>)> { self.camera_frame() }
    /// Advance scheduled inputs, querying a physical clock only on boards that need it.
    /// This replaces the existing advance call, not an additional producer poll.
    fn advance_inputs_with_clock(&mut self, cycle: VirtualCycle, _clock: &dyn Fn(u8) -> Option<(f64, u32)>) { self.advance_to(cycle); }
    /// Parallel camera wiring: D0..D7, PCLK, HREF, VSYNC. None on camera-free boards.
    fn camera_dvp_pins(&self) -> Option<[u8; 11]> { None }
    /// Most recent unclaimed scheduled camera falling edge, never a forced-low edge.
    /// Claiming prevents restart from replaying the same physical frame.
    fn camera_frame_start(&mut self, _claim: bool) -> Option<VirtualCycle> { None }
    /// Physical route changes invalidate the fresh-frame opportunity.
    fn invalidate_camera_frame_start(&mut self) {}
    /// Give the board's camera already-encoded baseline JPEG, delivered verbatim while the
    /// sensor outputs JPEG. Refusal (malformed, wrong size) keeps the previous input.
    fn set_camera_jpeg(&mut self, _jpeg: crate::picture::Jpeg) -> Result<(), crate::picture::JpegError> { Err(crate::picture::JpegError::Unsupported) }
    /// Whether `camera_frame_with_clock` currently returns one whole JPEG file (its length
    /// is the file's) rather than `w`x`h` raw pixels. Queried only by capture adapters.
    fn camera_frame_is_jpeg(&self) -> bool { false }
    /// The guest is coming out of a chip reset with `cause` (the reset-reason code the ROM reports;
    /// a wake from deep sleep is one too), called by every chip's reboot path before
    /// `attach_board_devices` reconnects the board. `cycle` is the board's clock, as in its other
    /// callbacks (emulated ns on the S31). The board itself persists across the reset, as a modem
    /// with its own supply does. Not called at power-on.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn guest_reset(&mut self, _cycle: VirtualCycle, _cause: u32) {}
    /// A battery, USB power or power key change at `cycle`, for boards with a power management
    /// chip that reports them. Returns false if the board has no such input.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn power_input(&mut self, _cycle: VirtualCycle, _input: PowerInput) -> bool { false }
    /// The display state of the panel `display()` shows, for the page: (display on, asleep, the
    /// `0x51` brightness value). Boards whose panel is a CO5300 have it; others return None.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn display_state(&self) -> Option<(bool, bool, u8)> { None }
    /// Pins on which the board follows an RMT transmitter's level, not only its frames (bit n = GPIO n).
    /// `attach_board_devices` caches it. Only the C6 uses it.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn rmt_level_pins(&self) -> u64 { 0 }
    /// An RMT transmitter puts `level` on one of `rmt_level_pins` at `cycle`. Calls come in order of time
    /// for each pin, up to one round late, and before the bus takes the board's edges of that round.
    /// Appended to preserve the existing board vtable's hot-call offsets.
    fn rmt_level_at(&mut self, _cycle: VirtualCycle, _pin: u8, _level: bool) {}
}

pub type Board = Box<dyn BoardModel>;

/// A bare module: nothing on the pins, console only.
pub struct NoBoard;
impl BoardModel for NoBoard {
    fn name(&self) -> &'static str { "none" }
    fn uses_gpio_edges(&self) -> bool { false }
}

/// One device the user wired onto a bare board. Each variant carries only what its bus really
/// needs: an I2C part takes a bus and a 7-bit address, an addressable LED strip a data pin and a
/// count, a bit-banged panel its SPI and D/C pins, a QSPI panel a host and its geometry. Addresses
/// belong to I2C alone — the other buses are not forced into that shape.
///
/// Parsed from `--device SPEC`, where the trailing field is always the model:
/// `BUS:ADDR:MODEL` (I2C, addr `0x76` or decimal `118`), `PIN:LEDS:ws2812`,
/// `SCLK:MOSI:CS:DC:st7735`, `HOST:WIDTH:HEIGHT:XOFF:co5300`, `SCLK:CS:SO:max6675`,
/// `PIN:CELSIUS:ds18b20`, `WR:RS:CS:D0:..:D7:ili9341`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceSpec {
    I2c { bus: u8, addr: u8, model: String },
    Ws2812 { pin: u8, leds: usize },
    /// A 160×80 ST7735 module (132×162 of GRAM, of which the glass shows 160×80) behind
    /// bit-banged SPI — the same panel atech14 carries.
    St7735 { sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// A 240×320 ILI9341 panel on SPI (the common 2.4" module).
    Ili9341 { sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// An ST7789 on SPI: 240×320 of RAM behind a glass of `glass` (x, y, width, height) in it.
    St7789 { sclk: u8, mosi: u8, cs: u8, dc: u8, glass: (usize, usize, usize, usize) },
    /// A 320×480 ILI9486 panel on SPI.
    Ili9486 { sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// A 320×480 ILI9488 panel on SPI.
    Ili9488 { sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// A round GC9D01 (160×160, GC9D01N DataSheet V1.1) or GC9A01 (240×240, GC9A01 Datasheet V1.0) panel on SPI,
    /// `size` pixels a side. Two may share SCLK, MOSI and D/C, each on its own CS: a pair of eyes.
    Gc9 { size: u8, sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// A 176×220 ILI9225 module on SPI (the 2.2" one TFT_22_ILI9225 drives); RS is its D/C.
    Ili9225 { sclk: u8, mosi: u8, cs: u8, rs: u8 },
    /// A 360×360 GC9B72 round panel on SPI.
    Gc9b72 { sclk: u8, mosi: u8, cs: u8, dc: u8 },
    /// A 128×64 monochrome NT7534 LCD on SPI; RS high selects command or data.
    Nt7534 { sclk: u8, mosi: u8, cs: u8, rs: u8 },
    /// A 128×64 ST7920 module in serial mode: SCLK, SID (MOSI) and an active-high CS, no D/C.
    St7920 { sclk: u8, mosi: u8, cs: u8 },
    /// An SSD1351 colour OLED on SPI, 128 pixels wide and `height` (128 or 96) high.
    Ssd1351 { sclk: u8, mosi: u8, cs: u8, dc: u8, height: usize },
    /// An SSD1677 with the 800×480 GDEQ0426T82 e-paper glass; the panel drives BUSY.
    Ssd1677 { sclk: u8, mosi: u8, cs: u8, dc: u8, rst: u8, busy: u8 },
    Co5300 { host: u8, width: usize, height: usize, x_offset: u16 },
    /// An ILI9341, ILI9486 or ILI9488 on an 8-bit 8080 bus of GPIOs: `WR:RS:CS:D0:..:D7:MODEL`.
    Dcs8080 { wr: u8, rs: u8, cs: u8, data: [u8; 8], model: &'static str },
    /// A read-only device on GPIOs: the guest toggles SCLK and CS and reads SO, which the device
    /// drives (the MAX6675).
    ShiftOut { sclk: u8, cs: u8, so: u8, model: String },
    /// A DS18B20 on a 1-Wire pin with its pull-up, at `temperature` sixteenths of a degree Celsius.
    Ds18b20 { pin: u8, temperature: i16 },
}

impl DeviceSpec {
    pub fn parse(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.split(':').map(str::trim).collect();
        let kind = parts.last().copied().unwrap_or("").to_ascii_lowercase();
        let fields = &parts[..parts.len().saturating_sub(1)];
        let numbers = |need: usize| -> Result<Vec<u32>, String> {
            if fields.len() != need {
                return Err(format!("--device: {kind} needs {need} fields before it, got {s:?}"));
            }
            fields.iter().map(|v| v.parse::<u32>()
                .map_err(|_| format!("--device: {v:?} is not a number in {s:?}"))).collect()
        };
        let byte = |v: u32, what: &str| -> Result<u8, String> {
            u8::try_from(v).map_err(|_| format!("--device: {what} {v} outside 0..255"))
        };
        match kind.as_str() {
            "tmp102" | "si5351" | "max30205" | "adxl345" | "ina226" | "amg8833" | "ms5611" | "ms5837" | "max30100" | "bmp180" | "bmp280" | "bmp388" | "bmp390" | "bmi160" | "bma400" | "bmi270" | "bmm150" | "qmc5883l" | "qmc5883p" | "lis2mdl" | "lsm303dlhc-accel" | "lsm303dlhc-mag" | "ft5x06" | "aht10" | "aht20" | "aht21" | "lsm6ds3" | "mpu6500" | "mpu6886" | "mpu9250" | "lis3dh" | "lis2dw12" | "sh1106" | "tcs34725" | "htu21d" | "sht21" | "si7021" | "max30102" | "vl6180x" | "cardkb2" | "pn532" | "serlcd" | "pcf8523" | "pcf8574" | "pcf8574a" | "mcp23008" | "mcp23017" | "drv2605l" | "rda5807m" => {
                if fields.len() != 2 {
                    return Err(format!("--device: I2C needs BUS:ADDR:{kind}, got {s:?}"));
                }
                let bus = fields[0].parse::<u32>()
                    .map_err(|_| format!("--device: bus {:?} is not a number in {s:?}", fields[0]))?;
                // The S3 has two I2C controllers; a third index would index past the bus table.
                if bus > 1 {
                    return Err(format!("--device: bus {bus} outside 0..1 in {s:?}"));
                }
                let a = fields[1];
                let addr = if let Some(hex) = a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")) {
                    u8::from_str_radix(hex, 16).ok()
                } else {
                    a.parse::<u32>().ok().and_then(|d| u8::try_from(d).ok())
                }.ok_or_else(|| format!("--device: bad I2C address {a:?} (0x08..0x77)"))?;
                // 0x00-0x07 and 0x78-0x7f are the reserved 7-bit addresses; no part sits there.
                if !(0x08..=0x77).contains(&addr) {
                    return Err(format!("--device: I2C address {a:?} outside the usable 7-bit range 0x08..0x77"));
                }
                if kind == "rda5807m" && addr != 0x10 && addr != 0x11 {
                    return Err("--device: rda5807m requires address 0x10 or 0x11".into());
                }
                Ok(DeviceSpec::I2c { bus: byte(bus, "bus")?, addr, model: kind })
            }
            "st7920" => {
                // Three GPIOs: CS is active high, so the board follows it from the pin itself, for
                // software SPI and for a GP-SPI host on SCLK and MOSI alike.
                let n = numbers(3)?;
                if n.iter().any(|&p| p > 48) { return Err(format!("--device: {kind} takes three GPIOs 0..48, got {s:?}")); }
                if n[0] == n[1] || n[0] == n[2] || n[1] == n[2] { return Err(format!("--device: {kind} needs three different pins, got {s:?}")); }
                Ok(DeviceSpec::St7920 { sclk: n[0] as u8, mosi: n[1] as u8, cs: n[2] as u8 })
            }
            "ssd1677" => {
                let n = numbers(6)?;
                if n.iter().any(|&p| p > 48) { return Err(format!("--device: {kind} takes six GPIOs 0..48, got {s:?}")); }
                if (1..n.len()).any(|i| n[..i].contains(&n[i])) { return Err(format!("--device: {kind} needs six different pins, got {s:?}")); }
                Ok(DeviceSpec::Ssd1677 { sclk: n[0] as u8, mosi: n[1] as u8, cs: n[2] as u8, dc: n[3] as u8, rst: n[4] as u8, busy: n[5] as u8 })
            }
            "ws2812" | "sk6812" | "neopixel" => {
                let n = numbers(2)?;
                if n[1] == 0 || n[1] > 2048 {
                    return Err(format!("--device: led count {} outside 1..2048", n[1]));
                }
                Ok(DeviceSpec::Ws2812 { pin: byte(n[0], "pin")?, leds: n[1] as usize })
            }
            "st7735" | "dcs-panel" | "lcd" | "ili9341" | "ili9486" | "ili9488" | "gc9d01" | "gc9a01" | "nt7534" | "st7565" => {
                if fields.len() == 11 { return Self::parse_8080(&kind, fields, s); }
                let n = numbers(4)?;
                let (sclk, mosi, cs, fourth) =
                    (byte(n[0], "sclk")?, byte(n[1], "mosi")?, byte(n[2], "cs")?, byte(n[3], "dc/rs")?);
                Ok(match kind.as_str() {
                    "ili9341" => DeviceSpec::Ili9341 { sclk, mosi, cs, dc: fourth },
                    "ili9486" => DeviceSpec::Ili9486 { sclk, mosi, cs, dc: fourth },
                    "ili9488" => DeviceSpec::Ili9488 { sclk, mosi, cs, dc: fourth },
                    "gc9d01" => DeviceSpec::Gc9 { size: 160, sclk, mosi, cs, dc: fourth },
                    "gc9a01" => DeviceSpec::Gc9 { size: 240, sclk, mosi, cs, dc: fourth },
                    "nt7534" | "st7565" => DeviceSpec::Nt7534 { sclk, mosi, cs, rs: fourth },
                    _ => DeviceSpec::St7735 { sclk, mosi, cs, dc: fourth },
                })
            }
            "ili9225" | "gc9b72" => {
                let n = numbers(4)?;
                let (sclk, mosi, cs, fourth) = (byte(n[0], "sclk")?, byte(n[1], "mosi")?, byte(n[2], "cs")?, byte(n[3], "dc/rs")?);
                Ok(if kind == "ili9225" { DeviceSpec::Ili9225 { sclk, mosi, cs, rs: fourth } } else { DeviceSpec::Gc9b72 { sclk, mosi, cs, dc: fourth } })
            }
            "st7789" | "st7789-240x240" | "st7789-170x320" | "st7789-135x240" => {
                let n = numbers(4)?;
                // Where the glass sits in the RAM with MADCTL 0: Adafruit_ST7789 1.11.0 `init()` and `setRotation(2)`
                // (_colstart2 52 and _rowstart2 40 on the 135×240, 35 on the 170×320, 0 on the 240×240).
                let glass = match kind.as_str() { "st7789-240x240" => (0, 0, 240, 240), "st7789-170x320" => (35, 0, 170, 320),
                    "st7789-135x240" => (52, 40, 135, 240), _ => (0, 0, 240, 320) };
                Ok(DeviceSpec::St7789 { sclk: byte(n[0], "sclk")?, mosi: byte(n[1], "mosi")?, cs: byte(n[2], "cs")?, dc: byte(n[3], "dc")?, glass })
            }
            "ssd1351" | "ssd1351-128x96" => {
                let n = numbers(4)?;
                let height = if kind == "ssd1351" { 128 } else { 96 };
                Ok(DeviceSpec::Ssd1351 { sclk: byte(n[0], "sclk")?, mosi: byte(n[1], "mosi")?, cs: byte(n[2], "cs")?, dc: byte(n[3], "dc")?, height })
            }
            "co5300" => {
                let n = numbers(4)?;
                if n[1] == 0 || n[1] > 1024 || n[2] == 0 || n[2] > 1024 {
                    return Err(format!("--device: panel {}x{} outside 1..1024", n[1], n[2]));
                }
                let x_offset = u16::try_from(n[3]).map_err(|_| format!("--device: x offset {} too large", n[3]))?;
                Ok(DeviceSpec::Co5300 { host: byte(n[0], "host")?, width: n[1] as usize, height: n[2] as usize, x_offset })
            }
            "max6675" => {
                let n = numbers(3)?;
                let (sclk, cs, so) = (byte(n[0], "sclk")?, byte(n[1], "cs")?, byte(n[2], "so")?);
                if sclk == cs || sclk == so || cs == so { return Err(format!("--device: {kind} needs three different pins, got {s:?}")); }
                Ok(DeviceSpec::ShiftOut { sclk, cs, so, model: kind })
            }
            "ds18b20" => {
                let (pin, celsius) = match fields {
                    [pin] => (pin, "25"),
                    [pin, celsius] => (pin, *celsius),
                    _ => return Err(format!("--device: {kind} takes PIN:{kind} or PIN:CELSIUS:{kind}, got {s:?}")),
                };
                let pin = pin.parse().ok().filter(|&p| p <= 48).ok_or_else(|| format!("--device: {pin:?} is not a GPIO 0..48 in {s:?}"))?;
                let celsius = celsius.parse::<f64>().ok().filter(|c| (-55.0..=125.0).contains(c))
                    .ok_or_else(|| format!("--device: {celsius:?} is not a temperature from -55 to 125 in {s:?}"))?;
                Ok(DeviceSpec::Ds18b20 { pin, temperature: (celsius * 16.0).round() as i16 })
            }
            _ => Err(format!("--device: unknown model {kind:?} (tmp102, max30205, adxl345, ina226, amg8833, ms5611, ms5837, max30100, bmp180, bmp280, bmp388, bmp390, bma400, bmi160, bmi270, bmm150, qmc5883l, qmc5883p, lis2mdl, lsm303dlhc-accel, lsm303dlhc-mag, ft5x06, aht10, aht20, aht21, lsm6ds3, mpu6500, mpu6886, mpu9250, lis3dh, lis2dw12, sh1106, tcs34725, htu21d, sht21, si7021, max30102, vl6180x, cardkb2, pn532, serlcd, pcf8523, pcf8574, pcf8574a, mcp23008, mcp23017, drv2605l, rda5807m, si5351, ws2812, st7735, st7789, st7789-240x240, st7789-170x320, st7789-135x240, ili9341, ili9486, ili9488, ili9225, gc9b72, gc9d01, gc9a01, nt7534, ssd1351, ssd1351-128x96, st7920, ssd1677, co5300, max6675, ds18b20)")),
        }
    }

    /// `WR:RS:CS:D0:D1:D2:D3:D4:D5:D6:D7:MODEL`: each data line names its own GPIO, since a
    /// shield's are rarely contiguous. Eleven distinct S3 GPIOs (0..48).
    fn parse_8080(kind: &str, fields: &[&str], s: &str) -> Result<Self, String> {
        let model = match kind { "ili9341" => "ili9341", "ili9486" => "ili9486", "ili9488" => "ili9488",
            _ => return Err(format!("--device: an 8080 bus takes ili9341, ili9486 or ili9488, got {s:?}")) };
        let mut pins = [0u8; 11];
        for (pin, v) in pins.iter_mut().zip(fields) {
            *pin = v.parse::<u8>().ok().filter(|&p| p <= 48).ok_or_else(|| format!("--device: {v:?} is not a GPIO 0..48 in {s:?}"))?;
        }
        if let Some(p) = pins.iter().enumerate().find_map(|(i, p)| pins[..i].contains(p).then_some(p)) {
            return Err(format!("--device: GPIO {p} is wired twice in {s:?}"));
        }
        let mut data = [0; 8]; data.copy_from_slice(&pins[3..]);
        Ok(DeviceSpec::Dcs8080 { wr: pins[0], rs: pins[1], cs: pins[2], data, model })
    }
}

/// Reject specs that would make the board ambiguous: two I2C parts on one address, or a second
/// panel of a kind the board has one slot for. Without this the later spec silently replaced the
/// earlier device or shared its framebuffer.
pub fn validate_specs(specs: &[DeviceSpec]) -> Result<(), String> {
    let mut addrs: Vec<(u8, u8)> = Vec::new();
    let mut panels: Vec<&'static str> = Vec::new();
    let mut selects: Vec<u8> = Vec::new();
    let mut round_cs: Vec<u8> = Vec::new();
    let mut one_wire: Vec<u8> = Vec::new();
    for spec in specs {
        let panel = match spec {
            // the one kind the board has two slots for; CS is what tells the two apart
            DeviceSpec::Gc9 { cs, .. } => {
                if round_cs.contains(cs) { return Err(format!("--device: two gc9d01/gc9a01 panels on CS pin {cs}")); }
                round_cs.push(*cs);
                match round_cs.len() {
                    1 => Some("a TFT panel (st7735/st7789/ili9341/ili9486/ili9488/ili9225/gc9b72/gc9d01/gc9a01)"),
                    2 => None,
                    _ => return Err("--device: this board already carries two gc9d01/gc9a01 panels".into()),
                }
            }
            DeviceSpec::St7735 { .. } | DeviceSpec::Ili9341 { .. } | DeviceSpec::Ili9486 { .. } | DeviceSpec::Ili9488 { .. } | DeviceSpec::Ili9225 { .. } | DeviceSpec::Gc9b72 { .. }
            | DeviceSpec::St7789 { .. } | DeviceSpec::Dcs8080 { .. } => Some("a TFT panel (st7735/st7789/ili9341/ili9486/ili9488/ili9225/gc9b72/gc9d01/gc9a01)"),
            DeviceSpec::Nt7534 { .. } => Some("an nt7534 panel"),
            DeviceSpec::St7920 { .. } => Some("an st7920 panel"),
            DeviceSpec::Ssd1351 { .. } => Some("an ssd1351 panel"),
            DeviceSpec::Ssd1677 { .. } => Some("an ssd1677 panel"),
            DeviceSpec::Co5300 { .. } => Some("a co5300 panel"),
            DeviceSpec::Ws2812 { .. } => None,
            // Several may share SCLK and SO, as on a breadboard; CS is what tells them apart.
            DeviceSpec::ShiftOut { cs, .. } => {
                if selects.contains(cs) { return Err(format!("--device: another device already uses pin {cs} as its CS")); }
                selects.push(*cs);
                None
            }
            DeviceSpec::Ds18b20 { pin, .. } => {
                if one_wire.contains(pin) { return Err(format!("--device: another ds18b20 already uses pin {pin}")); }
                one_wire.push(*pin);
                None
            }
            DeviceSpec::I2c { bus, addr, model } => {
                if addrs.contains(&(*bus, *addr)) {
                    return Err(format!("--device: another device already answers on bus {bus} at address {addr:#04x}"));
                }
                addrs.push((*bus, *addr));
                if model == "rda5807m" {
                    let other = if *addr == 0x10 { 0x11 } else { 0x10 };
                    if addrs.contains(&(*bus, other)) { return Err(format!("--device: another device already answers on bus {bus} at address {other:#04x}")); }
                    addrs.push((*bus, other));
                }
                if model == "mpu9250" {
                    if addrs.contains(&(*bus, 0x0c)) { return Err(format!("--device: MPU-9250 magnetometer conflicts on bus {bus} at address 0x0c")); }
                    addrs.push((*bus, 0x0c));
                }
                if model == "sh1106" { Some("an sh1106 panel") } else { None }
            }
        };
        if let Some(label) = panel {
            if panels.contains(&label) {
                return Err(format!("--device: this board already carries {label}"));
            }
            panels.push(label);
        }
    }
    Ok(())
}

/// A user-defined bare board: only the SoC, with the devices listed in `specs` wired on their real
/// buses. Created by the CLI for `--board custom --device ...`. No preset peripherals are attached.
pub struct ConfigurableBoard {
    specs: Vec<DeviceSpec>,
    motion: std::sync::Arc<crate::devices::imu_motion::ImuMotion>,
    pn532_tags: std::collections::HashMap<(u8, u8), crate::devices::pn532::SharedTag>,
    /// A DCS panel on SPI, with its D/C line kept out of the SPI model.
    tft: Option<crate::devices::DcsPanel>,
    /// The ILI9225's own index/data registers, when that is the panel: they take the TFT bytes
    /// in place of the DCS decoder and write the same GRAM.
    ili9225: Option<crate::devices::ili9225::Ili9225>,
    /// What that panel is, for the page's caption: ST7735 and ILI9341 share the pixel path.
    tft_label: &'static str,
    /// The glass shows the RAM's columns reversed: the 2.4"/2.8" ILI9341 modules, where
    /// Adafruit_ILI9341 1.6.2's and TFT_eSPI's rotation 0, MADCTL 0x48 (MX | BGR), is upright,
    /// and the 8080 ILI9341/ILI9486/ILI9488 shields, for TFT_eSPI's same rotation 0.
    tft_columns_reversed: bool,
    /// The part of the RAM the glass covers (x, y, width, height), on a module smaller than its controller's RAM.
    tft_window: Option<(usize, usize, usize, usize)>,
    bitbang: Option<crate::devices::SpiBitBang>,
    dc_pin: Option<u8>,
    /// The second of a pair of round panels, on its own CS.
    second: Option<SecondTft>,
    /// The `tft` panel's 8080 bus, when it is wired that way rather than on SPI.
    i8080: Option<crate::devices::I8080Bus>,
    /// A QSPI panel driven by a GP-SPI host.
    panel: Option<crate::devices::co5300::Co5300>,
    panel_host: Option<u8>,
    /// A 128×64 monochrome LCD on I2C; the RAM is shared so `display()` can publish it.
    sh1106: Option<MonoRam>,
    serlcd: Vec<(u8, u8, std::sync::Arc<std::sync::Mutex<crate::devices::serlcd::SerLcd>>)>,
    /// Si5351 clock generators by bus and address, for the report.
    si5351: Vec<(u8, u8, crate::devices::si5351::Si5351Shared)>,
    /// The same monochrome panel behind SPI (NT7534): its RAM, driver, bus and RS pin.
    nt7534: Option<MonoRam>,
    nt7534_driver: Option<crate::devices::Nt7534>,
    nt7534_spi: Option<crate::devices::SpiBitBang>,
    nt7534_rs: Option<u8>,
    /// A 128×64 ST7920 in serial mode, decoding its own wires (active-high CS, no D/C).
    st7920: Option<crate::devices::st7920::St7920>,
    /// An SSD1351 colour OLED: the controller, its SPI wires and its D/C pin.
    ssd1351: Option<(crate::devices::Ssd1351, crate::devices::SpiBitBang, u8)>,
    /// An SSD1677 e-paper, with its wires.
    ssd1677: Option<Ssd1677Module>,
    /// Addressable LED strips, each on the data pin its RMT channel drives.
    strips: Vec<(u8, crate::devices::Ws2812Chain)>,
    /// The fingers an FT5x06 reports, placed by `touch` and `touch_contact`. Kept here so they reach the controller
    /// `i2c_devices` builds after every reset; None without an FT5x06.
    ft5x06: Option<crate::devices::Ft5x06Points>,
    gpio_events: u64,
    /// GP-SPI master transactions, recorded for `--buslog` (host, bytes). Capped.
    spi_tx_log: Vec<(u8, Vec<u8>)>,
    /// Ticks per second of a guest cycle, so the scripted motion is sampled in guest time.
    clock_hz: u64,
    /// Whether `--buslog` asked for the decoded bus activity. Off means nothing is recorded and
    /// nothing is printed, which is what keeps a plain run's memory and stderr flat.
    buslog: bool,
    /// Read-only devices on GPIOs (SCLK, CS, SO), and the MAX6675s among them by CS pin.
    shift_outs: Vec<crate::devices::shift_out::ShiftOut>,
    max6675: Vec<(u8, crate::devices::max6675::Max6675Shared)>,
    /// The edges that devices drive onto input pins since the bus last drained them, and the pins they let go.
    edges: Vec<BoardEdge>,
    released: Vec<u8>,
    ds18b20: Vec<OneWire>,
    /// The bus cycle of the GPIO write being decoded, for the edges it causes.
    cycle: VirtualCycle,
}

/// Monochrome panel RAM shared between a device (which writes it) and the board (which shows it).
pub type MonoRam = std::sync::Arc<std::sync::Mutex<crate::devices::MonoPanel>>;

/// A DS18B20 and its pin. After an RMT transmitter drives the pin (`rmt`), the board ignores the GPIO
/// latch on it until the chip resets.
struct OneWire { pin: u8, slave: crate::devices::ds18b20::Ds18b20, rmt: bool }

struct SecondTft { tft: crate::devices::DcsPanel, label: &'static str, spi: crate::devices::SpiBitBang, dc: u8 }

/// A display a bare board can show, in the order the page lays the panels out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelSlot { Co5300, Tft, SecondTft, Ssd1351, Nt7534, Sh1106, St7920, Ssd1677 }

/// An SSD1677 on its six wires. BUSY is the one it drives: `level` is what the guest last saw.
struct Ssd1677Module { chip: crate::devices::Ssd1677, spi: crate::devices::SpiBitBang, dc: u8, rst: u8, busy: u8, level: bool }

impl Ssd1677Module {
    /// Queues BUSY's edge if it changed.
    fn publish(&mut self, cycle: VirtualCycle, edges: &mut Vec<BoardEdge>) {
        if self.chip.busy() == self.level { return; }
        self.level = !self.level;
        edges.push(BoardEdge { cycle, pin: self.busy, level: self.level });
    }
    /// Finishes a sequence that is due by `cycle`, with BUSY's edge at its own cycle.
    fn advance_to(&mut self, cycle: VirtualCycle, edges: &mut Vec<BoardEdge>) {
        let due = self.chip.next_deadline().map_or(cycle, |at| at.min(cycle));
        self.chip.advance_to(cycle);
        self.publish(due, edges);
    }
}

fn mono_ram(panel: crate::devices::MonoPanel) -> MonoRam {
    std::sync::Arc::new(std::sync::Mutex::new(panel))
}

fn mono_lock(ram: &MonoRam) -> std::sync::MutexGuard<'_, crate::devices::MonoPanel> {
    ram.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What a monochrome panel's glass shows, in the RGB565 shape `display()` promises.
fn mono_display(ram: &MonoRam) -> (u32, u32, Vec<u16>, u64) {
    let panel = mono_lock(ram);
    let (w, h, pixels) = panel.visible();
    (w, h, pixels, panel.pixels_written + panel.state_changes)
}

impl ConfigurableBoard {
    /// How many GP-SPI transactions the board holds for `--buslog`. Zero unless the flag asked
    /// for them: printing nothing while still recording every pixel write is the memory leak this
    /// exposes, and the report alone cannot tell the two apart.
    pub fn recorded_transactions(&self) -> usize { self.spi_tx_log.len() }

    /// Shared card for a PN532 at this bus/address; persists across chip resets.
    pub fn pn532_tag(&self, bus: u8, addr: u8) -> Option<crate::devices::pn532::SharedTag> { self.pn532_tags.get(&(bus, addr)).cloned() }

    /// Whether a spec carries a part that samples the shared motion script. Used to keep the
    /// guest clock running on a board with no panels, since that is what `--imu-motion` rides on.
    pub fn has_motion_sensor(&self) -> bool {
        self.specs.iter().any(|s| matches!(s, DeviceSpec::I2c { model, .. }
            if model == "adxl345" || model == "bmi160" || model == "bma400" || model == "ina226" || model == "amg8833" || model == "max30102" || model == "bmi270" || model == "bmm150" || model == "lsm303dlhc-accel" || model == "lsm303dlhc-mag" || model == "lis2mdl" || model == "qmc5883l" || model == "qmc5883p" || model == "lsm6ds3" || model == "mpu6500" || model == "mpu6886" || model == "mpu9250" || model == "lis3dh" || model == "lis2dw12" || model == "aht10" || model == "aht20" || model == "aht21" || model == "max30100"))
    }

    /// Keep the bit-banged panels' decoded transactions for `--buslog`. Off by default: a guest
    /// renders megabytes of pixels through these buses, and without the flag nothing reads them.
    pub fn record_buslog(&mut self) {
        self.buslog = true;
        if let Some(spi) = self.bitbang.as_mut() { spi.record(true); }
        if let Some(second) = self.second.as_mut() { second.spi.record(true); }
        if let Some(spi) = self.nt7534_spi.as_mut() { spi.record(true); }
        if let Some((_, spi, _)) = self.ssd1351.as_mut() { spi.record(true); }
        if let Some(panel) = self.ssd1677.as_mut() { panel.spi.record(true); }
    }

    /// `clock_hz` is the guest's CPU rate: the scripted motion is sampled at `cycle / clock_hz`
    /// seconds, so a sensor on this board moves on guest time like a preset board's does.
    pub fn new(specs: Vec<DeviceSpec>, clock_hz: u64) -> Self {
        let mut board = ConfigurableBoard {
            ili9225: None,
            specs, motion: std::sync::Arc::new(crate::devices::imu_motion::ImuMotion::default()), pn532_tags: Default::default(),
            tft: None, tft_label: "ST7735 (SPI)", tft_columns_reversed: false, tft_window: None, bitbang: None, dc_pin: None, second: None, panel: None, panel_host: None,
            sh1106: None, serlcd: Vec::new(), si5351: Vec::new(), nt7534: None, nt7534_driver: None, nt7534_spi: None, nt7534_rs: None,
            st7920: None, ssd1351: None, ssd1677: None,
            strips: Vec::new(), ft5x06: None, gpio_events: 0, spi_tx_log: Vec::new(), clock_hz, buslog: false,
            i8080: None,
            shift_outs: Vec::new(), max6675: Vec::new(), edges: Vec::new(), released: Vec::new(), ds18b20: Vec::new(), cycle: 0,
        };
        for spec in board.specs.clone() {
            match spec {
                DeviceSpec::St7735 { sclk, mosi, cs, dc } => {
                    board.tft = Some(crate::devices::DcsPanel::st7735());
                    board.tft_label = "ST7735 160×80 (SPI)";
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::Ili9341 { sclk, mosi, cs, dc } => {
                    // The 2.4" module's RAM is 240×320; the DCS pixel path is identical.
                    board.tft = Some(crate::devices::DcsPanel::new(240, 320));
                    board.tft_label = "ILI9341 240×320 (SPI)";
                    board.tft_columns_reversed = true;
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::St7789 { sclk, mosi, cs, dc, glass } => {
                    board.tft = Some(crate::devices::DcsPanel::st7789());
                    board.tft_label = match glass.2 { 135 => "ST7789 135×240 (SPI)", 170 => "ST7789 170×320 (SPI)",
                        _ if glass.3 == 240 => "ST7789 240×240 (SPI)", _ => "ST7789 240×320 (SPI)" };
                    board.tft_window = Some(glass);
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::Ili9486 { sclk, mosi, cs, dc } => {
                    board.tft = Some(crate::devices::DcsPanel::ili9486());
                    board.tft_label = "ILI9486 320×480 (SPI)";
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::Ili9488 { sclk, mosi, cs, dc } => {
                    board.tft = Some(crate::devices::DcsPanel::ili9488());
                    board.tft_label = "ILI9488 320×480 (SPI)";
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::Gc9 { size, sclk, mosi, cs, dc } => {
                    // RAM the size of the glass; esp_lcd_gc9d01 and esp_lcd_gc9a01 place pixels with the plain DCS commands.
                    let tft = if size == 160 { crate::devices::DcsPanel::new(160, 160) } else { crate::devices::DcsPanel::gc9a01() };
                    let label = if size == 160 { "GC9D01 160×160 (SPI)" } else { "GC9A01 240×240 (SPI)" };
                    let spi = crate::devices::SpiBitBang::new(sclk, mosi, cs);
                    if board.tft.is_some() { board.second = Some(SecondTft { tft, label, spi, dc }); }
                    else { board.tft = Some(tft); board.tft_label = label; board.bitbang = Some(spi); board.dc_pin = Some(dc); }
                }
                DeviceSpec::Ili9225 { sclk, mosi, cs, rs } => {
                    board.tft = Some(crate::devices::ili9225::Ili9225::gram());
                    board.ili9225 = Some(crate::devices::ili9225::Ili9225::new());
                    board.tft_label = "ILI9225 176×220 (SPI)";
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(rs);
                }
                DeviceSpec::Gc9b72 { sclk, mosi, cs, dc } => {
                    // GC9B71 DataSheet V1.1 (the GC9B72 has no public one): 360RGB×360 of frame memory.
                    board.tft = Some(crate::devices::DcsPanel::new(360, 360));
                    board.tft_label = "GC9B72 360×360 (SPI)";
                    board.bitbang = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.dc_pin = Some(dc);
                }
                DeviceSpec::Co5300 { host, width, height, x_offset } => {
                    board.panel = Some(crate::devices::co5300::Co5300::new(width, height, x_offset));
                    board.panel_host = Some(host);
                }
                DeviceSpec::Dcs8080 { wr, rs, cs, data, model } => {
                    let (cols, rows, label) = match model { "ili9341" => (240, 320, "ILI9341 240×320 (8080)"),
                        "ili9486" => (320, 480, "ILI9486 320×480 (8080)"), _ => (320, 480, "ILI9488 320×480 (8080)") };
                    board.tft = Some(crate::devices::DcsPanel::parallel(cols, rows));
                    board.tft_label = label;
                    // TFT_eSPI's rotation 0 is MADCTL 0x48 (MX | BGR) for all three, on SPI and 8080 alike.
                    board.tft_columns_reversed = true;
                    board.i8080 = Some(crate::devices::I8080Bus::new(wr, rs, cs, data));
                }
                DeviceSpec::Nt7534 { sclk, mosi, cs, rs } => {
                    // The NT7534 TG12864R glass starts at GDDRAM column 1, not the SH1106's 2.
                    let ram = mono_ram(crate::devices::MonoPanel::nt7534());
                    board.nt7534_driver = Some(crate::devices::Nt7534::new(ram.clone()));
                    board.nt7534 = Some(ram);
                    board.nt7534_spi = Some(crate::devices::SpiBitBang::new(sclk, mosi, cs));
                    board.nt7534_rs = Some(rs);
                }
                DeviceSpec::St7920 { sclk, mosi, cs } => board.st7920 = Some(crate::devices::st7920::St7920::new(sclk, mosi, cs)),
                DeviceSpec::Ssd1351 { sclk, mosi, cs, dc, height } => {
                    board.ssd1351 = Some((crate::devices::Ssd1351::new(height), crate::devices::SpiBitBang::new(sclk, mosi, cs), dc));
                }
                DeviceSpec::Ssd1677 { sclk, mosi, cs, dc, rst, busy } => {
                    let spi = crate::devices::SpiBitBang::new(sclk, mosi, cs);
                    board.ssd1677 = Some(Ssd1677Module { chip: crate::devices::Ssd1677::new(clock_hz), spi, dc, rst, busy, level: false });
                }
                DeviceSpec::Ws2812 { pin, leds } => {
                    board.strips.push((pin, crate::devices::Ws2812Chain::new(leds)));
                }
                DeviceSpec::I2c { bus, addr, model } => {
                    if model == "serlcd" { board.serlcd.push((bus, addr, std::sync::Arc::new(std::sync::Mutex::new(crate::devices::serlcd::SerLcd::new(Default::default(), addr))))); }
                    if model == "si5351" { board.si5351.push((bus, addr, Default::default())); }
                    if model == "pn532" {
                        board.pn532_tags.insert((bus, addr), std::sync::Arc::new(std::sync::Mutex::new(crate::devices::pn532::Pn532Tag::new(&[0xde, 0xad, 0xbe, 0xef]))));
                    }
                    if model == "sh1106" {
                        board.sh1106 = Some(mono_ram(crate::devices::MonoPanel::new()));
                    }
                    if model == "ft5x06" { board.ft5x06.get_or_insert_with(Default::default); }
                }
                DeviceSpec::ShiftOut { sclk, cs, so, model } => {
                    let device: Box<dyn crate::devices::shift_out::ShiftOutDevice> = match model.as_str() {
                        "max6675" => {
                            let max = crate::devices::max6675::Max6675Shared::default();
                            board.max6675.push((cs, max.clone()));
                            Box::new(max)
                        }
                        other => unreachable!("model {other} validated in DeviceSpec::parse"),
                    };
                    board.shift_outs.push(crate::devices::shift_out::ShiftOut::new(sclk, cs, so, device));
                }
                DeviceSpec::Ds18b20 { pin, temperature } => {
                    board.ds18b20.push(OneWire { pin, slave: crate::devices::ds18b20::Ds18b20::new(pin, temperature, clock_hz), rmt: false });
                }
            }
        }
        board
    }
    pub fn specs(&self) -> &[DeviceSpec] { &self.specs }
    /// The MAX6675 selected by this CS pin, to set its thermocouple temperature or open it.
    pub fn max6675(&self, cs: u8) -> Option<crate::devices::max6675::Max6675Shared> {
        self.max6675.iter().find(|(pin, _)| *pin == cs).map(|(_, max)| max.clone())
    }
    /// Shared display state, selected by its initial bus and address.
    pub fn serlcd(&self, bus: u8, address: u8) -> Option<crate::devices::serlcd::SerLcdShared> {
        self.serlcd.iter().find(|(b, a, _)| *b == bus && *a == address).map(|(_, _, lcd)| lcd.lock().unwrap().state.clone())
    }

    /// The panels wired on, in the order the page lays them out: slot 0 is whatever `display()`
    /// publishes, so a board with one panel keeps the layout it always had.
    fn panel_slots(&self) -> Vec<PanelSlot> {
        let mut slots = Vec::new();
        if self.panel.is_some() { slots.push(PanelSlot::Co5300); }
        if self.tft.is_some() { slots.push(PanelSlot::Tft); }
        if self.second.is_some() { slots.push(PanelSlot::SecondTft); }
        if self.ssd1351.is_some() { slots.push(PanelSlot::Ssd1351); }
        if self.nt7534.is_some() { slots.push(PanelSlot::Nt7534); }
        if self.sh1106.is_some() { slots.push(PanelSlot::Sh1106); }
        if self.st7920.is_some() { slots.push(PanelSlot::St7920); }
        if self.ssd1677.is_some() { slots.push(PanelSlot::Ssd1677); }
        slots
    }

    fn slot_label(&self, slot: PanelSlot) -> &'static str {
        match slot {
            PanelSlot::Co5300 => "CO5300 (QSPI)",
            PanelSlot::Tft => self.tft_label,
            PanelSlot::SecondTft => self.second.as_ref().map_or("custom", |s| s.label),
            PanelSlot::Ssd1351 => "SSD1351 (SPI)",
            PanelSlot::Nt7534 => "NT7534 3.5\" (SPI)",
            PanelSlot::Sh1106 => "SH1106 1.3\" (I2C)",
            PanelSlot::St7920 => "ST7920 128×64 (serial)",
            PanelSlot::Ssd1677 => "SSD1677 800×480 e-paper (SPI)",
        }
    }

    /// What the DCS panel's glass shows: black while the display is off or the controller asleep
    /// (DISPOFF/SLPIN, or on the ILI9225 R07h without D = 11 and GON, R10h STB/DSTB), else its RAM,
    /// with the columns reversed on a module wired that way. MADCTL MX/MY/MV are already in the
    /// RAM: `DcsPanel` applies them as it writes.
    fn tft_glass(&self, t: &crate::devices::DcsPanel) -> Vec<u16> {
        let (x, y, w, h) = self.tft_window.unwrap_or((0, 0, t.cols, t.rows));
        if !t.on || t.sleeping { return vec![0; w * h]; }
        if self.tft_window.is_some() { return t.gram.chunks(t.cols).skip(y).take(h).flat_map(|row| row[x..x + w].iter().copied()).collect(); }
        if !self.tft_columns_reversed { return t.gram.clone(); }
        t.gram.chunks(t.cols).flat_map(|row| row.iter().rev().copied()).collect()
    }

    /// One slot's frame. `full` false gives the geometry and change counter only, so a poll for
    /// "did this panel move" does not copy a framebuffer.
    fn slot_frame(&self, slot: PanelSlot, full: bool) -> Option<(u32, u32, Vec<u16>, u64)> {
        match slot {
            PanelSlot::Co5300 => self.panel.as_ref().map(|p| {
                (p.width() as u32, p.height() as u32, if full { p.visible() } else { Vec::new() }, p.frames + p.state_changes())
            }),
            PanelSlot::Tft | PanelSlot::SecondTft => if slot == PanelSlot::Tft { self.tft.as_ref() } else { self.second.as_ref().map(|s| &s.tft) }.map(|t| {
                let (_, _, w, h) = self.tft_window.unwrap_or((0, 0, t.cols, t.rows));
                (w as u32, h as u32, if full { self.tft_glass(t) } else { Vec::new() }, t.pixels_written + t.state_changes)
            }),
            PanelSlot::Ssd1351 => self.ssd1351.as_ref().map(|(p, ..)| {
                let (w, h) = p.size();
                (w as u32, h as u32, if full { p.visible() } else { Vec::new() }, p.version())
            }),
            PanelSlot::Nt7534 | PanelSlot::Sh1106 => {
                let ram = if slot == PanelSlot::Nt7534 { self.nt7534.as_ref() } else { self.sh1106.as_ref() }?;
                let panel = mono_lock(ram);
                let (w, h) = panel.size();
                let pixels = if full { panel.visible().2 } else { Vec::new() };
                Some((w, h, pixels, panel.pixels_written + panel.state_changes))
            }
            PanelSlot::St7920 => self.st7920.as_ref().map(|lcd| (128, 64, if full { lcd.visible() } else { Vec::new() }, lcd.words_written + lcd.state_changes)),
            PanelSlot::Ssd1677 => self.ssd1677.as_ref().map(|p| {
                let (w, h) = (crate::devices::SSD1677_WIDTH as u32, crate::devices::SSD1677_HEIGHT as u32);
                (w, h, if full { p.chip.visible().to_vec() } else { Vec::new() }, p.chip.refreshes)
            }),
        }
    }
}

impl ConfigurableBoard {
    /// Puts finger `id` down at (x, y), or lifts it: the FT5x06 reports it from its next read, in that touch ID's slot.
    /// A board without an FT5x06, or a contact past the five it reports, changes nothing.
    fn place_finger(&mut self, id: u8, x: u16, y: u16, down: bool) {
        let Some(points) = &self.ft5x06 else { return };
        if let Some(slot) = points.lock().unwrap().get_mut(usize::from(id)) { *slot = down.then_some((x, y)); }
    }
}

impl ConfigurableBoard {
    /// What the 1-Wire slaves do to their pins by `cycle`. Letting go of a line leaves it to its pull-up.
    fn drive_one_wire(&mut self, cycle: VirtualCycle) {
        for wire in &mut self.ds18b20 {
            while let Some((cycle, low)) = wire.slave.take_due(cycle) {
                if low { self.edges.push(BoardEdge { cycle, pin: wire.pin, level: false }); } else { self.released.push(wire.pin); }
            }
        }
    }
}

impl BoardModel for ConfigurableBoard {
    fn name(&self) -> &'static str { "custom" }
    /// Contact 0, from a script's `touch` or the page.
    fn touch(&mut self, x: u16, y: u16, down: bool) { self.place_finger(0, x, y, down); }
    fn touch_contact(&mut self, _cycle: VirtualCycle, id: u8, x: u16, y: u16, down: bool) { self.place_finger(id, x, y, down); }
    /// `--imu-motion N`: 0 holds every sensor still, 1 replays the handling script. A bare board is
    /// always wired with sensors, so the selector is accepted and shared with them.
    fn set_imu_motion(&mut self, mode: u32) -> bool {
        if mode > 1 { return false; }
        self.motion.mode.store(mode, std::sync::atomic::Ordering::Relaxed);
        true
    }
    fn imu_motion(&self) -> u32 { self.motion.mode.load(std::sync::atomic::Ordering::Relaxed) }
    /// The bit-banged panels read pin levels, and the scripted motion rides on the same flag: the
    /// S3 bus calls `advance_to` only when `board_edges` is set, and that is cached from here at
    /// attach. A board whose only sensor sits on I2C therefore still needs it, or `--imu-motion`
    /// never leaves the first frame — the clock stays at 0 for the whole run.
    fn uses_gpio_edges(&self) -> bool {
        self.bitbang.is_some() || self.nt7534_spi.is_some() || self.ssd1351.is_some() || !self.shift_outs.is_empty() || !self.ds18b20.is_empty() || self.has_motion_sensor()
            || self.specs.iter().any(|s| matches!(s, DeviceSpec::I2c { model, .. } if model == "drv2605l"))
            || self.specs.iter().any(|s| matches!(s, DeviceSpec::I2c { model, .. } if model == "pcf8523")) || self.st7920.is_some() || self.ssd1677.is_some()
    }

    fn advance_to(&mut self, cycle: VirtualCycle) {
        self.cycle = cycle;
        // The scripted motion is sampled in guest time. Storing the clock here is what makes an
        // I2C sensor on a bare board move like the same part on a preset board; without it the
        // clock stayed at 0 and mode 1 never left its first frame.
        self.motion.cycle.store(cycle, std::sync::atomic::Ordering::Relaxed);
        if let Some(panel) = self.ssd1677.as_mut() { panel.advance_to(cycle, &mut self.edges); }
        self.drive_one_wire(cycle);
    }
    fn rmt_level_pins(&self) -> u64 { self.ds18b20.iter().fold(0, |pins, wire| pins | 1 << wire.pin) }
    fn rmt_level_at(&mut self, cycle: VirtualCycle, pin: u8, level: bool) {
        for wire in self.ds18b20.iter_mut().filter(|wire| wire.pin == pin) {
            wire.rmt = true;
            wire.slave.master(cycle, !level);
        }
        self.drive_one_wire(cycle);
    }
    /// The next BUSY release of an e-paper panel, or what a 1-Wire slave does next to its line.
    fn next_deadline(&self) -> Option<VirtualCycle> {
        self.ssd1677.as_ref().and_then(|p| p.chip.next_deadline()).into_iter().chain(self.ds18b20.iter().filter_map(|wire| wire.slave.next_event())).min()
    }
    fn input_levels(&self) -> Vec<(u8, bool)> { self.ssd1677.iter().map(|p| (p.busy, p.level)).collect() }

    /// An 8080 panel reads the output and enable words, not the changes (`I8080Bus`). The S3
    /// and the C6 call this after a write that changes one of them. The 1-Wire slaves read them too.
    fn gpio_output_at(&mut self, cycle: VirtualCycle, changes: &[(u8, bool)], enabled: u64, output: u64) {
        self.cycle = cycle;
        if let Some(panel) = self.ssd1677.as_mut() { panel.advance_to(cycle, &mut self.edges); }
        if !changes.is_empty() { self.gpio_changes(changes); }
        if let (Some(bus), Some(tft)) = (self.i8080.as_mut(), self.tft.as_mut()) {
            if let Some((b, rs)) = bus.sample(enabled, output) { tft.dc = rs; tft.byte(b); }
        }
        if !self.ds18b20.is_empty() {
            for wire in self.ds18b20.iter_mut().filter(|wire| !wire.rmt) { wire.slave.master(cycle, (enabled & !output) >> wire.pin & 1 != 0); }
            self.drive_one_wire(cycle);
        }
    }
    /// What a read-only device put on its SO pin, or a DS18B20 on its line: the next GPIO read drains it, with no time passing.
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn released_inputs(&mut self) -> Vec<u8> { std::mem::take(&mut self.released) }
    /// A read-only device whose CS was low lets go of SO: the chip's pins are inputs again. A 1-Wire
    /// line goes back to its pull-up.
    fn guest_reset(&mut self, cycle: VirtualCycle, _cause: u32) {
        for wire in &mut self.ds18b20 {
            wire.rmt = false;
            wire.slave.master(cycle, false);
        }
        for so in &mut self.shift_outs {
            if so.reset() && !self.released.contains(&so.out_pin) { self.released.push(so.out_pin); }
        }
    }

    fn gpio_changes(&mut self, changes: &[(u8, bool)]) {
        if let Some(lcd) = self.st7920.as_mut() { for &(pin, level) in changes { lcd.pin(pin, level); } }
        self.gpio_events += changes.len() as u64;
        for &(pin, level) in changes {
            // The TFT keeps its D/C line out of the SPI model; an ILI9225's registers take its bytes.
            if let (Some(dc), Some(tft), Some(spi)) = (self.dc_pin, self.tft.as_mut(), self.bitbang.as_mut()) {
                if pin == dc { tft.dc = level; } else if let Some(b) = spi.pin(pin, level) {
                    if let Some(regs) = self.ili9225.as_mut() { regs.byte(tft, b) } else { tft.byte(b) }
                }
            }
            if let Some(SecondTft { tft, spi, dc, .. }) = self.second.as_mut() {
                if pin == *dc { tft.dc = level; } else if let Some(b) = spi.pin(pin, level) { tft.byte(b); }
            }
            // The monochrome panel (NT7534) does the same with RS.
            if let (Some(rs), Some(drv), Some(spi)) = (self.nt7534_rs, self.nt7534_driver.as_mut(), self.nt7534_spi.as_mut()) {
                if pin == rs { drv.set_rs(level); } else if let Some(b) = spi.pin(pin, level) { drv.byte(b); }
            }
            if let Some(panel) = self.ssd1677.as_mut() {
                if pin == panel.dc { panel.chip.dc = level; }
                else if pin == panel.rst { panel.chip.reset(level); }
                else if let Some(b) = panel.spi.pin(pin, level) { panel.chip.byte(b); }
                panel.publish(self.cycle, &mut self.edges);
            }
            // A read-only device answers on SO. The bus applies the edges before the releases, so a
            // pin driven again after its release is taken off the release list.
            for so in &mut self.shift_outs {
                match so.pin(pin, level) {
                    Some(crate::devices::shift_out::Drive::Level(out)) => {
                        self.released.retain(|&p| p != so.out_pin);
                        self.edges.push(BoardEdge { cycle: self.cycle, pin: so.out_pin, level: out });
                    }
                    Some(crate::devices::shift_out::Drive::Release) if !self.released.contains(&so.out_pin) => self.released.push(so.out_pin),
                    _ => {}
                }
            }
            if let Some((panel, spi, dc)) = self.ssd1351.as_mut() {
                if pin == *dc { panel.dc = level; } else if let Some(b) = spi.pin(pin, level) { panel.byte(b); }
            }
        }
    }

    fn rmt_frame(&mut self, pin: u8, bits: &[bool]) {
        for (strip_pin, chain) in &mut self.strips {
            if *strip_pin == pin { chain.from_bits(bits); }
        }
    }

    fn spi_tx(&mut self, host: u8, data: &[u8]) {
        // Record for `--buslog`: AI reads these transactions to verify a display's command
        // sequence without a waveform viewer. Cap both count and bytes per transaction, and keep
        // nothing at all unless the flag asked for it.
        if self.buslog && self.spi_tx_log.len() < 256 {
            let take = data.len().min(64);
            self.spi_tx_log.push((host, data[..take].to_vec()));
        }
        if self.panel_host == Some(host) {
            if let Some(panel) = self.panel.as_mut() { panel.transaction(data); }
        }
    }
    fn spi_transfer(&mut self, host: u8, tx: &[u8], rx_len: usize) -> Vec<u8> {
        self.spi_tx(host, tx);
        vec![0xff; rx_len]
    }
    /// A panel wired by `SCLK:MOSI:CS:DC` takes those wires from software or from a GP-SPI host
    /// routed onto them, as on a breadboard: Adafruit's hardware-SPI constructors and TFT_eSPI use
    /// the host. The routes are decoded only when such a panel is wired.
    fn uses_spi_pins(&self) -> bool { self.bitbang.is_some() || self.nt7534_spi.is_some() || self.ssd1351.is_some() || self.st7920.is_some() || self.ssd1677.is_some() }
    /// D/C (RS) is a GPIO: the bus flushes its edges to `gpio_changes` before the transaction, so
    /// the panel already holds the level these bytes are sent with.
    fn spi_transfer_pins(&mut self, host: u8, pins: SpiPins, tx: &[u8], rx_len: usize) -> Vec<u8> {
        let rx = self.spi_transfer(host, tx, rx_len);
        if let (Some(tft), Some(spi)) = (self.tft.as_mut(), self.bitbang.as_ref()) {
            if spi.wired_to(pins) {
                match self.ili9225.as_mut() { Some(regs) => for &b in tx { regs.byte(tft, b) }, None => for &b in tx { tft.byte(b) } }
            }
        }
        if let Some(SecondTft { tft, spi, .. }) = self.second.as_mut() {
            if spi.wired_to(pins) { for &b in tx { tft.byte(b); } }
        }
        if let (Some(drv), Some(spi)) = (self.nt7534_driver.as_mut(), self.nt7534_spi.as_ref()) {
            if spi.wired_to(pins) { for &b in tx { drv.byte(b); } }
        }
        // The ST7920's CS is a GPIO held high, which the board has followed from `gpio_changes`.
        if let Some(lcd) = self.st7920.as_mut() { if lcd.wired_to(pins) { lcd.spi_bytes(tx); } }
        if let Some((panel, spi, _)) = self.ssd1351.as_mut() {
            if spi.wired_to(pins) { for &b in tx { panel.byte(b); } }
        }
        if let Some(panel) = self.ssd1677.as_mut() {
            if panel.spi.wired_to(pins) { for &b in tx { panel.chip.byte(b); } }
            panel.publish(self.cycle, &mut self.edges);
        }
        rx
    }

    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn I2cDevice>)> {
        use crate::devices;
        let mut extras: Vec<(u8, u8, Box<dyn I2cDevice>)> = Vec::new();
        let mut devices: Vec<_> = self.specs.iter().filter_map(|s| match s {
            DeviceSpec::I2c { bus, addr, model } => {
                let dev: Box<dyn I2cDevice> = match model.as_str() {
                    "pcf8574" | "pcf8574a" | "mcp23008" | "mcp23017" => {
                        use devices::gpio_expander::{GpioExpander, GpioExpanderKind};
                        let kind = match model.as_str() {
                            "pcf8574" => GpioExpanderKind::Pcf8574,
                            "pcf8574a" => GpioExpanderKind::Pcf8574a,
                            "mcp23008" => GpioExpanderKind::Mcp23008,
                            _ => GpioExpanderKind::Mcp23017,
                        };
                        Box::new(GpioExpander::new(kind))
                    }
                    "serlcd" => Box::new(devices::serlcd::SerLcdI2c(self.serlcd.iter().find(|(b, a, _)| b == bus && a == addr).unwrap().2.clone())),
                    "si5351" => Box::new(self.si5351.iter().find(|(b, a, _)| b == bus && a == addr).unwrap().2.clone()),
                    "adxl345" => Box::new(devices::adxl345::Adxl345::new(self.motion.clone(), self.clock_hz)),
                    "max30102" => Box::new(devices::max30102::Max30102::new(self.motion.clone(), self.clock_hz)),
                    "cardkb2" => Box::new(devices::CardKb2::new()),
                    "tcs34725" => Box::new(devices::Tcs34725::new()),
                    "pn532" => Box::new(devices::pn532::Pn532::with_tag(self.pn532_tags[&(*bus, *addr)].clone())),
                    "rda5807m" => Box::new(devices::rda5807m::Rda5807m::new()),
                    "drv2605l" => Box::new(devices::drv2605l::Drv2605l::new(self.motion.clone(), self.clock_hz)),
                    "vl6180x" => Box::new(devices::vl6180x::Vl6180x::with_address(*addr)),
                    "pcf8523" => Box::new(devices::pcf8523::Pcf8523::new(self.motion.clone(), self.clock_hz)),
                    "ina226" => Box::new(devices::ina226::Ina226::new(self.motion.clone(), self.clock_hz)),
                    "amg8833" => Box::new(devices::amg8833::Amg8833::new(self.motion.clone(), self.clock_hz)),
                    "ms5611" | "ms5837" => Box::new(devices::ms56xx::Ms56xx::new(model == "ms5837")),
                    "max30100" => Box::new(devices::max30100::Max30100::new(self.motion.clone(), self.clock_hz)),
                    "bmp180" => Box::new(devices::Bmp180::new()),
                    "bmp280" => Box::new(devices::Bmp280::new()),
                    "tmp102" => Box::new(devices::PointerThermometer::tmp102()),
                    "max30205" => Box::new(devices::PointerThermometer::max30205()),
                    "bma400" => Box::new(devices::bma400::Bma400::new(self.motion.clone(), self.clock_hz)),
                    "bmp388" => Box::new(devices::Bmp3::new(devices::Bmp3Variant::Bmp388)),
                    "bmp390" => Box::new(devices::Bmp3::new(devices::Bmp3Variant::Bmp390)),
                    "bmi160" => Box::new(devices::bmi160::Bmi160::new(self.motion.clone(), self.clock_hz)),
                    "bmi270" => Box::new(devices::Bmi270::new(self.motion.clone(), self.clock_hz)),
                    "lis2mdl" => Box::new(devices::lis2mdl::Lis2mdl::with_motion(self.motion.clone(), self.clock_hz)),
                    "bmm150" => Box::new(devices::Bmm150::with_motion(devices::Bmm150Trim::default(), self.motion.clone(), self.clock_hz)),
                    "qmc5883l" => Box::new(devices::qmc5883::Qmc5883::new(devices::qmc5883::Variant::L, self.motion.clone(), self.clock_hz)),
                    "qmc5883p" => Box::new(devices::qmc5883::Qmc5883::new(devices::qmc5883::Variant::P, self.motion.clone(), self.clock_hz)),
                    "ft5x06" => Box::new(devices::Ft5x06::new(self.ft5x06.clone().unwrap_or_default())),
                    "aht10" => Box::new(devices::Aht20::with_variant_motion(devices::AhtVariant::Aht10, self.motion.clone(), self.clock_hz)),
                    "aht20" => Box::new(devices::Aht20::with_motion(self.motion.clone(), self.clock_hz)),
                    "aht21" => Box::new(devices::Aht20::with_motion(self.motion.clone(), self.clock_hz)),
                    "lsm303dlhc-accel" => Box::new(devices::lsm303dlhc::Lsm303dlhc::accel(self.motion.clone(), self.clock_hz)),
                    "lsm303dlhc-mag" => Box::new(devices::lsm303dlhc::Lsm303dlhc::mag(self.motion.clone(), self.clock_hz)),
                    "htu21d" => Box::new(devices::Sht2x::new(devices::Sht2xVariant::Htu21d)),
                    "sht21" => Box::new(devices::Sht2x::new(devices::Sht2xVariant::Sht21)),
                    "si7021" => Box::new(devices::Sht2x::new(devices::Sht2xVariant::Si7021)),
                    "lsm6ds3" => Box::new(devices::Lsm6ds3::with_motion(self.motion.clone(), self.clock_hz)),
                    "mpu6500" => Box::new(devices::mpu6500::Mpu6500::new(devices::mpu6500::MpuVariant::Mpu6500, self.motion.clone(), self.clock_hz)),
                    "mpu6886" => Box::new(devices::mpu6500::Mpu6500::new(devices::mpu6500::MpuVariant::Mpu6886, self.motion.clone(), self.clock_hz)),
                    "mpu9250" => {
                        let bypass = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        extras.push((*bus, devices::ak8963::AK8963_ADDRESS, Box::new(devices::ak8963::Ak8963::new(self.motion.clone(), self.clock_hz, bypass.clone()))));
                        Box::new(devices::mpu6500::Mpu6500::with_bypass(devices::mpu6500::MpuVariant::Mpu9250, self.motion.clone(), self.clock_hz, bypass))
                    }
                    "lis3dh" => Box::new(devices::st_accel::StAccel::with_motion(devices::st_accel::StAccelVariant::Lis3dh, self.motion.clone(), self.clock_hz)),
                    "lis2dw12" => Box::new(devices::st_accel::StAccel::with_motion(devices::st_accel::StAccelVariant::Lis2dw12, self.motion.clone(), self.clock_hz)),
                    "sh1106" => {
                        let ram = self.sh1106.clone().unwrap_or_else(|| mono_ram(crate::devices::MonoPanel::new()));
                        Box::new(devices::Sh1106::new(ram))
                    }
                    other => unreachable!("model {other} validated in DeviceSpec::parse"),
                };
                Some((*bus, *addr, dev))
            }
            _ => None,
        }).collect();
        devices.extend(extras);
        devices
    }

    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> {
        if let Some(panel) = &self.panel {
            Some((panel.width() as u32, panel.height() as u32, panel.visible(), panel.frames + panel.state_changes()))
        } else if self.tft.is_some() {
            self.slot_frame(PanelSlot::Tft, true)
        } else if self.ssd1351.is_some() {
            self.slot_frame(PanelSlot::Ssd1351, true)
        } else if let Some(ram) = &self.nt7534 {
            Some(mono_display(ram))
        } else {
            self.sh1106.as_ref().map(mono_display).or_else(|| self.st7920.as_ref().map(|lcd| (128, 64, lcd.visible(), lcd.words_written + lcd.state_changes)))
                .or_else(|| self.slot_frame(PanelSlot::Ssd1677, true))
        }
    }
    fn display_version(&self) -> u64 {
        // what draws, plus the commands that change the picture without drawing (on/off, sleep…)
        if let Some(panel) = &self.panel {
            panel.frames + panel.state_changes()
        } else if let Some(tft) = &self.tft {
            tft.pixels_written + tft.state_changes
        } else if let Some((panel, ..)) = &self.ssd1351 {
            panel.version()
        } else if let Some(ram) = self.nt7534.as_ref().or(self.sh1106.as_ref()) {
            let panel = mono_lock(ram);
            panel.pixels_written + panel.state_changes
        } else {
            self.st7920.as_ref().map(|lcd| lcd.words_written + lcd.state_changes).or(self.ssd1677.as_ref().map(|p| p.chip.refreshes)).unwrap_or(0)
        }
    }
    fn display_label(&self, i: usize) -> &'static str {
        match self.panel_slots().get(i) {
            Some(slot) => self.slot_label(*slot),
            None => "custom",
        }
    }
    fn extra_displays(&self) -> usize { self.panel_slots().len().saturating_sub(1) }
    fn extra_display(&self, i: usize, since: u64) -> Option<(u32, u32, Vec<u16>, u64)> {
        let slot = *self.panel_slots().get(i + 1)?;
        let (_, _, _, version) = self.slot_frame(slot, false)?;
        if version == since { return None; }
        self.slot_frame(slot, true)
    }
    fn display_frames(&self) -> u64 {
        if let Some(panel) = &self.panel {
            panel.frames
        } else if let Some(tft) = &self.tft {
            tft.frames
        } else if let Some((panel, ..)) = &self.ssd1351 {
            panel.frames
        } else if let Some(ram) = self.nt7534.as_ref().or(self.sh1106.as_ref()) {
            // A whole 128x64 frame is 1024 bytes; pixels_written counts bits, eight per byte.
            mono_lock(ram).pixels_written / 8192
        } else {
            // 512 GDRAM words make one 128x64 frame.
            self.st7920.as_ref().map(|lcd| lcd.words_written / 512).or(self.ssd1677.as_ref().map(|p| p.chip.refreshes)).unwrap_or(0)
        }
    }
    fn display_state(&self) -> Option<(bool, bool, u8)> {
        self.panel.as_ref().map(|p| (p.display_on(), p.sleeping(), p.brightness()))
    }
    fn leds(&self) -> Option<(&[[u8; 3]], u64)> {
        self.strips.first().map(|(_, chain)| (&chain.leds[..], chain.updates))
    }
    fn gpio_events(&self) -> u64 { self.gpio_events }
    fn report(&self) -> String {
        let mut out = String::new();
        // Hex of at most `take` bytes, with the real length when the frame is longer. Building it
        // from every byte is what put a 460 KB line in the report for one full-screen ILI9341 write.
        let hex = |bytes: &[u8], take: usize| -> String {
            let shown = &bytes[..bytes.len().min(take)];
            let mut s = shown.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
            if bytes.len() > take { s.push_str(&format!(" … ({} bytes)", bytes.len())); }
            s
        };
        // Decoded bit-bang SPI transactions — the readable form of the GPIO edges a
        // software-driven panel (ST7735/ILI9341/NT7534) puts on the wire. Neither section is
        // printed unless `--buslog` asked: a plain run must not grow a report per frame.
        if self.buslog && !self.spi_tx_log.is_empty() {
            out.push_str(&format!("[buslog] gpspi: {} master transactions (host, first 64 bytes)\n", self.spi_tx_log.len()));
            for (i, (host, bytes)) in self.spi_tx_log.iter().take(24).enumerate() {
                out.push_str(&format!("[buslog]   #{:<3} host{} {}\n", i + 1, host, hex(bytes, 64)));
            }
            if self.spi_tx_log.len() > 24 { out.push_str(&format!("[buslog]   … {} more\n", self.spi_tx_log.len() - 24)); }
        }
        if self.buslog {
            for (label, spi) in [("dcs", self.bitbang.as_ref()), ("dcs2", self.second.as_ref().map(|s| &s.spi)), ("nt7534", self.nt7534_spi.as_ref()), ("ssd1351", self.ssd1351.as_ref().map(|p| &p.1)), ("ssd1677", self.ssd1677.as_ref().map(|p| &p.spi))] {
                let Some(spi) = spi else { continue };
                let frames = spi.frames();
                if frames.is_empty() { continue; }
                out.push_str(&format!("[buslog] {label}: {} CS transactions (MSB-first)\n", frames.len()));
                for (i, bytes) in frames.iter().take(24).enumerate() {
                    out.push_str(&format!("[buslog]   #{:<3} {}\n", i + 1, hex(bytes, 16)));
                }
                if frames.len() > 24 { out.push_str(&format!("[buslog]   … {} more transactions\n", frames.len() - 24)); }
            }
        }
        for (bus, configured, lcd) in &self.serlcd {
            let lcd = lcd.lock().unwrap(); let s = lcd.state.lock().unwrap();
            let rows = s.cells[..usize::from(s.lines)].iter().map(|row| format!("{:?}", String::from_utf8_lossy(&row[..usize::from(s.width)]))).collect::<Vec<_>>().join(" / ");
            out.push_str(&format!("[emu] serlcd {bus}:{:#04x}: {rows} rgb={:02x}{:02x}{:02x}\n", lcd.address(*configured), s.rgb[0], s.rgb[1], s.rgb[2]));
        }
        for (bus, addr, synth) in &self.si5351 {
            let synth = synth.0.lock().unwrap();
            let clocks = (0..3).map(|c| synth.output_hz(c).map_or(format!("CLK{c} off"), |hz| format!("CLK{c} {hz:.2} Hz"))).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("[emu] si5351 {bus}:{addr:#04x}: {clocks}\n"));
        }
        if let Some(tft) = &self.tft {
            out.push_str(&format!("[emu] tft: {} RAMWR, {} pixels, madctl={:#x}\n", tft.frames, tft.pixels_written, tft.madctl));
        }
        if let Some(SecondTft { tft, .. }) = &self.second {
            out.push_str(&format!("[emu] tft2: {} RAMWR, {} pixels, madctl={:#x}\n", tft.frames, tft.pixels_written, tft.madctl));
        }
        if let Some((p, ..)) = &self.ssd1351 {
            out.push_str(&format!("[emu] ssd1351: {} RAM writes, {} pixels, display {}, remap={:#x}\n", p.frames, p.pixels_written, if p.on() { "on" } else { "off" }, p.remap()));
        }
        if let Some(panel) = &self.panel {
            out.push_str(&format!("[emu] panel: {} frames, {}x{}, display {}, {}, brightness {}\n", panel.frames, panel.width(), panel.height(),
                                  if panel.display_on() { "on" } else { "off" }, if panel.sleeping() { "asleep" } else { "awake" }, panel.brightness()));
        }
        if let Some(ram) = &self.nt7534 {
            let p = mono_lock(ram);
            out.push_str(&format!("[emu] mono nt7534: {} bytes written, on={}, contrast={:#x}\n", p.pixels_written / 8, p.is_on(), p.contrast));
        }
        if let Some(ram) = &self.sh1106 {
            let p = mono_lock(ram);
            out.push_str(&format!("[emu] mono sh1106: {} bytes written, on={}, contrast={:#x}\n", p.pixels_written / 8, p.is_on(), p.contrast));
        }
        if let Some(lcd) = &self.st7920 {
            out.push_str(&format!("[emu] st7920: {} GDRAM words, display {}, graphics {}{}\n", lcd.words_written,
                                  if lcd.display_on() { "on" } else { "off" }, if lcd.graphic_on() { "on" } else { "off" }, if lcd.standby() { ", standby" } else { "" }));
        }
        if let Some(panel) = &self.ssd1677 {
            out.push_str(&format!("[emu] ssd1677: {} refreshes, {} RAM bytes{}\n", panel.chip.refreshes, panel.chip.bytes_written,
                                  if panel.chip.sleeping() { ", deep sleep" } else { "" }));
        }
        for (pin, chain) in &self.strips {
            out.push_str(&format!("[emu] ws2812 on pin {pin}: {} updates, {} leds\n", chain.updates, chain.leds.len()));
        }
        for wire in &self.ds18b20 {
            out.push_str(&format!("[emu] ds18b20 on pin {}: {} C, {} conversions\n", wire.pin, f64::from(wire.slave.temperature()) / 16.0, wire.slave.conversions()));
        }
        out
    }
}

#[cfg(test)]
mod configurable_tests {
    use super::*;

    #[test]
    fn drv2605l_bare_board_clock_and_address() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x5b:drv2605l").unwrap()], 1000);
        assert!(board.uses_gpio_edges());
        let mut devices = board.i2c_devices();
        let (_, addr, d) = &mut devices[0];
        assert!(d.start_address(*addr, 0x5b, false));
        assert!(!d.start_address(*addr, 0x5a, false));
        d.start(false); d.write(1); d.write(0);
        d.start(false); d.write(0x0c); d.write(1);
        board.advance_to(60);
        d.start(false); d.write(0x0c); d.start(true); assert_eq!(d.read(), 0);
    }

    #[test]
    fn serlcd_reattach_preserves_state_and_reports_rows() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x72:serlcd").unwrap()], 1_000_000);
        let state = board.serlcd(0, 0x72).unwrap();
        let mut d = board.i2c_devices().pop().unwrap().2;
        d.start(false); for &b in b"Hello" { assert!(d.write(b)); } d.stop();
        d.start(false); for b in [124,25,0x30,124,47,124,43,255,0,0] { assert!(d.write(b)); } d.stop(); drop(d);
        let mut d = board.i2c_devices().pop().unwrap().2;
        assert_eq!(d.address(0x72), 0x30);
        d.start(false); for &b in b"\xfe\xc0World" { assert!(d.write(b)); } d.stop();
        d.start(false); for b in [124,24,5] { assert!(d.write(b)); } d.stop();
        { let s = state.lock().unwrap(); assert_eq!(&s.cells[0][..16], b"Hello           "); assert_eq!(&s.cells[1][..16], b"World           "); }
        assert!(board.report().contains("[emu] serlcd 0:0x30: \"Hello           \" / \"World           \" rgb=ff0000\n"));
        d.start(false); for b in [124,44] { assert!(d.write(b)); } d.stop();
        assert_eq!(&state.lock().unwrap().cells[0][..10], b"HelloWorld");
    }

    #[test]
    fn vl6180x_configured_and_reprogrammed_address() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x30:vl6180x").unwrap()], 1_000_000);
        let mut devices = board.i2c_devices();
        let (_, configured, device) = &mut devices[0];
        assert!(device.start_address(*configured, 0x30, false));
        assert!(!device.start_address(*configured, 0x29, false));
        for byte in [0x02, 0x12, 0xb1] { assert!(device.write(byte)); }
        assert!(!device.start_address(*configured, 0x30, false));
        assert!(device.start_address(*configured, 0x31, false));
    }

    #[test]
    fn max30102_only_board_runs_clock() {
        let board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x57:max30102").unwrap()], 1_000_000);
        assert!(board.uses_gpio_edges());
    }

    #[test]
    fn bmp3_variants_are_wired_with_distinct_chip_ids() {
        let specs = vec![DeviceSpec::parse("0:0x76:bmp388").unwrap(), DeviceSpec::parse("1:0x77:bmp390").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let mut devices = board.i2c_devices();
        assert_eq!(devices.len(), 2);
        for (i, expected) in [(0, 0x50), (1, 0x60)] {
            let d = &mut devices[i].2;
            d.start(false); d.write(0); d.start(true);
            assert_eq!(d.read(), expected);
        }
    }

    #[test]
    fn pn532_card_survives_device_reattachment() {
        fn cmd(d: &mut dyn I2cDevice, bytes: &[u8], response_len: usize) -> Vec<u8> {
            let mut body = vec![0xd4]; body.extend_from_slice(bytes);
            let len = body.len() as u8;
            let mut f = vec![0, 0, 0xff, len, len.wrapping_neg()]; f.extend_from_slice(&body);
            f.extend([body.iter().fold(0u8, |a, b| a.wrapping_add(*b)).wrapping_neg(), 0]);
            d.start(false); for b in f { assert!(d.write(b)); } d.stop();
            d.start(true); let ack: Vec<_> = (0..7).map(|_| d.read()).collect(); d.stop();
            assert_eq!(ack, [1, 0, 0, 0xff, 0, 0xff, 0]);
            d.start(true); let response: Vec<_> = (0..response_len+9).map(|_| d.read()).collect(); d.stop();
            response[8..8+response_len].to_vec()
        }
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x24:pn532").unwrap()], 1_000_000);
        let auth = [0x40, 1, 0x60, 4, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xde, 0xad, 0xbe, 0xef];
        let mut devices = board.i2c_devices(); let d = devices[0].2.as_mut();
        cmd(d, &[0x4a, 1, 0], 10); assert_eq!(cmd(d, &auth, 1), [0]);
        let mut write = vec![0x40, 1, 0xa0, 4]; write.extend(1..=16);
        assert_eq!(cmd(d, &write, 1), [0]);
        drop(devices);
        let mut devices = board.i2c_devices(); let d = devices[0].2.as_mut();
        cmd(d, &[0x4a, 1, 0], 10); assert_eq!(cmd(d, &auth, 1), [0]);
        assert_eq!(cmd(d, &[0x40, 1, 0x30, 4], 17), [&[0][..], &(1..=16).collect::<Vec<_>>()].concat());
        drop(devices);
        let tag = board.pn532_tag(0, 0x24).unwrap();
        *tag.lock().unwrap() = None;
        let mut devices = board.i2c_devices();
        assert_eq!(cmd(devices[0].2.as_mut(), &[0x4a, 1, 0], 1), [0]);
    }

    #[test]
    fn parses_each_bus_into_its_own_shape() {
        assert_eq!(DeviceSpec::parse("0:0x76:bmp280").unwrap(),
                   DeviceSpec::I2c { bus: 0, addr: 0x76, model: "bmp280".into() });
        assert_eq!(DeviceSpec::parse("1:118:BMP280").unwrap(),
                   DeviceSpec::I2c { bus: 1, addr: 0x76, model: "bmp280".into() });
        assert_eq!(DeviceSpec::parse("8:12:ws2812").unwrap(),
                   DeviceSpec::Ws2812 { pin: 8, leds: 12 });
        assert_eq!(DeviceSpec::parse("2:1:41:40:st7735").unwrap(),
                   DeviceSpec::St7735 { sclk: 2, mosi: 1, cs: 41, dc: 40 });
        assert_eq!(DeviceSpec::parse("2:368:448:16:co5300").unwrap(),
                   DeviceSpec::Co5300 { host: 2, width: 368, height: 448, x_offset: 16 });
        assert_eq!(DeviceSpec::parse("0:0x38:aht20").unwrap(),
                   DeviceSpec::I2c { bus: 0, addr: 0x38, model: "aht20".into() });
        assert_eq!(DeviceSpec::parse("1:0x6a:lsm6ds3").unwrap(),
                   DeviceSpec::I2c { bus: 1, addr: 0x6a, model: "lsm6ds3".into() });
        assert_eq!(DeviceSpec::parse("2:1:41:40:ili9341").unwrap(),
                   DeviceSpec::Ili9341 { sclk: 2, mosi: 1, cs: 41, dc: 40 });
        assert_eq!(DeviceSpec::parse("0:0x3c:sh1106").unwrap(),
                   DeviceSpec::I2c { bus: 0, addr: 0x3c, model: "sh1106".into() });
        assert_eq!(DeviceSpec::parse("2:1:41:40:nt7534").unwrap(),
                   DeviceSpec::Nt7534 { sclk: 2, mosi: 1, cs: 41, rs: 40 });
    }

    #[test]
    fn a_ds18b20_takes_a_pin_and_a_temperature() {
        let parse = |spec| DeviceSpec::parse(spec);
        assert_eq!(parse("2:ds18b20").unwrap(), DeviceSpec::Ds18b20 { pin: 2, temperature: 400 });
        assert_eq!(parse("48:-55:DS18B20").unwrap(), DeviceSpec::Ds18b20 { pin: 48, temperature: -880 });
        for bad in ["ds18b20", "49:ds18b20", "x:ds18b20", "2:125.1:ds18b20", "2:NaN:ds18b20", "2:3:4:ds18b20"] { assert!(parse(bad).is_err(), "{bad}"); }
        let pair = |a, b| validate_specs(&[parse(a).unwrap(), parse(b).unwrap()]);
        assert!(pair("2:ds18b20", "3:ds18b20").is_ok());
        assert!(pair("2:ds18b20", "2:30:ds18b20").is_err(), "one slave on each line");
    }

    #[test]
    fn a_ds18b20_answers_a_software_master() {
        // OneWire drives the line with the output enable, the latch low: 480 us, then the slave's 34 us wait.
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("4:ds18b20").unwrap()], 1_000_000);
        assert!(board.uses_gpio_edges());
        board.gpio_output_at(100, &[], 1 << 4, 0);
        board.gpio_output_at(300, &[(5, true)], 3 << 4, 1 << 5);   // another pin
        board.gpio_output_at(580, &[], 0, 0);
        assert_eq!(board.next_deadline(), Some(614));
        board.advance_to(620);
        assert_eq!(board.take_edges(), [BoardEdge { cycle: 614, pin: 4, level: false }]);
        board.advance_to(738);
        assert_eq!((board.take_edges(), board.released_inputs(), board.next_deadline()), (vec![], vec![4], None));
    }

    #[test]
    fn the_rmt_takes_a_ds18b20s_line_from_the_gpio_latch_until_a_reset() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("4:ds18b20").unwrap()], 1_000_000);
        board.rmt_level_at(0, 4, true);
        // The pin is an enabled output with its latch low, but the matrix routes the RMT to it.
        board.gpio_output_at(100, &[], 1 << 4, 0);
        board.gpio_output_at(600, &[], 0, 0);
        assert_eq!(board.next_deadline(), None);
        board.rmt_level_at(1000, 4, false);
        board.guest_reset(1500, 0);
        assert_eq!(board.next_deadline(), Some(1534), "the reset lets go of the line");
        board.advance_to(2000);
        board.gpio_output_at(3000, &[], 1 << 4, 0);
        board.gpio_output_at(3500, &[], 0, 0);
        assert_eq!(board.next_deadline(), Some(3534), "the latch drives it again");
    }

    #[test]
    fn rejects_bad_device_specs() {
        assert!(DeviceSpec::parse("0:0x76").is_err());
        assert!(DeviceSpec::parse("0:0x99:bmp280").is_err());
        assert!(DeviceSpec::parse("0:0x76:nope").is_err());
        assert!(DeviceSpec::parse("8:ws2812").is_err(), "ws2812 needs a pin and a led count");
        assert!(DeviceSpec::parse("2:1:41:st7735").is_err(), "st7735 needs four pins");
        assert!(DeviceSpec::parse("2:0:448:16:co5300").is_err(), "a panel needs a non-zero width");
    }

    #[test]
    fn configurable_board_returns_every_i2c_device() {
        let specs = vec![
            DeviceSpec::parse("0:0x76:bmp280").unwrap(),
            DeviceSpec::parse("0:0x69:bmi270").unwrap(),
            DeviceSpec::parse("1:0x10:bmm150").unwrap(),
            DeviceSpec::parse("1:0x38:ft5x06").unwrap(),
            DeviceSpec::parse("0:0x38:aht20").unwrap(),
            DeviceSpec::parse("1:0x6a:lsm6ds3").unwrap(),
        ];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let devs = board.i2c_devices();
        assert_eq!(devs.len(), 6);
        assert_eq!((devs[0].0, devs[0].1), (0, 0x76));
        assert_eq!((devs[3].0, devs[3].1), (1, 0x38));
        assert_eq!((devs[4].0, devs[4].1), (0, 0x38));
        assert_eq!((devs[5].0, devs[5].1), (1, 0x6a));
    }

    #[test]
    fn host_touches_reach_the_custom_boards_ft5x06() {
        // TD_STATUS and the first two point records, as esp_lcd_touch_ft5x06 reads them from 0x02.
        fn read(d: &mut Box<dyn I2cDevice>) -> Vec<u8> {
            d.start(false); d.write(0x02); d.start(true);
            (0..13).map(|_| d.read()).collect()
        }
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x38:ft5x06").unwrap()], 1_000_000_000);
        let (_, _, mut ft) = board.i2c_devices().pop().unwrap();
        assert_eq!(read(&mut ft)[0], 0, "no finger yet");
        board.touch(100, 200, true);
        board.touch_contact(0, 1, 0x123, 0x345, true);
        let r = read(&mut ft);
        assert_eq!(r[0], 2, "two fingers down");
        assert_eq!(r[1..5], [0x80, 100, 0x00, 200], "contact 0: X, then touch ID 0 and Y");
        assert_eq!(r[7..11], [0x81, 0x23, 0x13, 0x45], "contact 1: X 11:8 and 7:0, touch ID 1 and Y");
        // The controller built after a reset sees the same fingers; lifting one leaves the other.
        let (_, _, mut after_reset) = board.i2c_devices().pop().unwrap();
        board.touch_contact(0, 0, 100, 200, false);
        let r = read(&mut after_reset);
        assert_eq!((r[0], r[3] >> 4), (1, 1), "only contact 1 is left");
        board.touch_contact(0, 5, 1, 1, true);
        assert_eq!(read(&mut ft)[0], 1, "the FT5x06 reports five contacts, 0 to 4");
        // Without an FT5x06 a touch goes nowhere.
        let mut bare = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x76:bmp280").unwrap()], 1_000_000_000);
        bare.touch(1, 1, true);
        assert!(bare.ft5x06.is_none());
    }

    #[test]
    fn aht_models_answer_with_their_own_frame() {
        let specs = ["0:0x38:aht10", "1:0x38:aht21"].map(|s| DeviceSpec::parse(s).unwrap()).to_vec();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let seventh: Vec<u8> = board.i2c_devices().into_iter().map(|(_, _, mut d)| {
            d.start(false);
            for b in [0xAC, 0x33, 0x00] { d.write(b); }
            d.start(true);
            (0..7).map(|_| d.read()).last().unwrap()
        }).collect();
        assert_eq!(seventh[0], 0xff, "the AHT10 sends no CRC");
        assert_ne!(seventh[1], 0xff, "the AHT21 sends the AHT20's CRC");
        // Both follow --imu-motion, so a board with only one of them must still run the clock.
        for model in ["aht10", "aht21"] {
            let board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("0:0x38:{model}")).unwrap()], 1_000_000_000);
            assert!(board.uses_gpio_edges(), "{model} drifts with --imu-motion");
        }
    }

    #[test]
    fn spi_and_gpio_devices_never_take_an_i2c_address() {
        let specs = vec![
            DeviceSpec::parse("8:12:ws2812").unwrap(),
            DeviceSpec::parse("2:1:41:40:st7735").unwrap(),
            DeviceSpec::parse("2:368:448:16:co5300").unwrap(),
        ];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.i2c_devices().is_empty(), "SPI/GPIO devices must not show up on I2C");
        assert!(board.uses_gpio_edges(), "the bit-banged panel needs pin edges");

        board.rmt_frame(8, &[true, false, true]);
        assert!(board.leds().is_some(), "the strip wired to pin 8 is exposed for the UI");

        board.spi_transfer(2, &[0x02, 0x00, 0x2c, 0x00], 0);
        assert_eq!(board.display_frames(), 1, "a CO5300 RAMWR on host 2 is one frame");
        assert_eq!(board.display().map(|d| (d.0, d.1)), Some((368, 448)));
    }

    #[test]
    fn bit_banged_panel_decodes_dc_and_clocked_bytes() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:st7735").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        // CS low, then clock 0x29 (display on) out MSB first with D/C low.
        board.gpio_changes(&[(41, false)]);
        for bit in 0..8 {
            let level = 0x29u8 & (0x80 >> bit) != 0;
            board.gpio_changes(&[(1, level), (2, true), (2, false)]);
        }
        assert!(board.display().is_some(), "the DCS panel decodes the byte stream");
    }

    #[test]
    fn ili9341_glass_shows_adafruit_rotations_over_both_spi_paths() {
        // Adafruit_ILI9341 1.6.2 setRotation: MX|BGR, MV|BGR, MY|BGR, MX|MY|MV|BGR.
        for (madctl, first, second) in [(0x48, (0, 0), (1, 0)), (0x28, (239, 0), (239, 1)),
                                        (0x88, (239, 319), (238, 319)), (0xe8, (0, 319), (0, 318))] {
            for hardware in [false, true] {
                let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ili9341").unwrap()], 1_000_000_000);
                board.gpio_changes(&[(41, false)]);
                let send = |board: &mut ConfigurableBoard, dc: bool, bytes: &[u8]| {
                    board.gpio_changes(&[(40, dc)]);
                    if hardware { board.spi_transfer_pins(2, routed(1 << 41), bytes, 0); }
                    else { for &byte in bytes { for bit in 0..8 {
                        board.gpio_changes(&[(1, byte & (0x80 >> bit) != 0), (2, true), (2, false)]);
                    } } }
                };
                // Adafruit_ILI9341 `begin()` ends with SLPOUT and DISPON: the glass is black before.
                send(&mut board, false, &[0x11]); send(&mut board, false, &[0x29]);
                send(&mut board, false, &[0x36]); send(&mut board, true, &[madctl]);
                send(&mut board, false, &[0x2a]); send(&mut board, true, &[0, 0, 0, 1]);
                send(&mut board, false, &[0x2b]); send(&mut board, true, &[0, 0, 0, 0]);
                send(&mut board, false, &[0x2c]); send(&mut board, true, &[0xf8, 0, 0x07, 0xe0]);
                let (w, h, pixels, version) = board.display().unwrap();
                assert_eq!((w, h), (240, 320));
                assert_eq!(pixels[first.1 * 240 + first.0], 0xf800, "MADCTL {madctl:#x}, hardware {hardware}");
                assert_eq!(pixels[second.1 * 240 + second.0], 0x07e0, "MADCTL {madctl:#x}, hardware {hardware}");
                let slot = board.slot_frame(PanelSlot::Tft, true).unwrap();
                assert_eq!(version, slot.3);
                assert_eq!(pixels, slot.2);
            }
        }
    }

    /// Of the SPI DCS panels only the ILI9341 module's glass reverses the columns: the others show their RAM.
    #[test]
    fn other_dcs_panels_show_their_ram_as_written() {
        for model in ["st7735", "ili9486", "ili9488"] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("2:1:41:40:{model}")).unwrap()], 1_000_000_000);
            let send = |board: &mut ConfigurableBoard, dc: bool, bytes: &[u8]| {
                board.gpio_changes(&[(40, dc)]);
                board.spi_transfer_pins(2, routed(1 << 41), bytes, 0);
            };
            send(&mut board, false, &[0x11]); send(&mut board, false, &[0x29]);
            send(&mut board, false, &[0x36]); send(&mut board, true, &[0x48]);
            send(&mut board, false, &[0x2a]); send(&mut board, true, &[0, 0, 0, 0]);
            send(&mut board, false, &[0x2b]); send(&mut board, true, &[0, 0, 0, 0]);
            send(&mut board, false, &[0x2c]); send(&mut board, true, &[0xf8, 0, 0xfc, 0]);
            let (w, _, pixels, _) = board.display().unwrap();
            let lit: Vec<usize> = (0..pixels.len()).filter(|&i| pixels[i] != 0).collect();
            assert_eq!(lit, [w as usize - 1], "{model}: MX puts column 0 at the RAM's last column, and the glass shows the RAM");
        }
    }

    #[test]
    fn ili9341_panel_is_the_240x320_module() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:ili9341").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert_eq!(board.display().map(|d| (d.0, d.1)), Some((240, 320)));
        assert_eq!(board.display_frames(), 0, "no RAMWR yet");
        // CS low, then a clocked 0x11 (sleep out) with D/C low: the panel leaves sleep.
        board.gpio_changes(&[(41, false)]);
        for bit in 0..8 {
            let level = 0x11u8 & (0x80 >> bit) != 0;
            board.gpio_changes(&[(1, level), (2, true), (2, false)]);
        }
        assert_eq!(board.display().unwrap().3, 0, "still no pixels written");
    }

    #[test]
    fn mono_panels_are_wired_on_i2c_and_spi() {
        let specs = vec![
            DeviceSpec::parse("0:0x3c:sh1106").unwrap(),
            DeviceSpec::parse("2:1:41:40:nt7534").unwrap(),
        ];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert_eq!(board.i2c_devices().len(), 1, "the SH1106 is the only I2C device");
        assert_eq!(board.display().map(|d| (d.0, d.1)), Some((128, 64)));
        assert!(board.uses_gpio_edges(), "the NT7534 needs pin edges");

        // CS low, RS low, then 0xAF (display on) clocked MSB first.
        board.gpio_changes(&[(41, false), (40, false)]);
        for bit in 0..8 {
            let level = 0xAFu8 & (0x80 >> bit) != 0;
            board.gpio_changes(&[(1, level), (2, true), (2, false)]);
        }
        // RS high: eight data bytes with every pixel lit.
        board.gpio_changes(&[(40, true)]);
        for _ in 0..8 {
            for bit in 0..8 {
                let level = (0x80 >> bit) != 0;
                board.gpio_changes(&[(1, level), (2, true), (2, false)]);
            }
        }
        let d = board.display().unwrap();
        assert!(d.2.iter().any(|&p| p != 0), "the glass must show the written pixels");
    }

    /// Each ST7789 module shows its own part of the 240×320 RAM. The corners are written the way Adafruit_ST7789 1.11.0
    /// does in `setRotation(0)`, MADCTL MX | MY with `_colstart`/`_rowstart` added to the window, and in
    /// `setRotation(2)`, MADCTL 0 with `_colstart2`/`_rowstart2`.
    #[test]
    fn st7789_modules_show_their_part_of_the_ram() {
        for (model, label, w, h, start, start2) in [
            ("st7789", "ST7789 240×320 (SPI)", 240u16, 320u16, (0u16, 0u16), (0u16, 0u16)),
            ("st7789-240x240", "ST7789 240×240 (SPI)", 240, 240, (0, 80), (0, 0)),
            ("st7789-170x320", "ST7789 170×320 (SPI)", 170, 320, (35, 0), (35, 0)),
            ("st7789-135x240", "ST7789 135×240 (SPI)", 135, 240, (53, 40), (52, 40)),
        ] {
            for (madctl, (dx, dy), turned) in [(0xc0u8, start, true), (0x00, start2, false)] {
                for hardware in [false, true] {
                    let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("2:1:41:40:{model}")).unwrap()], 1_000_000_000);
                    assert_eq!(board.display_label(0), label);
                    board.gpio_changes(&[(41, false)]);
                    let mut send = |dc: bool, bytes: &[u8]| {
                        board.gpio_changes(&[(40, dc)]);
                        if hardware { board.spi_transfer_pins(2, routed(1 << 41), bytes, 0); }
                        else { for &byte in bytes { for bit in 0..8 { board.gpio_changes(&[(1, byte & (0x80 >> bit) != 0), (2, true), (2, false)]); } } }
                    };
                    let word = |v: u16| v.to_be_bytes();
                    send(false, &[0x36]); send(true, &[madctl]);
                    // RAMCTRL (B0h) as LVGL ports set it: the ST7789 takes these pixels low byte first.
                    send(false, &[0xb0]); send(true, &[0x00, 0xe8]);
                    for (x, y, colour) in [(0, 0, 0xf800u16), (w - 1, h - 1, 0x07e0)] {
                        let ([a, b], [c, d]) = (word(x + dx), word(y + dy));
                        send(false, &[0x2a]); send(true, &[a, b, a, b]);
                        send(false, &[0x2b]); send(true, &[c, d, c, d]);
                        send(false, &[0x2c]); send(true, &colour.to_le_bytes());
                    }
                    let lit = |board: &ConfigurableBoard| {
                        let (gw, gh, pixels, _) = board.display().unwrap();
                        assert_eq!((gw, gh, pixels.len()), (w.into(), h.into(), usize::from(w) * usize::from(h)));
                        (pixels[0], *pixels.last().unwrap(), pixels.iter().filter(|&&p| p != 0).count())
                    };
                    assert_eq!(lit(&board), (0, 0, 0), "{model}: black until SLPOUT and DISPON");
                    board.gpio_changes(&[(40, false)]);
                    board.spi_transfer_pins(2, routed(1 << 41), &[0x11, 0x29], 0);
                    let corners = if turned { (0x07e0, 0xf800, 2) } else { (0xf800, 0x07e0, 2) };
                    assert_eq!(lit(&board), corners, "{model}, MADCTL {madctl:#x}, hardware {hardware}");
                }
            }
        }
        assert!(DeviceSpec::parse("2:1:41:st7789").is_err(), "four pins");
        assert!(DeviceSpec::parse("2:1:41:40:st7789-1x1").is_err(), "a glass nobody sells");
        let two = ["2:1:41:40:st7789", "2:1:42:40:ili9341"].map(|m| DeviceSpec::parse(m).unwrap());
        assert!(validate_specs(&two).unwrap_err().contains("a TFT panel"));
    }

    /// The clocks run on through a reset of the ESP32, which builds the I2C devices again.
    #[test]
    fn si5351_keeps_its_clocks_over_a_reset_and_reports_them() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x60:si5351").unwrap()], 1_000_000);
        assert!(board.report().contains("[emu] si5351 0:0x60: CLK0 25000000.00 Hz, CLK1 25000000.00 Hz, CLK2 25000000.00 Hz\n"));
        let mut dev = board.i2c_devices().remove(0).2;
        dev.start(false); for b in [16, 0x03, 0x80] { dev.write(b); } // CLK0 from the crystal at 8 mA, CLK1 powered down
        drop(dev);
        let mut dev = board.i2c_devices().remove(0).2;
        dev.start(false); dev.write(16); dev.start(true);
        assert_eq!(dev.read(), 0x03);
        assert!(board.report().contains("CLK0 25000000.00 Hz, CLK1 off"), "{}", board.report());
    }

    /// Pins 1 (MOSI), 2 (SCLK) and 41 (CS) as the S3 bus reports a GP-SPI host routed onto them.
    fn routed(cs: u64) -> SpiPins { SpiPins { sclk: 1 << 2, mosi: 1 << 1, miso: None, cs } }

    #[test]
    fn a_hardware_spi_host_on_a_panels_wires_drives_it() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:ili9341").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.uses_spi_pins(), "a wired panel asks for the routes");
        // Adafruit_SPITFT: D/C low for each command byte, high for its parameters and the pixels.
        let send = |board: &mut ConfigurableBoard, dc: bool, cs: u64, bytes: &[u8]| {
            board.gpio_changes(&[(40, dc)]);
            assert_eq!(board.spi_transfer_pins(2, routed(cs), bytes, 0), Vec::<u8>::new());
        };
        send(&mut board, false, 1 << 41, &[0x11]);
        send(&mut board, false, 1 << 41, &[0x2a]);
        send(&mut board, true, 1 << 41, &[0x00, 0x00, 0x00, 0x01]);
        send(&mut board, false, 1 << 41, &[0x2b]);
        send(&mut board, true, 1 << 41, &[0x00, 0x00, 0x00, 0x00]);
        send(&mut board, false, 1 << 41, &[0x2c]);
        send(&mut board, true, 1 << 41, &[0xf8, 0x00, 0x07, 0xe0]);
        let d = board.display().unwrap();
        assert_eq!(&board.tft.as_ref().unwrap().gram[..2], [0xf800, 0x07e0], "two pixels from one transaction");
        assert_eq!(d.3, 2);

        // The same bytes with CS released, or on other wires, select nothing.
        send(&mut board, true, 0, &[0x00, 0x1f]);
        board.gpio_changes(&[(40, true)]);
        let elsewhere = SpiPins { sclk: 1 << 12, mosi: 1 << 11, miso: None, cs: 1 << 41 };
        board.spi_transfer_pins(2, elsewhere, &[0x00, 0x1f], 0);
        for pins in [SpiPins { sclk: 1 << 12, ..routed(1 << 41) }, SpiPins { mosi: 1 << 11, ..routed(1 << 41) }] {
            board.spi_transfer_pins(2, pins, &[0x00, 0x1f], 0);
            assert_eq!(board.display().unwrap().3, 2, "a single mismatched wire must not select the panel");
        }
        assert_eq!(board.display().unwrap().3, 2, "nothing reached the panel");
        assert_eq!(board.spi_transfer_pins(3, routed(1 << 41), &[0x00], 2), [0xff, 0xff], "MISO is not driven");
    }

    #[test]
    fn routed_spi_keeps_plain_transfer_buslog() {
        let specs = ["2:368:448:16:co5300", "12:11:10:9:ili9341"]
            .iter().map(|s| DeviceSpec::parse(s).unwrap()).collect();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        board.record_buslog();
        board.spi_transfer_pins(2, routed(0), &[0x5a], 0);
        assert_eq!(board.recorded_transactions(), 1);
    }

    #[test]
    fn a_hardware_spi_host_drives_the_nt7534_with_rs_as_a_gpio() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:nt7534").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.uses_spi_pins());
        board.gpio_changes(&[(40, false)]);
        board.spi_transfer_pins(2, routed(1 << 41), &[0xaf], 0);
        board.gpio_changes(&[(40, true)]);
        board.spi_transfer_pins(2, routed(1 << 41), &[0xff; 8], 0);
        assert!(board.display().unwrap().2.iter().any(|&p| p != 0), "the glass shows the written column");
    }

    #[test]
    fn boards_without_a_wired_panel_keep_the_plain_spi_path() {
        for spec in ["0:0x3c:sh1106", "2:368:448:16:co5300", "8:12:ws2812"] {
            let board = ConfigurableBoard::new(vec![DeviceSpec::parse(spec).unwrap()], 1_000_000_000);
            assert!(!board.uses_spi_pins(), "{spec} has no SCLK/MOSI/CS wires");
        }
    }

    /// How a library puts bytes on the panel's wires (SCLK 2, MOSI 1, CS 41, D/C or RS 40): toggling
    /// them itself, or with a GP-SPI host routed onto SCLK and MOSI while CS is a GPIO held low.
    fn wire_write(board: &mut ConfigurableBoard, hardware: bool, dc: bool, bytes: &[u8]) {
        board.gpio_changes(&[(40, dc), (41, false)]);
        if hardware { board.spi_transfer_pins(2, routed(1 << 41), bytes, 0); }
        else { for &b in bytes { for bit in 0..8 { board.gpio_changes(&[(1, b & (0x80 >> bit) != 0), (2, true), (2, false)]); } } }
        board.gpio_changes(&[(41, true)]);
    }

    /// TFT_22_ILI9225 1.4.5 `_writeRegister`: `_writeCommand16(reg)` with RS low, then
    /// `_writeData16(data)` with RS high, each its own CS pulse, upper byte first.
    fn ili9225_reg(board: &mut ConfigurableBoard, hardware: bool, reg: u16, data: &[u16]) {
        wire_write(board, hardware, false, &reg.to_be_bytes());
        for w in data { wire_write(board, hardware, true, &w.to_be_bytes()); }
    }

    #[test]
    fn ili9225_and_gc9b72_take_the_tft_slot() {
        assert_eq!(DeviceSpec::parse("2:1:41:40:ili9225").unwrap(), DeviceSpec::Ili9225 { sclk: 2, mosi: 1, cs: 41, rs: 40 });
        assert_eq!(DeviceSpec::parse("12:11:10:9:GC9B72").unwrap(), DeviceSpec::Gc9b72 { sclk: 12, mosi: 11, cs: 10, dc: 9 });
        for bad in ["2:1:41:ili9225", "2:1:41:40:39:gc9b72", "2:1:256:40:ili9225", "2:x:41:40:gc9b72"] { assert!(DeviceSpec::parse(bad).is_err(), "{bad}"); }
        for (model, label, size) in [("ili9225", "ILI9225 176×220 (SPI)", (176, 220)), ("gc9b72", "GC9B72 360×360 (SPI)", (360, 360))] {
            let board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("2:1:41:40:{model}")).unwrap()], 1_000_000_000);
            assert_eq!((board.display_label(0), board.display().map(|d| (d.0, d.1))), (label, Some(size)));
            assert!(board.uses_spi_pins() && board.uses_gpio_edges(), "{model} takes software or hardware SPI");
            for other in ["st7735", "ili9341", "ili9225", "gc9b72"] {
                let specs = [model, other].map(|m| DeviceSpec::parse(&format!("2:1:41:40:{m}")).unwrap());
                assert!(validate_specs(&specs).is_err(), "{model} and {other} share one TFT slot");
            }
            let with_8080 = [DeviceSpec::parse(&format!("2:1:41:40:{model}")).unwrap(), DeviceSpec::parse(&format!("{SPEC_8080}:ili9341")).unwrap()];
            assert!(validate_specs(&with_8080).unwrap_err().contains("a TFT panel"), "{model} and an 8080 ili9341 share one TFT slot");
        }
    }

    /// TFT_22_ILI9225 1.4.5 `begin()`'s register writes (its delays, reset pin and closing `clear()`
    /// left out), then `fillRectangle(10, 20, 12, 21, COLOR_RED)`, `drawPixel(5, 6, COLOR_GREEN)` and, at
    /// orientation 1, `drawPixel(0, 0, COLOR_BLUE)`: the software-SPI constructor and the
    /// hardware-SPI one (`SPI.write16`) give the same GRAM.
    #[test]
    fn tft_22_ili9225_draws_bit_banged_and_over_hardware_spi() {
        const BEGIN: [(u16, u16); 44] = [(0x10, 0), (0x11, 0), (0x12, 0), (0x13, 0), (0x14, 0), (0x11, 0x0018), (0x12, 0x6121), (0x13, 0x006f), (0x14, 0x495f),
            (0x10, 0x0800), (0x11, 0x103b), (0x01, 0x011c), (0x02, 0x0100), (0x03, 0x1038), (0x07, 0), (0x08, 0x0808), (0x0b, 0x1100), (0x0c, 0),
            (0x0f, 0x0d01), (0x15, 0x0020), (0x20, 0), (0x21, 0), (0x30, 0), (0x31, 0x00db), (0x32, 0), (0x33, 0), (0x34, 0x00db), (0x35, 0),
            (0x36, 0x00af), (0x37, 0), (0x38, 0x00db), (0x39, 0), (0x50, 0), (0x51, 0x0808), (0x52, 0x080a), (0x53, 0x000a), (0x54, 0x0a08),
            (0x55, 0x0808), (0x56, 0), (0x57, 0x0a00), (0x58, 0x0710), (0x59, 0x0710), (0x07, 0x0012), (0x07, 0x1017)];
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ili9225").unwrap()], 1_000_000_000);
            board.gpio_changes(&[(41, true)]);
            for (reg, value) in BEGIN { ili9225_reg(&mut board, hardware, reg, &[value]); }
            assert_eq!(board.display_version(), 1, "R07h 1017h turned the display on, hardware {hardware}");
            // `_setWindow(10, 20, 12, 21, TopDown_L2R)`, six `_writeData16`, `_resetWindow()`.
            for (reg, value) in [(0x03, 0x1038), (0x36, 12), (0x37, 10), (0x38, 21), (0x39, 20), (0x20, 10), (0x21, 20)] { ili9225_reg(&mut board, hardware, reg, &[value]); }
            ili9225_reg(&mut board, hardware, 0x22, &[0xf800; 6]);
            for (reg, value) in [(0x36, 0xaf), (0x37, 0), (0x38, 0xdb), (0x39, 0)] { ili9225_reg(&mut board, hardware, reg, &[value]); }
            // `drawPixel`: R20h, R21h, then R22h with the colour.
            for (x, y, colour) in [(5, 6, 0x07e0), (175, 0, 0x001f)] {
                for (reg, value) in [(0x20, x), (0x21, y), (0x22, colour)] { ili9225_reg(&mut board, hardware, reg, &[value]); }
            }
            let (w, h, pixels, version) = board.display().unwrap();
            let lit: Vec<(usize, u16)> = pixels.iter().enumerate().filter(|e| *e.1 != 0).map(|(i, &p)| (i, p)).collect();
            let red = |x: usize, y: usize| (y * 176 + x, 0xf800);
            assert_eq!((w, h), (176, 220));
            assert_eq!(lit, [(175, 0x001f), (6 * 176 + 5, 0x07e0), red(10, 20), red(11, 20), red(12, 20), red(10, 21), red(11, 21), red(12, 21)], "hardware {hardware}");
            assert_eq!(version, 8 + 1, "eight pixels and the display turned on");
        }
    }

    /// The same register writes with CS released, on other wires, or as DCS commands reach no pixel.
    #[test]
    fn an_ili9225_ignores_writes_it_is_not_selected_for_and_dcs_commands() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ili9225").unwrap()], 1_000_000_000);
        let words = [0x0000u16, 0x0022, 0xf800];
        for (i, w) in words.into_iter().enumerate() {
            board.gpio_changes(&[(40, i == 2)]);
            board.spi_transfer_pins(2, routed(0), &w.to_be_bytes(), 0);
            board.spi_transfer_pins(2, SpiPins { sclk: 1 << 12, ..routed(1 << 41) }, &w.to_be_bytes(), 0);
            for bit in 0..16 { board.gpio_changes(&[(1, w & (0x8000 >> bit) != 0), (2, true), (2, false)]); }
        }
        // Adafruit-style CASET/RASET/RAMWR: index 2Ah, 2Bh and 2Ch are not GRAM writes on this controller.
        for (dc, bytes) in [(false, &[0x2a][..]), (true, &[0, 0, 0, 1]), (false, &[0x2b]), (true, &[0, 0, 0, 0]), (false, &[0x2c]), (true, &[0xf8, 0, 0x07, 0xe0])] {
            wire_write(&mut board, true, dc, bytes);
        }
        assert_eq!(board.display().unwrap().3, 0, "nothing reached the GRAM");
    }

    /// Arduino_GC9B72 1.0.0 (GFX Library for Arduino) `tftInit()`, init list ported from xboot's
    /// fb-gc9b72.c, then `setRotation(0)` and `fillRect` through `writeAddrWindow`: CASET and RASET as
    /// two 16-bit values each, RAMWR, RGB565 high byte first. One CS-low batch per call, as
    /// Arduino_ESP32SPI (hardware) and Arduino_SWSPI (bit-banged) send it.
    #[test]
    fn arduino_gc9b72_draws_bit_banged_and_over_hardware_spi() {
        const INIT: &[(u8, &[u8])] = &[(0xfe, &[]), (0xef, &[]), (0x80, &[0x19]), (0x82, &[0x09]), (0x83, &[0x03]), (0x88, &[0x00]), (0x89, &[0x38]),
            (0x8a, &[0x40]), (0x8b, &[0x0a]), (0x8c, &[0x00]), (0x81, &[0xff]), (0x84, &[0xff]), (0x85, &[0xff]), (0x86, &[0xff]), (0x87, &[0xff]),
            (0x8e, &[0xff]), (0x8f, &[0xff]), (0x98, &[0x3e]), (0x99, &[0x3e]), (0x7d, &[0x72]), (0x70, &[0x02, 0x03, 0x03, 0x06, 0x03, 0x03, 0x09, 0x07, 0x09, 0x03]),
            (0x90, &[0x06, 0x06, 0x01, 0x01]), (0x93, &[0x02, 0xff, 0x00]), (0xcb, &[0x02]), (0xfb, &[0x00, 0x00]), (0xf6, &[0xc0]),
            (0x6c, &[0x00, 0x00, 0x22, 0x00, 0xcc, 0x04, 0x58]), (0xaa, &[0x0b, 0x00]), (0xec, &[0x07]), (0xf9, &[0x40]), (0xeb, &[0x01, 0x67]),
            (0x74, &[0x01, 0x60, 0x00, 0x00, 0x00, 0x00]), (0xb5, &[0x14, 0x14, 0x14]),
            (0x6e, &[0x0b, 0x0b, 0x09, 0x09, 0x13, 0x13, 0x11, 0x11, 0x16, 0x15, 0x01, 0x04, 0x00, 0x0d, 0x1d, 0x00,
                     0x00, 0x1d, 0x0d, 0x00, 0x04, 0x08, 0x15, 0x16, 0x12, 0x12, 0x14, 0x14, 0x0a, 0x0a, 0x0c, 0x0c]),
            (0x60, &[0x38, 0x1c, 0x13, 0x56]), (0x61, &[0xf8, 0x0a, 0x13, 0x56]), (0x62, &[0xf8, 0x0b, 0x13, 0x56]), (0x63, &[0x38, 0x1c, 0x13, 0x56]),
            (0x64, &[0x38, 0x20, 0x72, 0xf8, 0x13, 0x56]), (0x65, &[0x78, 0x1a, 0x70, 0x0b, 0x56, 0x13]), (0x66, &[0x38, 0x24, 0x72, 0xfc, 0x13, 0x56]),
            (0x68, &[0xb3, 0x08, 0x0e, 0x08, 0x0e, 0x0a, 0x0a]), (0x69, &[0xb3, 0x08, 0x0e, 0x08, 0x0e, 0x0a, 0x0a]), (0x6a, &[0x00, 0x00]),
            (0x3a, &[0x05]), (0x36, &[0x00]), (0x7c, &[0xb6, 0x29]), (0xac, &[0x40]), (0xc3, &[0x1a]), (0xc4, &[0x24]), (0xc9, &[0x2f]),
            (0xf0, &[0x11, 0x17, 0x08, 0x06, 0x05, 0x38]), (0xf1, &[0x4d, 0x72, 0x72, 0x2d, 0x34, 0x8f]), (0xf2, &[0x11, 0x17, 0x08, 0x06, 0x05, 0x38]),
            (0xf3, &[0x4d, 0x72, 0x72, 0x2d, 0x34, 0x8f]), (0xb4, &[0x0a]), (0x35, &[0x00]), (0xfe, &[]), (0xee, &[]), (0x11, &[])];
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:gc9b72").unwrap()], 1_000_000_000);
            let batch = |board: &mut ConfigurableBoard, cmds: &[(u8, &[u8])]| for (cmd, params) in cmds {
                wire_write(board, hardware, false, &[*cmd]);
                if !params.is_empty() { wire_write(board, hardware, true, params); }
            };
            batch(&mut board, INIT);
            batch(&mut board, &[(0x29, &[]), (0x36, &[0x00])]);
            assert_eq!(board.display_version(), 1, "DISPON after SLPOUT, hardware {hardware}");
            // fillRect(10, 10, 2, 2, RED), then fillRect(359, 359, 1, 1, GREEN).
            for (x, y, w, h, colour) in [(10u16, 10u16, 2u16, 2u16, 0xf800u16), (359, 359, 1, 1, 0x07e0)] {
                let (x1, y1) = (x + w - 1, y + h - 1);
                let caset = [x.to_be_bytes(), x1.to_be_bytes()].concat();
                let raset = [y.to_be_bytes(), y1.to_be_bytes()].concat();
                let pixels: Vec<u8> = (0..w * h).flat_map(|_| colour.to_be_bytes()).collect();
                batch(&mut board, &[(0x2a, &caset), (0x2b, &raset), (0x2c, &pixels)]);
            }
            let (w, h, pixels, version) = board.display().unwrap();
            let lit: Vec<(usize, u16)> = pixels.iter().enumerate().filter(|e| *e.1 != 0).map(|(i, &p)| (i, p)).collect();
            assert_eq!((w, h), (360, 360));
            assert_eq!(lit, [(3610, 0xf800), (3611, 0xf800), (3970, 0xf800), (3971, 0xf800), (360 * 360 - 1, 0x07e0)], "hardware {hardware}");
            assert_eq!(version, 5 + 1);
        }
    }

    /// The glass is black while the display is off or the controller is in standby/sleep, and shows
    /// the kept RAM again once both are undone; each change of the picture moves the change counter.
    /// TFT_22_ILI9225 1.4.5 `setDisplay(false)` is R07h 0000h, then R10h 0003h; `setDisplay(true)` is
    /// R10h 0000h, then R07h 1017h. GC9B71 DataSheet V1.1: DISPOFF 28h, SLPIN 10h.
    #[test]
    fn a_tft_panel_off_or_asleep_shows_black() {
        let lit = |board: &ConfigurableBoard| board.display().unwrap().2.iter().filter(|&&p| p != 0).count();
        for hardware in [false, true] {
            let mut ili = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ili9225").unwrap()], 1_000_000_000);
            assert_eq!((ili.tft.as_ref().unwrap().on, ili.tft.as_ref().unwrap().sleeping), (false, false), "out of reset: display off, not in standby");
            for (reg, value) in [(0x20, 5), (0x21, 6), (0x22, 0x07e0)] { ili9225_reg(&mut ili, hardware, reg, &[value]); }
            assert_eq!(lit(&ili), 0, "R07h still 0: the pixel is in GRAM, not on the glass, hardware {hardware}");
            for (writes, shown) in [(&[(0x07, 0x1017)][..], 1), (&[(0x07, 0)], 0), (&[(0x10, 3)], 0), (&[(0x07, 0x1017)], 0), (&[(0x10, 0)], 1),
                                    (&[(0x07, 0x0012)], 0), (&[(0x07, 0x1017)], 1)] {
                let (before, was) = (ili.display_version(), lit(&ili));
                for &(reg, value) in writes { ili9225_reg(&mut ili, hardware, reg, &[value]); }
                assert_eq!(lit(&ili), shown, "ILI9225 after {writes:x?}, hardware {hardware}");
                assert!(shown == was || ili.display_version() > before, "ILI9225 {writes:x?} moves the counter, hardware {hardware}");
            }

            let mut gc = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:gc9b72").unwrap()], 1_000_000_000);
            for (cmd, params) in [(0x2au8, &[0u8, 0, 0, 0][..]), (0x2b, &[0, 0, 0, 0]), (0x2c, &[0xf8, 0])] {
                wire_write(&mut gc, hardware, false, &[cmd]);
                wire_write(&mut gc, hardware, true, params);
            }
            assert_eq!(lit(&gc), 0, "power-on: asleep and off, hardware {hardware}");
            for (cmd, shown) in [(0x11u8, 0), (0x29, 1), (0x28, 0), (0x29, 1), (0x10, 0), (0x11, 1)] {
                let (before, was) = (gc.display_version(), lit(&gc));
                wire_write(&mut gc, hardware, false, &[cmd]);
                assert_eq!(lit(&gc), shown, "GC9B72 after {cmd:#04x}, hardware {hardware}");
                assert!(shown == was || gc.display_version() > before, "GC9B72 {cmd:#04x} moves the counter, hardware {hardware}");
            }
        }
    }

    /// Adafruit_SSD1351 1.3.4 on SCLK 2, MOSI 1, CS 41, D/C 40: `begin()`'s register writes that reach the
    /// picture, then `fillRect(1, 2, 2, 1, 0xF800)` and `drawPixel(127, 95, 0x07E0)`. Its software-SPI constructor
    /// toggles the wires, its hardware one uses a GP-SPI host with CS as a GPIO.
    fn draw_ssd1351(board: &mut ConfigurableBoard, hardware: bool, cs: bool) {
        board.gpio_changes(&[(41, cs)]);
        for (cmd, data) in [(0xfdu8, &[0x12u8][..]), (0xfd, &[0xb1]), (0xae, &[]), (0xca, &[127]), (0xa2, &[0]), (0xa6, &[]), (0xaf, &[]),
            (0xa0, &[0x74]), (0xa1, &[96]), (0x15, &[1, 2]), (0x75, &[2, 2]), (0x5c, &[0xf8, 0, 0xf8, 0]), (0x15, &[127, 127]), (0x75, &[95, 95]), (0x5c, &[0x07, 0xe0])] {
            for (dc, bytes) in [(false, &[cmd][..]), (true, data)] {
                board.gpio_changes(&[(40, dc)]);
                if hardware { board.spi_transfer_pins(2, routed(if cs { 0 } else { 1 << 41 }), bytes, 0); continue; }
                for &b in bytes { for bit in 0..8 { board.gpio_changes(&[(1, b & (0x80 >> bit) != 0), (2, true), (2, false)]); } }
            }
        }
        board.gpio_changes(&[(41, true)]);
    }

    #[test]
    fn adafruit_draws_on_an_ssd1351_bit_banged_and_over_hardware_spi() {
        let lit = |px: &[u16]| px.iter().enumerate().filter(|p| *p.1 != 0).map(|(i, &c)| (i % 128, i / 128, c)).collect::<Vec<_>>();
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ssd1351-128x96").unwrap()], 1_000_000_000);
            assert!(board.uses_gpio_edges() && board.uses_spi_pins());
            draw_ssd1351(&mut board, hardware, false);
            let (w, h, px, version) = board.display().unwrap();
            assert_eq!((w, h, lit(&px)), (128, 96, vec![(1, 2, 0xf800), (2, 2, 0xf800), (127, 95, 0x07e0)]), "hardware {hardware}");
            assert_eq!((version, board.display_frames()), (board.display_version(), 2));
            assert_eq!(board.report(), "[emu] ssd1351: 2 RAM writes, 3 pixels, display on, remap=0x74\n");
            let mut idle = ConfigurableBoard::new(vec![DeviceSpec::parse("2:1:41:40:ssd1351").unwrap()], 1_000_000_000);
            draw_ssd1351(&mut idle, hardware, true);
            assert_eq!((idle.display_version(), idle.display().unwrap().2), (0, vec![0; 128 * 128]), "CS stayed high, hardware {hardware}");
            let mut other = ConfigurableBoard::new(vec![DeviceSpec::parse("12:1:41:40:ssd1351").unwrap()], 1_000_000_000);
            draw_ssd1351(&mut other, hardware, false);
            assert_eq!(other.display_version(), 0, "SCLK is on another pin, hardware {hardware}");
        }
    }

    #[test]
    fn an_ssd1351_has_its_own_slot() {
        assert_eq!(DeviceSpec::parse("2:1:41:40:SSD1351").unwrap(), DeviceSpec::Ssd1351 { sclk: 2, mosi: 1, cs: 41, dc: 40, height: 128 });
        for bad in ["2:1:41:ssd1351", "2:1:41:40:39:ssd1351", "2:1:256:40:ssd1351", "2:1:41:40:ssd1331", "2:1:41:40:ssd1327"] { assert!(DeviceSpec::parse(bad).is_err(), "{bad}"); }
        let specs = |list: &[&str]| list.iter().map(|s| DeviceSpec::parse(s).unwrap()).collect::<Vec<_>>();
        assert!(validate_specs(&specs(&["2:1:41:40:ssd1351", "12:11:10:9:ssd1351-128x96"])).is_err(), "one SSD1351 slot");
        let two = specs(&["12:11:10:9:ili9341", "2:1:41:40:ssd1351"]);
        assert!(validate_specs(&two).is_ok());
        let mut board = ConfigurableBoard::new(two, 1_000_000_000);
        assert_eq!((board.display_label(1), board.extra_displays()), ("SSD1351 (SPI)", 1));
        let (w, h, _, idle) = board.extra_display(0, u64::MAX).unwrap();
        assert_eq!((w, h), (128, 128));
        assert!(board.extra_display(0, idle).is_none(), "an idle panel copies nothing");
        board.record_buslog();
        draw_ssd1351(&mut board, false, false);
        assert_eq!(board.display_version(), 0, "the ILI9341's wires stayed quiet");
        assert!(board.extra_display(0, idle).is_some());
        assert!(board.report().contains("[buslog] ssd1351: 1 CS transactions (MSB-first)"), "{}", board.report());
    }

    #[test]
    fn every_panel_gets_its_own_display_slot() {
        let specs = vec![
            DeviceSpec::parse("2:1:41:40:ili9341").unwrap(),
            DeviceSpec::parse("0:0x3c:sh1106").unwrap(),
        ];
        let board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert_eq!(board.extra_displays(), 1, "one panel beyond what display() publishes");
        assert_eq!(board.display_state(), None, "no CO5300, no display state for the page");
        assert_eq!(board.display_label(0), "ILI9341 240×320 (SPI)");
        assert_eq!(board.display_label(1), "SH1106 1.3\" (I2C)");
        assert_eq!(board.display_label(2), "custom", "past the last panel");
    }

    #[test]
    fn an_idle_extra_panel_copies_no_pixels() {
        let specs = vec![
            DeviceSpec::parse("2:1:41:40:ili9341").unwrap(),
            DeviceSpec::parse("0:0x3c:sh1106").unwrap(),
        ];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let (w, h, pixels, version) = board.extra_display(0, u64::MAX).expect("the OLED is slot 1");
        assert_eq!((w, h), (128, 64));
        assert_eq!(pixels.len(), 128 * 64);
        assert!(board.extra_display(0, version).is_none(), "unchanged since the page last saw it");

        // Write one page of data through the SH1106 and the slot reports a new frame.
        {
            let classes = board.i2c_devices();
            let mut oled = classes.into_iter().find(|(_, addr, _)| *addr == 0x3c).expect("SH1106").2;
            oled.start(false);
            for byte in [0x00u8, 0xB0, 0x00, 0x10] { oled.write(byte); }
            oled.stop();
            oled.start(false);
            oled.write(0x40);
            for _ in 0..8 { oled.write(0xFF); }
            oled.stop();
        }
        let moved = board.extra_display(0, version).expect("the panel moved");
        assert_ne!(moved.3, version);
    }

    /// Two I2C controllers exist on the S3, and 0x00-0x07 / 0x78-0x7f are the reserved 7-bit
    /// addresses: a spec naming either used to index past the bus table or claim a part that
    /// cannot exist, and the message quoted a range the check did not enforce.
    #[test]
    fn rejects_out_of_range_buses_and_reserved_addresses() {
        assert!(DeviceSpec::parse("2:0x76:bmp280").is_err(), "bus 2 would index past the bus table");
        assert!(DeviceSpec::parse("0:0x00:bmp280").is_err(), "0x00 is reserved");
        assert!(DeviceSpec::parse("0:0x78:aht20").is_err(), "0x78 is reserved");
        assert!(DeviceSpec::parse("0:0x08:aht20").is_ok(), "0x08 is the first usable address");
        assert!(DeviceSpec::parse("0:0x77:bmp280").is_ok(), "0x77 is the last usable address");
    }

    /// Silently replacing the earlier device hid a wiring mistake: the board has one slot per
    /// (bus, address) and one framebuffer per panel kind.
    #[test]
    fn rejects_duplicate_addresses_and_second_panels() {
        let dup_addr = vec![
            DeviceSpec::parse("0:0x76:bmp280").unwrap(),
            DeviceSpec::parse("0:0x76:aht20").unwrap(),
        ];
        let e = validate_specs(&dup_addr).unwrap_err();
        assert!(e.contains("bus 0") && e.contains("0x76"), "{e}");

        let dup_dcs = vec![
            DeviceSpec::parse("2:1:41:40:st7735").unwrap(),
            DeviceSpec::parse("2:1:41:40:ili9341").unwrap(),
        ];
        assert!(validate_specs(&dup_dcs).is_err(), "st7735 and ili9341 share one DCS slot");
        for (a, b) in [("ili9486", "ili9488"), ("ili9341", "ili9486"), ("ili9341", "ili9488"), ("ili9486", "ili9486"), ("ili9488", "ili9488")] {
            let specs = [a, b].map(|model| DeviceSpec::parse(&format!("2:1:41:40:{model}")).unwrap());
            assert!(validate_specs(&specs).is_err(), "{a} and {b} share one DCS slot");
        }

        let dup_oled = vec![
            DeviceSpec::parse("0:0x3c:sh1106").unwrap(),
            DeviceSpec::parse("1:0x3d:sh1106").unwrap(),
        ];
        assert!(validate_specs(&dup_oled).is_err(), "both would share one mono RAM");

        let dup_qspi = vec![
            DeviceSpec::parse("2:368:448:16:co5300").unwrap(),
            DeviceSpec::parse("2:368:448:16:co5300").unwrap(),
        ];
        assert!(validate_specs(&dup_qspi).is_err(), "the board has one QSPI panel slot");

        let dup_lcd = vec![
            DeviceSpec::parse("2:1:41:40:nt7534").unwrap(),
            DeviceSpec::parse("2:1:41:40:nt7534").unwrap(),
        ];
        assert!(validate_specs(&dup_lcd).is_err(), "the board has one NT7534 slot");
    }

    /// Two eyes on one bus: SCLK, MOSI and D/C are shared, and CS picks the panel.
    #[test]
    fn a_pair_of_round_panels_shares_the_bus_and_splits_on_cs() {
        let specs: Vec<_> = ["1:2:47:14:gc9d01", "1:2:13:14:gc9d01"].map(|s| DeviceSpec::parse(s).unwrap()).into();
        validate_specs(&specs).unwrap();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let mut draw = |cs: u64, pixel: [u8; 2]| {
            let pins = SpiPins { sclk: 1 << 1, mosi: 1 << 2, miso: None, cs };
            board.gpio_changes(&[(14, false)]); board.spi_transfer_pins(2, pins, &[0x11, 0x29, 0x2c], 0);
            board.gpio_changes(&[(14, true)]); board.spi_transfer_pins(2, pins, &pixel, 0);
        };
        draw(1 << 47, [0xf8, 0x00]);
        draw(1 << 13, [0x00, 0x1f]);
        draw(0, [0x07, 0xe0]);
        let (w, h, left, _) = board.display().unwrap();
        assert_eq!((w, h, left[0], board.extra_displays()), (160, 160, 0xf800, 1));
        let (w, h, right, version) = board.extra_display(0, u64::MAX).unwrap();
        assert_eq!((w, h, right[0], version), (160, 160, 0x001f, 2), "one pixel and one change to on and awake");
        assert!(board.report().contains("[emu] tft2: 1 RAMWR, 1 pixels"), "{}", board.report());
        let right_pins = SpiPins { sclk: 1 << 1, mosi: 1 << 2, miso: None, cs: 1 << 13 };
        board.gpio_changes(&[(14, false)]); board.spi_transfer_pins(2, right_pins, &[0x28], 0);
        assert_eq!(board.extra_display(0, version).unwrap().2[0], 0, "DISPOFF blacks out the right eye");
        assert_eq!(board.display().unwrap().2[0], 0xf800, "and leaves the left one alone");

        let refused = |specs: &[&str]| validate_specs(&specs.iter().map(|s| DeviceSpec::parse(s).unwrap()).collect::<Vec<_>>()).is_err();
        assert!(refused(&["1:2:47:14:gc9d01", "1:2:47:14:gc9d01"]), "one CS cannot select two panels");
        assert!(refused(&["1:2:47:14:gc9d01", "1:2:13:14:gc9d01", "1:2:12:14:gc9d01"]), "there are two slots");
        assert!(refused(&["1:2:47:14:gc9d01", "2:1:41:40:st7735"]) && refused(&["2:1:41:40:st7735", "1:2:47:14:gc9a01"]));
        assert!(refused(&["1:2:47:14:gc9d01", "1:2:13:14:gc9d01", "2:1:41:40:st7735"]));
    }

    /// A mixed pair: the GC9A01's size and label, and software SPI, where each CS picks its panel and both low
    /// reach both.
    #[test]
    fn a_mixed_pair_of_round_panels_takes_software_spi() {
        let specs: Vec<_> = ["1:2:47:14:gc9d01", "1:2:13:14:gc9a01"].map(|s| DeviceSpec::parse(s).unwrap()).into();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert_eq!([board.display_label(0), board.display_label(1)], ["GC9D01 160×160 (SPI)", "GC9A01 240×240 (SPI)"]);
        let draw = |board: &mut ConfigurableBoard, selected: &[u8], pixel: [u8; 2]| {
            let select = |level: bool| selected.iter().map(|&cs| (cs, level)).collect::<Vec<_>>();
            board.gpio_changes(&[(47, true), (13, true)]);
            board.gpio_changes(&select(false));
            for (dc, bytes) in [(false, &[0x11, 0x29, 0x2c][..]), (true, &pixel)] {
                board.gpio_changes(&[(14, dc)]);
                for &byte in bytes { for bit in 0..8 { board.gpio_changes(&[(2, byte & (0x80 >> bit) != 0), (1, true), (1, false)]); } }
            }
            board.gpio_changes(&select(true));
        };
        let shown = |board: &ConfigurableBoard| {
            let ((w, h, first, _), (w2, h2, second, _)) = (board.display().unwrap(), board.extra_display(0, u64::MAX).unwrap());
            assert_eq!(((w, h, first.len()), (w2, h2, second.len())), ((160, 160, 160 * 160), (240, 240, 240 * 240)));
            (first[0], second[239]) // the GC9A01's columns start from the right until B6h or MX
        };
        draw(&mut board, &[13], [0x00, 0x1f]);
        assert_eq!(shown(&board), (0, 0x001f), "only the second panel");
        draw(&mut board, &[47], [0xf8, 0x00]);
        assert_eq!(shown(&board), (0xf800, 0x001f), "only the first panel");
        draw(&mut board, &[47, 13], [0x07, 0xe0]);
        assert_eq!(shown(&board), (0x07e0, 0x07e0), "both");
    }

    /// Clock 40 bytes into the bit-banged panel, one CS pulse.
    fn clock_40_bytes(board: &mut ConfigurableBoard) {
        board.gpio_changes(&[(41, false)]);
        for byte in 0..40u8 {
            for bit in 0..8 {
                let level = byte & (0x80 >> bit) != 0;
                board.gpio_changes(&[(1, level), (2, true), (2, false)]);
            }
        }
    }

    /// `--buslog` is what turns the decoded transactions on: without it nothing is recorded, and
    /// with it the hex stops at 16 bytes instead of printing a whole frame (one full-screen
    /// ILI9341 write used to put 460 KB on a single line).
    #[test]
    fn the_bus_log_is_off_by_default_and_truncates_when_on() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:st7735").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        clock_40_bytes(&mut board);
        let quiet = board.report();
        assert!(!quiet.contains("[buslog]"), "a plain run prints no bus log:\n{quiet}");

        let specs = vec![DeviceSpec::parse("2:1:41:40:st7735").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        board.record_buslog();
        clock_40_bytes(&mut board);
        let loud = board.report();
        assert!(loud.contains("[buslog] dcs: 1 CS transactions"), "{loud}");
        assert!(loud.contains("(40 bytes)"), "the suffix must say what was left out:\n{loud}");
        let line = loud.lines().find(|l| l.contains("#1")).expect("transaction line");
        assert!(line.len() < 40 * 3, "the hex must be truncated, not printed whole: {line}");
    }

    #[test]
    fn pcf8523_bare_board_clock() {
        let specs = vec![DeviceSpec::parse("0:0x68:pcf8523").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000);
        assert!(board.uses_gpio_edges());
        let mut rtc = board.i2c_devices().pop().unwrap().2;
        board.advance_to(3_000_000);
        rtc.start(false); rtc.write(3); rtc.start(true);
        assert_eq!(rtc.read(), 0x83);
    }

    #[test]
    fn adxl345_bare_board_clock() {
        let specs = vec![DeviceSpec::parse("0:0x53:adxl345").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000);
        assert!(board.uses_gpio_edges());
        let mut sensor = board.i2c_devices().pop().unwrap().2;
        sensor.start(false); sensor.write(0x2d); sensor.write(8);
        board.advance_to(10_000);
        sensor.start(false); sensor.write(0x30); sensor.start(true);
        assert_eq!(sensor.read() & 0x80, 0x80);
    }

    /// The board has to store the guest clock: without it `--imu-motion 1` never left its first
    /// frame on a bare board, because the sensor samples `cycle / clock_hz`.
    #[test]
    fn the_guest_clock_reaches_the_sensors() {
        let specs = vec![DeviceSpec::parse("0:0x6a:lsm6ds3").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.set_imu_motion(1), "a custom board accepts the motion selector");
        let mut imu = board.i2c_devices().pop().expect("the LSM6DS3").2;
        let read_xl = |dev: &mut Box<dyn I2cDevice>| -> [u8; 6] {
            dev.start(false); dev.write(0x28); dev.start(true);
            let mut out = [0u8; 6];
            for b in out.iter_mut() { *b = dev.read(); }
            out
        };
        board.advance_to(4_000_000_000);
        let early = read_xl(&mut imu);
        board.advance_to(18_000_000_000);
        let late = read_xl(&mut imu);
        assert_ne!(early, late, "the script must advance with guest time: {early:?} vs {late:?}");
    }

    /// Each QMC part alone on a board must keep the guest clock running. L: continuous via 0x09,
    /// data from 0x00. P: MODE<1:0> = 11 (continuous) in 0x0a (QST 13-52-19 Rev. A §9.2.3 Table 17),
    /// data from 0x01.
    #[test]
    fn qmc5883_guest_clock_and_motion() {
        for (spec, control, value, output) in [("0:0x0d:qmc5883l", 9, 0x0d, 0), ("0:0x2c:qmc5883p", 0x0a, 3, 1)] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(spec).unwrap()], 1_000_000);
            assert!(board.uses_gpio_edges(), "{spec}"); assert!(board.set_imu_motion(1));
            let mut dev = board.i2c_devices().pop().unwrap().2;
            dev.start(false); dev.write(control); dev.write(value); dev.stop();
            let read = |dev: &mut Box<dyn I2cDevice>| -> Vec<u8> {
                dev.start(false); dev.write(output); dev.start(true); let bytes = (0..6).map(|_| dev.read()).collect(); dev.stop(); bytes
            };
            board.advance_to(10_000); let rest = read(&mut dev);
            board.advance_to(5_000_000); let moved = read(&mut dev); assert_ne!(rest, moved, "{spec}");
        }
    }

    #[test]
    fn st_accel_board_clock_reaches_rest_and_motion() {
        for (model, ctrl, output) in [("lis3dh", 0x57, 0xa8), ("lis2dw12", 0x54, 0x28)] {
            for mode in [0, 1] {
                let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("0:0x18:{model}")).unwrap()], 1_000_000);
                assert!(board.set_imu_motion(mode));
                assert!(board.uses_gpio_edges());
                let mut dev = board.i2c_devices().pop().unwrap().2;
                dev.start(false); dev.write(0x20); dev.write(ctrl);
                let sample = |d: &mut Box<dyn I2cDevice>| -> [u8; 6] {
                    d.start(false); d.write(output); d.start(true);
                    let mut out = [0; 6]; for b in &mut out { *b = d.read(); } out
                };
                board.advance_to(1_000_000); let rest = sample(&mut dev);
                if mode == 0 { assert!(i16::from_le_bytes([rest[4], rest[5]]) > 0, "{model} must sample positive gravity at rest"); }
                board.advance_to(5_000_000); let later = sample(&mut dev);
                if mode == 0 { assert_eq!(rest, later); } else { assert_ne!(rest, later, "{model} motion must advance"); }
            }
        }
    }

    #[test]
    fn lis2mdl_board_clock_reaches_motion() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x1e:lis2mdl").unwrap()], 1_000_000);
        assert!(board.set_imu_motion(1)); assert!(board.uses_gpio_edges());
        let mut dev = board.i2c_devices().pop().unwrap().2;
        dev.start(false); dev.write(0x60); dev.write(0);
        let sample = |d: &mut Box<dyn I2cDevice>| -> [u8; 6] {
            d.start(false); d.write(0x68); d.start(true);
            let mut out = [0; 6]; for b in &mut out { *b = d.read(); } out
        };
        board.advance_to(1_000_000); let rest = sample(&mut dev);
        board.advance_to(5_000_000); assert_ne!(sample(&mut dev), rest);
    }

    #[test]
    fn lsm303dlhc_guest_clock_reaches_both_dies() {
        for (spec, control, value, output) in [
            ("0:0x19:lsm303dlhc-accel", 0x20, 0x57, 0xa8),
            ("0:0x1e:lsm303dlhc-mag", 0x02, 0, 0x03),
        ] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(spec).unwrap()], 1_000_000);
            assert!(board.uses_gpio_edges());
            assert!(board.set_imu_motion(1));
            let mut dev = board.i2c_devices().pop().unwrap().2;
            dev.start(false); dev.write(control); dev.write(value); dev.stop();
            let read = |dev: &mut Box<dyn I2cDevice>| -> Vec<u8> {
                dev.start(false); dev.write(output); dev.start(true);
                let result = (0..6).map(|_| dev.read()).collect(); dev.stop(); result
            };
            board.advance_to(5_000_000); let early = read(&mut dev);
            board.advance_to(18_000_000); let late = read(&mut dev);
            assert_ne!(early, late, "{spec}");
        }
    }

    #[test]
    fn max30100_board_needs_guest_clock() {
        let board = ConfigurableBoard::new(vec![DeviceSpec::parse("0:0x57:max30100").unwrap()], 1_000_000);
        assert!(board.uses_gpio_edges());
    }

    /// `display_frames` divides bits by eight and bytes by 1024; a whole 128x64 frame is one frame,
    /// not 128. Nothing caught the divisor before.
    #[test]
    fn a_whole_mono_frame_counts_as_one_frame() {
        let specs = vec![DeviceSpec::parse("0:0x3c:sh1106").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        {
            let mut oled = board.i2c_devices().pop().expect("the SH1106").2;
            for page in 0..8u8 {
                oled.start(false);
                for b in [0x00u8, 0xB0 | page, 0x00, 0x10] { oled.write(b); }
                oled.stop();
                oled.start(false);
                oled.write(0x40);
                for _ in 0..128 { oled.write(0xFF); }
                oled.stop();
            }
        }
        assert_eq!(board.display_frames(), 1, "eight pages of 128 bytes is one 128x64 frame");
    }

    /// The NT7534 carries the TG12864R glass, whose first visible column is GDDRAM column 1, not
    /// the SH1106's 2. Building it with `MonoPanel::new()` left the suite green, so the left edge
    /// is checked through the board rather than on the panel alone.
    #[test]
    fn the_board_wires_the_nt7534_glass_at_column_one() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:nt7534").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        // CS low, RS low, then page 0 / column 1; RS high for one byte with every pixel lit.
        board.gpio_changes(&[(41, false), (40, false)]);
        for cmd in [0xB0u8, 0x01, 0x10] {
            for bit in 0..8 {
                let level = cmd & (0x80 >> bit) != 0;
                board.gpio_changes(&[(1, level), (2, true), (2, false)]);
            }
        }
        board.gpio_changes(&[(40, true)]);
        for bit in 0..8 {
            let level = (0x80u8 >> bit) != 0;
            board.gpio_changes(&[(1, level), (2, true), (2, false)]);
        }
        let d = board.display().expect("the mono panel");
        assert_ne!(d.2[0], 0, "GDDRAM column 1 is the left edge of this glass");
    }

    #[test]
    fn st7920_takes_three_distinct_gpios_and_its_own_slot() {
        assert_eq!(DeviceSpec::parse("18:23:5:ST7920").unwrap(), DeviceSpec::St7920 { sclk: 18, mosi: 23, cs: 5 });
        assert_eq!(DeviceSpec::parse("48:47:46:st7920").unwrap(), DeviceSpec::St7920 { sclk: 48, mosi: 47, cs: 46 });
        for bad in ["18:23:st7920", "18:23:5:4:st7920", "18:18:5:st7920", "18:23:23:st7920", "2:10:255:st7920", "49:23:5:st7920", "18:x:5:st7920"] {
            assert!(DeviceSpec::parse(bad).is_err(), "{bad}");
        }
        let specs = |list: &[&str]| list.iter().map(|s| DeviceSpec::parse(s).unwrap()).collect::<Vec<_>>();
        assert!(validate_specs(&specs(&["18:23:5:st7920", "12:11:10:st7920"])).is_err(), "one ST7920 slot");
        let bare = ConfigurableBoard::new(Vec::new(), 1_000_000_000);
        assert!(!bare.uses_gpio_edges() && !bare.uses_spi_pins());
        let board = ConfigurableBoard::new(specs(&["18:23:5:st7920"]), 1_000_000_000);
        assert!(board.uses_gpio_edges() && board.uses_spi_pins(), "software or hardware SPI");
        assert_eq!(board.report(), "[emu] st7920: 0 GDRAM words, display off, graphics off\n");
        let board = ConfigurableBoard::new(specs(&["2:1:41:40:nt7534", "18:23:5:st7920"]), 1_000_000_000);
        assert_eq!((board.display_label(1), board.extra_displays()), ("ST7920 128×64 (serial)", 1));
        assert_eq!(board.extra_display(0, u64::MAX).map(|d| (d.0, d.1, d.2.len(), d.3)), Some((128, 64, 128 * 64, 0)));
        assert!(board.extra_display(0, 0).is_none(), "an idle panel copies nothing");
    }

    /// U8g2 2.36.18 `U8G2_ST7920_128X64_F_SW_SPI(clock 18, data 23, cs 5)` and `_HW_SPI(cs 5)`:
    /// `begin()` (`u8x8_d_st7920_init_seq`, `clearDisplay`'s blank frame, `powersave0_seq`), then
    /// `sendBuffer()` of a drawn buffer. Each instruction goes out as `u8x8_cad_st7920_spi` sends it
    /// (0xF8, high nibble, low nibble; data after one 0xFA), each `DRAW_TILE` as
    /// `u8x8_d_st7920_common` does (0x3E twice, then per row Y and X, rows 32..63 at Y - 32 and
    /// X + 8). Bit-banged as `u8x8_byte_4wire_sw_spi` at spi_mode 3 (data, SCLK low, SCLK high), or
    /// with SPI2 on SCLK 18 / MOSI 23; CS is a GPIO held high for every transfer.
    fn u8g2_st7920(board: &mut ConfigurableBoard, hardware: bool, cs_level: bool, buf: &[u8; 1024]) {
        let routes = SpiPins { sclk: 1 << 18, mosi: 1 << 23, miso: None, cs: 0 };
        let send = |board: &mut ConfigurableBoard, bytes: &[u8]| {
            if hardware { board.spi_transfer_pins(2, routes, bytes, 0); return; }
            for &b in bytes { for i in 0..8 { board.gpio_changes(&[(23, b & (0x80 >> i) != 0), (18, false), (18, true)]); } }
        };
        let cmd = |board: &mut ConfigurableBoard, c: u8| send(board, &[0xf8, c & 0xf0, c << 4]);
        let data = |board: &mut ConfigurableBoard, d: &[u8]| send(board, &[&[0xfa][..], &d.iter().flat_map(|b| [b & 0xf0, b << 4]).collect::<Vec<_>>()].concat());
        let frame = |board: &mut ConfigurableBoard, buf: &[u8; 1024]| for tile_row in 0..8usize {
            let (y, x) = if tile_row * 8 >= 32 { (tile_row * 8 - 32, 8) } else { (tile_row * 8, 0) };
            board.gpio_changes(&[(5, cs_level)]);
            cmd(board, 0x3e); cmd(board, 0x3e);
            for i in 0..8 {
                cmd(board, 0x80 | (y + i) as u8); cmd(board, 0x80 | x);
                data(board, &buf[(tile_row * 8 + i) * 16..][..16]);
            }
            board.gpio_changes(&[(5, false)]);
        };
        board.gpio_changes(&[(5, false), (18, true)]);
        board.gpio_changes(&[(5, cs_level)]);
        for c in [0x38, 0x08, 0x06, 0x02, 0x01] { cmd(board, c); }
        board.gpio_changes(&[(5, false)]);
        frame(board, &[0; 1024]);
        board.gpio_changes(&[(5, cs_level)]);
        for c in [0x38, 0x0c] { cmd(board, c); }
        board.gpio_changes(&[(5, false)]);
        frame(board, buf);
    }

    /// The pixels of `u8g2_ll_hvline_horizontal_right_lsb`'s buffer: row y at y * 16, x MSB first.
    fn u8g2_buffer(pixels: &[(usize, usize)]) -> [u8; 1024] {
        let mut buf = [0u8; 1024];
        for &(x, y) in pixels { buf[y * 16 + x / 8] |= 0x80 >> (x % 8); }
        buf
    }

    #[test]
    fn u8g2_draws_on_an_st7920_bit_banged_and_over_hardware_spi() {
        // Corners, a line along row 31 and the first pixel of row 32: the halves meet there.
        let mut pixels = vec![(0, 0), (127, 0), (64, 32), (0, 63), (127, 63)];
        pixels.extend((10..=20).map(|x| (x, 31)));
        pixels.sort_by_key(|&(x, y)| (y, x));
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("18:23:5:st7920").unwrap()], 1_000_000_000);
            u8g2_st7920(&mut board, hardware, true, &u8g2_buffer(&pixels));
            let (w, h, px, version) = board.display().unwrap();
            let lit: Vec<(usize, usize)> = px.iter().enumerate().filter(|p| *p.1 != 0).map(|(i, _)| (i % 128, i / 128)).collect();
            assert_eq!((w, h, lit), (128, 64, pixels.clone()), "hardware {hardware}");
            assert_eq!((version, board.display_version()), (2 * 512 + 2, 2 * 512 + 2), "two whole frames, display on and graphics on");
            assert_eq!(board.display_frames(), 2);
            assert!(board.report().contains("[emu] st7920: 1024 GDRAM words, display on, graphics on\n"), "{}", board.report());
        }
    }

    /// CS is active high: the same stream with CS left low, or a host on other wires, draws nothing.
    #[test]
    fn an_st7920_ignores_a_low_cs_and_other_wires() {
        let buf = u8g2_buffer(&[(0, 0)]);
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("18:23:5:st7920").unwrap()], 1_000_000_000);
            u8g2_st7920(&mut board, hardware, false, &buf);
            assert_eq!(board.display().unwrap().3, 0, "hardware {hardware}");
        }
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("12:11:5:st7920").unwrap()], 1_000_000_000);
        u8g2_st7920(&mut board, true, true, &buf);
        assert_eq!(board.display().unwrap().3, 0, "SPI2 on SCLK 18 / MOSI 23 is not this panel's wires");
    }

    /// GxEPD2 1.6.9 `GxEPD2_426_GDEQ0426T82` on SCLK 12, MOSI 11, CS 10, D/C 9, RST 8, BUSY 7: reset, one
    /// byte at the top left and one at the bottom right, and a full refresh.
    fn gxepd2_ssd1677(board: &mut ConfigurableBoard, hardware: bool, cs: bool) {
        for (pin, level) in [(8, true), (8, false), (8, true), (10, cs)] { board.gpio_output_at(0, &[(pin, level)], 0, 0); }
        for (cmd, data) in [(0x11u8, &[1u8][..]), (0x44, &[0, 0, 7, 0]), (0x45, &[0xdf, 1, 0xdf, 1]), (0x4e, &[0, 0]), (0x4f, &[0xdf, 1]), (0x24, &[0x7f]),
            (0x44, &[0x18, 3, 0x1f, 3]), (0x45, &[0, 0, 0, 0]), (0x4e, &[0x18, 3]), (0x4f, &[0, 0]), (0x24, &[0xfe]), (0x22, &[0xf7]), (0x20, &[])] {
            for (dc, bytes) in [(false, &[cmd][..]), (true, data)] {
                board.gpio_output_at(0, &[(9, dc)], 0, 0);
                if hardware {
                    board.spi_transfer_pins(2, SpiPins { sclk: 1 << 12, mosi: 1 << 11, cs: if cs { 0 } else { 1 << 10 }, ..Default::default() }, bytes, 0);
                    continue;
                }
                for &b in bytes { for bit in 0..8 { board.gpio_output_at(0, &[(11, b & (0x80 >> bit) != 0), (12, true), (12, false)], 0, 0); } }
            }
        }
        board.gpio_output_at(0, &[(10, true)], 0, 0);
    }

    #[test]
    fn gxepd2_draws_on_an_ssd1677_and_waits_for_busy() {
        for hardware in [false, true] {
            let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("12:11:10:9:8:7:ssd1677").unwrap()], 1_000_000);
            assert!(board.uses_gpio_edges() && board.uses_spi_pins());
            assert_eq!((board.input_levels(), board.next_deadline()), (vec![(7, false)], None));
            gxepd2_ssd1677(&mut board, hardware, false);
            assert_eq!(board.take_edges(), [BoardEdge { cycle: 0, pin: 7, level: true }], "hardware {hardware}");
            assert_eq!((board.input_levels(), board.next_deadline(), board.display_version()), (vec![(7, true)], Some(4_000_000), 0));
            board.advance_to(4_000_010);
            assert_eq!(board.take_edges(), [BoardEdge { cycle: 4_000_000, pin: 7, level: false }], "the edge keeps its own cycle");
            let (w, h, px, version) = board.display().unwrap();
            let black: Vec<_> = px.iter().enumerate().filter(|p| *p.1 == 0).map(|(i, _)| i).collect();
            assert_eq!((w, h, black), (800, 480, vec![0, 800 * 480 - 1]), "hardware {hardware}");
            assert_eq!((version, board.display_version(), board.display_frames()), (1, 1, 1));
            assert_eq!(board.report(), "[emu] ssd1677: 1 refreshes, 2 RAM bytes\n");
            for (spec, cs, why) in [("12:11:10:9:8:7:ssd1677", true, "CS high"), ("13:11:10:9:8:7:ssd1677", false, "SCLK elsewhere"), ("12:13:10:9:8:7:ssd1677", false, "MOSI elsewhere"),
                ("12:11:10:13:8:7:ssd1677", false, "D/C elsewhere")] {
                let mut other = ConfigurableBoard::new(vec![DeviceSpec::parse(spec).unwrap()], 1_000_000);
                gxepd2_ssd1677(&mut other, hardware, cs);
                other.advance_to(10_000_000);
                assert!(!other.display().unwrap().2.contains(&0), "{why}, hardware {hardware}");
            }
        }
    }

    #[test]
    fn ssd1677_spi_busy_rising_edge_reaches_gpio_trace_at_current_cycle() {
        use crate::observers::gpio_trace::GpioTrace;
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("12:11:10:9:8:7:ssd1677").unwrap()], 240_000_000);
        let pins = SpiPins { sclk: 1 << 12, mosi: 1 << 11, cs: 1 << 10, ..Default::default() };
        let mut trace = GpioTrace::new(16, &[7], 240_000_000);
        trace.settle(200_000_000);
        board.advance_to(240_000_000);
        board.spi_transfer_pins(2, pins, &[0x12], 0);
        for edge in board.take_edges() { trace.record(edge.cycle, edge.pin, edge.level); }
        trace.finish();
        assert_eq!(trace.late(), 0);
        assert_eq!(trace.edges().map(|e| (e.cycle, e.pin, e.level)).collect::<Vec<_>>(), [(240_000_000, 7, true)]);
    }

    /// Deep sleep holds BUSY; only the RST wire ends it.
    #[test]
    fn an_ssd1677_wakes_on_its_reset_wire() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("12:11:10:9:8:7:ssd1677").unwrap()], 1_000_000);
        let pins = SpiPins { sclk: 1 << 12, mosi: 1 << 11, cs: 1 << 10, ..Default::default() };
        board.gpio_output_at(5, &[(9, false)], 0, 0);
        board.spi_transfer_pins(2, pins, &[0x10], 0);
        board.gpio_output_at(6, &[(9, true)], 0, 0);
        board.spi_transfer_pins(2, pins, &[1], 0);
        assert!(board.report().contains("deep sleep"));
        for (cycle, level) in [(20, true), (21, false), (22, true)] { board.gpio_output_at(cycle, &[(8, level)], 0, 0); }
        assert_eq!(board.take_edges(), [BoardEdge { cycle: 6, pin: 7, level: true }, BoardEdge { cycle: 22, pin: 7, level: false }]);
        // SWRESET is timed from the pin write before it.
        board.gpio_output_at(1000, &[(9, false)], 0, 0);
        board.spi_transfer_pins(2, pins, &[0x12], 0);
        assert_eq!(board.next_deadline(), Some(2000));
    }

    #[test]
    fn an_ssd1677_takes_six_gpios_and_its_own_slot() {
        assert_eq!(DeviceSpec::parse("12:11:10:9:8:7:SSD1677").unwrap(), DeviceSpec::Ssd1677 { sclk: 12, mosi: 11, cs: 10, dc: 9, rst: 8, busy: 7 });
        for bad in ["12:11:10:9:ssd1677", "12:11:10:9:8:8:ssd1677", "12:11:10:9:8:12:ssd1677", "12:11:10:9:8:49:ssd1677", "12:11:10:9:8:x:ssd1677"] {
            assert!(DeviceSpec::parse(bad).is_err(), "{bad}");
        }
        let specs = |list: &[&str]| list.iter().map(|s| DeviceSpec::parse(s).unwrap()).collect::<Vec<_>>();
        assert!(validate_specs(&specs(&["12:11:10:9:8:7:ssd1677", "1:2:3:4:5:6:ssd1677"])).is_err(), "one SSD1677 slot");
        let mut board = ConfigurableBoard::new(specs(&["2:1:41:40:nt7534", "12:11:10:9:8:7:ssd1677"]), 1_000_000);
        assert_eq!((board.display_label(1), board.extra_displays()), ("SSD1677 800×480 e-paper (SPI)", 1));
        assert!(board.extra_display(0, 0).is_none(), "an idle panel copies nothing");
        board.record_buslog();
        gxepd2_ssd1677(&mut board, false, false);
        board.advance_to(4_000_000);
        assert!(matches!(board.extra_display(0, 0), Some((800, 480, px, 1)) if px.len() == 800 * 480));
        assert!(board.report().contains("[buslog] ssd1677: 1 CS transactions (MSB-first)"), "{}", board.report());
    }

    /// Behind another panel the ST7920 is an extra display whose counter moves with its writes.
    #[test]
    fn an_st7920_behind_another_panel_moves_its_slots_counter() {
        let specs = ["2:1:41:40:nt7534", "18:23:5:st7920"].map(|s| DeviceSpec::parse(s).unwrap()).to_vec();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        u8g2_st7920(&mut board, false, true, &u8g2_buffer(&[(3, 40)]));
        let (w, h, px, version) = board.extra_display(0, 0).expect("the ST7920 slot moved");
        assert_eq!((w, h, version, board.display_version()), (128, 64, 2 * 512 + 2, 0), "the NT7534 in slot 0 did not");
        assert_eq!(px.iter().position(|&p| p != 0), Some(40 * 128 + 3));
    }

    /// The GP-SPI transaction log is `--buslog`-only. A CO5300 panel clocks megabytes of pixels
    /// through `spi_transfer`, so a plain run must record nothing and print no `[buslog]` section.
    #[test]
    fn the_gp_spi_log_is_off_unless_asked() {
        let tx = [0x02u8, 0x00, 0x2c, 0x00];
        let specs = vec![DeviceSpec::parse("2:368:448:16:co5300").unwrap()];
        let mut quiet = ConfigurableBoard::new(specs, 1_000_000_000);
        quiet.spi_transfer(2, &tx, 0);
        let report = quiet.report();
        assert_eq!(quiet.recorded_transactions(), 0, "a plain run must hold no transaction bytes");
        assert!(!report.contains("gpspi"), "a plain run prints no GP-SPI log:\n{report}");

        let specs = vec![DeviceSpec::parse("2:368:448:16:co5300").unwrap()];
        let mut loud = ConfigurableBoard::new(specs, 1_000_000_000);
        loud.record_buslog();
        loud.spi_transfer(2, &tx, 0);
        let report = loud.report();
        assert_eq!(loud.recorded_transactions(), 1, "with --buslog the transaction is kept");
        assert!(report.contains("gpspi"), "with --buslog the transactions show:\n{report}");
    }

    /// The `co5300` slot prints what the firmware set: sleep, display on/off and the `0x51` value.
    #[test]
    fn the_co5300_panel_report_shows_its_display_state() {
        let specs = vec![DeviceSpec::parse("2:466:466:6:co5300").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.report().contains("[emu] panel: 0 frames, 466x466, display off, asleep, brightness 0\n"), "{}", board.report());
        assert_eq!(board.display_state(), Some((false, true, 0)));
        let wake: [&[u8]; 4] = [&[0x02, 0, 0x11, 0], &[0x02, 0, 0x29, 0], &[0x02, 0, 0x51, 0, 0x80], &[0x02, 0, 0x2c, 0]];
        for tx in wake { board.spi_transfer(2, tx, 0); }
        assert!(board.report().contains("[emu] panel: 1 frames, 466x466, display on, awake, brightness 128\n"), "{}", board.report());
        assert_eq!(board.display_state(), Some((true, false, 128)), "(display on, asleep, brightness)");
    }

    /// The `co5300` slot shows frame memory only while the panel is awake with its display on.
    #[test]
    fn the_co5300_panel_is_black_until_awake_and_on() {
        let specs = vec![DeviceSpec::parse("2:466:466:6:co5300").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        board.spi_transfer(2, &[0x32, 0, 0x2c, 0, 0x12, 0x34], 0);
        assert_eq!(board.display().unwrap().2[0], 0, "asleep, with the display off");
        for tx in [[0x02, 0, 0x11, 0], [0x02, 0, 0x29, 0]] { board.spi_transfer(2, &tx, 0); }
        assert_eq!(board.display().unwrap().2[0], 0x1234);
        let version = board.display_version();
        board.spi_transfer(2, &[0x02, 0, 0x28, 0], 0);
        assert_eq!(board.display().unwrap().2[0], 0, "display off");
        assert_ne!(board.display_version(), version, "the page's counter moves without a drawing");
        assert_eq!(board.display().unwrap().3, board.display_version());
    }

    /// A TFT in the first slot and an SH1106 in the second: a command that changes the picture
    /// without drawing moves the counter of the slot it reaches, so the page gets it.
    #[test]
    fn a_command_that_changes_the_picture_moves_its_slots_counter() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:ili9341").unwrap(), DeviceSpec::parse("0:0x3c:sh1106").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let clock = |board: &mut ConfigurableBoard, byte: u8| {
            for bit in 0..8 { board.gpio_changes(&[(1, byte & (0x80 >> bit) != 0), (2, true), (2, false)]); }
        };
        board.gpio_changes(&[(41, false)]);
        clock(&mut board, 0x11);
        assert_eq!(board.display_version(), 0, "awake, but still off: nothing changed on the glass");
        clock(&mut board, 0x29);
        assert_eq!((board.display_version(), board.display().unwrap().3), (1, 1), "display on, no pixel written");

        let (_, _, _, version) = board.extra_display(0, u64::MAX).expect("the OLED is slot 1");
        let mut oled = board.i2c_devices().into_iter().find(|(_, addr, _)| *addr == 0x3c).expect("SH1106").2;
        oled.start(false);
        for byte in [0x00u8, 0xA7] { oled.write(byte); }
        oled.stop();
        let (_, _, pixels, now) = board.extra_display(0, version).expect("inversion is a new picture");
        assert_ne!(now, version);
        assert!(pixels.iter().all(|&p| p == 0xFFFF), "a blank RAM, inverted");
    }

    /// With a CO5300 in the first slot, the TFT is an extra slot, and `slot_frame` serves its
    /// counter: DISPOFF and MADCTL have to reach the page through `extra_display` too.
    #[test]
    fn a_tft_behind_the_co5300_moves_its_slots_counter_without_a_drawing() {
        let specs = vec![DeviceSpec::parse("2:368:448:16:co5300").unwrap(), DeviceSpec::parse("2:1:41:40:ili9341").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        let clock = |board: &mut ConfigurableBoard, byte: u8| {
            for bit in 0..8 { board.gpio_changes(&[(1, byte & (0x80 >> bit) != 0), (2, true), (2, false)]); }
        };
        board.gpio_changes(&[(41, false), (40, false)]);
        for cmd in [0x11, 0x29] { clock(&mut board, cmd); }
        let (_, _, _, version) = board.extra_display(0, u64::MAX).expect("the TFT is slot 1");
        assert_eq!(version, 1, "display on, no pixel written");
        clock(&mut board, 0x28);
        let (_, _, _, now) = board.extra_display(0, version).expect("DISPOFF is a new picture");
        assert_eq!(now, 2);
        clock(&mut board, 0x36);
        board.gpio_changes(&[(40, true)]);
        clock(&mut board, 0x60);
        let (_, _, _, now) = board.extra_display(0, now).expect("so is a new MADCTL");
        assert_eq!(now, 3);
        assert_eq!(board.display_version(), 0, "the CO5300's counter stays where it was");
    }

    /// An NT7534 alone is slot 0: `display()` builds its frame through `mono_display`, while
    /// `display_version()` reads the panel directly, and the two have to agree.
    #[test]
    fn an_nt7534_alone_reports_the_counter_the_page_reads() {
        let specs = vec![DeviceSpec::parse("2:1:41:40:nt7534").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        board.gpio_changes(&[(41, false), (40, false)]);
        for bit in 0..8 { board.gpio_changes(&[(1, 0xA7u8 & (0x80 >> bit) != 0), (2, true), (2, false)]); }
        assert_eq!(board.display_version(), 1, "inversion, no byte written");
        let (_, _, pixels, version) = board.display().expect("the mono panel");
        assert_eq!(version, board.display_version());
        assert!(pixels.iter().all(|&p| p == 0xFFFF), "a blank RAM, inverted");
    }

    /// The board has to hand its shared motion to the sensor it wires. Constructing the BMM150
    /// without it left `--imu-motion` doing nothing on a bare board, and a test that reads the
    /// board's own motion field cannot see that.
    #[test]
    fn the_board_hands_its_clock_to_the_magnetometer() {
        let specs = vec![DeviceSpec::parse("1:0x10:bmm150").unwrap()];
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        assert!(board.set_imu_motion(1), "the selector is accepted");
        let mut mag = board.i2c_devices().pop().expect("the BMM150").2;
        mag.start(false); mag.write(0x4b); mag.write(0x01); mag.stop();   // power control: on
        let read = |dev: &mut Box<dyn I2cDevice>| -> [u8; 6] {
            dev.start(false); dev.write(0x42); dev.start(true);
            let mut out = [0u8; 6];
            for b in out.iter_mut() { *b = dev.read(); }
            out
        };
        let early = read(&mut mag);
        board.advance_to(10_000_000_000);
        let late = read(&mut mag);
        assert_ne!(early, late, "10 s of guest time must turn the field: {early:?} vs {late:?}");
    }

    /// The GPIO output and enable words as the S3 bus hands them to the board: one call per
    /// register write, the changes in pin order (esp-periph `Gpio::note_out`).
    struct Gpio { out: u64, en: u64 }
    impl Gpio {
        fn write(&mut self, board: &mut ConfigurableBoard, out: u64, en: u64) {
            let (old, new) = (self.out & self.en, out & en);
            let changes: Vec<(u8, bool)> = (0..64u8).filter(|&p| (old ^ new) >> p & 1 != 0).map(|p| (p, new >> p & 1 != 0)).collect();
            (self.out, self.en) = (out, en);
            board.gpio_output_at(0, &changes, en, out);
        }
        fn set(&mut self, board: &mut ConfigurableBoard, mask: u64) { self.write(board, self.out | mask, self.en); }
        fn clr(&mut self, board: &mut ConfigurableBoard, mask: u64) { self.write(board, self.out & !mask, self.en); }
    }

    /// A shield's wiring: WR 11 between the data pins, CS in the upper bank, data out of order.
    const SPEC_8080: &str = "11:10:38:12:13:4:5:17:18:8:3";
    const D8080: [u8; 8] = [12, 13, 4, 5, 17, 18, 8, 3];
    const WR: u64 = 1 << 11; const RS: u64 = 1 << 10; const CS: u64 = 1 << 38;
    fn data_mask(byte: u8) -> u64 { (0..8).filter(|i| byte >> i & 1 != 0).map(|i| 1u64 << D8080[i]).sum() }
    const DATA: u64 = 1 << 12 | 1 << 13 | 1 << 4 | 1 << 5 | 1 << 17 | 1 << 18 | 1 << 8 | 1 << 3;

    /// TFT_eSPI 2.5.43 Processors/TFT_eSPI_ESP32_S3.h, TFT_PARALLEL_8_BIT with D0 and WR below 32:
    /// `tft_Write_8(C)` is `GPIO.out_w1tc = GPIO_DIR_MASK | WR; GPIO.out_w1ts = set_mask(C); WR_H`.
    fn tft_write_8(gpio: &mut Gpio, board: &mut ConfigurableBoard, c: u8) {
        gpio.clr(board, DATA | WR); gpio.set(board, data_mask(c)); gpio.set(board, WR);
    }
    /// `writecommand`/`writedata`: CS_L, DC_C or DC_D, the bytes, CS_H.
    fn tft_send(gpio: &mut Gpio, board: &mut ConfigurableBoard, rs: bool, bytes: &[u8]) {
        gpio.clr(board, CS);
        if rs { gpio.set(board, RS) } else { gpio.clr(board, RS) }
        for &b in bytes { tft_write_8(gpio, board, b); }
        gpio.set(board, CS);
    }
    /// `init()`: every line an output, CS, WR and RS high.
    fn wired_8080(model: &str) -> (ConfigurableBoard, Gpio) {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse(&format!("{SPEC_8080}:{model}")).unwrap()], 1_000_000_000);
        let mut gpio = Gpio { out: 0, en: 0 };
        gpio.write(&mut board, CS | WR | RS, DATA | WR | RS | CS);
        (board, gpio)
    }

    #[test]
    fn an_8080_spec_names_each_of_its_eleven_wires() {
        assert_eq!(DeviceSpec::parse(&format!("{SPEC_8080}:ili9488")).unwrap(),
                   DeviceSpec::Dcs8080 { wr: 11, rs: 10, cs: 38, data: D8080, model: "ili9488" });
        for bad in ["11:10:38:12:13:4:5:17:18:8:3:st7735", "11:10:38:12:13:4:5:17:18:8:49:ili9341", "11:10:38:12:13:4:5:17:18:8:x:ili9341",
                    "11:10:38:12:13:4:5:17:18:8:11:ili9341", "11:10:38:12:13:4:5:17:18:8:ili9341"] {
            assert!(DeviceSpec::parse(bad).is_err(), "{bad}");
        }
        let specs = [DeviceSpec::parse(&format!("{SPEC_8080}:ili9341")).unwrap(), DeviceSpec::parse("2:1:41:40:st7735").unwrap()];
        assert!(validate_specs(&specs).is_err(), "one DCS panel slot");
    }

    /// A TFT_eSPI parallel write sequence on noncontiguous pins draws two pixels; the label says 8080.
    #[test]
    fn tft_espi_parallel_writes_reach_an_8080_panel() {
        let (mut board, mut gpio) = wired_8080("ili9341");
        assert_eq!((board.display_label(0), board.display().unwrap().0), ("ILI9341 240×320 (8080)", 240));
        for (rs, bytes) in [(false, &[0x11][..]), (false, &[0x3a]), (true, &[0x55]), (false, &[0x2a]), (true, &[0, 0, 0, 1]),
                            (false, &[0x2b]), (true, &[0, 0, 0, 0]), (false, &[0x2c]), (true, &[0xf8, 0x00, 0x07, 0xe0])] {
            tft_send(&mut gpio, &mut board, rs, bytes);
        }
        let tft = board.tft.as_ref().unwrap();
        assert_eq!((&tft.gram[..3], tft.pixels_written, tft.sleeping), (&[0xf800, 0x07e0, 0][..], 2, false));
    }

    #[test]
    fn an_8080_panel_ignores_strobes_while_cs_is_high() {
        let (mut board, mut gpio) = wired_8080("ili9486");
        tft_send(&mut gpio, &mut board, false, &[0x2c]);
        gpio.set(&mut board, RS);
        for b in [0xf8, 0, 0] { tft_write_8(&mut gpio, &mut board, b); }
        assert_eq!(board.tft.as_ref().unwrap().pixels_written, 0, "CS high: no byte reaches the panel");
        tft_send(&mut gpio, &mut board, true, &[0, 0, 0xf8]);
        assert_eq!((board.tft.as_ref().unwrap().gram[0], board.tft.as_ref().unwrap().pixels_written), (0x001f, 1));
    }

    /// RS low makes a byte a command and RS high a parameter or pixel: 0x2a sent with RS high is half a pixel.
    #[test]
    fn rs_selects_command_or_data_on_an_8080_panel() {
        let (mut board, mut gpio) = wired_8080("ili9341");
        tft_send(&mut gpio, &mut board, false, &[0x3a]); tft_send(&mut gpio, &mut board, true, &[0x55]);
        tft_send(&mut gpio, &mut board, false, &[0x2c]);
        tft_send(&mut gpio, &mut board, true, &[0x2a, 0xf8, 0x2a, 0x00]);
        assert_eq!(&board.tft.as_ref().unwrap().gram[..2], &[0x2af8, 0x2a00]);
        tft_send(&mut gpio, &mut board, false, &[0x2a]); tft_send(&mut gpio, &mut board, true, &[0, 5, 0, 5]);
        tft_send(&mut gpio, &mut board, false, &[0x2c]); tft_send(&mut gpio, &mut board, true, &[0x12, 0x34]);
        assert_eq!(board.tft.as_ref().unwrap().gram[5], 0x1234, "0x2a with RS low set the column window");
    }

    /// A line is high only when it is enabled and set. TFT_eSPI's `busDir` releases the data lines
    /// for a read; set bits on a released line latch as 0, and an undriven WR strobes nothing.
    #[test]
    fn an_8080_panel_reads_the_driven_level_of_each_line() {
        let (mut board, mut gpio) = wired_8080("ili9341");
        tft_send(&mut gpio, &mut board, false, &[0x3a]); tft_send(&mut gpio, &mut board, true, &[0x55]);
        tft_send(&mut gpio, &mut board, false, &[0x2c]);
        gpio.clr(&mut board, CS); gpio.set(&mut board, RS);
        gpio.write(&mut board, gpio.out, gpio.en & !(1 << 12 | 1 << 3));        // D0 and D7 released
        tft_write_8(&mut gpio, &mut board, 0xff); tft_write_8(&mut gpio, &mut board, 0xff);
        assert_eq!(board.tft.as_ref().unwrap().gram[0], 0x7e7e, "D0 and D7 undriven");
        gpio.write(&mut board, gpio.out, gpio.en & !WR);                       // WR released, then toggled
        for _ in 0..3 { gpio.clr(&mut board, WR); gpio.set(&mut board, WR); }
        assert_eq!(board.tft.as_ref().unwrap().pixels_written, 1, "an undriven WR is no strobe");
    }

    /// TFT_eSPI's rotation 0, MADCTL 0x48 (MX | BGR) in ILI9341_Rotation.h, ILI9486_Rotation.h and
    /// ILI9488_Rotation.h, is upright on the 8080 shields: pixel (0, 0) shows at the top left.
    #[test]
    fn tft_espi_rotation_0_is_upright_on_8080_panels() {
        for model in ["ili9341", "ili9486", "ili9488"] {
            let (mut board, mut gpio) = wired_8080(model);
            for (rs, bytes) in [(false, &[0x11][..]), (false, &[0x29]), (false, &[0x3a]), (true, &[0x55]), (false, &[0x36]), (true, &[0x48]),
                                (false, &[0x2a]), (true, &[0, 0, 0, 1]), (false, &[0x2b]), (true, &[0, 0, 0, 0]),
                                (false, &[0x2c]), (true, &[0xf8, 0x00, 0x07, 0xe0])] {
                tft_send(&mut gpio, &mut board, rs, bytes);
            }
            let (w, _, pixels, _) = board.display().unwrap();
            let lit: Vec<(usize, u16)> = (0..pixels.len()).filter(|&i| pixels[i] != 0).map(|i| (i, pixels[i])).collect();
            assert_eq!(lit, [(0, 0xf800), (1, 0x07e0)], "{model} ({w} wide): (0, 0) top left, (1, 0) right of it");
        }
    }

    /// The byte is the output after the write, not the order of the change list: a write that raises
    /// WR (GPIO 11) and data on lower and higher pins together latches the new data.
    #[test]
    fn an_8080_byte_comes_from_the_output_words_not_the_change_order() {
        let (mut board, mut gpio) = wired_8080("ili9341");
        tft_send(&mut gpio, &mut board, false, &[0x3a]); tft_send(&mut gpio, &mut board, true, &[0x55]);
        tft_send(&mut gpio, &mut board, false, &[0x2c]);
        gpio.clr(&mut board, CS); gpio.set(&mut board, RS);
        for b in [0x81u8, 0x18] { gpio.clr(&mut board, DATA | WR); gpio.set(&mut board, data_mask(b) | WR); }
        assert_eq!(board.tft.as_ref().unwrap().gram[0], 0x8118);
    }

    /// SO as the guest's GPIO read sees it: what the board drove last, or None once released.
    fn so_level(board: &mut ConfigurableBoard, so: u8, level: &mut Option<bool>) {
        for e in board.take_edges() { if e.pin == so { *level = Some(e.level); } }
        if board.released_inputs().contains(&so) { *level = None; }
    }

    /// Adafruit MAX6675-library 1.1.2 `readCelsius`: CS low; per bit SCLK low, read SO, SCLK high;
    /// CS high. Returns the word and whether SO was let go after CS rose.
    fn read_max6675(board: &mut ConfigurableBoard, (sclk, cs, so): (u8, u8, u8)) -> (u16, bool) {
        let mut level = None;
        let write = |board: &mut ConfigurableBoard, pin: u8, high: bool, level: &mut Option<bool>| {
            board.gpio_output_at(7, &[(pin, high)], 0, 0);
            so_level(board, so, level);
        };
        write(board, cs, false, &mut level);
        let mut word = 0u16;
        for _ in 0..16 {
            write(board, sclk, false, &mut level);
            word = word << 1 | u16::from(level.expect("SO driven while CS is low"));
            write(board, sclk, true, &mut level);
        }
        write(board, cs, true, &mut level);
        (word, level.is_none())
    }

    #[test]
    fn max6675_spec_takes_three_distinct_pins_and_one_device_per_cs() {
        assert_eq!(DeviceSpec::parse("18:5:19:max6675").unwrap(), DeviceSpec::ShiftOut { sclk: 18, cs: 5, so: 19, model: "max6675".into() });
        for bad in ["18:5:max6675", "18:5:19:4:max6675", "18:18:19:max6675", "18:5:5:max6675", "18:5:256:max6675", "a:5:19:max6675"] {
            assert!(DeviceSpec::parse(bad).is_err(), "{bad}");
        }
        let specs = |list: &[&str]| list.iter().map(|s| DeviceSpec::parse(s).unwrap()).collect::<Vec<_>>();
        assert!(validate_specs(&specs(&["18:5:19:max6675", "18:6:19:max6675"])).is_ok(), "two on one SCLK and SO, told apart by CS");
        assert!(validate_specs(&specs(&["18:5:19:max6675", "17:5:16:max6675"])).is_err(), "one CS selects one device");
    }

    #[test]
    fn a_gpio_reader_sees_the_max6675_word_msb_first() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("18:5:19:max6675").unwrap()], 1_000_000_000);
        assert!(board.uses_gpio_edges(), "SO answers through the GPIO edge path");
        assert!(!board.uses_spi_pins(), "hardware SPI routes are not decoded for it");
        assert_eq!(read_max6675(&mut board, (18, 5, 19)), (100 << 3, true), "25 °C, then SO three-state");
        let max = board.max6675(5).expect("the MAX6675 on CS 5");
        assert!(board.max6675(18).is_none());
        max.lock().unwrap().set_temperature(1023.75);
        assert_eq!(read_max6675(&mut board, (18, 5, 19)).0, 0x7ff8, "D15 0, then every reading bit; SCLK was left high");
        max.lock().unwrap().set_temperature(200.5);
        assert_eq!(read_max6675(&mut board, (18, 5, 19)).0 >> 3, 802);
        max.lock().unwrap().set_open(true);
        assert_eq!(read_max6675(&mut board, (18, 5, 19)).0 & 4, 4, "D2: open thermocouple");
        let edge = { board.gpio_output_at(42, &[(5, false)], 0, 0); board.take_edges() };
        assert_eq!(edge, [BoardEdge { cycle: 42, pin: 19, level: false }], "at the cycle of the CS write");
    }

    #[test]
    fn cs_restarts_the_max6675_frame() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("18:5:19:max6675").unwrap()], 1_000_000_000);
        board.max6675(5).unwrap().lock().unwrap().set_temperature(1023.75);
        board.gpio_changes(&[(5, false)]);
        for _ in 0..5 { board.gpio_changes(&[(18, true), (18, false)]); }
        board.take_edges();
        board.gpio_changes(&[(5, true), (5, false)]);
        assert_eq!(board.take_edges().last().map(|e| e.level), Some(false), "D15 again");
        assert!(board.released_inputs().is_empty(), "driven again after the release in the same batch");
        board.gpio_changes(&[(18, true), (18, false)]);
        assert_eq!(board.take_edges().last().map(|e| e.level), Some(true), "then D14");
        // A chip reset mid-frame lets go of SO and starts over at D15.
        board.guest_reset(0, 1);
        assert_eq!(board.released_inputs(), [19]);
        assert_eq!(read_max6675(&mut board, (18, 5, 19)), (0x7ff8, true));
    }

    #[test]
    fn unrelated_pins_and_a_panel_on_the_same_clock_do_not_advance_it() {
        // The panel shares SCLK 18 and has its own CS 41; the second MAX6675 shares SCLK and SO.
        let specs = ["18:23:41:40:st7735", "18:5:19:max6675", "18:6:19:max6675"].map(|s| DeviceSpec::parse(s).unwrap()).to_vec();
        let mut board = ConfigurableBoard::new(specs, 1_000_000_000);
        board.max6675(5).unwrap().lock().unwrap().set_temperature(1.0);
        board.max6675(6).unwrap().lock().unwrap().set_temperature(2.0);
        board.gpio_changes(&[(41, false), (40, false)]);
        for bit in 0..8 { board.gpio_changes(&[(23, 0x29u8 & (0x80 >> bit) != 0), (18, true), (18, false)]); }
        board.gpio_changes(&[(41, true), (2, true), (2, false), (19, true), (40, true)]);
        assert!(board.take_edges().is_empty() && board.released_inputs().is_empty(), "nothing selects a MAX6675");
        assert!(board.tft.as_ref().unwrap().on, "the panel still took DISPON");
        assert_eq!(read_max6675(&mut board, (18, 5, 19)).0, 4 << 3, "CS 5 selects 1 °C");
        board.gpio_changes(&[(5, false)]);
        for _ in 0..3 { board.gpio_changes(&[(18, true), (18, false), (12, true), (12, false), (6, true)]); }
        board.take_edges();
        board.gpio_changes(&[(5, true), (6, false)]);
        assert_eq!(board.take_edges().last().map(|e| e.level), Some(false), "CS 6 drives its own D15");
        assert!(board.released_inputs().is_empty(), "SO stays driven by the device now selected");
        let mut word = 0u16; let mut level = Some(false);
        for _ in 0..16 {
            board.gpio_changes(&[(18, false)]); so_level(&mut board, 19, &mut level);
            word = word << 1 | u16::from(level.unwrap()); board.gpio_changes(&[(18, true)]);
        }
        assert_eq!(word, 8 << 3, "2 °C from the second device");
    }

    #[test]
    fn boards_without_one_drive_no_inputs() {
        let mut board = ConfigurableBoard::new(vec![DeviceSpec::parse("18:23:41:40:st7735").unwrap()], 1_000_000_000);
        board.gpio_output_at(5, &[(41, false), (18, true), (18, false), (41, true)], 0, 0);
        assert!(board.take_edges().is_empty() && board.released_inputs().is_empty());
        board.guest_reset(0, 1);
        assert!(board.released_inputs().is_empty());
        assert!(!ConfigurableBoard::new(vec![DeviceSpec::parse("8:12:ws2812").unwrap()], 1_000_000_000).uses_gpio_edges());
    }
}
