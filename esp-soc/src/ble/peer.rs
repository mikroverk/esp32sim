//! Scriptable central and Battery Service peripheral on the packet link.
use super::*;

/// Iterate complete AD structures; zero padding or a truncated structure ends the list.
pub fn ad_structures(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let len = *data.first()? as usize;
        if len == 0 || len + 1 > data.len() { data = &[]; return None }
        let field = (data[1], &data[2..len + 1]);
        data = &data[len + 1..];
        Some(field)
    })
}

/// Decode the name and service UUID fields shared by HCI and radio observers.
pub fn advertising_fields(data: &[u8]) -> Vec<String> {
    let mut fields = Vec::new();
    for (kind, v) in ad_structures(data) {
        match kind {
            8 | 9 => fields.push(format!("name={:?}", String::from_utf8_lossy(v))),
            2 | 3 => { for u in v.as_chunks::<2>().0 { fields.push(format!("service={}", uuid(u))); } }
            6 | 7 => { for u in v.as_chunks::<16>().0 { fields.push(format!("service={}", uuid(u))); } }
            _ => {}
        }
    }
    fields
}

const ADV: &[u8] = b"\x02\x01\x06\x03\x03\x0f\x18\x09\x09esp32sim";

/// A Bluetooth device around the station (`--ble-nearby`): the guest's scans report it with its
/// address, advertising data, scan response and signal, as a scannable advertiser that does not
/// accept connections (ADV_SCAN_IND). `addr` is in HCI order (least significant byte first);
/// `addr_type` 0 is public, 1 random.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby { pub addr: [u8; 6], pub addr_type: u8, pub rssi: i8, pub adv: Vec<u8>, pub scan_response: Vec<u8> }

/// The most devices around the peer reports.
pub const NEARBY_MAX: usize = 32;

impl Nearby {
    /// `--ble-nearby`'s `key=value,...`: `name` (a Complete Local Name after the LE General
    /// Discoverable Flags, at most 26 bytes so both fit the 31-byte advertising data), `adv` and
    /// `rsp` (the advertising data and the scan response as hex, at most 31 bytes each; `adv`
    /// replaces the data `name` builds), `addr` (as printed, most significant byte first; default:
    /// a random static address derived from the advertising data, the same every run; a random
    /// address may not have the reserved top bits 10, Vol 6 Part B 1.3.2), `type` `random` (default)
    /// or `public`, `rssi` in dBm, -127 to +20 or 127 for "not available" as an LE Advertising
    /// Report carries it (Vol 4 Part E 7.7.65.2; default -60). A device needs `name` or `adv`, not
    /// both.
    pub fn parse(spec: &str) -> Result<Nearby, String> {
        let (mut name, mut adv, mut rsp, mut addr, mut public, mut rssi) = (None, None, Vec::new(), None, false, -60i8);
        let data = |key: &str, value: &str| crate::web::hex_decode(value).filter(|d| d.len() <= 31)
            .ok_or_else(|| format!("invalid nearby-device {key} '{value}': expected hex, at most 31 bytes"));
        for entry in spec.split(',') {
            let (key, value) = entry.split_once('=').ok_or_else(|| format!("invalid nearby-device option '{entry}': expected key=value"))?;
            match key {
                "name" => name = Some(value.to_string()),
                "adv" => adv = Some(data(key, value)?),
                "rsp" => rsp = data(key, value)?,
                "addr" => addr = Some(parse_addr(value).ok_or_else(|| format!("invalid nearby-device addr '{value}': expected six hex octets, aa:bb:cc:dd:ee:ff"))?),
                "type" => public = match value {
                    "public" => true,
                    "random" => false,
                    _ => return Err(format!("invalid nearby-device type '{value}': expected public or random")),
                },
                "rssi" => rssi = value.parse().ok().filter(|r: &i8| (-127..=20).contains(r) || *r == 127)
                    .ok_or_else(|| format!("invalid nearby-device rssi '{value}': expected -127 through 20 dBm, or 127 (not available)"))?,
                _ => return Err(format!("unknown nearby-device option '{key}'")),
            }
        }
        let adv = match (adv, name) {
            (Some(_), Some(_)) => return Err("a nearby device takes name or adv, not both".into()),
            (Some(adv), None) => adv,
            (None, Some(name)) if (1..=26).contains(&name.len()) => {
                let mut d = vec![2, 0x01, 0x06, name.len() as u8 + 1, 0x09];
                d.extend_from_slice(name.as_bytes());
                d
            }
            (None, Some(name)) => return Err(format!("invalid nearby-device name '{name}': 1 to 26 bytes fit the advertising data")),
            (None, None) => return Err("a nearby device needs a name or advertising data (adv=)".into()),
        };
        let addr = addr.unwrap_or_else(|| {
            // FNV-1a over the advertising data; a random static address has its top two bits set
            let h = adv.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &c| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3)).to_le_bytes();
            [h[0], h[1], h[2], h[3], h[4], h[5] | 0xc0]
        });
        if !public && addr[5] >> 6 == 0b10 {
            return Err(format!("invalid nearby-device addr {}: a random address's top bits 10 are reserved", addr_text(&addr)));
        }
        Ok(Nearby { addr, addr_type: u8::from(!public), rssi, adv, scan_response: rsp })
    }

    /// Every `--ble-nearby` spec, at most `NEARBY_MAX`, each on an address of its own and none on
    /// the virtual peer's or the guest's: two advertisers on one address would answer as one.
    pub fn parse_all(specs: &[String]) -> Result<Vec<Nearby>, String> {
        if specs.len() > NEARBY_MAX { return Err(format!("more than {NEARBY_MAX} nearby devices")); }
        let list = specs.iter().map(|s| Self::parse(s)).collect::<Result<Vec<_>, _>>()?;
        for (i, n) in list.iter().enumerate() {
            if n.addr == super::PEER { return Err(format!("nearby device {} has the virtual peer's address", addr_text(&n.addr))); }
            if n.addr == super::ADDRESS { return Err(format!("nearby device {} has the guest's address", addr_text(&n.addr))); }
            if list[..i].iter().any(|o| o.addr == n.addr) { return Err(format!("two nearby devices share the address {}", addr_text(&n.addr))); }
        }
        Ok(list)
    }
}

/// An address as printed (most significant byte first) in HCI order (least significant first).
fn parse_addr(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<_> = text.split(':').collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2) { return None; }
    let mut a = [0u8; 6];
    for (b, p) in a.iter_mut().rev().zip(&parts) { *b = u8::from_str_radix(p, 16).ok()?; }
    Some(a)
}

/// An address as printed (most significant byte first), from its HCI order.
pub fn addr_text(a: &[u8; 6]) -> String { a.iter().rev().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":") }
pub fn hex(b: &[u8]) -> String { crate::web::hex_encode(b) }
fn uuid(b: &[u8]) -> String {
    let s = hex(&b.iter().rev().copied().collect::<Vec<_>>());
    if b.len() == 16 {
        format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..])
    } else { s }
}

#[derive(Clone, Copy, PartialEq)]
enum Request {
    /// A raw ATT request (`att HEX`) waiting for the guest's response.
    Raw,
    Services,
    Characteristics,
    Descriptors,
    Read(u16),
    Write(u16),
}

#[derive(Debug, PartialEq)]
pub enum Command {
    /// `att HEX`: one ATT PDU from an external client, sent unchanged (raw ATT mode).
    Att(Vec<u8>),
    Connect,
    CentralStop,
    Disconnect,
    Discover,
    Read(u16),
    Write(u16, Vec<u8>),
    /// ATT Write Command (opcode 0x52, Core 5.4 Vol 3 Part F 3.4.5.3): no response, so nothing waits for one.
    WriteCmd(u16, Vec<u8>),
    ReadUuid([u8; 16], [u8; 16]),
}
impl std::str::FromStr for Command {
    type Err = String;
    fn from_str(command: &str) -> Result<Self, String> {
        let parts: Vec<_> = command.split_whitespace().collect();
        match parts.as_slice() {
            ["connect"] => return Ok(Self::Connect),
            ["central-stop"] => return Ok(Self::CentralStop),
            ["disconnect"] => return Ok(Self::Disconnect),
            ["discover"] => return Ok(Self::Discover),
            ["read-uuid", service, characteristic] => return Ok(Self::ReadUuid(parse_uuid(service)?, parse_uuid(characteristic)?)),
            ["att", pdu] => return crate::web::hex_decode(pdu).filter(|p| (1..=ATT_PDU_MAX).contains(&p.len())).map(Self::Att)
                .ok_or_else(|| format!("ATT requires 1 to {ATT_PDU_MAX} bytes of hexadecimal data")),
            ["read" | "subscribe", _] | ["write" | "write-cmd", _, _] => {}
            _ => return Err("expected connect, central-stop, disconnect, discover, read HANDLE, read-uuid SERVICE CHARACTERISTIC, write HANDLE HEX, write-cmd HANDLE HEX, subscribe CCC_HANDLE, att PDU".into()),
        }
        let handle =
            if let Some(h) = parts[1].strip_prefix("0x") { u16::from_str_radix(h, 16) } else { parts[1].parse() }
                .ok()
                .filter(|h| *h != 0)
                .ok_or("invalid BLE attribute handle")?;
        Ok(match parts[0] {
            "read" => Self::Read(handle),
            "subscribe" => Self::Write(handle, vec![1, 0]),
            kind => {
                let value = parts[2];
                let bytes = crate::web::hex_decode(value).filter(|b| b.len() <= 20)
                    .ok_or("BLE write requires at most 20 bytes of hexadecimal data")?;
                if kind == "write" { Self::Write(handle, bytes) } else { Self::WriteCmd(handle, bytes) }
            }
        })
    }
}
fn parse_uuid(text: &str) -> Result<[u8; 16], String> {
    let digits: String = text.chars().filter(|c| *c != '-').collect();
    let mut bytes: [u8; 16] = crate::web::hex_decode(&digits).and_then(|b| b.try_into().ok())
        .ok_or("expected a 128-bit BLE UUID")?;
    bytes.reverse();
    Ok(bytes)
}
fn read_by_type(start: u16, end: u16) -> Vec<u8> {
    vec![8, start as u8, (start >> 8) as u8, end as u8, (end >> 8) as u8, 3, 0x28]
}

