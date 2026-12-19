//! Waveshare ESP32-S3-Touch-AMOLED-1.75: the CO5300 466x466 panel on QSPI, two CST9217 contacts, QMI8658 IMU,
//! PCF85063A clock and AXP2101 power management.
use esp_soc::board::{BoardEdge, BoardModel, PowerInput, VirtualCycle};
use esp_soc::devices::axp2101::{Axp2101, Axp2101Shared, Axp2101State, AXP2101_ADDRESS};
use esp_soc::devices::co5300::Co5300;
use esp_soc::devices::cst92xx::{Cst92xx, Cst92xxContacts, TouchState, CST9217, CST92XX_ADDRESS};
use esp_soc::devices::pcf85063::{Pcf85063, Pcf85063Shared, Pcf85063State, PCF85063_ADDRESS};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// Pins from Waveshare's `examples/arduino/libraries/Mylibrary/pin_config.h`
// (waveshareteam/ESP32-S3-Touch-AMOLED-1.75 at 54816190).
pub const PIN_AMOLED175_SDIO0: u8 = 4;
pub const PIN_AMOLED175_SDIO1: u8 = 5;
pub const PIN_AMOLED175_SDIO2: u8 = 6;
pub const PIN_AMOLED175_SDIO3: u8 = 7;
pub const PIN_AMOLED175_SCLK: u8 = 38;
pub const PIN_AMOLED175_CS: u8 = 12;
pub const PIN_AMOLED175_LCD_RESET: u8 = 39;
pub const PIN_AMOLED175_I2C_SCL: u8 = 14;
pub const PIN_AMOLED175_I2C_SDA: u8 = 15;
pub const PIN_AMOLED175_TOUCH_INT: u8 = 11;
pub const PIN_AMOLED175_TOUCH_RESET: u8 = 40;
pub const PIN_AMOLED175_BOOT: u8 = 0;
/// How long TP_INT stays low for the release report: 1 ms of board cycles.
const RELEASE_PULSE_CYCLES: VirtualCycle = crate::periph::CPU_HZ / 1000;

/// Waveshare ESP32-S3-Touch-AMOLED-1.75: CO5300 on SPI2 in QSPI mode, CST9217 on I2C0.
///
/// The display is the panel's own RAM orientation, as Arduino_GFX draws it at rotation 0. The
/// touch sensor is half a turn from it: Waveshare's LVGL sketches undo that with
/// `setMaxCoordinates(466, 466)` and `setMirrorXY(true, true)` (`06_LVGL_Widgets.ino`), and its
/// ESP-IDF BSP with `mirror_x = 1, mirror_y = 1`. A touch at panel (x, y) is therefore reported
/// as raw (465 - x, 465 - y).
///
/// Two contacts. TP_INT is low while either is down, and falls again for each report that
/// differs from the last (a second contact, a move, one of two lifting), where the real controller
/// pulses the line for every report it makes. The lift of the last contact is a report of its
/// own: the line goes high for a cycle and low again for 1 ms. A contact that lifts before its
/// press was read has the press and then the lift to report, so 1 ms after the lift's report the
/// line falls again, and every 1 ms until the lift has been read: a driver that reads once per
/// falling edge gets both. The QMI8658 is wired at 0x6B (`--imu-motion`).
/// The PCF85063A at 0x51 powers on with the board (2000-01-01, OS set) and counts board time; its
/// INT and CLKOUT pins are not wired.
///
/// The AXP2101 at 0x34 has the battery, USB power and the PWR key as host inputs (`power_input`).
/// The key and the chip's IRQ reach the SoC only through the TCA9554 (schematic
/// `ESP32-S3-Touch-AMOLED-1.75-schematic.pdf`): the key pulls PWRON low and, inverted by T1, drives
/// SYS_OUT on EXIO4 high while it is held; IRQ is EXIO5, low while an enabled interrupt is pending.
/// The expander's own INT pin goes to no GPIO, so firmware polls either the expander or the
/// AXP2101's status. Its other pins are register RAM; the codecs (ES8311 at 0x18, ES7210 at 0x40)
/// are initialization stubs; the SD socket, the `-G` variant's LC76G GNSS and the panel's tear
/// signal are not wired.
pub struct WaveshareAmoled175 {
    pub gpio_events: u64,
    pub panel: Co5300,
    /// The contacts by number, in raw sensor coordinates.
    pub touch_state: Cst92xxContacts,
    /// What the host last said of each contact: the sensor point while it is down.
    held: [Option<(u16, u16)>; 2],
    /// Board clock, which the QMI8658 and the PCF85063A read, and the handling-script selection.
    pub imu: Arc<crate::i2c::ImuMotion>,
    /// The PCF85063A's registers and time. The chip has no reset line: they outlive a chip reset
    /// of the ESP32-S3, which attaches fresh I2C devices.
    pub rtc: Pcf85063Shared,
    /// CST9217 reports the guest read that held a contact.
    pub contact_reports: Arc<AtomicU64>,
    cycle: VirtualCycle,
    touch_irq_level: bool,
    /// At most two touch IRQ transitions: the first observable edge and a coalesced final level.
    pending_touch_irq: Option<(VirtualCycle, bool)>,
    pending_touch_final: Option<bool>,
    /// When the 1 ms of the lift's report is over: always later than the queued transitions.
    lift_report_end: Option<VirtualCycle>,
    edges: Vec<BoardEdge>,
    /// The AXP2101: battery, USB power, the PWR key and the power-off request.
    pub power: Axp2101Shared,
    /// When the held PWR key becomes a long press: the chip's deadline, kept here so that
    /// `next_deadline` takes no lock.
    long_press_at: Option<VirtualCycle>,
}

