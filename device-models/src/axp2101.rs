//! X-Powers AXP2101 power management chip on I2C (0x34): what XPowersLib 0.2.6's `XPowersAXP2101`
//! reads and writes (`XPowersAXP2101.tpp`, `XPowersCommon.tpp`, `REG/AXP2101Constants.h`, as
//! bundled in waveshareteam/ESP32-S3-Touch-AMOLED-1.75 at 54816190). Registers and reset values
//! are X-Powers' "AXP2101 Datasheet V1.0", section 6.13, where no other source is named.
//!
//! The first byte of a write selects a register; reads and further writes move on by one
//! (XPowersLib reads several bytes in one transfer; the datasheet does not describe it).
//!
//! - REG 00 status 1: VBUS good (bit 5), battery present (bit 3). REG 01 status 2: battery current
//!   direction (bits 6:5: 0 standby, 1 charge, 2 discharge), system on (bit 4, always 1), charger
//!   state (bits 2:0: 2 constant current, 4 done, 5 not charging).
//! - REG 68 bit 0 enables battery detection (reset 1). With it clear the chip "considers that
//!   battery is always present" (section 6.7.3.5): REG 00 bit 3 reads 1 with or without a battery,
//!   and one put in or taken out raises no interrupt. Changing the bit raises none either; the
//!   datasheet does not say. Voltage, percentage and charging stay those of the host's battery.
//! - REG 03 reads 0x4A: XPowersLib's `XPOWERS_AXP2101_IC_TYPE` and `XPOWERS_AXP2101_CHIP_ID`. The
//!   datasheet does not list the register.
//! - REG 10 bit 0, soft power off, latches `power_off_requested`. Bits 1:0 read back 0, as do the
//!   other self-clearing bits (REG 17 bit 3, REG 19 bit 3). The restart of bit 1 is not acted on.
//! - REG 30 enables the ADC channels (reset 0x03: battery and TS). REG 34/35 battery, 38/39 VBUS
//!   and 3A/3B system voltage are 14 bits at 1 mV, high six bits first (section 6.10); 3C/3D is
//!   the die temperature. A channel that is not enabled reads 0 (the registers' reset value;
//!   whether the chip keeps its last conversion there is not in the datasheet).
//! - REG 40..42 interrupt enable (reset 0xFF, 0xFC, 0x5F) and REG 48..4A interrupt status. An
//!   event sets its status bit only while its enable bit is set (section 6.12.1), and a status
//!   bit is cleared by writing 1 to it, never by writing 0. Events: the PWRON key in REG 49 (bit 3
//!   short press, 2 long press, 1 falling edge, 0 rising edge), VBUS in and out (bits 7, 6),
//!   battery in and out (bits 5, 4), and charge start and done in REG 4A (bits 3, 4). Each of the
//!   last three pairs clears its opposite, as the datasheet says ("VBUS Remove to clear it").
//! - REG A4 is the battery percentage.
//! - REG 34 and REG 36 keep their bits 7:6 above the battery and TS readings: the ADC's debug
//!   channel select and, in REG 36 bit 7, low-frequency sampling (set at reset).
//! - Every other register is storage that starts at its default in section 6.13.2, the table in
//!   `Axp2101State::new`: REG 16 reads 0x04 (an input limit of 1500 mA) and REG 64 0x03 (a charge
//!   voltage of 4.2 V), as XPowersLib's `getVbusCurrentLimit` and `getChargeTargetVoltage` read
//!   them. A field whose default the datasheet gives as EFUSE starts at 0: the rail enables and
//!   voltages (REG 80 bits 4:0, 82..86, 90..9A), the charge current (REG 62), JEITA enable
//!   (REG 58), the power-off voltage (REG 24), and REG 22 bits 1:0, 25 bits 1:0, 27 bits 1:0,
//!   50 bits 4:2 and 69 bits 2:1. So does REG A1, the battery parameter ROM (default "xx").
//!   REG 12's table in the datasheet is REG 13's, word for word; its default is taken as printed.
//!
//! The battery (voltage and percentage, or none), USB power and the PWRON key are host inputs.
//! Everything derived from them is a rule of this model, not a measurement:
//! - VBUS reads 5000 mV while USB power is in. The system voltage reads that too, and the battery
//!   voltage without USB power. The die temperature reads 7214, which XPowersLib's
//!   `XPOWERS_AXP2101_CONVERSION` turns into 25.0 °C (the datasheet has no formula).
//! - With USB power, a battery and the charger enabled (REG 18 bit 1), the battery charges at
//!   constant current below 100 % and is done at 100 %. Without USB power it discharges.
//! - A key held for IRQLEVEL (REG 27 bits 5:4: 1, 1.5, 2 or 2.5 s, read when the key goes down)
//!   is a long press at that moment; one released earlier is a short press at its release. The
//!   datasheet names the four key events and IRQLEVEL but not how they are told apart.
//!
//! Not modelled: the rails themselves, power off by holding the key (OFFLEVEL, REG 10 bit 2), the
//! BATFET and limit bits of REG 00, pre-charge and constant voltage, the fuel gauge (the
//! percentage is the host's), its warning levels and the remaining interrupts, the TS pin, the
//! watchdog, sleep and wake-up, every limit, threshold and timer that the storage registers set
//! (the input and charge limits among them), and the power-on and power-off reasons (REG 20/21
//! read 0). No status bit is set at power-up.
use std::sync::{Arc, Mutex};
use esp_periph::i2c::I2cDevice;