pub enum ReadStep { Request(Vec<u8>), Value(Vec<u8>) }
enum UuidStage { Service, Characteristic(u16, u16), Value }
/// ATT discovery and read, independent of HCI or radio transport; default MTU 23.
pub struct UuidRead {
    service: [u8; 16],
    characteristic: [u8; 16],
    stage: UuidStage,
}
impl UuidRead {
    pub fn new(service: [u8; 16], characteristic: [u8; 16]) -> Self {
        Self { service, characteristic, stage: UuidStage::Service }
    }
    pub fn request(&self) -> Vec<u8> {
        let mut p = vec![6, 1, 0, 255, 255, 0, 0x28];
        p.extend(self.service);
        p
    }
    pub fn receive(&mut self, p: &[u8]) -> Result<ReadStep, String> {
        if p.first() == Some(&1) { return Err(format!("ATT error {}", hex(p))) }
        match self.stage {
            UuidStage::Service if p.len() >= 5 && p[0] == 7 && (p.len() - 1).is_multiple_of(4) => {
                let start = word(&p[1..]); let end = word(&p[3..]);
                if start == 0 || end < start { return Err("invalid service range".into()) }
                self.stage = UuidStage::Characteristic(start, end);
                Ok(ReadStep::Request(read_by_type(start, end)))
            }
            UuidStage::Characteristic(start, end) if p.len() > 2 && p[0] == 9 && matches!(p[1], 7 | 21) && (p.len() - 2).is_multiple_of(p[1] as usize) => {
                let mut last = start - 1;
                for item in p[2..].chunks_exact(p[1] as usize) {
                    let declaration = word(item); let handle = word(&item[3..]);
                    if declaration <= last || declaration > end || handle <= declaration || handle > end {
                        return Err("invalid characteristic handles".into());
                    }
                    last = declaration;
                    if item[5..] == self.characteristic {
                        if item[2] & 2 == 0 { return Err("characteristic is not readable".into()) }
                        self.stage = UuidStage::Value;
                        return Ok(ReadStep::Request(att_read(handle).to_vec()));
                    }
                }
                if last == end { return Err("characteristic UUID not found".into()) }
                let next = last + 1;
                self.stage = UuidStage::Characteristic(next, end);
                Ok(ReadStep::Request(read_by_type(next, end)))
            }
            UuidStage::Value if p.first() == Some(&0x0b) => Ok(ReadStep::Value(p[1..].to_vec())),
            _ => Err(format!("invalid ATT discovery response {}", hex(p))),
        }
    }
}
pub fn att_read(handle: u16) -> [u8; 3] { [0x0a, handle as u8, (handle >> 8) as u8] }

/// The largest ATT PDU: ATT_MTU 517 (Core 5.4 Vol 3 Part F 3.2.9).
pub const ATT_PDU_MAX: usize = 517;
/// Commands the peer queues at most; more are refused instead of growing without bound.
pub const COMMANDS_MAX: usize = 128;
/// ACL data packets for the guest that it has not read, at most, before the next PDU a command
/// sends waits (`LinkQueues::guest_unread`). A command's PDU (an `att`, or a scripted read, write
/// or discovery step) goes to the controller only while it fits within this many. Otherwise it
/// waits in order in the command queue and goes out as the guest reads, and once `COMMANDS_MAX`
/// commands wait, the next is refused ("BLE command queue is full"). So however fast a host sends
/// PDUs that have no response (Write Commands, notifications), a guest that reads nothing holds at
/// most this many of them, and what the host sent goes out in order once the guest reads again.
///
/// Nothing that answers the guest waits, and no HCI event does: the response or Error Response
/// to the guest's request and the confirmation of its indication (`att`), and the peer's own
/// replies (MTU, L2CAP signaling, a scripted session's confirmations, the guest central's
/// requests) go out at once, past this bound if need be. They answer what the guest sent, which
/// it sends only on the buffer credits (8) it reads back, so a guest that reads nothing gets only
/// a few of them, and a full queue never holds back the controller's events or the answers to
/// what the guest asked.
pub const ACL_TO_GUEST_MAX: usize = 32;
/// The ACL packets a PDU of `len` bytes takes on its way to the guest (`Controller::l2cap`).
fn acl_packets(len: usize) -> usize { (len + 4).div_ceil(ACL_DATA_MAX) }
/// Raw ATT events of the link up now waiting for their host before the peer reports itself busy
/// and the guest's ACL credits wait (`LinkQueues::peer_busy`, `AttRx`).
pub const ATT_RX_WINDOW: usize = 32;
/// Raw ATT events kept at most, the `Dropped` markers included, of the link up now and of links
/// that have ended (`AttRx`). Past it, PDUs are dropped and counted.
pub const ATT_RX_MAX: usize = 128;

/// What the guest's side of a raw ATT session produced, in order (`Session::take_att`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttEvent {
    /// One ATT PDU from the guest: a response, notification, indication or a request of its own.
    Pdu(Vec<u8>),
    /// The link ended (either side, an HCI reset, or a guest reset or controller deinit); the
    /// raw session ends with it.
    Disconnected,
    /// This many events were lost to `ATT_RX_MAX` before the next one.
    Dropped(u64),
}

/// The raw ATT events waiting for their host, in order, in at most `ATT_RX_MAX` places: each
/// event takes one, and a loss count waiting for the next event one more.
///
/// A raw link's credits wait (`full`) while `ATT_RX_WINDOW` (32) of its own events wait, or
/// `ATT_RX_MAX - ATT_RX_WINDOW` (96) in all, so a window's worth of places stays for what the
/// guest still sends on the 8 buffers it holds. A scripted link's credits never wait
/// (`Peer::update_busy`).
///
/// The events of links that have ended still wait in order, each link's end last, across a guest
/// reboot too. They take places but are no part of the next link's window. A link whose guest
/// honors its credits leaves at most 41 (its window, the 8 buffers, its end); behind up to 64
/// events of ended links the next raw link has its whole window, and behind more its credits wait
/// sooner, from its first PDU once 96 wait. So a guest honoring its credits loses nothing unless
/// its host leaves link after link unread: each new link frees its 8 buffers, and a host that
/// reads nothing across about five links loses PDUs.
///
/// A guest ignoring its credits loses PDUs past `ATT_RX_MAX - 2` (126), counted in the marker
/// before the next event (`pdu`). The two places kept mean a link's end, and the count before it,
/// always fit; only when an earlier link's end still waits in the last places is a later end
/// counted with its PDUs (`end`).
#[derive(Default)]
struct AttRx {
    events: VecDeque<AttEvent>,
    /// Events lost since the last one queued: a `Dropped` marker goes in before the next.
    dropped: u64,
    /// The oldest this many events are of links that have ended: they wait for the host and take
    /// their places, but are no part of the window of a link up now.
    ended: usize,
}
impl AttRx {
    fn push(&mut self, event: AttEvent) {
        if self.dropped > 0 { self.events.push_back(AttEvent::Dropped(std::mem::take(&mut self.dropped))); }
        self.events.push_back(event);
    }
    /// The places taken, a waiting marker's included.
    fn len(&self) -> usize { self.events.len() + usize::from(self.dropped > 0) }
    /// Room for this PDU and a waiting marker, short of the two places a link's end keeps.
    fn pdu(&mut self, pdu: Vec<u8>) {
        if self.len() + 1 > ATT_RX_MAX - 2 { self.dropped += 1; } else { self.push(AttEvent::Pdu(pdu)); }
    }
    /// A link's end fits unless an earlier link's end still waits in the last two places. Then
    /// no event of this link was queued either (its PDUs found no room), so it is counted with
    /// them: the last end queued still says the link is down, and the count follows it.
    fn end(&mut self) {
        if self.len() + 1 > ATT_RX_MAX { self.dropped += 1; } else { self.push(AttEvent::Disconnected); }
        self.ended = self.events.len();
    }
    /// The link up now waits for its host: a window of its own events waits, or so many in all
    /// that only a window's places are left. Events of ended links count only toward the latter.
    fn full(&self) -> bool { self.live() >= ATT_RX_WINDOW || self.len() >= ATT_RX_MAX - ATT_RX_WINDOW }
    fn front(&self) -> Option<AttEvent> {
        self.events.front().cloned().or_else(|| (self.dropped > 0).then_some(AttEvent::Dropped(self.dropped)))
    }
    fn take(&mut self) -> Option<AttEvent> {
        match self.events.pop_front() {
            Some(event) => { self.ended = self.ended.saturating_sub(1); Some(event) }
            None => (self.dropped > 0).then(|| AttEvent::Dropped(std::mem::take(&mut self.dropped))),
        }
    }
    /// The events of the link up now, which its credits wait on.
    fn live(&self) -> usize { self.events.len().saturating_sub(self.ended) }
}

/// An ATT response opcode (Core 5.4 Vol 3 Part F 3.4.8): it completes the client's request.
fn att_response(opcode: u8) -> bool { matches!(opcode, 0x01 | 0x03 | 0x05 | 0x07 | 0x09 | 0x0b | 0x0d | 0x0f | 0x11 | 0x13 | 0x17 | 0x19 | 0x21) }
/// An ATT request: neither a command (bit 6) nor a confirmation, so it has a response and the
/// client may have only one outstanding (Vol 3 Part F 3.3.2).
fn att_request(opcode: u8) -> bool { opcode & 0x40 == 0 && opcode != 0x1e && opcode & 1 == 0 }