impl WaveshareAmoled175 {
    pub const WIDTH: usize = 466;
    pub const HEIGHT: usize = 466;
    pub const X_OFFSET: u16 = 6;

    pub fn new() -> Self {
        let imu: Arc<crate::i2c::ImuMotion> = Default::default();
        Self {
            gpio_events: 0,
            panel: Co5300::new(Self::WIDTH, Self::HEIGHT, Self::X_OFFSET),
            touch_state: Default::default(),
            held: [None; 2],
            rtc: Pcf85063State::shared(imu.clone(), crate::periph::CPU_HZ),
            imu,
            contact_reports: Default::default(),
            cycle: 0,
            touch_irq_level: true,
            pending_touch_irq: None,
            pending_touch_final: None,
            lift_report_end: None,
            edges: Vec::new(),
            power: Arc::new(Mutex::new(Axp2101State::new(crate::periph::CPU_HZ / 1000))),
            long_press_at: None,
        }
    }

    /// The TCA9554's pins as the board drives them: EXIO4 (SYS_OUT) high while the PWR key is
    /// held, EXIO5 (AXP_IRQ) low while the AXP2101 has an enabled interrupt pending. The others
    /// (EXIO3 RTC_INT, EXIO6 QMI_INT1 and the outputs) read high.
    fn expander_pins(power: &Axp2101Shared) -> u8 {
        let power = power.lock().unwrap_or_else(|e| e.into_inner());
        0xcf | u8::from(power.key_down()) << 4 | u8::from(!power.irq_low()) << 5
    }

    /// Raw CST9217 coordinates of a touch at panel (x, y), clamped to the glass.
    pub fn sensor_point(x: u16, y: u16) -> (u16, u16) {
        (Self::WIDTH as u16 - 1 - x.min(Self::WIDTH as u16 - 1), Self::HEIGHT as u16 - 1 - y.min(Self::HEIGHT as u16 - 1))
    }

    fn queue_irq_level(&mut self, cycle: VirtualCycle, level: bool) {
        let queued_level = self.pending_touch_final.or(self.pending_touch_irq.map(|(_, level)| level)).unwrap_or(self.touch_irq_level);
        if level != queued_level {
            match self.pending_touch_irq {
                Some((_, first_level)) if level == first_level => self.pending_touch_final = None,
                Some(_) => self.pending_touch_final = Some(level),
                None => self.pending_touch_irq = Some((cycle.max(self.cycle).saturating_add(1), level)),
            }
        }
    }

    /// A new report: TP_INT falls, after a cycle high if it is low already. Returns the cycle at
    /// which it is low again.
    fn queue_report(&mut self, cycle: VirtualCycle) -> VirtualCycle {
        self.queue_irq_level(cycle, true);
        self.queue_irq_level(cycle, false);
        let (first, _) = self.pending_touch_irq.expect("a report queues a transition of TP_INT");
        first + VirtualCycle::from(self.pending_touch_final.is_some())
    }

