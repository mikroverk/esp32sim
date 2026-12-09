//! SparkFun SerLCD I2C: OpenLCD 88bf6f6 (OpenLCD.ino, Setting_Control.ino), LiquidCrystalFast 1.1 (begin2, write).
use std::sync::{Arc, Mutex};
use esp_periph::i2c::I2cDevice;

pub const SERLCD_ADDRESS: u8 = 0x72;
/// Visible character codes and backlight, shared with the host.
#[derive(Clone)]
pub struct SerLcdState { pub cells: [[u8; 20]; 4], pub width: u8, pub lines: u8, pub rgb: [u8; 3], pub display_on: bool, pub cursor: bool, pub blink: bool, pub glyphs: [[u8; 8]; 8], pub version: u64 }
impl Default for SerLcdState {
    fn default() -> Self { Self { cells: [[b' '; 20]; 4], width: 16, lines: 2, rgb: [255; 3], display_on: true, cursor: false, blink: false, glyphs: [[0; 8]; 8], version: 0 } }
}
pub type SerLcdShared = Arc<Mutex<SerLcdState>>;
#[derive(Clone, Copy)]
enum Mode { Normal, Setting, Command, Contrast, Address, Rgb(usize), Glyph(u8, usize) }
pub struct SerLcd {
    pub state: SerLcdShared, mode: Mode, address: u8, read_pos: usize, write_pos: u8,
    saved: [u8; 80], count: usize, x: usize, y: usize, messages: bool,
    pending: [u8; 8], ddram: [u8; 128], hw: u8, shift: u8, scroll: i8, wrapped: bool, increment: bool, entry_shift: bool,
}
impl SerLcd {
    pub fn new(state: SerLcdShared, address: u8) -> Self {
        Self { state, mode: Mode::Normal, address, read_pos: 0, write_pos: 0, saved: [b' '; 80], count: 0, x: 0, y: 0, messages: true, pending: [0; 8], ddram: [b' '; 128], hw: 0, shift: 0, scroll: 0, wrapped: false, increment: true, entry_shift: false }
    }
    fn dimensions(&self) -> (usize, usize) { let s = self.state.lock().unwrap(); (s.width as usize, s.lines as usize) }
    fn refresh(&self) {
        let mut s = self.state.lock().unwrap();
        let width = usize::from(s.width); let lines = usize::from(s.lines);
        let starts = [0usize, 64, width, 64 + width];
        for (row, start) in starts.iter().enumerate().take(lines) {
            for col in 0..width { s.cells[row][col] = self.ddram[(start & 64) | ((start % 64 + col + usize::from(self.shift)) % 40)]; }
        }
        s.version = s.version.wrapping_add(1);
    }
    fn set_cursor(&mut self, x: usize, y: usize) {
        let (w,h) = self.dimensions(); self.x = x; self.y = y.min(h - 1); self.wrapped = false;
        let start = [0, 64, w, 64+w][self.y];
        self.hw = ((start & 64) | ((x as i32 + (start & 63) as i32 + i32::from(self.scroll)).rem_euclid(40) as usize)) as u8;
    }
    fn clear(&mut self, saved: bool) {
        self.ddram.fill(b' '); self.hw = 0; self.shift = 0; self.scroll = 0; self.x = 0; self.y = 0; self.wrapped = false; self.increment = true;
        if saved { self.saved.fill(b' '); self.count = 0; }
        self.refresh();
    }
    fn begin(&mut self) {
        { let mut s = self.state.lock().unwrap(); s.display_on = true; s.cursor = false; s.blink = false; }
        self.entry_shift = false; self.clear(false);
    }
    fn put(&mut self, b: u8, record: bool) {
        let (w, h) = self.dimensions();
        if self.wrapped || self.scroll != 0 { self.set_cursor(self.x, self.y); }
        if b != b'\r' && b != b'\n' {
            self.ddram[usize::from(self.hw & 127)] = b;
            self.hw = if self.increment { match self.hw { 0x27 => 0x40, 0x67 => 0, x => x.wrapping_add(1) & 127 } } else { match self.hw { 0 => 0x67, 0x40 => 0x27, x => x.wrapping_sub(1) & 127 } };
            if self.entry_shift { self.shift = (self.shift + if self.increment { 1 } else { 39 }) % 40; }
            self.refresh();
        }
        self.wrapped = false; self.x += 1;
        if b == b'\r' || self.x >= w { self.x = 0; self.y = (self.y + 1) % h; self.wrapped = true; }
        if record { self.saved[self.count] = b; self.count = (self.count + 1) % (w * h); }
    }
    fn redraw(&mut self) {
        self.clear(false);
        let (w, h) = self.dimensions();
        for i in 0..w*h { self.put(self.saved[i], false); }
        self.set_cursor(self.count % w, self.count / w);
    }
    fn message(&mut self) { if self.messages { self.redraw(); } }
    fn setting(&mut self, b: u8) {
        match b {
            3..=7 => {
                { let mut s = self.state.lock().unwrap(); match b { 3 => s.width = 20, 4 => s.width = 16, 5 => s.lines = 4, 6 => s.lines = 2, _ => s.lines = 1 }; }
                self.begin(); self.clear(true); self.message();
            }
            8 => { self.mode = Mode::Normal; self.begin(); self.clear(true); }
            9..=23 | 26 | 48 | 49 => self.message(),
            24 => self.mode = Mode::Contrast,
            25 => self.mode = Mode::Address,
            27..=34 => self.mode = Mode::Glyph(b - 27, 0),
            35..=42 => self.put(b - 35, false),
            43 => self.mode = Mode::Rgb(0),
            44 => self.redraw(),
            45 => self.clear(true),
            46 => { self.messages = true; self.redraw(); }
            47 => self.messages = false,
            124 => self.put(b, true),
            128..=217 => {
                { let mut s = self.state.lock().unwrap(); s.rgb[((b - 128) / 30) as usize] = (u16::from((b - 128) % 30) * 255 / 29) as u8; s.version = s.version.wrapping_add(1); }
                self.message();
            }
            _ => ()
        }
    }
    fn command(&mut self, b: u8) {
        if b >= 0x80 {
            let a = b & 0x7f;
            let (x, y) = match a { 0..=19 => (a, 0), 64..=83 => (a-64, 1), 20..=39 => (a-20, 2), 84..=103 => (a-84, 3), _ => (0, 0) };
            self.set_cursor(x as usize, y as usize);
        } else if b >= 0x40 { self.mode = Mode::Glyph((b & 0x3f).wrapping_sub(27) & 7, 0); }
        else if (0x18..=0x1f).contains(&b) {
            let right = b & 4 != 0; self.shift = (self.shift + if right { 39 } else { 1 }) % 40;
            self.scroll = (self.scroll + if right { -1 } else { 1 }) % 40; self.refresh();
        } else if (0x10..=0x17).contains(&b) {
            let (w, h) = self.dimensions(); self.count = if b & 4 != 0 { (self.count + 1) % (w*h) } else { (self.count + w*h - 1) % (w*h) }; self.set_cursor(self.count % w, self.count / w);
        } else if (8..=15).contains(&b) { let mut s = self.state.lock().unwrap(); s.display_on = b & 4 != 0; s.cursor = b & 2 != 0; s.blink = b & 1 != 0; s.version = s.version.wrapping_add(1); }
        else if (4..=7).contains(&b) { self.increment = b & 2 != 0; self.entry_shift = b & 1 != 0; }
        else if b == 1 { self.ddram.fill(b' '); self.hw = 0; self.shift = 0; self.increment = true; self.refresh(); } else if b == 2 || b == 3 { self.hw = 0; self.shift = 0; self.refresh(); }
    }
    fn receive(&mut self, b: u8) {
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => match b { 124 => self.mode = Mode::Setting, 254 => self.mode = Mode::Command, 8 => { let (w,h) = self.dimensions(); self.count = (self.count + w*h - 1) % (w*h); self.saved[self.count] = b' '; self.redraw(); }, _ => self.put(b, true) },
            Mode::Setting => self.setting(b), Mode::Command => self.command(b), Mode::Contrast => self.message(),
            Mode::Address => { self.address = if (1..=127).contains(&b) { b } else { SERLCD_ADDRESS }; self.message(); }
            Mode::Rgb(i) => { self.pending[i] = b; if i < 2 { self.mode = Mode::Rgb(i+1); } else { let mut s = self.state.lock().unwrap(); s.rgb.copy_from_slice(&self.pending[..3]); s.version = s.version.wrapping_add(1); } }
            Mode::Glyph(slot, i) => { self.pending[i] = b; if i < 7 { self.mode = Mode::Glyph(slot, i+1); } else { { let mut s = self.state.lock().unwrap(); s.glyphs[slot as usize] = self.pending.map(|v| v & 31); } self.begin(); } }
        }
    }
}
impl I2cDevice for SerLcd {
    fn address(&self, _: u8) -> u8 { self.address }
    fn start(&mut self, read: bool) -> bool { if read { self.read_pos = 0; } else { self.write_pos = 0; } true }
    fn write(&mut self, b: u8) -> bool {
        // ArduinoCore-avr 1.8.6 Wire/utility/twi.{h,c}: 32 stored bytes, byte 33 ACKed but dropped, then NACK.
        self.write_pos = self.write_pos.saturating_add(1);
        if self.write_pos <= 32 { self.receive(b); }
        self.write_pos <= 33
    }
    fn read(&mut self) -> u8 { let b = if self.read_pos == 0 { 0 } else { 0xff }; self.read_pos = self.read_pos.saturating_add(1); b }
}
pub struct SerLcdI2c(pub Arc<Mutex<SerLcd>>);
impl I2cDevice for SerLcdI2c {
    fn address(&self, configured: u8) -> u8 { self.0.lock().unwrap().address(configured) }
    fn start(&mut self, read: bool) -> bool { self.0.lock().unwrap().start(read) }
    fn write(&mut self, b: u8) -> bool { self.0.lock().unwrap().write(b) }
    fn read(&mut self) -> u8 { self.0.lock().unwrap().read() }
    fn stop(&mut self) { self.0.lock().unwrap().stop(); }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn send(d: &mut SerLcd, bytes: &[u8]) { assert!(d.start(false)); for &b in bytes { assert!(d.write(b)); } d.stop(); }
    #[test]
    fn serlcd_library_commands() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, &[124, 43, 255, 0, 16, 124, 24, 5, 124, 45]); send(&mut d, b"Hello, World!");
        { let s = s.lock().unwrap(); assert_eq!(&s.cells[0][..13], b"Hello, World!"); assert_eq!(s.rgb, [255, 0, 16]); }
        send(&mut d, &[254, 0xc0]); send(&mut d, b"Line 2"); assert_eq!(&s.lock().unwrap().cells[1][..6], b"Line 2");
        send(&mut d, &[124, 157, 124, 158, 124, 217]); assert_eq!(s.lock().unwrap().rgb, [255, 0, 255]);
        send(&mut d, &[124, 25, 0x55]); assert_eq!(d.address(SERLCD_ADDRESS), 0x55);
        assert!(d.start(true)); assert_eq!(d.read(), 0); assert_eq!(d.read(), 0xff);
    }
    #[test]
    fn serlcd_geometry_redraw_and_address_fallback() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, &[124, 3, 124, 5]);
        { let state = s.lock().unwrap(); assert_eq!((state.width, state.lines), (20, 4)); }
        send(&mut d, b"First"); send(&mut d, &[254, 0xc0]); send(&mut d, b"Second");
        send(&mut d, &[124, 24, 5]);
        assert_eq!(&s.lock().unwrap().cells[0][..11], b"FirstSecond");
        send(&mut d, &[124, 25, 0]); assert_eq!(d.address(0), SERLCD_ADDRESS);
    }
    #[test]
    fn serlcd_hd44780_commands_and_fast_backlight() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        assert_eq!(s.lock().unwrap().rgb, [255; 3]);
        // SerLCD 1.0.9 setBacklight: display off, legacy RGB, display on.
        send(&mut d, &[254, 8, 124, 157, 124, 187, 124, 217, 254, 12]);
        send(&mut d, &[124, 43, 12, 34, 56, 124, 45]); send(&mut d, b"Hello, World!");
        send(&mut d, &[254, 0xc0]); send(&mut d, b"Line 2");
        { let s = s.lock().unwrap(); assert_eq!(s.rgb, [12,34,56]); assert_eq!(&s.cells[0][..13], b"Hello, World!"); assert_eq!(&s.cells[1][..6], b"Line 2"); }
        send(&mut d, &[254, 0x18]); assert_eq!(&s.lock().unwrap().cells[0][..5], b"ello,");
        send(&mut d, &[254, 0x1c]); assert_eq!(&s.lock().unwrap().cells[0][..5], b"Hello");
        send(&mut d, &[254, 0x0b]); { let s = s.lock().unwrap(); assert!(!s.display_on && s.cursor && s.blink); }
        send(&mut d, &[254, 0x0c, 254, 0x05]); assert!(!d.increment && d.entry_shift);
        send(&mut d, &[254, 0x06, 254, 0x02]); assert_eq!((d.hw,d.shift), (0,0));
        send(&mut d, &[124, 27, 1,2,3,4,5,6,7,31]); assert_eq!(s.lock().unwrap().glyphs[0], [1,2,3,4,5,6,7,31]);
        send(&mut d, &[124, 45]); assert_eq!(s.lock().unwrap().cells[0], [b' ';20]);
        send(&mut d, &[124, 24, 5]); assert_eq!(s.lock().unwrap().cells[0], [b' ';20]);
    }
    #[test]
    fn serlcd_split_commands_wrap_and_clear() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, b"12345678901234567"); assert_eq!(s.lock().unwrap().cells[1][0], b'7');
        send(&mut d, &[124]); send(&mut d, &[45]); assert_eq!(s.lock().unwrap().cells[0], [b' ';20]);
        send(&mut d, &[124, 124]); assert_eq!(s.lock().unwrap().cells[0][0], b'|');
    }
    #[test]
    fn serlcd_wire_receive_limit() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        assert!(d.start(false));
        for (i, &b) in b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ!".iter().enumerate() { assert_eq!(d.write(b), i < 33, "byte {}", i+1); }
        d.stop();
        { let s = s.lock().unwrap(); assert_eq!(&s.cells[0][..16], b"0123456789ABCDEF"); assert_eq!(&s.cells[1][..16], b"GHIJKLMNOPQRSTUV"); }
        send(&mut d, b"!"); assert_eq!(s.lock().unwrap().cells[0][0], b'!');
        send(&mut d, &[124]); send(&mut d, &[45]); assert_eq!(s.lock().unwrap().cells[0], [b' ';20]);
    }
    #[test]
    fn serlcd_begin_resets_display_and_entry_flags() {
        for restart in [&[124, 4][..], &[124, 27, 1,2,3,4,5,6,7,8], &[124, 8]] {
            let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
            send(&mut d, &[254, 0x0b, 254, 0x05]); send(&mut d, b"Text"); send(&mut d, restart);
            let s = s.lock().unwrap(); assert!(s.display_on); assert!(!s.cursor && !s.blink); assert!(d.increment && !d.entry_shift); assert_eq!(&s.cells[0][..16], &[b' ';16]);
        }
    }
    #[test]
    fn serlcd_raw_clear_preserves_library_cursor() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, b"Hello"); send(&mut d, &[254, 1]);
        assert_eq!(&s.lock().unwrap().cells[0][..16], &[b' ';16]);
        send(&mut d, b"ABCDEFGHIJKLMNOP");
        { let s = s.lock().unwrap(); assert_eq!(&s.cells[0][..16], b"ABCDEFGHIJK     "); assert_eq!(&s.cells[1][..16], b"LMNOP           "); }
        send(&mut d, &[254, 0x18]); let cursor = (d.x,d.y,d.scroll,d.wrapped);
        send(&mut d, &[254, 1]); assert_eq!((d.x,d.y,d.scroll,d.wrapped), cursor);
    }
    #[test]
    fn serlcd_messages_version_and_unrecorded_glyph() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, b"A"); send(&mut d, &[254, 0xc0]); send(&mut d, b"B");
        send(&mut d, &[124, 47, 124, 24, 5, 124, 128]);
        { let s = s.lock().unwrap(); assert_eq!(s.cells[0][0], b'A'); assert_eq!(s.cells[0][1], b' '); assert_eq!(s.cells[1][0], b'B'); }
        send(&mut d, &[124, 44]); assert_eq!(&s.lock().unwrap().cells[0][..2], b"AB");
        send(&mut d, &[124, 35]); assert_eq!(s.lock().unwrap().cells[0][2], 0);
        send(&mut d, &[124, 46]); assert_eq!(&s.lock().unwrap().cells[0][..3], b"AB ");
        send(&mut d, &[254, 0xc0]); send(&mut d, b"C"); send(&mut d, &[124, 24, 5]);
        assert_eq!(&s.lock().unwrap().cells[0][..3], b"ABC");
    }
    #[test]
    fn serlcd_backspace_cursor_moves_and_carriage_return() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, b"ABC\x08Z"); assert_eq!(&s.lock().unwrap().cells[0][..3], b"ABZ");
        send(&mut d, &[254, 0x10, b'L', 254, 0x14, b'R']); assert_eq!(&s.lock().unwrap().cells[0][..5], b"ABL R");
        send(&mut d, b"\rN"); assert_eq!(s.lock().unwrap().cells[1][0], b'N');
    }
    #[test]
    fn serlcd_geometry_scroll_and_entry_modes() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, &[124, 5, 254, 0x94, b'C', 254, 0xd4, b'D']);
        { let s = s.lock().unwrap(); assert_eq!(s.cells[2][0], b'C'); assert_eq!(s.cells[3][0], b'D'); }
        assert_eq!((d.ddram[16],d.ddram[80]), (b'C',b'D'));
        send(&mut d, &[124, 7]); assert_eq!(s.lock().unwrap().lines, 1);
        send(&mut d, &[254, 0x18, 254, 0x80, b'S']); assert_eq!(s.lock().unwrap().cells[0][0], b'S');
        send(&mut d, &[124, 45, 254, 0x07, b'A']); assert_eq!(d.shift, 1); assert_eq!(s.lock().unwrap().cells[0][0], b' ');
        send(&mut d, &[254, 0x06, 124, 45, 254, 0x04, b'X', b'Y']);
        assert_eq!(d.ddram[0x67], b'Y'); assert_eq!(d.hw, 0x66);
    }
    #[test]
    fn serlcd_command_glyph_slot_and_clear() {
        let s: SerLcdShared = Default::default(); let mut d = SerLcd::new(s.clone(), SERLCD_ADDRESS);
        send(&mut d, b"Text"); send(&mut d, &[254, 0x40, 1,2,3,4,5,6,7,255]);
        { let s = s.lock().unwrap(); assert_eq!(s.glyphs[5], [1,2,3,4,5,6,7,31]); assert_eq!(&s.cells[0][..16], &[b' ';16]); }
        send(&mut d, &[124, 44]); assert_eq!(&s.lock().unwrap().cells[0][..4], b"Text");
    }

}
