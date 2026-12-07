//! A firmware-free guest GATT server on the virtual controller's H4 side, for raw ATT tests.
use super::peer::Session;
use std::collections::VecDeque;

/// The fixture service's 128-bit UUID, 7a3f0001-5e1d-4c2b-9a8e-0f1e2d3c4b5a, in ATT (little-endian) order.
pub const FIXTURE_SERVICE: [u8; 16] = [0x5a, 0x4b, 0x3c, 0x2d, 0x1e, 0x0f, 0x8e, 0x9a, 0x2b, 0x4c, 0x1d, 0x5e, 0x01, 0x00, 0x3f, 0x7a];
pub const VALUE: u16 = 3;
pub const NOTIFY: u16 = 5;
pub const NOTIFY_CCC: u16 = 6;
pub const INDICATE: u16 = 8;
pub const INDICATE_CCC: u16 = 9;
pub const SECURED: u16 = 11;
/// The server's receive MTU, which the exchange answers with.
pub const SERVER_MTU: u16 = 247;
/// ATT PDUs the host holds for credits before a notification is refused (NimBLE's BLE_HS_ENOMEM).
pub const TX_QUEUE_MAX: usize = 16;

const PRIMARY: u16 = 0x2800;
const CHARACTERISTIC: u16 = 0x2803;
const CCC: u16 = 0x2902;
const READ: u8 = 0x02;
const WRITE_NO_RESPONSE: u8 = 0x04;
const WRITE: u8 = 0x08;
const NOTIFY_PROPERTY: u8 = 0x10;
const INDICATE_PROPERTY: u8 = 0x20;

#[derive(Debug, PartialEq, Eq)]
pub enum SendError {
    NotConnected,
    /// The client has not enabled it in the CCC.
    NotSubscribed,
    /// An indication waits for its confirmation (one at a time, Vol 3 Part F 3.4.7.2).
    IndicationPending,
    /// Every transmit buffer is taken: the link is congested.
    Congested,
}

struct Attribute { handle: u16, kind: Vec<u8>, value: Vec<u8> }

/// A guest host stack in place of firmware: it drives the controller through H4 packets as a guest
/// does through VHCI, reads its ACL buffer count from LE Read Buffer Size and sends only against
/// Number Of Completed Packets credits, as NimBLE and Bluedroid do, so congestion reaches it the
/// same way. Its table (fixed handles, `FIXTURE_SERVICE` primary service at 1): `VALUE` (read,
/// write, write without response), `NOTIFY` and `INDICATE` with their CCCs, and `SECURED`, whose
/// read answers Insufficient Authentication: the fixture has no keys.
pub struct GattGuest {
    pub session: Session,
    table: Vec<Attribute>,
    /// ACL buffers the controller has room for (LE Read Buffer Size, then credits).
    credits: u16,
    acl_max: usize,
    tx: VecDeque<Vec<u8>>,
    rx: Vec<u8>,
    connected: bool,
    pub mtu: u16,
    indication_pending: bool,
    /// What the client did, in order: `write HANDLE HEX`, `command HANDLE HEX`, `confirmed`,
    /// `smp HEX` (what the peer's security manager answered), `disconnected REASON`.
    pub log: Vec<String>,
}

fn word(b: &[u8]) -> u16 { u16::from_le_bytes([b[0], b[1]]) }
fn error(request: u8, handle: u16, code: u8) -> Vec<u8> { vec![1, request, handle as u8, (handle >> 8) as u8, code] }