pub const AXP2101_ADDRESS: u8 = 0x34;

// XPowersLib's `xpowers_chg_status_t`, REG 01 bits 2:0.
const CHARGE_CC: u8 = 2;
const CHARGE_DONE: u8 = 4;
const CHARGE_STOP: u8 = 5;

/// The chip's registers and what the host connected to it, shared between a board and `Axp2101`.
pub struct Axp2101State {
    regs: [u8; 256],
    battery: Option<(u16, u8)>,
    usb: bool,
    key_down: bool,
    /// When the held key becomes a long press, in the board's cycles.
    long_press_at: Option<u64>,
    cycles_per_ms: u64,
    /// REG 10 bit 0 was written. The chip would switch off every rail; the board decides what
    /// that means for the run.
    pub power_off_requested: bool,
}
pub type Axp2101Shared = Arc<Mutex<Axp2101State>>;

impl Axp2101State {
    /// The battery a board starts with: 3900 mV at 60 %, not charging. Synthetic.
    pub const DEFAULT_BATTERY: (u16, u8) = (3900, 60);
    /// What VBUS reads while USB power is in. Synthetic.
    pub const VBUS_MV: u16 = 5000;
    /// The die temperature reading: 25.0 °C by XPowersLib's conversion. Synthetic.
    pub const DIE_TEMPERATURE: u16 = 7214;

    /// `cycles_per_ms` is the board's clock, for the key's long press.
    pub fn new(cycles_per_ms: u64) -> Self {
        let mut regs = [0; 256];
        // Every default of section 6.13.2 that is not 0, with EFUSE fields as 0. REG 03 is XPowersLib's.
        for (reg, value) in [(0x03, 0x4a), (0x10, 0x30), (0x12, 0x03), (0x13, 0x03), (0x14, 0x60), (0x15, 0x06), (0x16, 0x04),
            (0x18, 0x0a), (0x19, 0x06), (0x1a, 0xa1), (0x22, 0x04), (0x23, 0x3f), (0x25, 0x18), (0x26, 0x08), (0x27, 0x14),
            (0x30, 0x03), (0x36, 0x80), (0x40, 0xff), (0x41, 0xfc), (0x42, 0x5f), (0x50, 0x02), (0x52, 0x02), (0x53, 0x01),
            (0x54, 0x29), (0x55, 0x58), (0x56, 0x3e), (0x57, 0x4c), (0x59, 0x14), (0x5a, 0x37), (0x5b, 0x1e), (0x5c, 0x02),
            (0x5d, 0x58), (0x61, 0x05), (0x63, 0x15), (0x64, 0x03), (0x65, 0x02), (0x67, 0xe6), (0x68, 0x01), (0x69, 0x01),
            (0x6a, 0x03)] { regs[reg] = value; }
        Self { regs, battery: Some(Self::DEFAULT_BATTERY), usb: false, key_down: false, long_press_at: None, cycles_per_ms, power_off_requested: false }
    }

    /// Connect a battery of this voltage (millivolts, at most 8191) and charge (percent, at most
    /// 100), or take it out.
    pub fn set_battery(&mut self, battery: Option<(u16, u8)>) {
        let (was, charge) = (self.battery_present(), self.charge());
        self.battery = battery.map(|(mv, percent)| (mv.min(8191), percent.min(100)));
        match (was, self.battery_present()) {
            (false, true) => self.event(1, 0x20, 0x10),
            (true, false) => self.event(1, 0x10, 0x20),
            _ => {}
        }
        self.charge_changed(charge);
    }

