//! Hynitron CST92xx capacitive touch controllers (I2C 0x5A: CST9217 `0x9217`, CST9220 `0x9220`),
//! answering both SensorLib 0.3.1's `TouchDrvCST92xx` (`getAttribute`, `getPoint`) and
//! esp-iot-solution's `esp_lcd_touch_cst9220` (`components/display/lcd_touch/esp_lcd_touch_cst9220`).
//!
//! Two-byte big-endian writes select a 16-bit register or issue a command (`0xD101` report/info,
//! `0xD105` sleep, `0xD109` normal, `0xD11E` command-mode probe answered with `0x1E` at `0x0003`).
//! Identity registers: `0xD1F8` resolution (X, Y little-endian), `0xD1FC` check code (`0xCACA0000`),
//! `0xD204` project ID (`0x6854`) and chip type, `0xD208` firmware version, `0xD224` chip high byte
//! and `0xCACA`, `0xD228` checksum.
//!
//! Report at `0xD000`, latched when a read of `0xD000` starts (host acknowledges with `D0 00 AB`):
//! two five-byte contact slots at offsets 0 and 7 (`[id << 4 | event, x >> 4, y >> 4,
//! (x & 15) << 4 | (y & 15), 0]`), record count at 5 and `0xAB` at 6. Active contacts carry event 6,
//! lowest contact ID first. When one of two contacts lifts, the survivor is reported alone with
//! event 6 so SensorLib (which aborts `getPoint` on any record whose event nibble is not 6) keeps
//! seeing it. On the first report after the last contact lifts, one release record for it is sent
//! with event 0 (`count = 1`), followed by `count = 0` on later reads (derived from SensorLib,
//! `esp_lcd_touch_cst9220` and Hynitron's `hyn_cst92xx.c`, not a logic-analyser trace from silicon).
//!
//! A tap that lifts before its press was read is kept (`TouchState`): the next read reports the
//! press and the one after it the release. The interrupt line belongs to the board, which pulses
//! it again until both are read (`TouchState::lift_unread`).
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use esp_periph::i2c::I2cDevice;

pub const CST92XX_ADDRESS: u8 = 0x5a;
pub const CST92XX_CONTACTS: usize = 2;
pub const CST9217: u16 = 0x9217;
pub const CST9220: u16 = 0x9220;

/// Touch state shared between a board (UI) and its touch controller.
#[derive(Default, Debug, Clone, Copy)]
pub struct TouchState { pub down: bool, pub x: u16, pub y: u16, pub seen: bool, pub release_pending: bool }
impl TouchState {
    pub fn update(&mut self, x: u16, y: u16, down: bool) {
        self.x = x; self.y = y;
        if down { self.down = true; self.seen = false; self.release_pending = false; }
        else if self.seen { self.down = false; }
        else { self.release_pending = true; }
    }
    /// Keep even a short tap readable until the guest has observed the press once.
    pub fn observe(&mut self) {
        if self.release_pending && self.seen { self.down = false; self.release_pending = false; }
        if self.down { self.seen = true; }
    }
    /// A lift the guest has not read out: the tap ended before its press was read, so the press
    /// and then the release are still to be reported. A board keeps the controller's interrupt
    /// pulsing while this holds, for a driver that reads once per falling edge.
    pub fn lift_unread(&self) -> bool { self.down && self.release_pending }
}

/// Two contact slots in controller coordinates, shared between the board and `Cst92xx`.
pub type Cst92xxContacts = Arc<Mutex<[TouchState; CST92XX_CONTACTS]>>;

pub struct Cst92xx {
    ptr: u16,
    phase: u8,
    report: [u8; 12],
    reported_down: [bool; CST92XX_CONTACTS],
    probed: bool,
    pub sleeping: bool,
    pub reports: u64,
    touch: Cst92xxContacts,
    contacts: Arc<AtomicU64>,
    chip_type: u16,
    width: u16,
    height: u16,
}

impl Cst92xx {
    pub const REPORT: u16 = 0xd000;
    pub const ACK: u8 = 0xab;
    const PROJECT_ID: u16 = 0x6854;
    const EMPTY: [u8; 12] = [0, 0, 0, 0, 0, 0, Self::ACK, 0, 0, 0, 0, 0];