impl Default for GattGuest { fn default() -> Self { Self::new() } }
impl GattGuest {
    /// Initialize the controller and start advertising the fixture service.
    pub fn new() -> Self {
        let mut table = Vec::new();
        let mut add = |handle: u16, kind: u16, value: Vec<u8>| table.push(Attribute { handle, kind: kind.to_le_bytes().to_vec(), value });
        add(1, PRIMARY, FIXTURE_SERVICE.to_vec());
        let declaration = |properties: u8, handle: u16, uuid: u16| { let mut d = vec![properties, handle as u8, (handle >> 8) as u8]; d.extend(uuid.to_le_bytes()); d };
        add(2, CHARACTERISTIC, declaration(READ | WRITE | WRITE_NO_RESPONSE, VALUE, 0xf001));
        add(VALUE, 0xf001, b"hello".to_vec());
        add(4, CHARACTERISTIC, declaration(NOTIFY_PROPERTY, NOTIFY, 0xf002));
        add(NOTIFY, 0xf002, Vec::new());
        add(NOTIFY_CCC, CCC, vec![0, 0]);
        add(7, CHARACTERISTIC, declaration(INDICATE_PROPERTY, INDICATE, 0xf003));
        add(INDICATE, 0xf003, Vec::new());
        add(INDICATE_CCC, CCC, vec![0, 0]);
        add(10, CHARACTERISTIC, declaration(READ, SECURED, 0xf004));
        add(SECURED, 0xf004, b"secret".to_vec());
        let mut guest = Self {
            session: Session::default(), table, credits: 0, acl_max: 0, tx: VecDeque::new(), rx: Vec::new(),
            connected: false, mtu: 23, indication_pending: false, log: Vec::new(),
        };
        guest.hci(0x0c03, &[]);
        guest.hci(0x2002, &[]);
        let mut adv = [0u8; 32];
        let data = [2, 1, 6, 17, 7];
        adv[0] = (data.len() + 16) as u8;
        adv[1..6].copy_from_slice(&data);
        adv[6..22].copy_from_slice(&FIXTURE_SERVICE);
        guest.hci(0x2008, &adv);
        guest.advertise();
        guest
    }
    pub fn advertise(&mut self) { self.hci(0x200a, &[1]); }
    pub fn is_connected(&self) -> bool { self.connected }
    pub fn credits(&self) -> u16 { self.credits }
    /// ATT PDUs waiting for a credit.
    pub fn queued(&self) -> usize { self.tx.len() }
    /// An attribute's value; empty for a handle the table does not have.
    pub fn value(&self, handle: u16) -> &[u8] { self.table.iter().find(|a| a.handle == handle).map_or(&[][..], |a| a.value.as_slice()) }
    /// The guest ends the link (Remote User Terminated Connection).
    pub fn disconnect(&mut self) { self.hci(0x0406, &[1, 0, 0x13]); }
    /// The peripheral asks for security (SMP Security Request, bonding with MITM).
    pub fn security_request(&mut self) { self.l2cap(6, &[0x0b, 0x05]); self.pump(); }

    pub fn notify(&mut self, value: &[u8]) -> Result<(), SendError> {
        self.subscribed(NOTIFY_CCC, 1)?;
        if self.tx.len() >= TX_QUEUE_MAX { return Err(SendError::Congested) }
        let mut p = vec![0x1b, NOTIFY as u8, 0];
        p.extend_from_slice(&value[..value.len().min(self.mtu as usize - 3)]);
        self.att(p);
        Ok(())
    }
    pub fn indicate(&mut self, value: &[u8]) -> Result<(), SendError> {
        self.subscribed(INDICATE_CCC, 2)?;
        if self.indication_pending { return Err(SendError::IndicationPending) }
        if self.tx.len() >= TX_QUEUE_MAX { return Err(SendError::Congested) }
        let mut p = vec![0x1d, INDICATE as u8, 0];
        p.extend_from_slice(&value[..value.len().min(self.mtu as usize - 3)]);
        self.indication_pending = true;
        self.att(p);
        Ok(())
    }
    fn subscribed(&self, ccc: u16, bit: u8) -> Result<(), SendError> {
        if !self.connected { return Err(SendError::NotConnected) }
        if self.value(ccc).first().is_none_or(|v| v & bit == 0) { return Err(SendError::NotSubscribed) }
        Ok(())
    }

    fn hci(&mut self, op: u16, p: &[u8]) {
        let mut packet = vec![1, op as u8, (op >> 8) as u8, p.len() as u8];
        packet.extend_from_slice(p);
        self.session.send(&packet);
        self.pump();
    }
    fn att(&mut self, pdu: Vec<u8>) { self.tx.push_back(pdu); self.pump(); }
    fn l2cap(&mut self, cid: u16, pdu: &[u8]) {
        let mut data = (pdu.len() as u16).to_le_bytes().to_vec();
        data.extend(cid.to_le_bytes());
        data.extend_from_slice(pdu);
        self.acl(&data);
    }
    fn acl(&mut self, data: &[u8]) {
        for (i, part) in data.chunks(self.acl_max.max(27)).enumerate() {
            let mut packet = vec![2, 1, if i == 0 { 0x00 } else { 0x10 }];
            packet.extend((part.len() as u16).to_le_bytes());
            packet.extend_from_slice(part);
            self.credits = self.credits.saturating_sub(1);
            self.session.send(&packet);
        }
    }