pub struct Peer {
    link: Link,
    log: Vec<String>,
    commands: VecDeque<Command>,
    advertising: bool,
    connected: bool,
    connecting: bool,
    guest_central: bool,
    pending: Option<Request>,
    discovery_start: u16,
    value: Vec<u8>,
    /// A raw ATT session on this link: `att` sent a PDU, and the guest's ATT goes to its host
    /// unchanged instead of to the scripted central. It owns the link's ATT and ends with it.
    raw: bool,
    /// A host takes the raw ATT events (`Session::take_att`, `claim_att`). Until one does, they
    /// are `att-rx` lines in the log, so a script's exchange is visible and never congests the guest.
    host: bool,
    att_rx: AttRx,
    /// The guest's side of ATT in a raw session: its request the host has yet to answer, and
    /// whether an indication of its waits for the host's confirmation (Core 5.4 Vol 3 Part F
    /// 3.3.2). They are independent of the host's own request outstanding (`pending`).
    guest_request: Option<u8>,
    guest_indication: bool,
    /// The devices around (`set_nearby`), and the guest's scan, active or passive, while it runs.
    nearby: Vec<Nearby>,
    scanning: Option<bool>,
    /// The next command waits for the guest to read (`ACL_TO_GUEST_MAX`): it goes out as the
    /// guest does, without another event.
    held: bool,
}
impl Peer {
    fn new(link: Link) -> Self {
        Self {
            link,
            log: Vec::new(),
            commands: VecDeque::new(),
            advertising: false,
            connected: false,
            connecting: false,
            guest_central: false,
            pending: None,
            discovery_start: 1,
            value: vec![100],
            raw: false,
            host: false,
            att_rx: AttRx::default(),
            guest_request: None,
            guest_indication: false,
            nearby: Vec::new(),
            scanning: None,
            held: false,
        }
    }
    /// The devices around, replacing the ones there were; a running scan hears the new list at once.
    pub fn set_nearby(&mut self, list: Vec<Nearby>) {
        self.nearby = list;
        if let Some(active) = self.scanning { self.report_nearby(active); }
    }
    fn report_nearby(&mut self, active: bool) {
        for n in &self.nearby {
            self.link.borrow_mut().to_controller.push_back(LinkAction::Report {
                addr: n.addr, addr_type: n.addr_type, data: n.adv.clone(), scan_response: n.scan_response.clone(), rssi: n.rssi, active,
            });
            let fields: Vec<_> = [&n.adv, &n.scan_response].into_iter().flat_map(|data| advertising_fields(data)).collect();
            self.log.push(format!("scan report addr={} rssi={} {}", addr_text(&n.addr), n.rssi, fields.join(" ")));
        }
    }
    fn advertisement(&mut self, adv: Vec<u8>, scan_response: Vec<u8>) {
        let fields: Vec<_> = [&adv, &scan_response].into_iter().flat_map(|data| advertising_fields(data)).collect();
        self.log.push(format!("advertising {} data={}", fields.join(" "), hex(&adv)));
    }
    pub fn command(&mut self, command: &str) -> Result<(), String> {
        let command = command.parse()?;
        if matches!(command, Command::CentralStop | Command::ReadUuid(..)) { return Err("central-stop/read-uuid requires full BLE".into()) }
        if command == Command::Disconnect {
            if !self.connected { return Err("disconnect requires a connection".into()) }
            // Remote User Terminated Connection. The request in flight and the raw session's
            // queued PDUs end with the link, as at the guest's disconnect (`link_ended`).
            self.commands.retain(|c| !matches!(c, Command::Att(_)));
            self.pending = None;
            self.link.borrow_mut().to_controller.push_back(LinkAction::Disconnect(0x13));
            return Ok(());
        }
        if let Command::Att(p) = &command {
            if self.connected && self.guest_central { return Err("raw ATT requires the guest as peripheral".into()) }
            // A response to the guest's request or a confirmation of its indication answers the
            // guest's side of ATT: it neither waits for nor holds up the host's own request.
            if let Some(&opcode) = p.first().filter(|&&o| o == 0x1e || att_response(o)) { return self.answer_guest(opcode, p) }
        } else if command != Command::Connect && (self.raw || self.commands.iter().any(|c| matches!(c, Command::Att(_)))) {
            // One owner per link: scripted ATT would take the raw host's responses and wait forever.
            return Err("the raw ATT session owns this link's ATT until the link ends".into());
        }
        if self.commands.len() >= COMMANDS_MAX { return Err("BLE command queue is full".into()) }
        self.commands.push_back(command);
        self.run_commands();
        Ok(())
    }
    fn run_commands(&mut self) {
        self.held = false;
        while self.pending.is_none() {
            let Some(command) = self.commands.front() else { break };
            if matches!(command, Command::Connect) {
                if !self.advertising || self.connected { break; }
                self.link.borrow_mut().to_controller.push_back(LinkAction::Connect);
                self.advertising = false;
                self.connecting = true;
                self.commands.pop_front();
                break;
            }
            if !self.connected || self.guest_central { break; }
            // A scripted step's PDU fits ATT's default MTU (23): one ACL packet.
            let len = if let Command::Att(p) = command { p.len() } else { 23 };
            if self.to_guest() + acl_packets(len) > ACL_TO_GUEST_MAX {
                self.held = true;
                break;
            }
            match self.commands.pop_front().unwrap() {
                Command::Connect | Command::CentralStop | Command::Disconnect | Command::ReadUuid(..) => unreachable!(),
                Command::Att(p) => {
                    self.raw = true;
                    self.update_busy();
                    if p.first().is_some_and(|&o| att_request(o)) { self.pending = Some(Request::Raw); }
                    self.att(&p);
                }
                Command::Discover => self.discover(Request::Services, 1),
                Command::Read(handle) => {
                    self.pending = Some(Request::Read(handle));
                    self.att(&att_read(handle));
                }
                Command::Write(handle, value) => {
                    self.pending = Some(Request::Write(handle));
                    let mut p = vec![0x12, handle as u8, (handle >> 8) as u8];
                    p.extend(value);
                    self.att(&p);
                }
                Command::WriteCmd(handle, value) => {
                    let mut p = vec![0x52, handle as u8, (handle >> 8) as u8];
                    p.extend(value);
                    self.att(&p);
                    self.log.push(format!("write command handle=0x{handle:04x}"));
                }
            }
        }
    }
    /// The host's answer to the guest, sent unchanged once it matches what the guest has
    /// outstanding: a confirmation (its opcode alone, Core 5.4 Vol 3 Part F 3.4.7.3) of the
    /// guest's indication, or the response or Error Response to the guest's request (3.3.2).
    fn answer_guest(&mut self, opcode: u8, p: &[u8]) -> Result<(), String> {
        if !(self.raw && self.connected) { return Err("raw ATT has nothing of the guest's to answer".into()) }
        if opcode == 0x1e {
            if p.len() != 1 { return Err("a Handle Value Confirmation is its opcode alone".into()) }
            if !std::mem::take(&mut self.guest_indication) { return Err("no indication of the guest's waits for confirmation".into()) }
        } else {
            let Some(request) = self.guest_request else { return Err("no ATT request of the guest's waits for an answer".into()) };
            if opcode != 0x01 && opcode != request.wrapping_add(1) {
                return Err(format!("ATT opcode 0x{opcode:02x} does not answer the guest's request 0x{request:02x}"));
            }
            self.guest_request = None;
        }
        self.att(p);
        Ok(())
    }
    /// The ACL packets on their way to the guest: those the controller holds that it has not read,
    /// and those of the PDUs the controller has yet to take.
    fn to_guest(&self) -> usize {
        let link = self.link.borrow();
        let sent: usize = link.to_controller.iter().map(|a| if let LinkAction::Data(_, p) = a { acl_packets(p.len()) } else { 0 }).sum();
        link.guest_unread + sent
    }
    fn att(&mut self, pdu: &[u8]) { self.l2cap(4, pdu); }
    fn l2cap(&mut self, cid: u16, pdu: &[u8]) { self.link.borrow_mut().to_controller.push_back(LinkAction::Data(cid, pdu.to_vec())); }
    fn poll(&mut self) {
        loop {
            let event = self.link.borrow_mut().to_peer.pop_front();
            let Some(event) = event else { break };
            match event {
                LinkEvent::Advertising(adv, response) => {
                    self.advertising = true;
                    self.advertisement(adv, response);
                }
                LinkEvent::AdvertisingStopped => self.advertising = false,
                LinkEvent::Scan(active) => {
                    self.link.borrow_mut().to_controller.push_back(LinkAction::Advertisement(ADV.to_vec(), active));
                    self.log.push("scan report name=esp32sim service=180f".into());
                    self.scanning = Some(active);
                    self.report_nearby(active);
                }
                LinkEvent::ScanStopped => self.scanning = None,
                LinkEvent::Connected(central) => {
                    self.connecting = false;
                    self.connected = true;
                    self.advertising = false;
                    self.guest_central = central;
                    self.log.push(format!(
                        "connected handle=0x{HANDLE:04x} guest={}",
                        if central { "central" } else { "peripheral" }
                    ));
                }
                LinkEvent::Disconnected => self.link_ended(true),
                LinkEvent::Reset => {
                    self.advertising = false;
                    self.link_ended(self.connected);
                }
                LinkEvent::Data(cid, p) => match cid {
                    4 => self.receive_att(&p),
                    5 if p.len() >= 4 && p[0] == 0x12 => self.l2cap(5, &[0x13, p[1], 2, 0, 0, 0]),
                    6 => self.l2cap(6, &[5, 5]),
                    _ => self.log.push(format!("unsupported L2CAP cid=0x{cid:04x}")),
                },
                LinkEvent::Invalid(reason) => self.log.push(
                    match reason {
                        LinkError::H4 => "invalid H4 packet",
                        LinkError::AclLength => "invalid ACL length or connection handle",
                        LinkError::AclContinuation => "invalid ACL continuation",
                        LinkError::L2capLength => "invalid L2CAP length",
                    }
                    .into(),
                ),
                LinkEvent::Unsupported(op) => self.log.push(format!("unsupported HCI opcode=0x{op:04x}")),
            }
            self.run_commands();
        }
        // What waited for the guest to read goes out as it reads.
        if self.held { self.run_commands(); }
    }
    fn discover(&mut self, kind: Request, start: u16) {
        self.pending = Some(kind);
        self.discovery_start = start;
        let p = match kind {
            Request::Characteristics => read_by_type(start, u16::MAX),
            Request::Services => vec![0x10, start as u8, (start >> 8) as u8, 0xff, 0xff, 0, 0x28],
            _ => vec![4, start as u8, (start >> 8) as u8, 0xff, 0xff],
        };
        self.att(&p);
    }
    fn discovery_next(&mut self, kind: Request) {
        match kind {
            Request::Services => self.discover(Request::Characteristics, 1),
            Request::Characteristics => self.discover(Request::Descriptors, 1),
            Request::Descriptors => self.log.push("discovery complete".into()),
            _ => {}
        }
    }
    /// The link ended: by either side, an HCI reset, or a guest reset or controller deinit
    /// (`Session::reset`). The requests outstanding in both directions end with it, and so does
    /// a raw session: its queued PDUs go, while a queued `connect` and scripted commands wait for
    /// the next link as before. The raw host learns of the end after the events it has not taken.
    fn link_ended(&mut self, was_up: bool) {
        self.connecting = false;
        self.connected = false;
        self.pending = None;
        self.guest_request = None;
        self.guest_indication = false;
        if was_up { self.log.push("disconnected".into()); }
        if !std::mem::take(&mut self.raw) { return }
        self.commands.retain(|c| !matches!(c, Command::Att(_)));
        if self.host { self.att_rx.end(); } else { self.log.push("att-rx disconnected".into()); }
        self.update_busy();
    }
    fn raw_pdu(&mut self, p: &[u8]) {
        if self.host { self.att_rx.pdu(p.to_vec()); } else { self.log.push(format!("att-rx {}", hex(p))); }
        self.update_busy();
    }
    /// Only a raw session's link waits on the raw events: a scripted link's packets never queue
    /// there, so a backlog of ended links holds none of its credits.
    fn update_busy(&mut self) { self.link.borrow_mut().peer_busy = self.raw && self.att_rx.full(); }
    /// The oldest raw ATT event; taking one can release the guest's withheld ACL credits.
    pub fn take_att(&mut self) -> Option<AttEvent> {
        let event = self.att_rx.take();
        self.update_busy();
        event
    }
    fn receive_att(&mut self, p: &[u8]) {
        if p.is_empty() {
            self.log.push("empty ATT packet".into());
            return;
        }
        if self.raw {
            // Everything goes to the external client unchanged: it answers the guest's requests,
            // confirms indications, and sees errors such as Insufficient Authentication as sent.
            let opcode = p[0];
            if att_response(opcode) && self.pending == Some(Request::Raw) { self.pending = None; }
            if att_request(opcode) { self.guest_request = Some(opcode); }
            if opcode == 0x1d { self.guest_indication = true; }
            self.raw_pdu(p);
            return;
        }
        if p[0] == 2 && p.len() == 3 {
            self.att(&[3, 23, 0]);
            return;
        }
        if p[0] == 0x1b || p[0] == 0x1d {
            if p.len() >= 3 {
                self.log.push(format!(
                    "notification handle=0x{:04x} value={} text={:?}",
                    word(&p[1..]),
                    hex(&p[3..]),
                    String::from_utf8_lossy(&p[3..])
                ));
            }
            if p[0] == 0x1d { self.att(&[0x1e]); }
            return;
        }
        if self.guest_central {
            self.peripheral_att(p);
            return;
        }
        let Some(kind) = self.pending.take() else {
            self.log.push(format!("unsolicited ATT {}", hex(p)));
            return;
        };
        if p[0] == 1 && p.len() == 5 {
            if p[4] == 0x0a && matches!(kind, Request::Services | Request::Characteristics | Request::Descriptors) {
                self.discovery_next(kind);
            } else {
                self.log.push(format!(
                    "ATT error request=0x{:02x} handle=0x{:04x} error=0x{:02x}",
                    p[1],
                    word(&p[2..]),
                    p[4]
                ));
            }
            return;
        }
        match kind {
            Request::Read(handle) if p[0] == 0x0b => self.log.push(format!(
                "read handle=0x{handle:04x} value={} text={:?}",
                hex(&p[1..]),
                String::from_utf8_lossy(&p[1..])
            )),
            Request::Write(handle) if p == [0x13] => self.log.push(format!("write complete handle=0x{handle:04x}")),
            Request::Services | Request::Characteristics | Request::Descriptors => {
                let expected = match kind {
                    Request::Services => 0x11,
                    Request::Characteristics => 9,
                    _ => 5,
                };
                if p[0] != expected || p.len() < 2 {
                    self.log.push(format!("invalid ATT discovery response {}", hex(p)));
                    return;
                }
                let size = if kind == Request::Descriptors {
                    match p[1] {
                        1 => 4,
                        2 => 18,
                        _ => 0,
                    }
                } else {
                    p[1] as usize
                };
                let allowed = match kind {
                    Request::Services => matches!(size, 6 | 20),
                    Request::Characteristics => matches!(size, 7 | 21),
                    _ => matches!(size, 4 | 18),
                };
                if !allowed || p.len() == 2 || !(p.len() - 2).is_multiple_of(size) {
                    self.log.push(format!("invalid ATT entry size {}", hex(p)));
                    return;
                }
                let mut last = 0;
                for item in p[2..].chunks_exact(size) {
                    let handle = word(item);
                    let end = if kind == Request::Services { word(&item[2..]) } else { handle };
                    if handle < self.discovery_start || handle <= last || end < handle {
                        self.log.push("invalid non-progressing ATT discovery handles".into());
                        return;
                    }
                    last = end;
                    match kind {
                        Request::Services => {
                            last = word(&item[2..]);
                            self.log.push(format!(
                                "service start=0x{:04x} end=0x{last:04x} uuid={}",
                                word(item),
                                uuid(&item[4..])
                            ));
                        }
                        Request::Characteristics => self.log.push(format!(
                            "characteristic declaration=0x{last:04x} handle=0x{:04x} properties=0x{:02x} uuid={}",
                            word(&item[3..]),
                            item[2],
                            uuid(&item[5..])
                        )),
                        _ => self.log.push(format!("attribute handle=0x{last:04x} uuid={}", uuid(&item[2..]))),
                    }
                }
                if last == u16::MAX {
                    self.discovery_next(kind);
                } else { self.discover(kind, last + 1); }
            }
            _ => self.log.push(format!("unexpected ATT response {}", hex(p))),
        }
    }
    fn peripheral_att(&mut self, p: &[u8]) {
        let error = |code, handle, reason| vec![1, code, handle as u8, (handle >> 8) as u8, reason];
        let response = match p[0] {
            0x10 if p.len() == 7 && word(&p[5..]) == 0x2800 => {
                if word(&p[1..]) == 1 && word(&p[3..]) >= 1 {
                    vec![0x11, 6, 1, 0, 3, 0, 0x0f, 0x18]
                } else { error(p[0], word(&p[1..]), 0x0a) }
            }
            8 if p.len() == 7 && word(&p[5..]) == 0x2803 => {
                if (1..=2).contains(&word(&p[1..])) && word(&p[3..]) >= 2 {
                    vec![9, 7, 2, 0, 0x0a, 3, 0, 0x19, 0x2a]
                } else { error(p[0], word(&p[1..]), 0x0a) }
            }
            4 if p.len() == 5 => {
                let mut response = vec![5, 1];
                for (handle, kind) in [(1u16, 0x2800u16), (2, 0x2803), (3, 0x2a19)] {
                    if (word(&p[1..])..=word(&p[3..])).contains(&handle) {
                        response.extend_from_slice(&handle.to_le_bytes());
                        response.extend_from_slice(&kind.to_le_bytes());
                    }
                }
                if response.len() == 2 {
                    error(p[0], word(&p[1..]), 0x0a)
                } else { response }
            }
            0x0a if p.len() == 3 && word(&p[1..]) == 3 => {
                let mut r = vec![0x0b];
                r.extend_from_slice(&self.value);
                r
            }
            0x12 | 0x52 if p.len() >= 3 && word(&p[1..]) == 3 => {
                self.value = p[3..].to_vec();
                if p[0] == 0x52 { return; }
                vec![0x13]
            }
            _ => error(p[0], if p.len() >= 3 { word(&p[1..]) } else { 0 }, 0x0a),
        };
        self.att(&response);
    }
}

