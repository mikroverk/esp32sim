//! NXP PN532 NFC controller on I2C (UM0701-02 §§6.2, 7).
use esp_periph::i2c::I2cDevice;
use std::collections::VecDeque;

pub const PN532_ADDRESS: u8 = 0x24;
const ACK: [u8; 6] = [0, 0, 0xff, 0, 0xff, 0];
const NACK: [u8; 6] = [0, 0, 0xff, 0xff, 0, 0];
const TRAILER: [u8; 16] = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 7, 0x80, 0x69, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];

/// One simulated ISO14443A card. Four-byte UIDs model Classic 1K; seven-byte UIDs model NTAG213.
#[derive(Clone)]
pub struct Pn532Tag { uid: Vec<u8>, memory: Vec<u8> }
impl Pn532Tag {
    /// Reject lengths not supported by ISO14443A. A ten-byte UID has no simulated memory.
    pub fn new(uid: &[u8]) -> Option<Self> {
        if ![4, 7, 10].contains(&uid.len()) { return None; }
        let mut memory = match uid.len() { 4 => vec![0; 1024], 7 => vec![0; 180], _ => vec![] };
        let bcc = |b: &[u8]| b.iter().fold(0, |a, b| a ^ b);
        if uid.len() == 4 {
            memory[..8].copy_from_slice(&[uid[0], uid[1], uid[2], uid[3], bcc(uid), 8, 4, 0]);
            for i in (48..1024).step_by(64) { memory[i..i+16].copy_from_slice(&TRAILER); }
        } else if uid.len() == 7 {
            memory[..16].copy_from_slice(&[uid[0], uid[1], uid[2], 0x88 ^ bcc(&uid[..3]), uid[3], uid[4], uid[5], uid[6], bcc(&uid[3..]), 0x48, 0, 0, 0xe1, 0x10, 0x12, 0]);
            memory[16..24].copy_from_slice(&[1, 3, 0xa0, 0x0c, 0x34, 3, 0, 0xfe]);
            memory[160..176].copy_from_slice(&[0, 0, 0, 0xbd, 4, 0, 0, 0xff, 0, 5, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        }
        Some(Self { uid: uid.to_vec(), memory })
    }
    pub fn uid(&self) -> &[u8] { &self.uid }
}

/// Operations complete immediately; no IRQ, RF timing or analog field is simulated.
pub struct Pn532 {
    tag: Option<Pn532Tag>, selected: bool, sector: Option<usize>,
    input: Vec<u8>, reading: bool, pos: usize, queue: VecDeque<Vec<u8>>, last: Vec<u8>,
}
impl Default for Pn532 { fn default() -> Self { Self::new() } }
impl Pn532 {
    pub fn new() -> Self {
        Self { tag: Pn532Tag::new(&[0xde, 0xad, 0xbe, 0xef]), selected: false, sector: None,
            input: Vec::new(), reading: false, pos: 0, queue: VecDeque::new(), last: Vec::new() }
    }
    /// Replace or remove the card. The caller can retain a removed tag and reinsert it with its memory.
    pub fn set_tag(&mut self, tag: Option<Pn532Tag>) -> Option<Pn532Tag> {
        self.selected = false; self.sector = None; std::mem::replace(&mut self.tag, tag)
    }
    pub fn tag(&self) -> Option<&Pn532Tag> { self.tag.as_ref() }
    fn frame(body: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 0xff];
        if body.len() <= 255 {
            let n = body.len() as u8; out.extend([n, n.wrapping_neg()]);
        } else {
            let [hi, lo] = (body.len() as u16).to_be_bytes();
            out.extend([0xff, 0xff, hi, lo, hi.wrapping_add(lo).wrapping_neg()]);
        }
        out.extend_from_slice(body);
        out.extend([body.iter().fold(0u8, |a, b| a.wrapping_add(*b)).wrapping_neg(), 0]);
        out
    }
    fn finish_write(&mut self) {
        let input = std::mem::take(&mut self.input);
        if input == ACK { self.queue.clear(); return; }
        if input == NACK { self.queue.clear(); if !self.last.is_empty() { self.queue.push_back(self.last.clone()); } return; }
        if input.len() < 7 || input[..3] != [0, 0, 0xff] { return; }
        let (start, len) = if input[3..5] == [0xff, 0xff] {
            if input.len() < 10 || input[5].wrapping_add(input[6]).wrapping_add(input[7]) != 0 { return; }
            (8, u16::from_be_bytes([input[5], input[6]]) as usize)
        } else {
            if input[3].wrapping_add(input[4]) != 0 { return; }
            (5, input[3] as usize)
        };
        if len < 2 || input.len() != start + len + 2 || input[start + len + 1] != 0 ||
            input[start..=start+len].iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 || input[start] != 0xd4 { return; }
        let cmd = input[start+1];
        let result = self.command(cmd, &input[start+2..start+len]);
        let body = match result { Some(payload) => [&[0xd5, cmd.wrapping_add(1)][..], &payload].concat(), None => vec![0x7f] };
        self.last = Self::frame(&body);
        self.queue.clear(); self.queue.push_back(ACK.to_vec()); self.queue.push_back(self.last.clone());
    }
    fn command(&mut self, cmd: u8, a: &[u8]) -> Option<Vec<u8>> {
        match (cmd, a) {
            (0x02, []) => Some(vec![0x32, 1, 6, 7]),
            (0x14, [1..=4, rest @ ..]) if rest.len() <= 2 => Some(vec![]),
            (0x32, [item, rest @ ..]) if matches!((*item, rest.len()), (1, 1) | (2, 3) | (4, 1) | (5, 3) | (10, 11) | (11, 8) | (12, 3) | (13, 9)) => Some(vec![]),
            (0x4a, [1..=2, 0, ..]) => {
                self.sector = None; self.selected = self.tag.is_some();
                Some(match &self.tag {
                    None => vec![0],
                    Some(t) => { let (atqa, sak) = match t.uid.len() { 4 => (4, 8), 7 => (0x44, 0), _ => (0x84, 0) };
                        [&[1, 1, 0, atqa, sak, t.uid.len() as u8][..], &t.uid].concat() }
                })
            }
            (0x40, [tg, data @ ..]) => self.exchange(*tg, data),
            (0x44 | 0x52, [1]) => { self.selected = false; self.sector = None; Some(vec![0]) }
            _ => None,
        }
    }
    fn exchange(&mut self, tg: u8, data: &[u8]) -> Option<Vec<u8>> {
        if tg != 1 || !self.selected || self.tag.is_none() { return Some(vec![0x27]); }
        let tag = self.tag.as_mut()?;
        let result: Option<Vec<u8>> = match (tag.uid.len(), data) {
            (4, [key @ (0x60 | 0x61), block, rest @ ..]) if rest.len() == 10 && *block < 64 => {
                let offset = (usize::from(*block) | 3) * 16 + if *key == 0x60 { 0 } else { 10 };
                if tag.memory[offset..offset+6] == rest[..6] && tag.uid == rest[6..] {
                    self.sector = Some(usize::from(*block) / 4); Some(vec![])
                } else { None }
            }
            (4, [0x30, block]) if *block < 64 && self.sector == Some(usize::from(*block) / 4) => {
                let i = usize::from(*block) * 16; let mut b = tag.memory[i..i+16].to_vec();
                if block % 4 == 3 { b[..6].fill(0); } Some(b)
            }
            (4, [0xa0, block, bytes @ ..]) if *block > 0 && *block < 64 && bytes.len() == 16 && self.sector == Some(usize::from(*block) / 4) => {
                let i = usize::from(*block) * 16; tag.memory[i..i+16].copy_from_slice(bytes); Some(vec![])
            }
            (7, [0x30, page]) if *page < 45 => Some((0..16).map(|i| { let p = (usize::from(*page) + i/4) % 45; if p < 43 { tag.memory[p*4+i%4] } else { 0 } }).collect()),
            (7, [0xa2, page, bytes @ ..]) if (2..45).contains(page) && bytes.len() == 4 => {
                for (i, b) in bytes.iter().enumerate() { let cell = &mut tag.memory[usize::from(*page)*4+i];
                    match page { 2 if i < 2 => (), 2 | 3 => *cell |= *b, _ => *cell = *b } }
                Some(vec![])
            }
            _ => None,
        };
        Some(match result { Some(bytes) => [&[0][..], &bytes].concat(), None => { self.sector = None; vec![0x14] } })
    }
}
impl I2cDevice for Pn532 {
    fn start(&mut self, read: bool) -> bool {
        if !self.reading && !self.input.is_empty() { self.finish_write(); }
        self.reading = read; self.pos = 0; true
    }
    fn write(&mut self, b: u8) -> bool { if self.input.len() < 65545 { self.input.push(b); true } else { false } }
    fn read(&mut self) -> u8 {
        let b = if self.pos == 0 { u8::from(!self.queue.is_empty()) } else { self.queue.front().and_then(|f| f.get(self.pos-1)).copied().unwrap_or(0) };
        self.pos = self.pos.saturating_add(1); b
    }
    fn stop(&mut self) {
        // UM0701-02 §6.2.4 implies STOP loses unread bytes. Real modules tolerate
        // Adafruit's status-only poll, so keep the frame until it has been read in full.
        if self.reading {
            if self.queue.front().is_some_and(|f| self.pos > f.len()) { self.queue.pop_front(); }
        } else if !self.input.is_empty() { self.finish_write(); }
        self.pos = 0;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn write(d: &mut Pn532, b: &[u8]) { assert!(d.start(false)); for &x in b { assert!(d.write(x)); } d.stop(); }
    fn read(d: &mut Pn532, n: usize) -> Vec<u8> { assert!(d.start(true)); let v = (0..n).map(|_| d.read()).collect(); d.stop(); v }
    fn send(d: &mut Pn532, cmd: &[u8]) { write(d, &Pn532::frame(&[&[0xd4][..], cmd].concat())); }
    fn cmd(d: &mut Pn532, body: &[u8]) -> Vec<u8> {
        send(d, body); assert_eq!(read(d, 7), [1, 0, 0, 0xff, 0, 0xff, 0]);
        let n = d.queue.front().unwrap().len(); let f = read(d, n+1);
        assert_eq!(f[0], 1); f[6..f.len()-2].to_vec()
    }
    #[test]
    fn pn532_adafruit_poll_and_seeed_single_read() {
        let mut d = Pn532::new(); send(&mut d, &[2]);
        assert_eq!(read(&mut d, 1), [1]); assert_eq!(read(&mut d, 1), [1]);
        assert_eq!(read(&mut d, 7), [1, 0, 0, 0xff, 0, 0xff, 0]);
        assert_eq!(read(&mut d, 1), [1]);
        assert_eq!(read(&mut d, 14), [1, 0, 0, 0xff, 6, 0xfa, 0xd5, 3, 0x32, 1, 6, 7, 0xe8, 0]);
        assert_eq!(read(&mut d, 1), [0]);
        send(&mut d, &[2]); assert_eq!(read(&mut d, 7), [1, 0, 0, 0xff, 0, 0xff, 0]);
        assert_eq!(read(&mut d, 14)[6..12], [0xd5, 3, 0x32, 1, 6, 7]);
    }
    #[test]
    fn pn532_cards_and_exchange() {
        let mut d = Pn532::new();
        assert_eq!(cmd(&mut d, &[0x14, 1, 0x14, 1]), [0xd5, 0x15]);
        assert_eq!(cmd(&mut d, &[0x4a, 1, 0]), [0xd5, 0x4b, 1, 1, 0, 4, 8, 4, 0xde, 0xad, 0xbe, 0xef]);
        let auth = [0x40, 1, 0x60, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xde, 0xad, 0xbe, 0xef];
        assert_eq!(cmd(&mut d, &auth), [0xd5, 0x41, 0]);
        assert_eq!(&cmd(&mut d, &[0x40, 1, 0x30, 0])[3..11], &[0xde, 0xad, 0xbe, 0xef, 0x22, 8, 4, 0]);
        assert_eq!(cmd(&mut d, &[0x40, 1, 0x30, 255]), [0xd5, 0x41, 0x14]);
        let old = d.set_tag(Pn532Tag::new(&[4, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66]));
        assert_eq!(old.unwrap().uid(), [0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(&cmd(&mut d, &[0x4a, 1, 0])[8..], &[4, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        assert_eq!(&cmd(&mut d, &[0x40, 1, 0x30, 0])[3..7], &[4, 0x11, 0x22, 0xbf]);
        d.set_tag(None); assert_eq!(cmd(&mut d, &[0x4a, 1, 0]), [0xd5, 0x4b, 0]);
        assert!(Pn532Tag::new(&[1, 2, 3]).is_none());
    }
    #[test]
    fn pn532_frames_and_recovery() {
        let mut d = Pn532::new(); let mut f = Pn532::frame(&[0xd4, 2]); f[4] ^= 1;
        write(&mut d, &f); assert_eq!(read(&mut d, 1), [0]);
        let mut f = Pn532::frame(&[0xd4, 2]); f[7] ^= 1;
        write(&mut d, &f); assert_eq!(read(&mut d, 1), [0]);
        write(&mut d, &[0, 0, 0xff, 0xff, 0xff, 0, 2, 0xfe, 0xd4, 2, 0x2a, 0]);
        assert_eq!(read(&mut d, 7), [1, 0, 0, 0xff, 0, 0xff, 0]);
        assert_eq!(read(&mut d, 2), [1, 0]);
        assert_eq!(read(&mut d, 14)[6..12], [0xd5, 3, 0x32, 1, 6, 7]);
        write(&mut d, &NACK); assert_eq!(read(&mut d, 14)[6..12], [0xd5, 3, 0x32, 1, 6, 7]);
        send(&mut d, &[0xff]); write(&mut d, &ACK); assert_eq!(read(&mut d, 1), [0]);
    }
}