    /// Send what credits allow and handle everything the controller has, until neither moves.
    pub fn pump(&mut self) {
        loop {
            let mut moved = false;
            while self.connected {
                let Some(pdu) = self.tx.front() else { break };
                if (pdu.len() + 4).div_ceil(self.acl_max.max(27)) > self.credits as usize { break }
                let Some(pdu) = self.tx.pop_front() else { break };
                self.l2cap(4, &pdu);
                moved = true;
            }
            while let Some(packet) = self.session.pop_packet() {
                moved = true;
                self.packet(&packet);
            }
            if !moved { break }
        }
    }
    fn packet(&mut self, p: &[u8]) {
        match p {
            // Command Complete of LE Read Buffer Size: the ACL data length and buffer count.
            [4, 0x0e, _, _, 0x02, 0x20, 0, len0, len1, count, ..] => { self.acl_max = word(&[*len0, *len1]) as usize; self.credits = *count as u16; }
            [4, 0x3e, _, 1, 0, ..] => { self.connected = true; self.mtu = 23; }
            [4, 0x05, _, 0, _, _, reason] => {
                // The host flushes what the link held and forgets the unbonded client's CCCs.
                self.connected = false;
                self.tx.clear();
                self.indication_pending = false;
                for ccc in [NOTIFY_CCC, INDICATE_CCC] { self.set(ccc, vec![0, 0]); }
                self.credits = 8;
                self.log.push(format!("disconnected 0x{reason:02x}"));
            }
            [4, 0x13, _, 1, _, _, n0, n1] => self.credits = self.credits.saturating_add(word(&[*n0, *n1])),
            [2, _, flags, len0, len1, data @ ..] if data.len() == word(&[*len0, *len1]) as usize => {
                if flags & 0x30 != 0x10 { self.rx.clear(); }
                self.rx.extend_from_slice(data);
                if self.rx.len() < 4 || self.rx.len() < 4 + word(&self.rx) as usize { return }
                let frame = std::mem::take(&mut self.rx);
                let pdu = &frame[4..];
                match word(&frame[2..]) {
                    4 => self.server(pdu),
                    6 => self.log.push(format!("smp {}", super::peer::hex(pdu))),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn set(&mut self, handle: u16, value: Vec<u8>) {
        if let Some(a) = self.table.iter_mut().find(|a| a.handle == handle) { a.value = value; }
    }
    fn range(&self, p: &[u8]) -> Option<(u16, u16)> {
        let (start, end) = (word(&p[1..]), word(&p[3..]));
        (start != 0 && start <= end).then_some((start, end))
    }
    /// The ATT server (Core 5.4 Vol 3 Part F 3.4), for the requests a GATT client's discovery,
    /// reads, writes and subscriptions use; others get Request Not Supported.
    fn server(&mut self, p: &[u8]) {
        let Some(&opcode) = p.first() else { return };
        let response = match opcode {
            0x02 if p.len() == 3 => {
                self.mtu = word(&p[1..]).clamp(23, SERVER_MTU);
                let mut r = vec![3];
                r.extend(SERVER_MTU.to_le_bytes());
                r
            }
            0x04 if p.len() == 5 => match self.range(p) {
                None => error(opcode, word(&p[1..]), 0x01),
                Some((start, end)) => {
                    let mut r = vec![5, 1];
                    for a in self.table.iter().filter(|a| (start..=end).contains(&a.handle)) {
                        if r.len() + 4 > self.mtu as usize { break }
                        r.extend(a.handle.to_le_bytes());
                        r.extend_from_slice(&a.kind);
                    }
                    if r.len() == 2 { error(opcode, start, 0x0a) } else { r }
                }
            },
            0x08 | 0x10 if p.len() == 7 => match self.range(p) {
                None => error(opcode, word(&p[1..]), 0x01),
                Some((start, end)) => {
                    let kind = &p[5..7];
                    let found: Vec<_> = self.table.iter().filter(|a| (start..=end).contains(&a.handle) && a.kind == kind).collect();
                    // A long value is cut to (ATT_MTU - 4) or 253 octets by type, (ATT_MTU - 6) or 251
                    // by group type (Core 5.4 Vol 3 Part F 3.4.4.2, 3.4.4.10): the first entry always fits.
                    let fits = if opcode == 0x10 { (self.mtu as usize - 6).min(251) } else { (self.mtu as usize - 4).min(253) };
                    let mut r = vec![opcode + 1, 0];
                    for a in &found {
                        let group_end = if opcode == 0x10 { SECURED } else { a.handle };
                        let mut entry = a.handle.to_le_bytes().to_vec();
                        if opcode == 0x10 { entry.extend(group_end.to_le_bytes()); }
                        entry.extend_from_slice(&a.value[..a.value.len().min(fits)]);
                        if r[1] == 0 { r[1] = entry.len() as u8; } else if r[1] as usize != entry.len() { break }
                        if r.len() + entry.len() > self.mtu as usize { break }
                        r.extend(entry);
                    }
                    if found.is_empty() { error(opcode, start, 0x0a) } else { r }
                }
            },
            0x0a if p.len() == 3 => {
                let handle = word(&p[1..]);
                match self.table.iter().find(|a| a.handle == handle) {
                    None => error(opcode, handle, 0x01),
                    Some(_) if handle == SECURED => error(opcode, handle, 0x05),
                    Some(a) => {
                        let mut r = vec![0x0b];
                        r.extend_from_slice(&a.value[..a.value.len().min(self.mtu as usize - 1)]);
                        r
                    }
                }
            }
            0x12 | 0x52 if p.len() >= 3 => {
                let handle = word(&p[1..]);
                let value = p[3..].to_vec();
                let status = match handle {
                    VALUE => Ok(()),
                    NOTIFY_CCC | INDICATE_CCC if value.len() == 2 => Ok(()),
                    NOTIFY_CCC | INDICATE_CCC => Err(0x0d),
                    h if self.table.iter().any(|a| a.handle == h) => Err(0x03),
                    _ => Err(0x01),
                };
                match status {
                    Ok(()) => {
                        self.log.push(format!("{} 0x{handle:04x} {}", if opcode == 0x12 { "write" } else { "command" }, super::peer::hex(&value)));
                        self.set(handle, value);
                        if opcode == 0x52 { return }
                        vec![0x13]
                    }
                    Err(_) if opcode == 0x52 => return,
                    Err(code) => error(opcode, handle, code),
                }
            }
            0x1e if p.len() == 1 => {
                self.indication_pending = false;
                self.log.push("confirmed".into());
                return;
            }
            // Commands and the client's responses need no answer; every other request does.
            o if o & 0x40 != 0 || o & 1 != 0 => return,
            _ => error(opcode, 0, 0x06),
        };
        self.att(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::peer::{AttEvent, ATT_RX_WINDOW};

    fn pdu(text: &str) -> Vec<u8> { crate::web::hex_decode(&text.replace(' ', "")).unwrap() }
    /// A guest advertising the fixture and an external client connected to it.
    fn connected() -> GattGuest {
        let mut g = GattGuest::new();
        g.session.command("connect").unwrap();
        g.pump();
        assert!(g.is_connected());
        assert_eq!(g.session.take_att(), None);
        g
    }
    /// The client sends one PDU; what the guest answers.
    fn exchange(g: &mut GattGuest, request: &str) -> Vec<AttEvent> {
        g.session.command(&format!("att {}", request.replace(' ', ""))).unwrap();
        g.pump();
        std::iter::from_fn(|| g.session.take_att()).collect()
    }
    fn one(g: &mut GattGuest, request: &str) -> Vec<u8> {
        match exchange(g, request).as_slice() {
            [AttEvent::Pdu(p)] => p.clone(),
            other => panic!("{request}: {other:?}"),
        }
    }

    #[test]
    fn raw_att_exchanges_mtu_and_carries_large_pdus_in_acl_fragments() {
        let mut g = connected();
        assert_eq!(one(&mut g, "0200 02"), pdu("03f700"), "server MTU 247 for a client MTU 512");
        assert_eq!(g.mtu, 247);
        // A long write crosses the 251-byte ACL data length: the controller fragments it.
        let long: Vec<u8> = (0..245).map(|i| i as u8).collect();
        assert_eq!(one(&mut g, &format!("120300{}", crate::web::hex_encode(&long))), [0x13]);
        assert_eq!(g.value(VALUE), long);
        let mut expected = vec![0x0b];
        expected.extend(&long);
        assert_eq!(one(&mut g, "0a0300"), expected);
        // The guest's own MTU request reaches the client unchanged, which answers it.
        g.session.command("att 0a0300").unwrap();
        g.tx.push_back(vec![2, 0x17, 0]);
        g.pump();
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        assert!(events.contains(&AttEvent::Pdu(vec![2, 0x17, 0])), "{events:?}");
        assert!(g.session.command("att 031700").is_ok());
    }

    #[test]
    fn raw_att_discovers_reads_and_writes_the_guest_table() {
        let mut g = connected();
        let mut services = pdu("1106 0100 0b00");
        services[1] = 20;
        services.extend(FIXTURE_SERVICE);
        assert_eq!(one(&mut g, "100100ffff0028"), services);
        // At the default MTU 23 a page holds three declarations; the client continues after the last.
        assert_eq!(one(&mut g, "080100ffff0328"), pdu("0907 0200 0e0300 01f0 0400 100500 02f0 0700 200800 03f0"));
        assert_eq!(one(&mut g, "080800ffff0328"), pdu("0907 0a00 020b00 04f0"));
        assert_eq!(one(&mut g, "040500 0600"), pdu("0501 0500 02f0 0600 0229"));
        assert_eq!(one(&mut g, "0a0300"), b"\x0bhello");
        assert_eq!(one(&mut g, "1203004849"), [0x13]);
        assert_eq!(one(&mut g, "0a0300"), b"\x0bHI");
        // A write without response is a command: nothing comes back, and the next request goes at once.
        assert_eq!(exchange(&mut g, "5203002a"), []);
        assert_eq!(g.value(VALUE), [0x2a]);
        // ATT errors go to the client as the guest sent them.
        assert_eq!(one(&mut g, "0a0001"), pdu("010a000101"));
        assert_eq!(one(&mut g, "120500ff"), pdu("0112050003"));
        assert_eq!(g.log, ["write 0x0003 4849", "command 0x0003 2a"]);
    }

    #[test]
    fn raw_att_requests_wait_for_the_outstanding_response() {
        let mut g = connected();
        g.session.command("att 0a0300").unwrap();
        g.session.command("att 1203002b").unwrap();
        g.session.command("att 0a0300").unwrap();
        // One request at a time (Vol 3 Part F 3.3.2): the guest sees the next only after answering.
        assert_eq!(g.session.pending_commands(), 3);
        g.pump();
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        assert_eq!(events, [AttEvent::Pdu(b"\x0bhello".to_vec()), AttEvent::Pdu(vec![0x13]), AttEvent::Pdu(vec![0x0b, 0x2b])]);
        assert_eq!(g.session.pending_commands(), 0);
    }

    #[test]
    fn raw_att_subscriptions_carry_notifications_and_confirmed_indications() {
        let mut g = connected();
        assert_eq!(g.notify(b"n"), Err(SendError::NotSubscribed));
        assert_eq!(one(&mut g, "1206000100"), [0x13]);
        assert_eq!(one(&mut g, "1209000200"), [0x13]);
        g.notify(b"tick").unwrap();
        g.indicate(b"alarm").unwrap();
        // The raw client confirms an indication itself: the guest holds the next one until then.
        assert_eq!(g.indicate(b"again"), Err(SendError::IndicationPending));
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        assert_eq!(events, [AttEvent::Pdu(pdu("1b0500 7469636b")), AttEvent::Pdu(pdu("1d0800 616c61726d"))]);
        // A confirmation goes out even while a request is outstanding.
        g.session.command("att 0a0300").unwrap();
        g.session.command("att 1e").unwrap();
        g.pump();
        assert_eq!(g.log.last().map(String::as_str), Some("confirmed"));
        g.indicate(b"again").unwrap();
        assert_eq!(std::iter::from_fn(|| g.session.take_att()).count(), 2, "the read's response and the second indication");
        // Unsubscribing stops them.
        assert_eq!(one(&mut g, "1206000000"), [0x13]);
        assert_eq!(g.notify(b"n"), Err(SendError::NotSubscribed));
    }

    #[test]
    fn raw_att_backpressure_withholds_guest_credits_until_the_host_reads() {
        let mut g = connected();
        assert_eq!(one(&mut g, "1206000100"), [0x13]);
        // The host reads nothing: once ATT_RX_WINDOW events wait, the controller holds the
        // guest's buffer credits, its 8 buffers fill, and then its transmit queue.
        let mut sent = 0;
        while g.notify(&[sent as u8]).is_ok() { sent += 1; }
        assert_eq!(g.notify(b"x"), Err(SendError::Congested));
        assert_eq!(g.credits(), 0);
        assert_eq!(g.queued(), TX_QUEUE_MAX);
        assert_eq!(sent, ATT_RX_WINDOW + 8 + TX_QUEUE_MAX);
        // Reading releases the credits; every notification arrives once, in order, none dropped.
        let mut received = Vec::new();
        while received.len() < sent {
            let Some(event) = g.session.take_att() else { g.pump(); continue };
            received.push(event);
        }
        g.pump();
        assert_eq!(g.session.take_att(), None);
        let expected: Vec<_> = (0..sent).map(|i| AttEvent::Pdu(vec![0x1b, NOTIFY as u8, 0, i as u8])).collect();
        assert_eq!(received, expected);
        assert_eq!((g.credits(), g.queued()), (8, 0));
        g.notify(b"y").unwrap();
    }

    /// 37 events of a link the host has not read yet wait across the reconnect, with its end. They
    /// hold back none of the next link's credits: its first answer joins them at once, its own
    /// window fills, then the guest's 8 buffers and its queue, and the guest congests before any
    /// PDU is lost. A guest reset then ends the link after all of them, in order.
    #[test]
    fn an_unread_ended_link_leaves_the_next_its_whole_window_and_nothing_is_lost() {
        let mut g = connected();
        assert_eq!(one(&mut g, "1206000100"), [0x13]);
        g.session.command("att 0a0300").unwrap();
        g.pump();
        for i in 0..36 { g.notify(&[i]).unwrap(); }
        assert_eq!(g.queued(), 0, "a window and five of the guest's buffers");
        g.disconnect();
        g.pump();
        g.advertise();
        g.session.command("connect").unwrap();
        g.pump();
        g.session.command("att 1206000100").unwrap();
        g.pump();
        assert_eq!(g.credits(), 8, "the old link's events charge the new one nothing");
        let mut sent = 0;
        while sent < 4 * ATT_RX_WINDOW && g.notify(&[sent as u8]).is_ok() { sent += 1; }
        assert_eq!(g.credits(), 0);
        assert_eq!(sent, ATT_RX_WINDOW - 1 + 8 + TX_QUEUE_MAX, "the new link's own window (its answer first), the 8 buffers, the queue");
        g.session.reset();
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        let notification = |i: usize| AttEvent::Pdu(vec![0x1b, NOTIFY as u8, 0, i as u8]);
        let mut expected = vec![AttEvent::Pdu(b"\x0bhello".to_vec())];
        expected.extend((0..36).map(notification));
        expected.extend([AttEvent::Disconnected, AttEvent::Pdu(vec![0x13])]);
        // What the reset caught in the guest's queue never went out.
        expected.extend((0..ATT_RX_WINDOW - 1 + 8).map(notification));
        expected.push(AttEvent::Disconnected);
        assert_eq!(events, expected);
    }

    #[test]
    fn raw_att_ends_with_either_side_disconnecting_and_a_new_link_starts_clean() {
        let mut g = connected();
        assert_eq!(one(&mut g, "1206000100"), [0x13]);
        // The client disconnects: queued requests of the old link are dropped.
        g.session.command("att 0a0300").unwrap();
        g.session.command("att 0a0300").unwrap();
        g.session.command("disconnect").unwrap();
        g.pump();
        assert!(!g.is_connected());
        assert_eq!(g.log.last().map(String::as_str), Some("disconnected 0x13"));
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        assert_eq!(events.last(), Some(&AttEvent::Disconnected));
        assert_eq!(g.session.pending_commands(), 0);
        assert!(g.session.command("disconnect").is_err());
        // A new link: the unbonded subscription is gone, and the guest's MTU is the default again.
        g.advertise();
        g.session.command("connect").unwrap();
        g.pump();
        assert_eq!(g.notify(b"n"), Err(SendError::NotSubscribed));
        assert_eq!(g.mtu, 23);
        assert_eq!(one(&mut g, "0a0300"), b"\x0bhello");
        // The guest disconnects with withheld credits outstanding: they are flushed, not returned.
        assert_eq!(one(&mut g, "1206000100"), [0x13]);
        while g.notify(b"z").is_ok() {}
        g.disconnect();
        g.pump();
        assert!(!g.is_connected());
        let events: Vec<_> = std::iter::from_fn(|| g.session.take_att()).collect();
        assert_eq!(events.last(), Some(&AttEvent::Disconnected));
        g.pump();
        assert_eq!(g.credits(), 8, "no credit for the flushed packets arrives later");
    }

    #[test]
    fn raw_att_leaves_security_and_authentication_to_the_guest() {
        let mut g = connected();
        // An attribute that needs keys answers Insufficient Authentication unchanged; the seam
        // neither pairs nor hides the error.
        assert_eq!(one(&mut g, "0a0b00"), pdu("010a0b0005"));
        // The virtual peer's security manager still answers: Pairing Failed, Pairing Not Supported.
        g.security_request();
        assert_eq!(g.log.last().map(String::as_str), Some("smp 0505"));
        assert_eq!(g.session.take_att(), None, "SMP is not ATT");
    }

    #[test]
    fn a_long_value_read_by_type_after_a_reconnect_at_mtu_23_is_cut_to_fit() {
        let mut g = connected();
        assert_eq!(one(&mut g, "020002"), pdu("03f700"));
        let long: Vec<u8> = (0..245).map(|i| i as u8).collect();
        assert_eq!(one(&mut g, &format!("120300{}", crate::web::hex_encode(&long))), [0x13]);
        g.session.command("disconnect").unwrap();
        g.pump();
        assert_eq!(std::iter::from_fn(|| g.session.take_att()).last(), Some(AttEvent::Disconnected));
        g.advertise();
        g.session.command("connect").unwrap();
        g.pump();
        assert_eq!(g.mtu, 23);
        // One entry, the value cut to ATT_MTU - 4 octets (Core 5.4 Vol 3 Part F 3.4.4.2).
        let mut expected = vec![0x09, 2 + 19, 3, 0];
        expected.extend(&long[..19]);
        assert_eq!(one(&mut g, "080100ffff01f0"), expected);
        // Group type entries at MTU 23 stay whole: a service's value is its 16-octet UUID.
        assert_eq!(one(&mut g, "100100ffff0028")[1], 20);
        assert_eq!(one(&mut g, "020002"), pdu("03f700"));
        let mut expected = vec![0x09, 2 + 243, 3, 0];
        expected.extend(&long[..243]);
        assert_eq!(one(&mut g, "080100ffff01f0"), expected);
    }

    #[test]
    fn without_a_host_raw_att_events_are_logged_and_never_congest_the_guest() {
        let mut g = GattGuest::new();
        g.session.command("connect").unwrap();
        g.pump();
        g.session.drain_log();
        g.session.command("att 1206000100").unwrap();
        g.pump();
        for i in 0..ATT_RX_WINDOW + 20 { g.notify(&[i as u8]).unwrap(); g.pump(); g.session.drain_log(); }
        assert_eq!(g.credits(), 8);
        g.session.command("disconnect").unwrap();
        g.pump();
        let log = g.session.drain_log();
        assert!(log.iter().any(|l| l == "att-rx disconnected"), "{log:?}");
    }

    #[test]
    fn the_scripted_central_is_unchanged_on_the_fixture() {
        let mut g = GattGuest::new();
        g.session.command("connect").unwrap();
        g.session.command("read 3").unwrap();
        g.session.command("subscribe 6").unwrap();
        g.pump();
        g.notify(b"hi").unwrap();
        g.pump();
        let log = g.session.drain_log();
        assert!(log.iter().any(|l| l.starts_with("read handle=0x0003 value=68656c6c6f")), "{log:?}");
        assert!(log.iter().any(|l| l.starts_with("notification handle=0x0005 value=6869")), "{log:?}");
        assert!(!log.iter().any(|l| l.starts_with("att-rx")));
    }
}