    fn queue_touch(&mut self, cycle: VirtualCycle, id: u8, x: u16, y: u16, down: bool) {
        let Some(held) = self.held.get(usize::from(id)).copied() else { return };
        let point = Self::sensor_point(x, y);
        let now = down.then_some(point);
        // The same point again and a lift with no contact are no report.
        if now == held { return; }
        self.held[usize::from(id)] = now;
        let unread = {
            let mut state = self.touch_state.lock().expect("AMOLED 1.75 touch state mutex poisoned");
            let contact = &mut state[usize::from(id)];
            // A move is not a new press: if the contact lifts before the move is read, it is gone,
            // where a press not yet read stays for one report.
            if held.is_some() && down { contact.x = point.0; contact.y = point.1; } else { contact.update(point.0, point.1, down); }
            state.iter().any(TouchState::lift_unread)
        };
        let touched = self.held.iter().any(Option::is_some);
        // Every report that differs is a falling edge. A contact holds the line low after it; the
        // last lift's report holds it for 1 ms, and a lift not yet read is looked at again then.
        let low_at = self.queue_report(cycle);
        self.lift_report_end = (unread || !touched).then_some(low_at + RELEASE_PULSE_CYCLES);
    }
}

impl Default for WaveshareAmoled175 { fn default() -> Self { Self::new() } }