    pub fn new(chip_type: u16, width: u16, height: u16, touch: Cst92xxContacts) -> Self {
        assert!(width > 0 && height > 0);
        Self {
            ptr: 0, phase: 0, report: Self::EMPTY, reported_down: [false; CST92XX_CONTACTS],
            probed: false, sleeping: false, reports: 0, touch, contacts: Default::default(),
            chip_type, width, height,
        }
    }

    /// Count reports read at `0xD000` that carried at least one active contact (event 6).
    pub fn with_contact_reports(mut self, contacts: Arc<AtomicU64>) -> Self { self.contacts = contacts; self }

    fn latch_report(&mut self) {
        let mut touch = self.touch.lock().expect("CST92xx touch state mutex poisoned");
        self.report = Self::EMPTY;
        let mut count = 0;
        let mut released = None;
        for (id, t) in touch.iter_mut().enumerate() {
            t.observe();
            let (x, y) = (t.x.min(self.width - 1), t.y.min(self.height - 1));
            if t.down {
                let at = if count == 0 { 0 } else { 7 };
                self.report[at..at + 4].copy_from_slice(&[(id as u8) << 4 | 0x06, (x >> 4) as u8, (y >> 4) as u8, ((x & 15) << 4 | (y & 15)) as u8]);
                count += 1;
            } else if self.reported_down[id] && t.seen && released.is_none() {
                released = Some((id as u8, x, y));
            }
            self.reported_down[id] = t.down;
        }
        if count != 0 {
            self.report[5] = count;
            self.contacts.fetch_add(1, Ordering::Relaxed);
        } else if let Some((id, x, y)) = released {
            self.report[..4].copy_from_slice(&[id << 4, (x >> 4) as u8, (y >> 4) as u8, ((x & 15) << 4 | (y & 15)) as u8]);
            self.report[5] = 1;
        }
    }

    fn reg(&self, addr: u16) -> u8 {
        let [wl, wh] = self.width.to_le_bytes(); let [hl, hh] = self.height.to_le_bytes();
        let [pl, ph] = Self::PROJECT_ID.to_le_bytes(); let [cl, ch] = self.chip_type.to_le_bytes();
        match addr {
            0x0003 if self.probed => 0x1e,
            0xd000..=0xd00b => self.report[usize::from(addr - 0xd000)],
            0xd1f8 => wl, 0xd1f9 => wh, 0xd1fa => hl, 0xd1fb => hh,
            0xd1fe | 0xd1ff => 0xca,
            0xd204 => pl, 0xd205 => ph, 0xd206 => cl, 0xd207 => ch,
            0xd208 => 0x01,
            0xd225 => ch, 0xd226 | 0xd227 => 0xca,
            0xd228..=0xd22b => 0x1234_5678u32.to_le_bytes()[usize::from(addr - 0xd228)],
            _ => 0,
        }
    }
}

impl I2cDevice for Cst92xx {
    fn start(&mut self, read: bool) -> bool {
        if !read { self.phase = 0; } else if self.ptr == Self::REPORT { self.reports += 1; self.latch_report(); }
        true
    }
    fn write(&mut self, byte: u8) -> bool {
        match self.phase {
            0 => { self.ptr = u16::from(byte) << 8; self.phase = 1; }
            1 => {
                self.ptr |= u16::from(byte);
                self.phase = 2;
                match self.ptr {
                    0xd11e => self.probed = true,
                    0xd105 => self.sleeping = true,
                    0xd109 => self.sleeping = false,
                    _ => {}
                }
            }
            _ => { self.ptr = self.ptr.wrapping_add(1); }
        }
        true
    }
    fn read(&mut self) -> u8 { let value = self.reg(self.ptr); self.ptr = self.ptr.wrapping_add(1); value }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_repeated(device: &mut Cst92xx, addr: u16, count: usize) -> Vec<u8> {
        assert!(device.start(false));
        for byte in addr.to_be_bytes() { assert!(device.write(byte)); }
        assert!(device.start(true));
        (0..count).map(|_| device.read()).collect()
    }