    /// Plug USB power in or pull it out.
    pub fn set_usb(&mut self, on: bool) {
        if on == self.usb { return; }
        let charge = self.charge();
        self.usb = on;
        if on { self.event(1, 0x80, 0x40) } else { self.event(1, 0x40, 0x80) }
        self.charge_changed(charge);
    }

    /// Press or release the key on PWRON at `cycle`.
    pub fn key(&mut self, cycle: u64, down: bool) {
        self.advance_to(cycle);
        if down == self.key_down { return; }
        self.key_down = down;
        if down {
            let irqlevel_ms = 1000 + 500 * u64::from(self.regs[0x27] >> 4 & 3);
            self.long_press_at = Some(cycle.saturating_add(irqlevel_ms.saturating_mul(self.cycles_per_ms)));
            self.event(1, 0x02, 0);
        } else {
            self.event(1, 0x01, 0);
            if self.long_press_at.take().is_some() { self.event(1, 0x08, 0); }
        }
    }

    /// The cycle at which a held key becomes a long press.
    pub fn next_deadline(&self) -> Option<u64> { self.long_press_at }

    pub fn advance_to(&mut self, cycle: u64) {
        if self.long_press_at.is_some_and(|at| at <= cycle) {
            self.long_press_at = None;
            self.event(1, 0x04, 0);
        }
    }

    /// The PWRON pin is low.
    pub fn key_down(&self) -> bool { self.key_down }

    /// The IRQ pin is low: a status bit is set whose enable bit is set.
    pub fn irq_low(&self) -> bool { (0..3).any(|i| self.regs[0x48 + i] & self.regs[0x40 + i] != 0) }

    /// REG 00 bit 3, the result of battery detection: with detection off (REG 68 bit 0) the chip
    /// takes the battery to be present.
    fn battery_present(&self) -> bool { self.battery.is_some() || self.regs[0x68] & 1 == 0 }

    /// REG 01's battery current direction and charger state.
    fn charge(&self) -> (u8, u8) {
        match self.battery {
            Some((_, percent)) if self.usb && self.regs[0x18] & 2 != 0 => if percent < 100 { (1, CHARGE_CC) } else { (0, CHARGE_DONE) },
            Some(_) if !self.usb => (2, CHARGE_STOP),
            _ => (0, CHARGE_STOP),
        }
    }

    fn charge_changed(&mut self, before: (u8, u8)) {
        match (before.1, self.charge().1) {
            (CHARGE_CC, CHARGE_CC) => {}
            (_, CHARGE_CC) => self.event(2, 0x08, 0x10),
            (CHARGE_CC, CHARGE_DONE) => self.event(2, 0x10, 0x08),
            _ => {}
        }
    }

    /// An event of interrupt register `index`: its status bit is set if it is enabled, and the
    /// status of the opposite event is cleared.
    fn event(&mut self, index: usize, bit: u8, opposite: u8) {
        self.regs[0x48 + index] = self.regs[0x48 + index] & !opposite | bit & self.regs[0x40 + index];
    }

    /// An ADC channel of REG 30: 0 battery, 2 VBUS, 3 system, 4 die temperature. TS (1) reads 0.
    fn adc(&self, channel: u8) -> u16 {
        if self.regs[0x30] & 1 << channel == 0 { return 0; }
        let battery = self.battery.map_or(0, |(mv, _)| mv);
        match channel {
            0 => battery,
            2 if self.usb => Self::VBUS_MV,
            3 => if self.usb { Self::VBUS_MV } else { battery },
            4 => Self::DIE_TEMPERATURE,
            _ => 0,
        }
    }

    fn read(&self, reg: u8) -> u8 {
        // REG 34..3D in the order battery, TS, VBUS, system, die; REG 30 has them as bits 0..4.
        let adc = |reg: u8| { let value = self.adc((reg - 0x34) / 2).to_be_bytes(); value[usize::from(reg & 1)] };
        match reg {
            0x00 => u8::from(self.usb) << 5 | u8::from(self.battery_present()) << 3,
            0x01 => { let (direction, charger) = self.charge(); direction << 5 | 0x10 | charger }
            // Bits 7:6 of REG 34 and REG 36 are configuration, stored above the reading.
            0x34 | 0x36 => self.regs[usize::from(reg)] | adc(reg) & 0x3f,
            0x35 | 0x37..=0x3d => adc(reg),
            0xa4 => self.battery.map_or(0, |(_, percent)| percent),
            _ => self.regs[usize::from(reg)],
        }
    }