/// Guest H4 endpoint plus an independently replaceable controller and peer link.
pub struct Session {
    pub controller: Box<dyn HciController>,
    pub peer: Peer,
    cycles: u64,
}
impl Default for Session {
    fn default() -> Self {
        let link = Link::default();
        Self::new(Box::new(Controller::new(link.clone())), link)
    }
}
impl Session {
    pub fn new(controller: Box<dyn HciController>, link: Link) -> Self { Self { controller, peer: Peer::new(link), cycles: 0 } }
    /// A guest reset (a reboot, or the controller's deinit): the controller and the peer start
    /// over. A link it ends ends as any other (`Peer::link_ended`): a `disconnected` line, and
    /// for a raw session `AttEvent::Disconnected` after the events its host has not taken. Those
    /// events, their loss count, the host, the log not yet drained and the devices around carry
    /// over, the devices as they are not the chip's; queued commands go, as before.
    pub fn reset(&mut self) {
        let up = self.peer.connected;
        self.peer.link_ended(up);
        self.controller.reset();
        let link = self.peer.link.clone();
        let old = std::mem::replace(&mut self.peer, Peer::new(link));
        self.peer.nearby = old.nearby;
        self.peer.log = old.log;
        self.peer.host = old.host;
        self.peer.att_rx = old.att_rx;
        self.peer.update_busy();
        self.cycles = 0;
    }
    pub fn advance_to(&mut self, cycles: u64) {
        self.cycles = cycles;
        for _ in 0..64 {
            self.controller.advance_to(cycles);
            self.peer.poll();
            if self.peer.link.borrow().to_controller.is_empty() { break; }
        }
    }
    pub fn send(&mut self, packet: &[u8]) {
        self.controller.send_h4(packet);
        self.advance_to(self.cycles);
    }
    pub fn pop_packet(&mut self) -> Option<Vec<u8>> {
        self.advance_to(self.cycles);
        self.controller.poll_h4()
    }
    /// Give the peer a command (`Command`), refused with the reason. It runs at once or waits in
    /// the queue: for the connection, behind the request outstanding, or while the guest has
    /// `ACL_TO_GUEST_MAX` ACL packets unread. Once `COMMANDS_MAX` wait, the next is refused with
    /// "BLE command queue is full". An answer to the guest's request or indication never waits.
    pub fn command(&mut self, command: &str) -> Result<(), String> {
        self.peer.command(command)?;
        self.advance_to(self.cycles);
        Ok(())
    }
    pub fn pending_commands(&self) -> usize {
        self.peer.commands.len() + usize::from(self.peer.pending.is_some()) + usize::from(self.peer.connecting)
    }
    pub fn drain_log(&mut self) -> Vec<String> { std::mem::take(&mut self.peer.log) }
    /// Make the caller the host of the raw ATT events: from now on they wait for it instead of
    /// becoming `att-rx` lines, and while `ATT_RX_WINDOW` of a link's wait (or
    /// `ATT_RX_MAX - ATT_RX_WINDOW` in all), its ACL credits do too. A host claims before it sends
    /// its first `att`, so the guest's answer finds it.
    pub fn claim_att(&mut self) { self.peer.host = true; }
    /// The oldest raw ATT event (`Peer::take_att`); what it releases goes out. Claims, as
    /// `claim_att` does.
    pub fn take_att(&mut self) -> Option<AttEvent> {
        self.peer.host = true;
        let event = self.peer.take_att();
        self.advance_to(self.cycles);
        event
    }
    /// Hand the raw ATT events to their host in order while `deliver` accepts them: the first it
    /// refuses stays first, and the guest's credits wait with it, so a host that cannot take
    /// more congests the guest instead of losing events. Claims, as `claim_att` does.
    pub fn deliver_att(&mut self, deliver: &mut dyn FnMut(&AttEvent) -> bool) {
        self.peer.host = true;
        while let Some(event) = self.peer.att_rx.front() {
            if !deliver(&event) { break }
            self.peer.take_att();
        }
        self.advance_to(self.cycles);
    }
    pub fn is_connected(&self) -> bool { self.peer.connected }
    /// `Peer::set_nearby`, then what it sent goes out.
    pub fn set_nearby(&mut self, list: Vec<Nearby>) {
        self.peer.set_nearby(list);
        self.advance_to(self.cycles);
    }
    pub fn is_advertising(&self) -> bool { self.peer.advertising }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn cmd(c: &mut Session, op: u16, p: &[u8]) {
        let mut packet = vec![1, op as u8, (op >> 8) as u8, p.len() as u8];
        packet.extend_from_slice(p);
        c.send(&packet);
    }
    fn acl(c: &mut Session, p: &[u8]) {
        let mut packet = vec![2, 1, 0x20, (p.len() + 4) as u8, 0, p.len() as u8, 0, 4, 0];
        packet.extend_from_slice(p);
        c.send(&packet);
    }
    const ACL_DATA_MAX_TEST: usize = 251;
    fn connect(c: &mut Session) {
        cmd(c, 0x200a, &[1]);
        c.command("connect").unwrap();
        while c.pop_packet().is_some() {}
    }
    #[test]
    fn full_controller_commands_do_not_queue_in_hci_mode() {
        let mut session = Session::default();
        for command in ["central-stop", "read-uuid 4fafc201-1fb5-459e-8fcc-c5c9c331914b beb5483e-36e1-4688-b7f5-ea07361b26a8"] {
            assert!(session.command(command).unwrap_err().contains("requires full BLE"));
            assert_eq!(session.pending_commands(), 0);
        }
    }

    #[test]
    fn raw_att_commands_are_bounded() {
        assert_eq!("att 0a0300".parse::<Command>().unwrap(), Command::Att(vec![0x0a, 3, 0]));
        assert!(format!("att {}", "00".repeat(ATT_PDU_MAX)).parse::<Command>().is_ok());
        for bad in ["att", "att 0", "att zz", &format!("att {}", "00".repeat(ATT_PDU_MAX + 1))] { assert!(bad.parse::<Command>().is_err(), "{bad}"); }
        let mut c = Session::default();
        for _ in 0..COMMANDS_MAX { c.command("att 0a0300").unwrap(); }
        assert!(c.command("att 0a0300").unwrap_err().contains("full"));
        assert!(c.command("disconnect").unwrap_err().contains("connection"));
    }