    fn read_stopped(device: &mut Cst92xx, addr: u16, count: usize) -> Vec<u8> {
        assert!(device.start(false));
        for byte in addr.to_be_bytes() { assert!(device.write(byte)); }
        device.stop();
        assert!(device.start(true));
        (0..count).map(|_| device.read()).collect()
    }

    fn command(device: &mut Cst92xx, cmd: u16) {
        assert!(device.start(false));
        for byte in cmd.to_be_bytes() { assert!(device.write(byte)); }
        device.stop();
    }

    fn ack(device: &mut Cst92xx) {
        assert!(device.start(false));
        for byte in [0xd0, 0x00, Cst92xx::ACK] { assert!(device.write(byte)); }
    }

    #[test]
    fn cst9217_identity_is_what_sensorlib_accepts() {
        let mut device = Cst92xx::new(CST9217, 466, 466, Default::default());
        // SensorLib 0.3.1 `TouchDrvCST92xx::getAttribute`: command mode, then four reads.
        command(&mut device, 0xd101);
        let check = read_repeated(&mut device, 0xd1fc, 4);
        assert_eq!(u32::from_le_bytes(check.try_into().unwrap()) & 0xffff_0000, 0xcaca_0000);
        assert_eq!(read_repeated(&mut device, 0xd1f8, 4), [0xd2, 0x01, 0xd2, 0x01], "466 x 466");
        let kind = read_repeated(&mut device, 0xd204, 4);
        assert_eq!(u16::from_le_bytes([kind[2], kind[3]]), 0x9217);
        let version = read_repeated(&mut device, 0xd208, 8);
        assert_ne!(version[..4], [0xa5; 4], "0xA5A5A5A5 means no firmware");
    }

    #[test]
    fn cst9220_identity_commands_and_report_as_esp_iot_solution_decodes_them() {
        let touch: Cst92xxContacts = Default::default();
        let mut d = Cst92xx::new(CST9220, 480, 480, touch.clone());
        assert_eq!(read_stopped(&mut d, 0x0002, 2), [0, 0]);
        command(&mut d, 0xd11e);
        assert_eq!(read_stopped(&mut d, 0x0002, 2)[1], 0x1e, "command-mode probe");
        command(&mut d, 0xd105);
        assert!(d.sleeping);
        command(&mut d, 0xd109);
        assert!(!d.sleeping);
        let p = read_stopped(&mut d, 0xd204, 8);
        assert_eq!(u16::from_le_bytes([p[0], p[1]]), 0x6854);
        assert_eq!(u16::from_le_bytes([p[2], p[3]]), 0x9220);
        let c = read_stopped(&mut d, 0xd224, 4);
        assert_eq!((c[1], u16::from_le_bytes([c[2], c[3]])), (p[3], 0xcaca));
        assert_eq!(read_stopped(&mut d, 0xd228, 4), 0x1234_5678u32.to_le_bytes());
        assert_eq!(read_stopped(&mut d, 0xd1f8, 4), [0xe0, 1, 0xe0, 1]);
        assert_eq!(read_stopped(&mut d, 0xd000, 7), [0, 0, 0, 0, 0, 0, 0xab], "idle before any touch: count 0");
        touch.lock().unwrap()[0].update(300, 123, true);
        let r = read_stopped(&mut d, 0xd000, 7);
        assert_eq!(r[0] & 15, 6);
        assert_eq!((u16::from(r[1]) << 4 | u16::from(r[3] >> 4), u16::from(r[2]) << 4 | u16::from(r[3] & 15)), (300, 123));
        touch.lock().unwrap()[0].update(300, 123, false);
        assert_eq!(read_stopped(&mut d, 0xd000, 7), [0x00, 0x12, 0x07, 0xcb, 0, 1, 0xab], "first read after lift: event-0 release record");
        assert_eq!(read_stopped(&mut d, 0xd000, 7), [0, 0, 0, 0, 0, 0, 0xab], "then count 0");
        assert_eq!(d.reports, 4);
    }