    fn write(&mut self, reg: u8, value: u8) {
        match reg {
            0x00 | 0x01 | 0x03 | 0x20 | 0x21 | 0x35 | 0x37..=0x3d | 0xa4 => {}
            0x34 | 0x36 => self.regs[usize::from(reg)] = value & 0xc0,
            0x10 => { self.power_off_requested |= value & 1 != 0; self.regs[0x10] = value & !3; }
            0x17 | 0x19 => self.regs[usize::from(reg)] = value & !8,
            0x18 => { let charge = self.charge(); self.regs[0x18] = value; self.charge_changed(charge); }
            0x48..=0x4a => self.regs[usize::from(reg)] &= !value,
            _ => self.regs[usize::from(reg)] = value,
        }
    }
}

pub struct Axp2101 { state: Axp2101Shared, ptr: u8, first: bool }
impl Axp2101 {
    pub fn new(state: Axp2101Shared) -> Self { Axp2101 { state, ptr: 0, first: true } }
}
impl I2cDevice for Axp2101 {
    fn start(&mut self, read: bool) -> bool { if !read { self.first = true; } true }
    fn write(&mut self, b: u8) -> bool {
        if self.first { self.ptr = b; self.first = false; return true; }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).write(self.ptr, b);
        self.ptr = self.ptr.wrapping_add(1);
        true
    }
    fn read(&mut self) -> u8 {
        let value = self.state.lock().unwrap_or_else(|e| e.into_inner()).read(self.ptr);
        self.ptr = self.ptr.wrapping_add(1);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;

    fn chip() -> (Axp2101Shared, Axp2101) {
        let state = Arc::new(Mutex::new(Axp2101State::new(MS)));
        (state.clone(), Axp2101::new(state))
    }
    // XPowersCommon.tpp: `readRegister` and `writeRegister` of one byte.
    fn read(d: &mut Axp2101, reg: u8) -> u8 { d.start(false); d.write(reg); d.start(true); d.read() }
    fn write(d: &mut Axp2101, reg: u8, value: u8) { d.start(false); d.write(reg); d.write(value); }
    // `readRegisterH5L8` (battery) and `readRegisterH6L8` (VBUS, system, die temperature).
    fn h5l8(d: &mut Axp2101, high: u8) -> u16 { u16::from(read(d, high) & 0x1f) << 8 | u16::from(read(d, high + 1)) }
    fn h6l8(d: &mut Axp2101, high: u8) -> u16 { u16::from(read(d, high) & 0x3f) << 8 | u16::from(read(d, high + 1)) }
    // `isCharging`, `isDischarge`, `isStandby` compare REG 01 >> 5; `getChargerStatus` masks 7.
    fn charge(d: &mut Axp2101) -> (u8, u8) { let status = read(d, 0x01); (status >> 5, status & 7) }
    // `isVbusGood`, `isBatteryConnect`, and `isVbusIn` (REG 01 bit 3 clear and VBUS good).
    fn vbus_battery(d: &mut Axp2101) -> (bool, bool) {
        let status = read(d, 0x00);
        (status & 0x20 != 0 && read(d, 0x01) & 0x08 == 0, status & 0x08 != 0)
    }

    #[test]
    fn identity_and_the_default_battery_as_xpowerslib_reads_them() {
        let (_, mut d) = chip();
        assert_eq!(read(&mut d, 0x03), 0x4a, "initImpl compares getChipID with XPOWERS_AXP2101_CHIP_ID");
        write(&mut d, 0x03, 0);
        assert_eq!(read(&mut d, 0x03), 0x4a);
        assert_eq!(vbus_battery(&mut d), (false, true));
        assert_eq!(charge(&mut d), (2, CHARGE_STOP), "discharging, not charging");
        assert_eq!(read(&mut d, 0x01) & 0x10, 0x10, "isPowerOn");
        assert_eq!((h5l8(&mut d, 0x34), read(&mut d, 0xa4)), (3900, 60));
        // Reset values: interrupt enables, ADC channels, key timing, charger and gauge, detection.
        assert_eq!([0x40, 0x41, 0x42, 0x30, 0x27, 0x18, 0x10, 0x68].map(|reg| read(&mut d, reg)), [0xff, 0xfc, 0x5f, 0x03, 0x14, 0x0a, 0x30, 0x01]);
        // One transfer reads on from the pointer.
        d.start(false); d.write(0x00); d.start(true);
        assert_eq!([d.read(), d.read()], [0x08, 0x55]);
    }

    #[test]
    fn registers_start_at_the_datasheets_defaults() {
        let (_, mut d) = chip();
        // getChargeTargetVoltage is REG 64 & 7: 3 is XPOWERS_AXP2101_CHG_VOL_4V2. getVbusCurrentLimit
        // is REG 16 & 7: 4 is XPOWERS_AXP2101_VBUS_CUR_LIM_1500MA.
        assert_eq!((read(&mut d, 0x64) & 0x07, read(&mut d, 0x16) & 0x07), (3, 4));
        // getVbusVoltageLimit (4.36 V), getLinearChargerVsysDpm (4.7 V), getDieOverTempLevel1 (125 °C,
        // unshifted), getLowBatWarnThreshold (5 + 10 %), getLowBatShutdownThreshold (1 %),
        // getWatchdogTimerout (64 s), getThermaThreshold (100 °C), isChargerTerminationLimit.
        assert_eq!([read(&mut d, 0x15) & 0x0f, read(&mut d, 0x14) >> 4 & 0x07, read(&mut d, 0x13) & 0x06, read(&mut d, 0x1a) >> 4,
            read(&mut d, 0x1a) & 0x0f, read(&mut d, 0x19) & 0x07, read(&mut d, 0x65) & 0x03, read(&mut d, 0x63) >> 4 & 1], [6, 6, 2, 10, 1, 6, 2, 1]);
        // Section 6.13.2 register by register, each default that is not 0; REG 03 is XPowersLib's
        // chip ID. Everything else reads 0, the EFUSE fields included (the rails, REG 24, 58, 62).
        let defaults = [(0x03, 0x4a), (0x10, 0x30), (0x12, 0x03), (0x13, 0x03), (0x14, 0x60), (0x15, 0x06), (0x16, 0x04), (0x18, 0x0a),
            (0x19, 0x06), (0x1a, 0xa1), (0x22, 0x04), (0x23, 0x3f), (0x25, 0x18), (0x26, 0x08), (0x27, 0x14), (0x30, 0x03), (0x36, 0x80),
            (0x40, 0xff), (0x41, 0xfc), (0x42, 0x5f), (0x50, 0x02), (0x52, 0x02), (0x53, 0x01), (0x54, 0x29), (0x55, 0x58), (0x56, 0x3e),
            (0x57, 0x4c), (0x59, 0x14), (0x5a, 0x37), (0x5b, 0x1e), (0x5c, 0x02), (0x5d, 0x58), (0x61, 0x05), (0x63, 0x15), (0x64, 0x03),
            (0x65, 0x02), (0x67, 0xe6), (0x68, 0x01), (0x69, 0x01), (0x6a, 0x03)];
        // The status and the battery's readings come from the host's inputs, not from storage.
        for reg in (0x00..=0xff).filter(|reg| ![0x00, 0x01, 0x34, 0x35, 0xa4].contains(reg)) {
            let default = defaults.iter().find(|(r, _)| *r == reg).map_or(0, |(_, value)| *value);
            assert_eq!(read(&mut d, reg), default, "REG {reg:02X}");
        }
        // disableTSPinLowFreqSample clears REG 36 bit 7. Only bits 7:6 of REG 34 and REG 36 are kept.
        write(&mut d, 0x36, 0x00);
        assert_eq!(read(&mut d, 0x36), 0x00);
        write(&mut d, 0x36, 0xff); write(&mut d, 0x34, 0xff);
        assert_eq!((read(&mut d, 0x36), read(&mut d, 0x34), h5l8(&mut d, 0x34)), (0xc0, 0xcf, 3900));
    }

    #[test]
    fn adc_channels_read_zero_until_enabled() {
        let (state, mut d) = chip();
        state.lock().unwrap().set_usb(true);
        // Reset enables the battery channel only: VBUS, system and die temperature read 0.
        assert_eq!([h5l8(&mut d, 0x34), h6l8(&mut d, 0x38), h6l8(&mut d, 0x3a), h6l8(&mut d, 0x3c)], [3900, 0, 0, 0]);
        // enableVbusVoltageMeasure, enableSystemVoltageMeasure, enableTemperatureMeasure: bits 2, 3, 4.
        write(&mut d, 0x30, 0x1f);
        assert_eq!([h6l8(&mut d, 0x38), h6l8(&mut d, 0x3a), h6l8(&mut d, 0x3c), h6l8(&mut d, 0x36)], [5000, 5000, 7214, 0]);
        assert_eq!(22.0 + (7274.0 - f64::from(h6l8(&mut d, 0x3c))) / 20.0, 25.0, "XPOWERS_AXP2101_CONVERSION");
        state.lock().unwrap().set_usb(false);
        assert_eq!([h6l8(&mut d, 0x38), h6l8(&mut d, 0x3a)], [0, 3900], "on battery the system is at its voltage");
        // disableBattVoltageMeasure: bit 0. The data registers are read-only.
        write(&mut d, 0x30, 0x1e);
        assert_eq!(h5l8(&mut d, 0x34), 0);
        write(&mut d, 0x30, 0x1f);
        write(&mut d, 0x34, 0xff); write(&mut d, 0xa4, 7);
        assert_eq!((h5l8(&mut d, 0x34), read(&mut d, 0xa4)), (3900, 60));
        // Inputs are clamped to what the registers hold.
        state.lock().unwrap().set_battery(Some((u16::MAX, 255)));
        assert_eq!((h5l8(&mut d, 0x34), h6l8(&mut d, 0x34), read(&mut d, 0xa4)), (8191, 8191, 100));
    }

    #[test]
    fn with_battery_detection_off_the_battery_always_reads_present() {
        let (state, mut d) = chip();
        let battery = |battery| state.lock().unwrap().set_battery(battery);
        battery(None);
        assert_eq!((vbus_battery(&mut d).1, read(&mut d, 0x49)), (false, 0x10), "detection on: battery out, and its interrupt");
        write(&mut d, 0x49, 0xff);
        // disableBattDetection clears REG 68 bit 0: isBatteryConnect is true with no battery.
        write(&mut d, 0x68, 0x00);
        assert_eq!((vbus_battery(&mut d).1, read(&mut d, 0x49)), (true, 0), "present, and no interrupt for the switch");
        // getBattVoltage and getBatteryPercent then read the registers: there is nothing to measure.
        assert_eq!((h5l8(&mut d, 0x34), read(&mut d, 0xa4), charge(&mut d)), (0, 0, (0, CHARGE_STOP)));
        battery(Some((3700, 40)));
        battery(None);
        assert_eq!((vbus_battery(&mut d).1, read(&mut d, 0x49)), (true, 0), "nothing is detected: no in or out interrupt");
        // enableBattDetection: the result is the host's battery again.
        write(&mut d, 0x68, 0x01);
        assert_eq!((vbus_battery(&mut d).1, read(&mut d, 0x49)), (false, 0));
        battery(Some((3700, 40)));
        assert_eq!((vbus_battery(&mut d).1, read(&mut d, 0x49), read(&mut d, 0xa4)), (true, 0x20, 40));
    }

    #[test]
    fn usb_power_and_battery_set_status_and_charge_state() {
        let (state, mut d) = chip();
        let input = |f: &dyn Fn(&mut Axp2101State)| f(&mut state.lock().unwrap());
        input(&|s| s.set_usb(true));
        assert_eq!((vbus_battery(&mut d), charge(&mut d)), ((true, true), (1, CHARGE_CC)));
        input(&|s| s.set_battery(Some((4200, 100))));
        assert_eq!(charge(&mut d), (0, CHARGE_DONE), "full: standby, charge done");
        input(&|s| s.set_battery(Some((3700, 40))));
        // disableCellbatteryCharge clears REG 18 bit 1.
        write(&mut d, 0x18, 0x08);
        assert_eq!(charge(&mut d), (0, CHARGE_STOP));
        write(&mut d, 0x18, 0x0a);
        assert_eq!(charge(&mut d), (1, CHARGE_CC));
        input(&|s| s.set_battery(None));
        assert_eq!((vbus_battery(&mut d), charge(&mut d)), ((true, false), (0, CHARGE_STOP)));
        assert_eq!((h5l8(&mut d, 0x34), read(&mut d, 0xa4)), (0, 0));
        input(&|s| s.set_usb(false));
        assert_eq!((read(&mut d, 0x00), read(&mut d, 0x01)), (0x00, 0x15));
    }

    #[test]
    fn a_short_press_sets_its_status_and_only_writing_one_clears_it() {
        let (state, mut d) = chip();
        // The Waveshare sketch: disableIRQ(ALL), clearIrqStatus, enableIRQ(PKEY_SHORT_IRQ).
        for reg in 0x40..=0x42 { write(&mut d, reg, 0); }
        for reg in 0x48..=0x4a { write(&mut d, reg, 0xff); }
        write(&mut d, 0x41, 0x08);
        state.lock().unwrap().key(10 * MS, true);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().irq_low()), (0, false), "the edges are not enabled");
        state.lock().unwrap().key(160 * MS, false);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().irq_low()), (0x08, true), "isPekeyShortPressIrq");
        // Reading, writing 0 and writing other bits leave it set.
        for value in [0x00, 0xf7] { write(&mut d, 0x49, value); assert_eq!(read(&mut d, 0x49), 0x08); }
        write(&mut d, 0x48, 0xff); write(&mut d, 0x4a, 0xff);
        assert_eq!(read(&mut d, 0x49), 0x08);
        // clearIrqStatus writes 0xFF to all three.
        write(&mut d, 0x49, 0xff);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().irq_low()), (0, false));
    }

    #[test]
    fn clearing_interrupts_never_makes_a_key_press() {
        let (state, mut d) = chip();
        write(&mut d, 0x41, 0x0f);
        // A firmware that acknowledges what it enabled, again and again, with no key touched.
        for _ in 0..3 {
            for value in [0x0b, 0x0f, 0xff] { write(&mut d, 0x49, value); assert_eq!(read(&mut d, 0x49), 0); }
        }
        assert!(!state.lock().unwrap().irq_low());
        // With all four key events pending, clearing one leaves the others.
        state.lock().unwrap().key(0, true);
        state.lock().unwrap().key(100 * MS, false);
        assert_eq!(read(&mut d, 0x49), 0x0b, "falling edge, rising edge, short press");
        write(&mut d, 0x49, 0x08);
        assert_eq!(read(&mut d, 0x49), 0x03);
        write(&mut d, 0x49, 0x03);
        assert_eq!(read(&mut d, 0x49), 0);
        // The enable register is ordinary storage.
        assert_eq!(read(&mut d, 0x41), 0x0f);
    }

    #[test]
    fn a_key_held_for_irqlevel_is_a_long_press_and_not_a_short_one() {
        let (state, mut d) = chip();
        write(&mut d, 0x41, 0x0f);
        state.lock().unwrap().key(0, true);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().next_deadline()), (0x02, Some(1500 * MS)), "IRQLEVEL resets to 1.5 s");
        state.lock().unwrap().advance_to(1500 * MS - 1);
        assert_eq!(read(&mut d, 0x49), 0x02);
        state.lock().unwrap().advance_to(1500 * MS);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().next_deadline()), (0x06, None), "isPekeyLongPressIrq");
        state.lock().unwrap().key(2000 * MS, false);
        assert_eq!(read(&mut d, 0x49), 0x07, "the release is a rising edge, not a short press");
        write(&mut d, 0x49, 0xff);
        // setIrqLevelTime(0): 1 s. A release that arrives after the deadline still finds the long press.
        write(&mut d, 0x27, 0x04);
        state.lock().unwrap().key(3000 * MS, true);
        assert_eq!(state.lock().unwrap().next_deadline(), Some(4000 * MS));
        state.lock().unwrap().key(4000 * MS, false);
        assert_eq!(read(&mut d, 0x49), 0x07);
        // A second press while down and a release while up are not events.
        write(&mut d, 0x49, 0xff);
        state.lock().unwrap().key(5000 * MS, false);
        assert_eq!(read(&mut d, 0x49), 0);
        state.lock().unwrap().key(5000 * MS, true);
        state.lock().unwrap().key(5100 * MS, true);
        assert_eq!((read(&mut d, 0x49), state.lock().unwrap().next_deadline()), (0x02, Some(6000 * MS)));
    }

    #[test]
    fn usb_battery_and_charge_events_clear_their_opposites() {
        let (state, mut d) = chip();
        let input = |f: &dyn Fn(&mut Axp2101State)| f(&mut state.lock().unwrap());
        // Reset enables: VBUS and battery in and out (REG 41), charge start and done (REG 42).
        input(&|s| s.set_usb(true));
        assert_eq!((read(&mut d, 0x49), read(&mut d, 0x4a)), (0x80, 0x08), "isVbusInsertIrq, isBatChargeStartIrq");
        input(&|s| s.set_usb(true));
        input(&|s| s.set_battery(Some((4200, 100))));
        assert_eq!(read(&mut d, 0x4a), 0x10, "isBatChargeDoneIrq; the start is cleared");
        input(&|s| s.set_usb(false));
        assert_eq!((read(&mut d, 0x49), read(&mut d, 0x4a)), (0x40, 0x10), "isVbusRemoveIrq; the insert is cleared");
        input(&|s| s.set_battery(None));
        assert_eq!(read(&mut d, 0x49), 0x50, "isBatRemoveIrq");
        input(&|s| s.set_battery(Some((3700, 50))));
        assert_eq!(read(&mut d, 0x49), 0x60, "isBatInsertIrq; the remove is cleared");
        // A battery that is already full when USB power arrives was not charged: no event.
        write(&mut d, 0x4a, 0xff);
        input(&|s| s.set_battery(Some((4200, 100))));
        input(&|s| s.set_usb(true));
        assert_eq!(read(&mut d, 0x4a), 0);
        // A disabled event sets nothing, and still clears its opposite.
        write(&mut d, 0x41, 0x80);
        input(&|s| s.set_usb(false));
        assert_eq!(read(&mut d, 0x49) & 0xc0, 0);
    }

    #[test]
    fn a_charge_event_alone_pulls_irq_low() {
        let (state, mut d) = chip();
        let input = |f: &dyn Fn(&mut Axp2101State)| f(&mut state.lock().unwrap());
        input(&|s| s.set_usb(true));
        input(&|s| s.set_battery(Some((4200, 100))));
        for reg in 0x48..=0x4a { write(&mut d, reg, 0xff); }
        assert!(!state.lock().unwrap().irq_low());
        // Full, then 50 %: charge done to constant current. The battery stays in, so REG 49 has no
        // event, and charge start (REG 4A bit 3) is enabled at reset.
        input(&|s| s.set_battery(Some((4100, 50))));
        assert_eq!(([0x48, 0x49, 0x4a].map(|reg| read(&mut d, reg)), state.lock().unwrap().irq_low()), ([0, 0, 0x08], true));
        write(&mut d, 0x4a, 0x08);
        assert_eq!((read(&mut d, 0x4a), state.lock().unwrap().irq_low()), (0, false));
    }

    #[test]
    fn soft_power_off_is_latched_and_its_bit_reads_back_clear() {
        let (state, mut d) = chip();
        // setRegisterBit(COMMON_CONFIG, 1) is reset(); bit 0 is shutdown().
        write(&mut d, 0x10, 0x32);
        assert_eq!((read(&mut d, 0x10), state.lock().unwrap().power_off_requested), (0x30, false));
        write(&mut d, 0x10, 0x35);
        assert_eq!((read(&mut d, 0x10), state.lock().unwrap().power_off_requested), (0x34, true));
        write(&mut d, 0x10, 0x30);
        assert!(state.lock().unwrap().power_off_requested, "latched");
        // resetGauge and clrWatchdog set self-clearing bits.
        write(&mut d, 0x17, 0x0c); write(&mut d, 0x19, 0x0e);
        assert_eq!((read(&mut d, 0x17), read(&mut d, 0x19)), (0x04, 0x06));
    }

    #[test]
    fn rail_registers_keep_what_is_written() {
        let (_, mut d) = chip();
        // enableALDO1 (REG 90 bit 0), setALDO1Voltage(3300) = (3300 - 500) / 100, setDC1Voltage(3300).
        assert_eq!([0x80, 0x90, 0x91, 0x92, 0x82].map(|reg| read(&mut d, reg)), [0; 5]);
        d.start(false); d.write(0x90); d.write(0x01); d.write(0x01); d.write(28);
        write(&mut d, 0x82, 18);
        assert_eq!([0x90, 0x91, 0x92, 0x82].map(|reg| read(&mut d, reg)), [0x01, 0x01, 28, 18]);
    }
}