impl BoardModel for WaveshareAmoled175 {
    fn name(&self) -> &'static str { "waveshare-amoled175" }
    fn gpio_changes(&mut self, changes: &[(u8, bool)]) {
        self.gpio_events += changes.len() as u64;
        for &(pin, level) in changes {
            if level { continue; }
            // Both resets are active low.
            if pin == PIN_AMOLED175_LCD_RESET { self.panel.reset(); }
            if pin == PIN_AMOLED175_TOUCH_RESET {
                *self.touch_state.lock().expect("AMOLED 1.75 touch state mutex poisoned") = Default::default();
                self.held = [None; 2];
                self.lift_report_end = None;
                self.queue_irq_level(self.cycle, true);
            }
        }
    }
    fn gpio_events(&self) -> u64 { self.gpio_events }
    fn spi_transfer(&mut self, host: u8, tx: &[u8], rx_len: usize) -> Vec<u8> {
        if host == 2 { self.panel.transaction(tx); }
        vec![0xff; rx_len]
    }
    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn crate::i2c::I2cDevice>)> {
        use crate::i2c::*;
        vec![
            (0, 0x18, Box::new(Reg8Device::new("es8311", &[(0xfd, 0x83), (0xfe, 0x11)]))),
            (0, 0x20, Box::new(Tca9554::register_ram_stub().with_pin_levels({ let power = self.power.clone(); move || Self::expander_pins(&power) }))),
            (0, AXP2101_ADDRESS, Box::new(Axp2101::new(self.power.clone()))),
            (0, 0x40, Box::new(Reg8Device::new("es7210", &[(0x3d, 0x72), (0x3e, 0x10)]))),
            (0, PCF85063_ADDRESS, Box::new(Pcf85063::new(self.rtc.clone()))),
            (0, CST92XX_ADDRESS, Box::new(Cst92xx::new(CST9217, Self::WIDTH as u16, Self::HEIGHT as u16, self.touch_state.clone()).with_contact_reports(self.contact_reports.clone()))),
            (0, 0x6b, Box::new(Qmi8658::new(self.imu.clone()).with_reset_and_ctrl9())),
        ]
    }
    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> {
        Some((Self::WIDTH as u32, Self::HEIGHT as u32, self.panel.visible(), self.panel.pixels_written + self.panel.state_changes()))
    }
    fn gram(&self) -> Option<(Vec<u16>, usize, usize)> { Some((self.panel.frame.clone(), Self::WIDTH, Self::HEIGHT)) }
    fn display_version(&self) -> u64 { self.panel.pixels_written + self.panel.state_changes() }
    fn display_frames(&self) -> u64 { self.panel.frames }
    fn display_state(&self) -> Option<(bool, bool, u8)> { Some((self.panel.display_on(), self.panel.sleeping(), self.panel.brightness())) }
    fn set_imu_motion(&mut self, mode: u32) -> bool { self.imu.mode.store(mode, Ordering::Relaxed); true }
    fn imu_motion(&self) -> u32 { self.imu.mode.load(Ordering::Relaxed) }
    fn set_rtc_epoch(&mut self, seconds: u64) -> bool { self.rtc.lock().expect("PCF85063A state mutex poisoned").set_epoch(seconds) }
    fn input_levels(&self) -> Vec<(u8, bool)> {
        vec![(PIN_AMOLED175_BOOT, true), (PIN_AMOLED175_TOUCH_INT, self.touch_irq_level)]
    }
    fn touch(&mut self, x: u16, y: u16, down: bool) { self.queue_touch(self.cycle, 0, x, y, down); }
    fn touch_at(&mut self, cycle: VirtualCycle, x: u16, y: u16, down: bool) { self.queue_touch(cycle, 0, x, y, down); }
    fn touch_contact(&mut self, cycle: VirtualCycle, id: u8, x: u16, y: u16, down: bool) { self.queue_touch(cycle, id, x, y, down); }
    fn next_deadline(&self) -> Option<VirtualCycle> {
        let touch = self.pending_touch_irq.map(|(cycle, _)| cycle).or(self.lift_report_end);
        match (touch, self.long_press_at) { (Some(touch), Some(key)) => Some(touch.min(key)), (touch, key) => touch.or(key) }
    }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        assert!(cycle >= self.cycle, "board time moved backwards from {} to {}", self.cycle, cycle);
        if self.long_press_at.is_some_and(|at| at <= cycle) {
            self.power.lock().unwrap_or_else(|e| e.into_inner()).advance_to(cycle);
            self.long_press_at = None;
        }
        loop {
            if let Some((deadline, level)) = self.pending_touch_irq.filter(|(deadline, _)| *deadline <= cycle) {
                self.touch_irq_level = level;
                self.edges.push(BoardEdge { cycle: deadline, pin: PIN_AMOLED175_TOUCH_INT, level });
                self.pending_touch_irq = self.pending_touch_final.take().filter(|final_level| *final_level != level).map(|final_level| (deadline.saturating_add(1), final_level));
            } else if let Some(end) = self.lift_report_end.filter(|end| *end <= cycle && self.pending_touch_irq.is_none()) {
                // 1 ms after a lift's report. With nothing held, the release pulse is over and
                // TP_INT goes high. If a contact lifted before its press was read, the press and
                // then the lift are still to be read: the line goes high and falls again a cycle
                // later, for another 1 ms, until that lift is out.
                let unread = self.touch_state.lock().expect("AMOLED 1.75 touch state mutex poisoned").iter().any(TouchState::lift_unread);
                let touched = self.held.iter().any(Option::is_some);
                if (unread || !touched) && !self.touch_irq_level {
                    self.touch_irq_level = true;
                    self.edges.push(BoardEdge { cycle: end, pin: PIN_AMOLED175_TOUCH_INT, level: true });
                }
                self.pending_touch_irq = unread.then_some((end + 1, false));
                self.lift_report_end = unread.then_some(end + 1 + RELEASE_PULSE_CYCLES);
            } else { break; }
        }
        self.cycle = cycle;
        self.imu.cycle.store(cycle, Ordering::Relaxed);
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn named_pin(&self, name: &str) -> Option<u8> {
        match name {
            "boot" => Some(PIN_AMOLED175_BOOT),
            _ => None,
        }
    }
    fn report(&self) -> String {
        // The panel's display state is a second line, so that the first stays what it was.
        // The third is the AXP2101's: power off is reported, not acted on.
        format!("[amoled175] size={}x{} frames={} pixels={} touch_contact_reports={}\n[amoled175] display_on={} sleeping={} brightness={}\n[amoled175] power_off_requested={}", Self::WIDTH, Self::HEIGHT,
            self.panel.frames, self.panel.pixels_written, self.contact_reports.load(Ordering::Relaxed),
            self.panel.display_on(), self.panel.sleeping(), self.panel.brightness(),
            self.power.lock().unwrap_or_else(|e| e.into_inner()).power_off_requested)
    }
    fn power_input(&mut self, cycle: VirtualCycle, input: PowerInput) -> bool {
        let mut power = self.power.lock().unwrap_or_else(|e| e.into_inner());
        match input {
            PowerInput::Battery(battery) => power.set_battery(battery),
            PowerInput::Usb(on) => power.set_usb(on),
            PowerInput::Key(down) => power.key(cycle.max(self.cycle), down),
        }
        self.long_press_at = power.next_deadline();
        true
    }
}