    #[test]
    fn short_tap_is_kept_until_read_then_emits_release_record_then_zero() {
        let touch: Cst92xxContacts = Default::default();
        let contacts = Arc::new(AtomicU64::new(0));
        let mut device = Cst92xx::new(CST9217, 466, 466, touch.clone()).with_contact_reports(contacts.clone());
        assert_eq!(read_repeated(&mut device, 0xd000, 15), [0, 0, 0, 0, 0, 0, 0xab, 0, 0, 0, 0, 0, 0, 0, 0]);
        touch.lock().unwrap()[0].update(0x1a5, 0x0c3, true);
        touch.lock().unwrap()[0].update(0x1a5, 0x0c3, false);
        let report = read_repeated(&mut device, 0xd000, 15);
        assert_eq!(report[..7], [0x06, 0x1a, 0x0c, 0x53, 0, 1, 0xab]);
        assert_eq!(report[7..], [0; 8], "no second contact");
        ack(&mut device);
        assert_eq!(read_repeated(&mut device, 0xd000, 7), [0x00, 0x1a, 0x0c, 0x53, 0, 1, 0xab], "event-0 release record");
        ack(&mut device);
        assert_eq!(read_repeated(&mut device, 0xd000, 7), [0, 0, 0, 0, 0, 0, 0xab], "then count 0");
        assert_eq!(contacts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn identity_reads_do_not_consume_a_contact() {
        let touch: Cst92xxContacts = Default::default();
        let mut device = Cst92xx::new(CST9217, 466, 466, touch.clone());
        touch.lock().unwrap()[0].update(10, 20, true);
        touch.lock().unwrap()[0].update(10, 20, false);
        read_repeated(&mut device, 0xd204, 4);
        let report = read_repeated(&mut device, 0xd000, 7);
        assert_eq!((report[0] & 0x0f, report[5]), (6, 1));
    }

    #[test]
    fn two_contacts_keep_the_survivor_visible_on_partial_lift_and_release_the_last_with_event_zero() {
        let touch: Cst92xxContacts = Default::default();
        let contacts = Arc::new(AtomicU64::new(0));
        let mut device = Cst92xx::new(CST9217, 466, 466, touch.clone()).with_contact_reports(contacts.clone());
        touch.lock().unwrap()[0].update(0x1a5, 0x0c3, true);
        touch.lock().unwrap()[1].update(0x012, 0x1d1, true);
        assert_eq!(read_repeated(&mut device, 0xd000, 15), [0x06, 0x1a, 0x0c, 0x53, 0, 2, 0xab, 0x16, 0x01, 0x1d, 0x21, 0, 0, 0, 0]);
        // Partial lift of contact 0: contact 1 stays visible at slot 0 with id 1 and event 6.
        touch.lock().unwrap()[0].update(0x1a5, 0x0c3, false);
        assert_eq!(read_repeated(&mut device, 0xd000, 15), [0x16, 0x01, 0x1d, 0x21, 0, 1, 0xab, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Last contact lifts: one release record for contact 1 (id 1, event 0), then count 0.
        touch.lock().unwrap()[1].update(0x012, 0x1d1, false);
        assert_eq!(read_repeated(&mut device, 0xd000, 15), [0x10, 0x01, 0x1d, 0x21, 0, 1, 0xab, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(read_repeated(&mut device, 0xd000, 15), [0, 0, 0, 0, 0, 0, 0xab, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(contacts.load(Ordering::Relaxed), 2, "active reports only, not the release record");
    }

    #[test]
    fn clearing_touch_state_on_reset_skips_any_pending_release_record() {
        let touch: Cst92xxContacts = Default::default();
        let mut device = Cst92xx::new(CST9217, 466, 466, touch.clone());
        touch.lock().unwrap()[0].update(100, 200, true);
        assert_eq!(read_repeated(&mut device, 0xd000, 7)[0] & 0x0f, 6);
        *touch.lock().unwrap() = Default::default();
        assert_eq!(read_repeated(&mut device, 0xd000, 7), [0, 0, 0, 0, 0, 0, 0xab]);
    }
}