    #[test]
    fn raw_att_fragments_fit_the_acl_data_length_including_the_l2cap_header() {
        let mut c = Session::default(); connect(&mut c);
        for len in [246usize, 247, 248, 251, ATT_PDU_MAX] {
            let mut p = vec![0x52, 7, 0]; p.extend((0..len - 3).map(|n| n as u8));
            c.command(&format!("att {}", hex(&p))).unwrap();
            let mut data = Vec::new();
            for i in 0..(len + 4).div_ceil(ACL_DATA_MAX_TEST) {
                let packet = c.pop_packet().unwrap();
                assert_eq!(packet[2], if i == 0 { 0x20 } else { 0x10 });
                assert_eq!(word(&packet[3..]) as usize, packet.len() - 5);
                assert!(packet.len() - 5 <= ACL_DATA_MAX_TEST);
                data.extend_from_slice(&packet[5..]);
            }
            assert!(c.pop_packet().is_none());
            assert_eq!((word(&data) as usize, word(&data[2..])), (len, 4));
            assert_eq!(&data[4..], p);
        }
    }

    #[test]
    fn a_guest_ignoring_its_credits_is_bounded_and_the_loss_counted() {
        let mut c = Session::default(); connect(&mut c);
        c.command("att 0a0300").unwrap();
        assert!(c.take_att().is_none());
        for i in 0..ATT_RX_MAX + 3 { acl(&mut c, &[0x1b, 5, 0, i as u8]); }
        assert!(c.peer.link.borrow().peer_busy);
        assert!(c.peer.att_rx.events.len() <= ATT_RX_MAX - 2, "two places stay for the link's end");
        let mut events = Vec::new();
        while let Some(e) = c.take_att() { events.push(e); }
        assert_eq!(events.len(), ATT_RX_MAX - 1);
        assert_eq!(events.last(), Some(&AttEvent::Dropped(5)));
        assert!(!c.peer.link.borrow().peer_busy);
        // The withheld credits all come back in one Number Of Completed Packets.
        let credits: Vec<u16> = std::iter::from_fn(|| c.pop_packet()).filter(|p| p[1] == 0x13).map(|p| word(&p[6..])).collect();
        assert_eq!(credits.iter().map(|&n| n as usize).sum::<usize>(), ATT_RX_MAX + 3, "every packet is credited once");
        assert_eq!(*credits.last().unwrap() as usize, ATT_RX_MAX + 3 - ATT_RX_WINDOW);
    }