#[cfg(test)]
mod amoled175_tests {
    use super::*;

    #[test]
    fn board_name_and_alias_select_this_board() {
        assert_eq!(crate::board::make_board("waveshare-amoled175").unwrap().name(), "waveshare-amoled175");
        assert_eq!(crate::board::make_board("amoled175").unwrap().name(), "waveshare-amoled175");
        assert!(crate::board::make_board("waveshare-amoled17").is_none());
    }

    #[test]
    fn touch_burst_keeps_the_first_edge_and_ends_in_the_release_pulse() {
        let edge = |cycle, level| BoardEdge { cycle, pin: PIN_AMOLED175_TOUCH_INT, level };
        let mut board = WaveshareAmoled175::new();
        for index in 0..1000 { board.touch(100, 200, index % 2 == 0); }
        // 500 taps in one cycle are one falling edge: the last press and its release report.
        assert_eq!((board.pending_touch_irq, board.pending_touch_final), (Some((1, false)), None));
        assert_eq!(board.lift_report_end, Some(1 + RELEASE_PULSE_CYCLES));
        board.advance_to(2);
        assert_eq!(board.take_edges(), [edge(1, false)]);
        assert_eq!(board.next_deadline(), Some(1 + RELEASE_PULSE_CYCLES));
        // Nothing has read the tap: the pulse repeats, one cycle high in every millisecond.
        board.advance_to(1 + 2 * RELEASE_PULSE_CYCLES);
        assert_eq!(board.take_edges(), [edge(1 + RELEASE_PULSE_CYCLES, true), edge(2 + RELEASE_PULSE_CYCLES, false)]);
        assert_eq!(board.next_deadline(), Some(2 + 2 * RELEASE_PULSE_CYCLES));
        // The press and then the release are read (`Cst92xx` observes the contact at each report).
        for _ in 0..2 { board.touch_state.lock().unwrap()[0].observe(); }
        board.advance_to(3 * (1 + RELEASE_PULSE_CYCLES));
        assert_eq!(board.take_edges(), [edge(2 + 2 * RELEASE_PULSE_CYCLES, true)]);
        assert_eq!(board.next_deadline(), None);
        assert_eq!(board.input_levels(), [(PIN_AMOLED175_BOOT, true), (PIN_AMOLED175_TOUCH_INT, true)]);
    }

    #[test]
    fn a_lift_with_no_contact_and_the_same_point_again_are_no_reports() {
        let mut board = WaveshareAmoled175::new();
        board.touch(100, 200, false);
        assert_eq!((board.next_deadline(), board.touch_state.lock().unwrap()[0].release_pending), (None, false));
        board.touch(100, 200, true);
        board.advance_to(1);
        board.touch(100, 200, true);
        assert_eq!(board.next_deadline(), None, "the same report");
        assert_eq!(board.take_edges(), [BoardEdge { cycle: 1, pin: PIN_AMOLED175_TOUCH_INT, level: false }]);
        board.touch(120, 220, true);
        assert_eq!(board.next_deadline(), Some(2), "a move is a report");
        let contact = board.touch_state.lock().unwrap()[0];
        assert_eq!((contact.x, contact.y), WaveshareAmoled175::sensor_point(120, 220));
    }

    #[test]
    fn sensor_axes_are_half_a_turn_from_the_panel() {
        assert_eq!(WaveshareAmoled175::sensor_point(0, 0), (465, 465));
        assert_eq!(WaveshareAmoled175::sensor_point(465, 465), (0, 0));
        assert_eq!(WaveshareAmoled175::sensor_point(120, 340), (345, 125));
        assert_eq!(WaveshareAmoled175::sensor_point(9999, 9999), (0, 0), "clamped to the glass");
    }
}