    #[test]
    fn a_reset_ends_a_raw_session_but_keeps_pre_boot_script_commands() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        c.command("att 0a0300").unwrap();
        cmd(&mut c, 0x0c03, &[]);
        assert_eq!(c.pending_commands(), 0, "the raw session's queued request ended with the link");
        assert_eq!(c.take_att(), Some(AttEvent::Disconnected));
        assert!(c.drain_log().iter().any(|l| l == "disconnected"), "an HCI reset ends the link as a disconnection does");
        c.command("connect").unwrap();
        c.command("read 3").unwrap();
        cmd(&mut c, 0x0c03, &[]);
        assert_eq!(c.pending_commands(), 2, "no raw session: an ordinary script survives NimBLE's reset");
        c.command("att 0a0300").unwrap();
        assert_eq!(c.pending_commands(), 3);
    }

    /// The guest's notifications, as a guest ignoring its credits sends them.
    /// An HCI reset ends the link and the credits withheld for it: none comes back afterwards for
    /// a handle that no longer exists, even once the host takes the events they waited on.
    #[test]
    fn an_hci_reset_returns_no_credit_withheld_before_it() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        while c.pop_packet().is_some() {}
        notifications(&mut c, ATT_RX_WINDOW + 2);
        assert_eq!(credits(&mut c), ATT_RX_WINDOW, "two credits are withheld");
        cmd(&mut c, 0x0c03, &[]);
        assert_eq!(std::iter::from_fn(|| c.pop_packet()).collect::<Vec<_>>(), [vec![4, 14, 4, 1, 3, 12, 0]], "the reset completes, and nothing else");
        while c.take_att().is_some() {}
        assert_eq!(credits(&mut c), 0);
    }
    fn notifications(c: &mut Session, n: usize) { for i in 0..n { acl(c, &[0x1b, 5, 0, i as u8]); } }
    /// The ATT PDU of the next ACL packet the peer sent the guest, past any credits.
    fn sent(c: &mut Session) -> Vec<u8> {
        std::iter::from_fn(|| c.pop_packet()).find(|p| p[0] == 2).map(|p| p[9..].to_vec()).unwrap_or_default()
    }
    fn credits(c: &mut Session) -> usize {
        std::iter::from_fn(|| c.pop_packet()).filter(|p| p[1] == 0x13).map(|p| word(&p[6..]) as usize).sum()
    }

    #[test]
    fn a_full_queue_still_ends_the_link_and_stays_bounded() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        notifications(&mut c, ATT_RX_MAX + 6);
        cmd(&mut c, 0x0406, &[1, 0, 0x13]);
        assert!(c.peer.att_rx.events.len() <= ATT_RX_MAX);
        let events: Vec<_> = std::iter::from_fn(|| c.take_att()).collect();
        assert_eq!(events.len(), ATT_RX_MAX);
        assert_eq!(&events[ATT_RX_MAX - 2..], [AttEvent::Dropped(8), AttEvent::Disconnected], "the end is never a drop");
    }

    #[test]
    fn unread_events_of_an_ended_link_hold_back_no_credits_of_the_next() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        notifications(&mut c, ATT_RX_WINDOW + 4);
        assert!(c.peer.link.borrow().peer_busy);
        c.command("disconnect").unwrap();
        assert!(!c.peer.link.borrow().peer_busy, "no link waits on the old events");
        while c.pop_packet().is_some() {}
        // The next link, scripted: its packets are credited at once while the old events wait.
        connect(&mut c);
        notifications(&mut c, 3);
        assert_eq!(credits(&mut c), 3);
        let events: Vec<_> = std::iter::from_fn(|| c.take_att()).collect();
        assert_eq!(events.len(), ATT_RX_WINDOW + 5);
        assert_eq!(events.last(), Some(&AttEvent::Disconnected));
        // A raw session on the next link waits on its own events only.
        c.command("att 0a0300").unwrap();
        notifications(&mut c, ATT_RX_WINDOW - 1);
        assert!(!c.peer.link.borrow().peer_busy);
        notifications(&mut c, 1);
        assert!(c.peer.link.borrow().peer_busy);
    }

    #[test]
    fn two_unread_ends_merge_into_the_count_after_the_first() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        notifications(&mut c, ATT_RX_MAX);
        c.command("disconnect").unwrap();
        connect(&mut c);
        c.command("att 0a0300").unwrap();
        notifications(&mut c, 2);
        c.command("disconnect").unwrap();
        assert_eq!(c.peer.att_rx.events.len(), ATT_RX_MAX);
        let events: Vec<_> = std::iter::from_fn(|| c.take_att()).collect();
        // The second link queued nothing: its two PDUs and its end are counted after the first end.
        assert_eq!(&events[ATT_RX_MAX - 2..], [AttEvent::Dropped(2), AttEvent::Disconnected, AttEvent::Dropped(3)]);
    }

    /// Notifications as a guest honoring its credits sends them on a new link: on its 8 free
    /// buffers, then on what the controller returns. How many it sent before it congested.
    fn honoring(c: &mut Session) -> usize {
        let (mut held, mut sent) = (8, 0);
        while sent < 4 * ATT_RX_WINDOW {
            if held == 0 {
                held = credits(c);
                if held == 0 { break }
            }
            acl(c, &[0x1b, 5, 0, sent as u8]);
            held -= 1;
            sent += 1;
        }
        sent
    }

    #[test]
    fn behind_unread_ended_links_a_raw_link_congests_before_anything_is_lost() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        let mut sent = Vec::new();
        for _ in 0..4 {
            c.command("att 0a0300").unwrap();
            sent.push(honoring(&mut c));
            assert!(c.peer.link.borrow().peer_busy);
            c.command("disconnect").unwrap();
            connect(&mut c);
        }
        // One unread link (41 events with its end) leaves the next its own window and the
        // guest's 8 buffers; behind two (82), the credits wait once 96 events wait in all (14
        // more, then the 8 buffers), and behind more, from the session's first PDU.
        let window = ATT_RX_WINDOW + 8;
        assert_eq!(sent, [window, window, 14 + 8, 8]);
        // A scripted link behind all of them is not held back at all.
        notifications(&mut c, 3);
        assert_eq!(credits(&mut c), 3);
        let events: Vec<_> = std::iter::from_fn(|| c.take_att()).collect();
        assert!(events.iter().all(|e| !matches!(e, AttEvent::Dropped(_))), "a guest honoring its credits loses nothing");
        assert_eq!(events.len(), sent.iter().sum::<usize>() + 4);
    }

    #[test]
    fn raw_and_scripted_att_never_share_a_link() {
        let mut c = Session::default(); connect(&mut c);
        // A scripted request in flight: the raw session waits for it, then owns the link.
        c.command("read 3").unwrap();
        c.command("att 0a0300").unwrap();
        assert!(c.command("read 3").unwrap_err().contains("raw ATT session owns"), "nothing scripted queues behind a raw PDU");
        while c.pop_packet().is_some() {}
        acl(&mut c, &[0x0b, 0x2a]);
        assert!(c.drain_log().iter().any(|l| l.starts_with("read handle=0x0003 value=2a")));
        assert_eq!(c.pending_commands(), 1, "the raw read went out once the scripted one was answered");
        acl(&mut c, &[0x0b, 0x2b]);
        assert_eq!(c.pending_commands(), 0);
        for command in ["discover", "read 3", "write 3 00", "subscribe 4"] {
            assert!(c.command(command).unwrap_err().contains("raw ATT session owns"), "{command}");
        }
        assert_eq!(c.pending_commands(), 0, "nothing waits that could wedge the queue");
        // The link ends: a queued connect is kept for the next one, and scripted ATT works again.
        c.command("disconnect").unwrap();
        cmd(&mut c, 0x200a, &[1]);
        c.command("connect").unwrap();
        c.command("read 3").unwrap();
        assert_eq!(c.pending_commands(), 1);
    }

    #[test]
    fn replies_to_the_guest_go_out_at_once_and_are_checked_not_rewritten() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        assert!(c.command("att 1e").unwrap_err().contains("nothing of the guest's"), "no raw session yet");
        c.command("att 0a0300").unwrap();
        while c.pop_packet().is_some() {}
        // The guest asks for an MTU exchange while the host's read is outstanding.
        acl(&mut c, &[0x02, 0x00, 0x02]);
        assert_eq!(c.take_att(), Some(AttEvent::Pdu(vec![0x02, 0x00, 0x02])));
        assert!(c.command("att 0b00").unwrap_err().contains("does not answer"));
        assert!(c.command("att 1e").unwrap_err().contains("no indication"));
        c.command("att 031700").unwrap();
        assert_eq!(sent(&mut c), [0x03, 0x17, 0x00], "the answer does not wait for the read");
        assert!(c.command("att 031700").unwrap_err().contains("no ATT request"));
        // The guest's indication is confirmed once, by the opcode alone, sent as given.
        acl(&mut c, &[0x1d, 5, 0, 1]);
        assert!(c.command("att 1e00").unwrap_err().contains("opcode alone"));
        c.command("att 1e").unwrap();
        assert_eq!(sent(&mut c), [0x1e]);
        assert!(c.command("att 1e").unwrap_err().contains("no indication"));
        // An Error Response answers any request; the read still waits for its own response.
        acl(&mut c, &[0x0a, 3, 0]);
        c.command("att 010a030006").unwrap();
        assert_eq!(sent(&mut c), [0x01, 0x0a, 3, 0, 6]);
        assert_eq!(c.pending_commands(), 1);
        acl(&mut c, &[0x0b, 0x2a]);
        assert_eq!(c.pending_commands(), 0);
    }

    #[test]
    fn a_guest_reset_ends_the_link_after_the_events_its_host_has_not_taken() {
        let mut c = Session::default(); connect(&mut c);
        c.claim_att();
        c.command("att 0a0300").unwrap();
        notifications(&mut c, ATT_RX_WINDOW);
        assert!(c.peer.link.borrow().peer_busy);
        c.reset();
        assert!(c.drain_log().iter().any(|l| l == "disconnected"), "a scripted or browser consumer learns the link ended");
        assert!(!c.is_connected());
        assert_eq!(c.pending_commands(), 0);
        assert!(!c.peer.link.borrow().peer_busy);
        let events: Vec<_> = std::iter::from_fn(|| c.take_att()).collect();
        assert_eq!(events.len(), ATT_RX_WINDOW + 1);
        assert_eq!(events[0], AttEvent::Pdu(vec![0x1b, 5, 0, 0]));
        assert_eq!(events.last(), Some(&AttEvent::Disconnected));
        // The host stays the host across the reset: the next session's events wait for it.
        connect(&mut c);
        c.command("att 0a0300").unwrap();
        acl(&mut c, &[0x0b, 1]);
        assert_eq!(c.take_att(), Some(AttEvent::Pdu(vec![0x0b, 1])));
        // Without a host, a scripted link's reset is a line too, and a raw one's end an att-rx line.
        let mut c = Session::default(); connect(&mut c);
        c.drain_log();
        c.reset();
        assert_eq!(c.drain_log(), ["disconnected"]);
        let mut c = Session::default(); connect(&mut c);
        c.command("att 0a0300").unwrap();
        c.drain_log();
        c.reset();
        assert_eq!(c.drain_log(), ["disconnected", "att-rx disconnected"]);
        assert_eq!(c.take_att(), None);
    }

    #[test]
    fn delivery_keeps_what_the_host_refuses_and_its_credits_wait() {
        let mut c = Session::default(); connect(&mut c);
        c.command("att 0a0300").unwrap();
        c.claim_att();
        while c.pop_packet().is_some() {}
        notifications(&mut c, ATT_RX_WINDOW + 2);
        assert_eq!(credits(&mut c), ATT_RX_WINDOW, "the last two wait for the host");
        let mut taken = Vec::new();
        c.deliver_att(&mut |_| false);
        assert_eq!(credits(&mut c), 0, "a host that takes nothing releases nothing");
        c.deliver_att(&mut |e| { taken.push(e.clone()); taken.len() < 5 });
        assert_eq!(taken.len(), 5);
        assert_eq!(c.take_att(), Some(taken[4].clone()), "the refused event stays first");
        assert_eq!(credits(&mut c), 2);
    }

    #[test]
    fn raw_att_refuses_a_guest_central() {
        let mut c = Session::default();
        let mut p = [0; 25];
        p[6..12].copy_from_slice(&PEER);
        cmd(&mut c, 0x200d, &p);
        assert!(c.command("att 0a0300").unwrap_err().contains("peripheral"));
    }

    #[test]
    fn hex_bytes_and_read_by_type_preserve_wire_values() {
        assert_eq!(crate::web::hex_decode("00aAFF"), Some(vec![0,170,255]));
        for bad in ["0", "0g", "é0"] { assert_eq!(crate::web::hex_decode(bad), None); }
        assert_eq!("write 1 00aAFF".parse::<Command>().unwrap(), Command::Write(1, vec![0,170,255]));
        for bad in ["write 1 0", "write 1 zz", "write 1 é0", "write 1 000000000000000000000000000000000000000000"] { assert!(bad.parse::<Command>().is_err()); }
        assert_eq!(read_by_type(0x1234, 0x5678), [8,0x34,0x12,0x78,0x56,3,0x28]);
    }

    #[test]
    fn uuid_read_discovers_handles_and_rejects_invalid_ranges() {
        let Command::ReadUuid(service, characteristic) = "read-uuid 4fafc201-1fb5-459e-8fcc-c5c9c331914b beb5483e-36e1-4688-b7f5-ea07361b26a8".parse().unwrap() else { panic!("UUID command") };
        let mut read = UuidRead::new(service, characteristic);
        assert_eq!(&read.request()[7..], &service);
        assert!(matches!(read.receive(&[7,14,0,16,0]).unwrap(), ReadStep::Request(p) if p == [8,14,0,16,0,3,0x28]));
        let mut declaration = vec![9,21,15,0,2,16,0]; declaration.extend(characteristic);
        assert!(matches!(read.receive(&declaration).unwrap(), ReadStep::Request(p) if p == [10,16,0]));
        assert!(matches!(read.receive(&[11,42]).unwrap(), ReadStep::Value(p) if p == [42]));
        let mut invalid = UuidRead::new(service, characteristic);
        assert!(invalid.receive(&[7,16,0,14,0]).is_err());
        assert!("read-uuid zz ab".parse::<Command>().is_err());
    }

    #[test]
    fn uuid_read_validates_pages_permissions_and_errors() {
        let service = [1;16]; let characteristic = [2;16];
        assert_eq!(parse_uuid("00010203-0405-0607-0809-0a0b0c0d0e0f").unwrap(), [15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0]);
        for text in ["", "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", "é000000000000000000000000000000"] { assert!(parse_uuid(text).is_err()); }
        for bad in [&[7,0,0,16,0][..], &[7,16,0,14,0], &[7,1,0], &[1,6,0,0,10]] {
            assert!(UuidRead::new(service, characteristic).receive(bad).is_err());
        }
        let page = |declaration, handle, properties, uuid: [u8;16]| {
            let mut p = vec![9,21,declaration,0,properties,handle,0]; p.extend(uuid); p
        };
        for bad in [page(0,2,2,characteristic), page(17,18,2,characteristic), page(2,2,2,characteristic),
            page(2,17,2,characteristic), page(2,3,0,characteristic), vec![9,0], vec![9,21,1]] {
            let mut read = UuidRead::new(service, characteristic); read.receive(&[7,1,0,16,0]).unwrap();
            assert!(read.receive(&bad).is_err());
        }
        let mut read = UuidRead::new(service, characteristic); read.receive(&[7,1,0,16,0]).unwrap();
        assert!(matches!(read.receive(&page(2,3,2,[3;16])).unwrap(), ReadStep::Request(p) if p == [8,3,0,16,0,3,0x28]));
        assert!(matches!(read.receive(&page(4,5,2,characteristic)).unwrap(), ReadStep::Request(p) if p == [10,5,0]));
        assert!(read.receive(&[9]).is_err());
        assert!(matches!(read.receive(&[11]).unwrap(), ReadStep::Value(p) if p.is_empty()));
    }

    /// A host sends what has no response to a guest that reads nothing: what the guest has not
    /// read stops at `ACL_TO_GUEST_MAX`, `COMMANDS_MAX` more wait and the rest are refused, while
    /// the controller's events and the answer to the guest's own request still go out. Once the
    /// guest reads, all of it goes out in order and the host sends again.
    #[test]
    fn a_guest_that_reads_nothing_bounds_what_a_host_sends_it() {
        let mut c = Session::default();
        connect(&mut c);
        c.claim_att();
        c.command("att 520300ff").unwrap();
        acl(&mut c, &[0x0a, 3, 0]);
        while c.pop_packet().is_some() {}
        assert_eq!(c.take_att(), Some(AttEvent::Pdu(vec![0x0a, 3, 0])), "the guest asks the host something");
        // From here the guest reads nothing.
        let (mut accepted, mut refused) = (0, 0);
        for _ in 0..100_000 {
            match c.command("att 520300ff") {
                Ok(()) => accepted += 1,
                Err(e) => { assert_eq!(e, "BLE command queue is full"); refused += 1; }
            }
        }
        assert_eq!((accepted, refused), (ACL_TO_GUEST_MAX + COMMANDS_MAX, 100_000 - ACL_TO_GUEST_MAX - COMMANDS_MAX));
        assert_eq!(c.peer.link.borrow().guest_unread, ACL_TO_GUEST_MAX);
        assert_eq!(c.peer.commands.len(), COMMANDS_MAX);
        cmd(&mut c, 0x2002, &[]);
        c.command("att 0b2a").expect("the answer to the guest's request does not wait");
        assert_eq!(c.peer.link.borrow().guest_unread, ACL_TO_GUEST_MAX + 1);
        let packets: Vec<_> = std::iter::from_fn(|| c.pop_packet()).collect();
        let write = [0x52, 3, 0, 0xff];
        let mut expected = vec![&write[..]; ACL_TO_GUEST_MAX];
        expected.push(&[0x0b, 0x2a]);
        expected.extend(vec![&write[..]; COMMANDS_MAX]);
        assert_eq!(packets.iter().filter(|p| p[0] == 2).map(|p| &p[9..]).collect::<Vec<_>>(), expected);
        let complete = packets.iter().position(|p| p[..6] == [4, 0x0e, 7, 1, 2, 0x20]).expect("LE Read Buffer Size completes");
        assert_eq!(complete, ACL_TO_GUEST_MAX, "behind what the guest had not read, ahead of everything after");
        assert!(c.peer.commands.is_empty());
        assert_eq!(c.peer.link.borrow().guest_unread, 0);
        // A PDU goes out whole or not at all: 517 bytes are three ACL packets.
        let long = format!("att 5203{}", "00".repeat(ATT_PDU_MAX - 3));
        for _ in 0..ACL_TO_GUEST_MAX / 3 + 1 { c.command(&long).unwrap(); }
        assert_eq!(c.peer.link.borrow().guest_unread, ACL_TO_GUEST_MAX / 3 * 3);
        assert_eq!(c.peer.commands.len(), 1);
        while c.pop_packet().is_some() {}
        assert!(c.peer.commands.is_empty());
        // Behind a request, what waits goes out at its response, as far as the bound.
        c.command("att 0a0300").unwrap();
        for _ in 0..ACL_TO_GUEST_MAX + 8 { c.command("att 520300ff").unwrap(); }
        while c.pop_packet().is_some() {}
        assert_eq!(c.peer.commands.len(), ACL_TO_GUEST_MAX + 8, "they wait for the response");
        acl(&mut c, &[0x0b, 1]);
        assert_eq!(c.peer.link.borrow().guest_unread, ACL_TO_GUEST_MAX);
        assert_eq!(c.peer.commands.len(), 8);
    }

    #[test]
    fn deferred_controller_is_bounded_and_pending_commands_survive() {
        struct Deferred { link: Link, calls: std::rc::Rc<std::cell::Cell<usize>> }
        impl HciController for Deferred {
            fn send_h4(&mut self, _: &[u8]) {}
            fn poll_h4(&mut self) -> Option<Vec<u8>> { None }
            fn reset(&mut self) {}
            fn next_deadline(&self) -> Option<u64> { Some(100) }
            fn advance_to(&mut self, cycles: u64) {
                self.calls.set(self.calls.get() + 1);
                if cycles >= 100 {
                    let mut link = self.link.borrow_mut();
                    while let Some(action) = link.to_controller.pop_front() {
                        if matches!(action, LinkAction::Connect) { link.to_peer.push_back(LinkEvent::Connected(false)); }
                    }
                }
            }
        }
        let link = Link::default();
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut c = Session::new(Box::new(Deferred { link: link.clone(), calls: calls.clone() }), link.clone());
        c.command("connect").unwrap();
        assert_eq!(c.pending_commands(), 1);
        link.borrow_mut().to_peer.push_back(LinkEvent::Advertising(ADV.to_vec(), Vec::new()));
        calls.set(0);
        c.advance_to(99);
        assert_eq!(calls.get(), 64);
        assert_eq!(c.pending_commands(), 1);
        assert_eq!(link.borrow().to_controller.len(), 1);
        c.advance_to(100);
        assert_eq!(c.pending_commands(), 0);
        c.command("read 3").unwrap();
        c.command("write 3 01").unwrap();
        assert_eq!(c.pending_commands(), 2);
        link.borrow_mut().to_peer.push_back(LinkEvent::Data(4, vec![0x0b, 42]));
        c.advance_to(101);
        assert_eq!(c.pending_commands(), 1);
        link.borrow_mut().to_peer.push_back(LinkEvent::Data(4, vec![0x13]));
        c.advance_to(102);
        assert_eq!(c.pending_commands(), 0);
        c.command("read 3").unwrap();
        c.reset();
        assert_eq!(c.pending_commands(), 0);
    }

    #[test]
    fn initialization_advertising_and_scanning_use_standard_packets() {
        let mut c = Session::default();
        cmd(&mut c, 0x080f, &[3, 0]);
        assert_eq!(c.pop_packet().unwrap(), [4, 14, 4, 1, 15, 8, 0]);

        let mut name = [0u8; 248];
        name[..8].copy_from_slice(b"esp32sim");
        cmd(&mut c, 0x0c13, &name);
        c.pop_packet();
        cmd(&mut c, 0x0c14, &[]);
        let response = c.pop_packet().unwrap();
        assert_eq!(&response[..7], &[4, 14, 252, 1, 20, 12, 0]);
        assert_eq!(&response[7..], name);
        cmd(&mut c, 0x1004, &[1]);
        assert_eq!(c.pop_packet().unwrap(), [4, 14, 14, 1, 4, 16, 0, 1, 1, 2, 0, 0, 0, 0, 0, 0, 0]);
        let mut data = [0u8; 32];
        data[0] = ADV.len() as u8;
        data[1..1 + ADV.len()].copy_from_slice(ADV);
        cmd(&mut c, 0x2008, &data);
        cmd(&mut c, 0x200a, &[1]);
        assert!(c.is_advertising());
        let log = c.drain_log();
        assert!(log[0].contains("name=\"esp32sim\""));
        assert!(log[0].contains("service=180f"));
        while c.pop_packet().is_some() {}
        cmd(&mut c, 0x200c, &[1, 1]);
        c.pop_packet();
        let report = c.pop_packet().unwrap();
        assert_eq!(&report[..7], &[4, 0x3e, (ADV.len() + 12) as u8, 2, 1, 0, 0]);
        assert!(report.windows(8).any(|s| s == b"esp32sim"));
        c.send(&[1, 3, 12, 1]);
        assert_eq!(c.pop_packet().unwrap(), [4, 14, 4, 1, 3, 12, 0x12]);
        cmd(&mut c, 0x7777, &[]);
        assert_eq!(c.pop_packet().unwrap(), [4, 14, 4, 1, 0x77, 0x77, 1]);
    }
    #[test]
    fn central_discovers_reads_writes_subscribes_and_receives_notifications() {
        let mut c = Session::default();
        connect(&mut c);
        c.command("discover").unwrap();
        assert_eq!(&c.pop_packet().unwrap()[9..], &[0x10, 1, 0, 0xff, 0xff, 0, 0x28]);
        acl(&mut c, &[0x11, 6, 1, 0, 5, 0, 0x0f, 0x18]);
        acl(&mut c, &[1, 0x10, 6, 0, 0x0a]);
        acl(&mut c, &[9, 7, 2, 0, 0x1a, 3, 0, 0x19, 0x2a]);
        acl(&mut c, &[1, 8, 3, 0, 0x0a]);
        acl(&mut c, &[5, 1, 4, 0, 2, 0x29]);
        acl(&mut c, &[1, 4, 5, 0, 0x0a]);
        assert!(c.peer.pending.is_none());
        assert!(c.peer.log.iter().any(|s| s.contains("uuid=180f")));
        c.command("read 3").unwrap();

        acl(&mut c, b"\x0bhello");
        c.command("write 0x3 4849").unwrap();
        acl(&mut c, &[0x13]);
        c.command("subscribe 4").unwrap();
        acl(&mut c, &[0x13]);
        acl(&mut c, &[0x1b, 3, 0, 0, 0, 0, 0]);
        assert!(c.peer.log.iter().any(|s| s.contains("text=\"hello\"")));
        assert!(c.peer.log.iter().any(|s| s.contains("notification handle=0x0003 value=00000000")));
        assert!(c.command("write 3 invalid").is_err());
    }
    #[test]
    fn write_commands_need_no_response() {
        let mut c = Session::default();
        assert_eq!("write-cmd 0x10 00ff".parse::<Command>().unwrap(), Command::WriteCmd(0x10, vec![0, 255]));
        assert!("write-cmd 0x10 zz".parse::<Command>().is_err());
        assert!(format!("write-cmd 3 {}", "00".repeat(21)).parse::<Command>().is_err());
        connect(&mut c);
        c.command("write-cmd 3 2a").unwrap();
        c.command("read 3").unwrap();
        let packets: Vec<_> = std::iter::from_fn(|| c.pop_packet()).collect();
        assert_eq!(&packets[0][9..], &[0x52, 3, 0, 42]);
        assert_eq!(&packets[1][9..], &[0x0a, 3, 0], "the read goes out at once: a write command waits for nothing");
        assert!(c.peer.log.iter().any(|s| s == "write command handle=0x0003"));
    }
    #[test]
    fn malformed_commands_and_discovery_do_not_advance_state() {
        let mut c = Session::default();
        cmd(&mut c, 0x0c13, &[1]);
        assert_eq!(c.pop_packet().unwrap().last(), Some(&0x12));
        cmd(&mut c, 0x0c35, &[1]);
        assert_eq!(c.pop_packet().unwrap().last(), Some(&0x12));
        cmd(&mut c, 0xfd09, &[1]);
        assert_eq!(c.pop_packet().unwrap().last(), Some(&0x12));
        connect(&mut c);
        c.command("discover").unwrap();
        while c.pop_packet().is_some() {}
        acl(&mut c, &[0x11, 6, 2, 0, 1, 0, 0x0f, 0x18]);
        assert!(c.peer.pending.is_none());
        assert!(c.drain_log().iter().any(|s| s.contains("non-progressing")));
        assert_eq!(std::iter::from_fn(|| c.pop_packet()).count(), 1, "only ACL credit, no repeated discovery request");
    }
    #[test]
    fn acl_reassembly_rejects_bad_lengths_and_virtual_peripheral_answers_att() {
        let mut c = Session::default();
        let mut p = [0; 25];
        p[6..12].copy_from_slice(&PEER);
        cmd(&mut c, 0x200d, &p);
        while c.pop_packet().is_some() {}
        c.send(&[2, 1, 0x20, 5, 0, 3, 0, 4, 0, 0x0a]);
        c.send(&[2, 1, 0x10, 2, 0, 3, 0]);
        let packets: Vec<_> = std::iter::from_fn(|| c.pop_packet()).collect();
        assert_eq!(&packets[2][9..], &[0x0b, 100]);
        c.send(&[2, 1, 0x20, 5, 0]);
        assert!(c.drain_log().iter().any(|s| s.contains("invalid ACL")));
        acl(&mut c, &[0x12, 3, 0, 42]);
        acl(&mut c, &[0x0a, 3, 0]);
        assert_eq!(&std::iter::from_fn(|| c.pop_packet()).last().unwrap()[9..], &[0x0b, 42]);
    }
    #[test]
    fn commands_wait_for_advertising_and_serialize_att() {
        let mut c = Session::default();
        c.command("connect").unwrap();
        c.command("read 3").unwrap();
        c.command("write 3 2a").unwrap();
        assert!(c.pop_packet().is_none());
        // Host initialization must not discard commands queued before advertising.
        cmd(&mut c, 0x0c03, &[]);
        c.pop_packet();
        cmd(&mut c, 0x200a, &[1]);
        c.pop_packet(); // command complete
        assert_eq!(c.pop_packet().unwrap()[1], 0x3e);
        assert_eq!(&c.pop_packet().unwrap()[9..], &[0x0a, 3, 0]);
        assert!(c.pop_packet().is_none());
        acl(&mut c, &[0x0b, 100]);
        c.pop_packet(); // ACL credit
        assert_eq!(&c.pop_packet().unwrap()[9..], &[0x12, 3, 0, 42]);
        assert!(c.pop_packet().is_none());
        acl(&mut c, &[0x13]);
        assert!(c.peer.pending.is_none());
        assert!(c.peer.commands.is_empty());
    }

    #[test]
    fn peer_works_with_a_different_timed_controller() {
        struct Timed {
            link: Link,
            now: u64,
            advertised: bool,
        }
        impl HciController for Timed {
            fn send_h4(&mut self, _: &[u8]) {}
            fn poll_h4(&mut self) -> Option<Vec<u8>> { None }
            fn reset(&mut self) {
                self.now = 0;
                self.advertised = false;
                *self.link.borrow_mut() = LinkQueues::default();
            }
            fn next_deadline(&self) -> Option<u64> { (!self.advertised).then_some(100) }
            fn advance_to(&mut self, cycles: u64) {
                self.now = cycles;
                if !self.advertised && cycles >= 100 {
                    self.advertised = true;
                    self.link.borrow_mut().to_peer.push_back(LinkEvent::Advertising(ADV.to_vec(), Vec::new()));
                }
                loop {
                    let action = self.link.borrow_mut().to_controller.pop_front();
                    let Some(action) = action else { break };
                    let event = match action {
                        LinkAction::Connect => LinkEvent::Connected(false),
                        LinkAction::Data(4, p) => {
                            assert_eq!(p, [0x0a, 3, 0]);
                            LinkEvent::Data(4, vec![0x0b, 42])
                        }
                        _ => panic!("unexpected link action"),
                    };
                    self.link.borrow_mut().to_peer.push_back(event);
                }
            }
        }
        let link = Link::default();
        let mut c = Session::new(Box::new(Timed { link: link.clone(), now: 0, advertised: false }), link);
        c.command("connect").unwrap();
        c.command("read 3").unwrap();
        assert_eq!(c.controller.next_deadline(), Some(100));
        c.advance_to(99);
        assert!(c.drain_log().is_empty());
        c.advance_to(100);
        assert!(c.drain_log().iter().any(|s| s.contains("read handle=0x0003 value=2a")));
        assert_eq!(c.controller.next_deadline(), None);
        c.reset();
        assert_eq!(c.controller.next_deadline(), Some(100));
        assert!(!c.peer.connected);
        assert!(c.peer.commands.is_empty());
    }
    /// One LE Advertising Report: (kind, address type, address in HCI order, data, rssi).
    type Report = (u8, u8, [u8; 6], Vec<u8>, i8);
    /// The LE Advertising Reports of the packets the guest gets.
    fn reports(c: &mut Session) -> Vec<Report> {
        let mut out = Vec::new();
        while let Some(p) = c.pop_packet() {
            if p[1] != 0x3e || p[3] != 2 { continue; }
            let n = p[13] as usize;
            out.push((p[5], p[6], p[7..13].try_into().unwrap(), p[14..14 + n].to_vec(), p[14 + n] as i8));
        }
        out
    }
    fn thermo() -> Nearby { Nearby::parse("name=Thermo,rssi=-70,addr=c4:aa:01:02:03:04,type=public,rsp=03030f18").unwrap() }
    /// LE Set Scan Parameters (active or passive), then LE Set Scan Enable.
    fn scan(c: &mut Session, active: bool) {
        cmd(c, 0x200b, &[u8::from(active), 0x10, 0, 0x10, 0, 0, 0]);
        cmd(c, 0x200c, &[1, 0]);
    }

    #[test]
    fn nearby_specs_parse_with_defaults_and_their_own_addresses() {
        let t = thermo();
        assert_eq!(t.adv, b"\x02\x01\x06\x07\x09Thermo");
        assert_eq!((t.addr, t.addr_type, t.rssi), ([4, 3, 2, 1, 0xaa, 0xc4], 0, -70), "addr in HCI order, public");
        assert_eq!(t.scan_response, [3, 3, 0x0f, 0x18]);
        let plain = Nearby::parse("name=Thermo").unwrap();
        assert_eq!((plain.addr_type, plain.rssi, plain.addr[5] & 0xc0), (1, -60, 0xc0), "random static by default");
        assert_eq!(plain.addr, Nearby::parse("name=Thermo,rssi=-90").unwrap().addr, "the same address every time");
        assert_ne!(plain.addr, Nearby::parse("name=Scale").unwrap().addr);
        assert_eq!(Nearby::parse("adv=0201060303aafe").unwrap().adv, [2, 1, 6, 3, 3, 0xaa, 0xfe]);
        // An LE Advertising Report's RSSI: -127 to +20 dBm, or 127 for not available.
        for (rssi, v) in [("-127", -127), ("20", 20), ("127", 127)] { assert_eq!(Nearby::parse(&format!("name=a,rssi={rssi}")).unwrap().rssi, v); }
        // The reserved top bits 10 only refuse a random address; a public one may have them.
        assert_eq!(Nearby::parse("name=a,addr=84:aa:01:02:03:04,type=public").unwrap().addr_type, 0);
        for bad in ["rssi=-60", "name=", &format!("name={}", "x".repeat(27)), &format!("adv={}", "00".repeat(32)), "name=a,rsp=zz",
            "name=a,addr=c4:aa:01:02:03", "name=a,addr=c4:aa:01:02:03:4", "name=a,type=static", "name=a,rssi=loud", "name=a,uuid=180f", "name",
            "name=a,adv=020106", "name=a,rssi=-128", "name=a,rssi=21", "name=a,rssi=126", "name=a,addr=84:aa:01:02:03:04"] {
            assert!(Nearby::parse(bad).is_err(), "{bad}");
        }
        let specs = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(Nearby::parse_all(&specs(&["name=Thermo", "name=Thermo,rssi=-90"])).unwrap_err().contains("share the address"));
        assert!(Nearby::parse_all(&specs(&["name=a,addr=02:53:49:00:00:02"])).unwrap_err().contains("virtual peer"));
        assert!(Nearby::parse_all(&specs(&["name=a,addr=02:53:49:00:00:01"])).unwrap_err().contains("guest"));
        assert!(Nearby::parse_all(&vec!["name=x".to_string(); NEARBY_MAX + 1]).is_err());
        assert_eq!(Nearby::parse_all(&specs(&["name=Thermo", "name=Scale"])).unwrap().len(), 2);
    }

    #[test]
    fn a_scan_reports_the_devices_around_after_the_virtual_peer() {
        for active in [true, false] {
            let mut c = Session::default();
            c.set_nearby(vec![thermo()]);
            assert!(reports(&mut c).is_empty(), "nothing before a scan");
            scan(&mut c, active);
            let r = reports(&mut c);
            let peer: Vec<_> = r.iter().filter(|x| x.2 == super::super::PEER).collect();
            let around: Vec<_> = r.iter().filter(|x| x.2 == thermo().addr).map(|x| (x.0, x.1, x.3.clone(), x.4)).collect();
            assert!(!peer.is_empty(), "the virtual peer first");
            let mut expected = vec![(2, 0, thermo().adv, -70)];
            if active { expected.push((4, 0, vec![3, 3, 0x0f, 0x18], -70)); }
            assert_eq!(around, expected, "ADV_SCAN_IND, and SCAN_RSP for an active scan (active={active})");
            assert!(c.drain_log().iter().any(|l| l.starts_with("scan report addr=c4:aa:01:02:03:04 rssi=-70 name=\"Thermo\"")));
        }
    }

    #[test]
    fn a_running_scan_hears_a_new_list_at_once_and_a_stopped_one_nothing() {
        let mut c = Session::default();
        scan(&mut c, true);
        assert!(reports(&mut c).iter().all(|x| x.2 == super::super::PEER));
        c.set_nearby(vec![thermo()]);
        assert_eq!(reports(&mut c).iter().filter(|x| x.2 == thermo().addr).count(), 2, "ADV_SCAN_IND and SCAN_RSP at once");
        cmd(&mut c, 0x200c, &[0, 0]);
        reports(&mut c);
        c.set_nearby(vec![thermo()]);
        assert!(reports(&mut c).is_empty(), "no scan, no report");
    }

    #[test]
    fn the_devices_around_survive_a_guest_reset() {
        let mut c = Session::default();
        c.set_nearby(vec![thermo()]);
        c.reset();
        scan(&mut c, false);
        assert_eq!(reports(&mut c).iter().filter(|x| x.2 == thermo().addr).count(), 1);
    }

    /// The status of one command's Command Complete.
    fn status(c: &mut Session, op: u16, p: &[u8]) -> u8 {
        cmd(c, op, p);
        let r = c.pop_packet().unwrap();
        assert_eq!(&r[..6], &[4, 14, r[2], 1, op as u8, (op >> 8) as u8]);
        r[6]
    }
    /// LE Add Device To Resolving List for a public address ending in `last` (HCI order).
    fn rl_add(last: u8) -> Vec<u8> {
        let mut p = vec![0, last, 0, 0, 0, 0, 0];
        p.extend((7..39).map(|i| (i + last as usize) as u8));
        p
    }

    #[test]
    fn ll_privacy_is_reported_and_the_resolving_list_answers_as_on_an_s3() {
        let mut c = Session::default();
        cmd(&mut c, 0x2003, &[]);
        let features = c.pop_packet().unwrap();
        assert_eq!(features[7] & 0x40, 0x40, "LE feature bit 6, LL Privacy");
        cmd(&mut c, 0x1002, &[]);
        let commands = c.pop_packet().unwrap();
        assert_eq!((commands[7 + 34] & 0xf8, commands[7 + 35] & 0x07, commands[7 + 39] & 0x04), (0xf8, 0x07, 0x04));
        cmd(&mut c, 0x202a, &[]);
        assert_eq!(c.pop_packet().unwrap(), [4, 14, 5, 1, 0x2a, 0x20, 0, 10]);
        // The sequence the receipt's probe sent to an ESP32-S3, with the statuses it answered.
        let remove = |last: u8| vec![0, last, 0, 0, 0, 0, 0];
        let script: Vec<(u16, Vec<u8>, u8)> = vec![
            (0x2029, vec![], 0),
            (0x2028, remove(0), 0x02),
            (0x2027, rl_add(0), 0),
            (0x2027, rl_add(0), 0x12),
            (0x2028, remove(0), 0),
            (0x2028, remove(0), 0x02),
        ];
        for (op, p, expected) in script { assert_eq!(status(&mut c, op, &p), expected, "0x{op:04x} {p:02x?}"); }
        for last in 1..=10 { assert_eq!(status(&mut c, 0x2027, &rl_add(last)), 0, "entry {last}"); }
        assert_eq!(status(&mut c, 0x2027, &rl_add(11)), 0x07, "the eleventh: Memory Capacity Exceeded");
        let script: Vec<(u16, Vec<u8>, u8)> = vec![
            (0x2029, vec![], 0),
            (0x202d, vec![1], 0),
            (0x202d, vec![2], 0x12),
            (0x2027, rl_add(1), 0),
            (0x202d, vec![0], 0),
            (0x202e, vec![0x84, 0x03], 0),
            (0x202e, vec![0, 0], 0x12),
            (0x202e, vec![0x10, 0x0e], 0),
            (0x202e, vec![0x11, 0x0e], 0),
            (0x204e, vec![0, 1, 0, 0, 0, 0, 0, 1], 0),
            (0x204e, vec![0, 0x7f, 0, 0, 0, 0, 0, 1], 0x02),
            (0x204e, vec![0, 1, 0, 0, 0, 0, 0, 2], 0x12),
        ];
        for (op, p, expected) in script { assert_eq!(status(&mut c, op, &p), expected, "0x{op:04x} {p:02x?}"); }
        for (op, entry) in [(0x202b, 1), (0x202b, 0x7f), (0x202c, 1)] {
            cmd(&mut c, op, &remove(entry));
            assert_eq!(c.pop_packet().unwrap(), [4, 14, 10, 1, op as u8, 0x20, 2, 0, 0, 0, 0, 0, 0]);
        }
        // HCI Reset and a guest reset empty the list.
        status(&mut c, 0x0c03, &[]);
        assert_eq!(status(&mut c, 0x204e, &[0, 1, 0, 0, 0, 0, 0, 1]), 0x02);
        assert_eq!(status(&mut c, 0x2027, &rl_add(1)), 0);
        c.reset();
        assert_eq!(status(&mut c, 0x2028, &remove(1)), 0x02);
        assert!(c.drain_log().iter().all(|l| !l.contains("unsupported")));
    }
}
