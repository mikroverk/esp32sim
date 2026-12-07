//! `--board socket:PATH` / `--board tcp:HOST:PORT`: a `BoardModel` whose devices run in another
//! process, reached over NDJSON on a Unix or TCP socket (protocol v1, docs/socket-board.md).
//!
//! The emulator keeps the clock and its normal run loop. The peer says how long it will stay quiet
//! (`quiet_until`) and how soon it can answer something it is sent (`latency`); the board waits for
//! it only at `min(quiet_until, first unanswered event + latency)`, which is its `next_deadline`.
//! There it sends `sync {t}` and reads the peer's output up to `done`. Between those points the
//! guest runs at full speed and the board's callbacks cost no exchange. Times are nanoseconds of
//! emulated time, derived from the bus's cycle counter, which never restarts, so a deterministic
//! peer gives a reproducible run.
//!
//! What the peer sends a UART is released one character time apart at the baud it names, from the
//! time it names (`UartInput` carries no line timing and the RX FIFO drops what overflows it, so a
//! 1500-byte PPP frame sent at once would mostly be lost). What the guest transmits is stamped at
//! the FIFO write (`uart_tx`), not when it would leave the wire.
//!
//! GPIO: the output changes the bus reports go to the peer as `gpio_out`, for the pins it asked for
//! in `hello`. What the peer drives (`gpio_in`) or stops driving (`release`) waits in a queue
//! ordered by time and goes to the chip as an edge, or a release, at the cycle it names.
use esp_soc::board::{BoardEdge, BoardModel, VirtualCycle};
use esp_soc::json::{parse_json, Json};
use esp_soc::uart::{UartInput, UartRoute};
use esp_soc::web::{hex_decode, hex_encode, json_escape};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::io::{BufWriter, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

pub const VERSION: i64 = 1;
/// Wall time the peer has to answer a message (from the moment it was sent to its `hello` or
/// `done`), and to take what the board writes.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Bytes of one `uart_tx` message at most; consecutive bytes on one route share a message.
const TX_RUN_MAX: usize = 256;
/// The longest line accepted from the peer, by default.
pub const LINE_MAX: usize = 16 << 20;
/// Received bytes not yet on the line, at most, by default, each message counted with
/// `RX_MESSAGE_COST` more: 64 MiB is 97 minutes at 115200 baud.
pub const RX_QUEUE_MAX: usize = 64 << 20;
/// What a queued `uart_rx` message counts against `RX_QUEUE_MAX` on top of its data, so many small
/// messages are bounded by their memory too. An estimate: a message holds its slot in its pin's
/// queue, which keeps at most four slots per message queued (it grows by doubling and gives back
/// what it no longer needs), and its data's allocation, which the allocator rounds up (32 bytes
/// at least with glibc). What the queues hold stays within about twice what they count.
pub const RX_MESSAGE_COST: usize = 128;
/// A `quiet_until` earlier than this after its sync ("at any moment", or nearly) is taken as this
/// much after it, so such a peer costs at most one exchange per 10 µs of emulated time. Anything
/// it would say sooner it can send at the sync with a later `t`.
pub const MIN_QUIET_NS: u64 = 10_000;

/// A connection to the peer: a stream the board can put wall-time limits on.
pub trait Conn: Read + Write {
    fn set_timeouts(&self, read: Option<Duration>, write: Option<Duration>) -> std::io::Result<()>;
    fn try_clone_conn(&self) -> std::io::Result<Box<dyn Conn>>;
}
macro_rules! conn {
    ($t:ty) => {
        impl Conn for $t {
            fn set_timeouts(&self, read: Option<Duration>, write: Option<Duration>) -> std::io::Result<()> { self.set_read_timeout(read)?; self.set_write_timeout(write) }
            fn try_clone_conn(&self) -> std::io::Result<Box<dyn Conn>> { Ok(Box::new(self.try_clone()?)) }
        }
    };
}
conn!(std::net::TcpStream);
#[cfg(unix)]
conn!(std::os::unix::net::UnixStream);

/// Where the peer listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint { Unix(std::path::PathBuf), Tcp(String) }
impl Endpoint {
    /// `socket:PATH` or `tcp:HOST:PORT`; `None` for any other board name.
    pub fn parse(spec: &str) -> Option<Result<Self, String>> {
        if let Some(path) = spec.strip_prefix("socket:") {
            if path.is_empty() { return Some(Err("--board socket:PATH: the path is empty".into())); }
            return Some(Ok(Endpoint::Unix(path.into())));
        }
        let addr = spec.strip_prefix("tcp:")?;
        Some(match addr.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p != 0) => Ok(Endpoint::Tcp(addr.into())),
            _ => Err(format!("--board tcp:HOST:PORT: expected a host and a port, got {addr:?}")),
        })
    }
    fn connect(&self, timeout: Duration) -> Result<Box<dyn Conn>, String> {
        match self {
            #[cfg(unix)]
            Endpoint::Unix(path) => Ok(Box::new(std::os::unix::net::UnixStream::connect(path).map_err(|e| format!("cannot connect: {e}"))?)),
            #[cfg(not(unix))]
            Endpoint::Unix(_) => Err("Unix sockets need a Unix host; use tcp:HOST:PORT".into()),
            Endpoint::Tcp(addr) => {
                use std::net::ToSocketAddrs;
                let mut last = format!("{addr} resolves to no address");
                for a in addr.to_socket_addrs().map_err(|e| format!("cannot resolve: {e}"))? {
                    match std::net::TcpStream::connect_timeout(&a, timeout) {
                        Ok(s) => { s.set_nodelay(true).map_err(|e| e.to_string())?; return Ok(Box::new(s)); }
                        Err(e) => last = format!("{a}: {e}"),
                    }
                }
                Err(format!("cannot connect: {last}"))
            }
        }
    }
}
impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self { Endpoint::Unix(p) => write!(f, "socket:{}", p.display()), Endpoint::Tcp(a) => write!(f, "tcp:{a}") }
    }
}

/// Exchange counts for the end-of-run report. `gpio_out`: messages sent; `gpio_in`: `gpio_in` and
/// `release` messages received. `late_rx`: messages from the peer (`uart_rx`, `gpio_in`,
/// `release`) stamped before its own promises allowed, delivered at the sync that brought them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats { pub syncs: u64, pub tx_bytes: u64, pub rx_bytes: u64, pub resets: u64, pub late_rx: u64, pub gpio_out: u64, pub gpio_in: u64 }

/// Transmitted bytes on one route written closer together than half a character time (a FIFO
/// fill), not yet sent.
struct TxRun { route: UartRoute, t: u64, t_end: u64, data: Vec<u8> }

/// One `uart_rx` message on the line: byte i completes at `start + (i + 1) * bits * hz / baud`.
/// `seq` is its place in arrival order, which settles a tie between pins; the pin is its queue.
struct RxRun { bits: u8, baud: u32, start: VirtualCycle, seq: u64, data: Vec<u8>, next: usize }
impl RxRun {
    fn due(&self, i: usize, hz: u64) -> VirtualCycle {
        let c = ((i as u128 + 1) * self.bits as u128 * hz as u128).div_ceil(self.baud as u128);
        self.start.saturating_add(c.min(u64::MAX as u128) as u64)
    }
}

/// A `gpio_in` (`level` `Some`) or a `release` (`None`) from the peer, due at `due`; `seq` is its
/// place in arrival order, which settles a tie. Ordered by time, then arrival.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct GpioEvent { due: VirtualCycle, seq: u64, pin: u8, level: Option<bool> }

pub struct SocketBoard {
    /// The endpoint as given, which every error names.
    peer: String,
    /// What the peer's `hello` called itself.
    name: String,
    input: Box<dyn Conn>,
    /// Received bytes not yet taken as lines, and how far they hold no newline.
    pending: Vec<u8>,
    scanned: usize,
    output: BufWriter<Box<dyn Conn>>,
    timeout: Duration,
    /// Warned once that the peer named a `quiet_until` sooner than `MIN_QUIET_NS` after a sync.
    warned_busy: bool,
    hz: u64,
    now: VirtualCycle,
    /// The next sync for the peer's own output (ns); `None`: none ever.
    quiet_until: Option<u64>,
    /// What the peer promised for it: `quiet_until` as it said, but no earlier than the sync it
    /// said it at. It differs from `quiet_until` where the board moved that to `MIN_QUIET_NS`.
    quiet_promise: Option<u64>,
    /// No answer sooner than this after an event (ns); `None`: it never answers.
    latency: Option<u64>,
    /// The first event since the last `sync` (ns).
    unanswered: Option<u64>,
    /// UART ports the peer listens to (bit n = port n).
    uarts: u32,
    /// The chip's GPIO count: a pin the peer names must be below it.
    pins: u8,
    tx: Option<TxRun>,
    /// Per pin, the messages on its line in order (runs on one pin never overlap), the pins with
    /// any, and the pin whose head byte is due first, and when: the board looks at it every tick.
    rx: Vec<VecDeque<RxRun>>,
    rx_pins: u64,
    rx_next: Option<(u8, VirtualCycle)>,
    rx_seq: u64,
    /// Bytes not yet on the line, plus `RX_MESSAGE_COST` per queued message (`uart_rx`, `gpio_in`
    /// and `release` alike).
    rx_held: usize,
    /// GPIOs whose output changes the peer asked for (bit n = GPIO n), and what it was last told:
    /// the pins it saw driven high, and the GPIO_ENABLE bits.
    gpio_watch: u64,
    gpio_high: u64,
    gpio_enable: u64,
    /// The peer's `gpio_in` and `release` messages, earliest first (then in arrival order), in any
    /// order they arrive at a cost of O(log n) each; those due by the last advance, for the bus to
    /// take; the pins of the releases among them.
    gpio_q: BinaryHeap<Reverse<GpioEvent>>,
    edges: Vec<BoardEdge>,
    releases: Vec<u8>,
    releasing: u64,
    /// The levels the peer drives, as the chip has them (bit n = GPIO n), for `input_levels`.
    driven: u64,
    driven_high: u64,
    line_max: usize,
    rx_max: usize,
    /// The cycle of the last sync: the next one comes later.
    last_sync: Option<VirtualCycle>,
    warned_late: bool,
    /// Per pin, the cycle its line is free again after the bytes already scheduled.
    line_free: [VirtualCycle; 64],
    stats: Stats,
    failed: Option<String>,
    /// The CLI ends the run on a peer failure; a test inspects `report()` instead.
    exit_on_error: bool,
}

/// GPIOs of `chip`: SOC_GPIO_PIN_COUNT in IDF v5.5.5 components/soc/<chip>/include/soc/soc_caps.h,
/// 40 on the classic ESP32 and 49 on the S3 (as v4.4), 31 on the C6 (from v5.1, its first); 64,
/// what a pin mask holds, for a chip not listed. Gaps below the count (the S3 has no GPIO22..25,
/// `SOC_GPIO_VALID_GPIO_MASK`) are not refused.
fn gpio_count(chip: &str) -> u8 { match chip { "esp32" => 40, "esp32s3" => 49, "esp32c6" => 31, _ => 64 } }

/// The first cycle at or after `ns`, and the time of a cycle, at `hz` bus cycles per second.
fn cycle_of_ns(ns: u64, hz: u64) -> VirtualCycle { (ns as u128 * hz as u128).div_ceil(1_000_000_000).min(u64::MAX as u128) as u64 }
fn ns_of_cycle(c: VirtualCycle, hz: u64) -> u64 { (c as u128 * 1_000_000_000 / hz as u128).min(u64::MAX as u128) as u64 }
/// The earlier of two optional times; `None` is never.
fn earlier(a: Option<u64>, b: Option<u64>) -> Option<u64> { match (a, b) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) } }

/// A time field: absent or null is `None`; anything but a nonnegative integer is an error.
fn time_field(msg: &Json, key: &str) -> Result<Option<u64>, String> {
    match msg.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Int(t)) if *t >= 0 => Ok(Some(*t as u64)),
        Some(v) => Err(format!("{key}: expected nanoseconds or null, got {v:?}")),
    }
}
/// A promise the peer must always state: a missing one is an error, `null` means never.
fn required_time(msg: &Json, key: &str) -> Result<Option<u64>, String> {
    match msg.get(key) {
        None => Err(format!("{} without {key} (null: never)", msg.str_or("type", "message"))),
        Some(Json::Null) => Ok(None),
        Some(Json::Int(t)) if *t >= 0 => Ok(Some(*t as u64)),
        Some(v) => Err(format!("{key}: expected nanoseconds or null, got {v:?}")),
    }
}
fn int_field(msg: &Json, key: &str, range: std::ops::RangeInclusive<i64>) -> Result<i64, String> {
    match msg.get(key) {
        Some(Json::Int(v)) if range.contains(v) => Ok(*v),
        v => Err(format!("{key}: expected an integer in {}..={}, got {v:?}", range.start(), range.end())),
    }
}

impl SocketBoard {
    /// Connect to the peer and exchange `hello`. `hz` is the bus cycle rate of `chip`.
    pub fn connect(endpoint: &Endpoint, chip: &str, hz: u64) -> Result<Self, String> {
        let conn = endpoint.connect(DEFAULT_TIMEOUT).map_err(|e| format!("[socket] peer {endpoint}: {e}"))?;
        Self::over(endpoint.to_string(), conn, chip, hz, DEFAULT_TIMEOUT)
    }
    /// End the process when the peer fails, as the CLI does, instead of going inert.
    pub fn exit_on_failure(mut self) -> Self { self.exit_on_error = true; self }

    /// The board over an established connection (tests use a socket pair), with `timeout` for
    /// each answer and each write. Exchanges `hello`.
    pub fn over(peer: String, conn: Box<dyn Conn>, chip: &str, hz: u64, timeout: Duration) -> Result<Self, String> {
        let timeout = timeout.max(Duration::from_millis(1));
        let setup = |e: std::io::Error| format!("[socket] peer {peer}: {e}");
        conn.set_timeouts(Some(timeout), Some(timeout)).map_err(setup)?;
        let output = BufWriter::new(conn.try_clone_conn().map_err(setup)?);
        let mut b = SocketBoard {
            peer, name: String::new(), input: conn, pending: Vec::new(), scanned: 0, output, timeout, warned_busy: false, hz: hz.max(1), now: 0,
            quiet_until: None, quiet_promise: None, latency: None, unanswered: None, uarts: u32::MAX, pins: gpio_count(chip), tx: None,
            rx: (0..64).map(|_| VecDeque::new()).collect(), rx_pins: 0, rx_next: None, rx_seq: 0, rx_held: 0, line_max: LINE_MAX, rx_max: RX_QUEUE_MAX, last_sync: None, warned_late: false,
            gpio_watch: 0, gpio_high: 0, gpio_enable: 0, gpio_q: BinaryHeap::new(), edges: Vec::new(), releases: Vec::new(), releasing: 0, driven: 0, driven_high: 0,
            line_free: [0; 64], stats: Stats::default(), failed: None, exit_on_error: false,
        };
        b.hello(chip).map_err(|e| format!("[socket] peer {}: {e}", b.peer))?;
        Ok(b)
    }

    pub fn stats(&self) -> Stats { self.stats }
    /// The longest line accepted and the most received bytes held before they are on the line
    /// (`LINE_MAX`, `RX_QUEUE_MAX` by default); beyond either the peer is given up on.
    pub fn set_limits(&mut self, line_max: usize, rx_queue_max: usize) { self.line_max = line_max; self.rx_max = rx_queue_max; }
    /// Memory the receive queues hold: their slots and the payloads' capacity, in bytes.
    pub fn rx_queue_memory(&self) -> usize {
        self.rx.iter().map(|q| q.capacity() * std::mem::size_of::<RxRun>() + q.iter().map(|r| r.data.capacity()).sum::<usize>()).sum::<usize>()
            + self.gpio_q.capacity() * std::mem::size_of::<GpioEvent>()
    }
    /// Why the peer was given up on, if it was.
    pub fn error(&self) -> Option<&str> { self.failed.as_deref() }

    fn hello(&mut self, chip: &str) -> Result<(), String> {
        self.send(&format!("{{\"type\":\"hello\",\"version\":{VERSION},\"chip\":\"{}\"}}", json_escape(chip)))?;
        self.flush()?;
        let deadline = Instant::now() + self.timeout;
        let msg = self.read_msg("hello", deadline)?;
        if msg.str_or("type", "") != "hello" { return Err(format!("expected hello, got {:?}", msg.str_or("type", ""))); }
        let version = msg.i64_or("version", 0);
        if version != VERSION { return Err(format!("speaks protocol version {version}, this emulator {VERSION}")); }
        self.name = msg.str_or("name", "").to_string();
        self.quiet_until = required_time(&msg, "quiet_until")?;
        self.quiet_promise = self.quiet_until;
        self.latency = required_time(&msg, "latency")?;
        if let Some(ports) = msg.get("uarts") {
            let ports = ports.as_arr().ok_or("uarts: expected an array of port numbers")?;
            self.uarts = 0;
            for p in ports { match p { Json::Int(n @ 0..=31) => self.uarts |= 1 << n, v => return Err(format!("uarts: bad port {v:?}")) } }
        }
        // `gpio_out` is a message type a v1 peer may not know, so it goes only to a peer that asks.
        if let Some(pins) = msg.get("gpio") {
            let pins = pins.as_arr().ok_or("gpio: expected an array of GPIO numbers")?;
            for p in pins { match p { Json::Int(n) if (0..i64::from(self.pins)).contains(n) => self.gpio_watch |= 1 << n, v => return Err(format!("gpio: bad GPIO {v:?} (this chip has {})", self.pins)) } }
        }
        Ok(())
    }

    fn write_error(&self, e: std::io::Error) -> String {
        match e.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => format!("took nothing the emulator wrote for {:?}", self.timeout),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => format!("closed the connection while the emulator wrote to it ({e})"),
            _ => format!("write: {e}"),
        }
    }
    fn send(&mut self, line: &str) -> Result<(), String> {
        self.output.write_all(line.as_bytes()).and_then(|_| self.output.write_all(b"\n")).map_err(|e| self.write_error(e))
    }
    fn flush(&mut self) -> Result<(), String> { self.output.flush().map_err(|e| self.write_error(e)) }

    /// The next message, which must be complete by `deadline` (wall time).
    fn read_msg(&mut self, waiting_for: &str, deadline: Instant) -> Result<Json, String> {
        let mut chunk = [0u8; 4096];
        loop {
            while let Some(nl) = self.pending[self.scanned..].iter().position(|&b| b == b'\n').map(|i| self.scanned + i) {
                if nl > self.line_max { return Err(format!("sent a line longer than {} bytes", self.line_max)); }
                // The line keeps the buffer it arrived in; only what follows it is copied.
                let rest = self.pending.split_off(nl + 1);
                let line = std::mem::replace(&mut self.pending, rest);
                self.scanned = 0;
                let text = String::from_utf8_lossy(&line);
                let text = text.trim_end();
                if text.is_empty() { continue; }
                return parse_json(text).map_err(|e| format!("bad message ({e}): {text:.120}"));
            }
            self.scanned = self.pending.len();
            if self.pending.len() > self.line_max { return Err(format!("sent a line longer than {} bytes", self.line_max)); }
            let timeout = || format!("no answer within {:?} while the emulator waited for {waiting_for}", self.timeout);
            let closed = |e: std::io::Error| format!("closed the connection while the emulator waited for {waiting_for} ({e})");
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err(timeout()); }
            // macOS refuses a timeout (EINVAL) on a socket the peer has closed or reset. Read anyway:
            // a dead connection does not block, and what the peer sent before it closed is still
            // there, then the end of the stream or the reset. Any other failure ends the wait.
            if let Err(e) = self.input.set_timeouts(Some(left), Some(self.timeout)) {
                if e.kind() != ErrorKind::InvalidInput { return Err(closed(e)); }
            }
            match self.input.read(&mut chunk) {
                Ok(0) => return Err(format!("closed the connection while the emulator waited for {waiting_for}")),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Err(timeout()),
                // A TCP peer that hung up resets the connection once the board writes to it.
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe) => return Err(closed(e)),
                Err(e) => return Err(format!("read: {e}")),
            }
        }
    }

    fn ns(&self, cycle: VirtualCycle) -> u64 { ns_of_cycle(cycle, self.hz) }

    /// The earliest time (ns) the peer may answer what it has been sent since the last sync.
    fn answer_due(&self) -> Option<u64> { self.unanswered.zip(self.latency).map(|(t, l)| t.saturating_add(l)) }
    /// The next sync's due time (ns).
    fn horizon_ns(&self) -> Option<u64> { earlier(self.quiet_until, self.answer_due()) }
    /// The first cycle at which the board must hear from the peer, never the last sync's.
    fn horizon(&self) -> Option<VirtualCycle> {
        let c = cycle_of_ns(self.horizon_ns()?, self.hz);
        Some(self.last_sync.map_or(c, |l| c.max(l.saturating_add(1))))
    }

    fn flush_tx(&mut self) -> Result<(), String> {
        let Some(run) = self.tx.take() else { return Ok(()) };
        let r = run.route;
        let pins: Vec<String> = (0..64).filter(|&p| r.tx_pins & (1u64 << p) != 0).map(|p: u32| p.to_string()).collect();
        let opt = |v: Option<u32>| v.map_or("null".to_string(), |v| v.to_string());
        self.send(&format!("{{\"type\":\"uart_tx\",\"t\":{},\"t_end\":{},\"port\":{},\"tx\":[{}],\"rx\":{},\"baud\":{},\"data\":\"{}\"}}",
            run.t, run.t_end, r.port, pins.join(","), opt(r.rx_pin.map(u32::from)), opt(r.baud), hex_encode(&run.data)))
    }

    /// `gpio_out` with the changes on the pins the peer watches, as `[pin, level]`, and the watched
    /// bits of GPIO_ENABLE and GPIO_OUT. Remembers what the peer was told.
    fn send_gpio_out(&mut self, t: u64, changes: &[(u8, bool)], enable: u64, output: u64) -> Result<(), String> {
        let mut list = String::new();
        for &(pin, level) in changes {
            if !list.is_empty() { list.push(','); }
            list.push_str(&format!("[{pin},{}]", u8::from(level)));
            if level { self.gpio_high |= 1 << pin; } else { self.gpio_high &= !(1 << pin); }
        }
        self.gpio_enable = enable;
        self.stats.gpio_out += 1;
        self.flush_tx()?;
        self.send(&format!("{{\"type\":\"gpio_out\",\"t\":{t},\"changes\":[{list}],\"enable\":{enable},\"out\":{output}}}"))
    }

    /// An event the peer may answer: it must hear back within `latency`.
    fn note_event(&mut self, t: u64) { if self.unanswered.is_none() { self.unanswered = Some(t); } }

    fn sync(&mut self, cycle: VirtualCycle) -> Result<(), String> {
        let t = self.ns(cycle);
        self.flush_tx()?;
        self.send(&format!("{{\"type\":\"sync\",\"t\":{t}}}"))?;
        self.flush()?;
        let deadline = Instant::now() + self.timeout;
        self.stats.syncs += 1;
        // Nothing the peer says can be stamped before this without breaking a promise. A sync that
        // comes after its due time (a device tick later) does not move the promise.
        let promised = earlier(self.quiet_promise, self.answer_due()).unwrap_or(t).min(t);
        self.last_sync = Some(cycle);
        // The peer answers everything it has been sent in this exchange (with later `t` where it
        // must), or names the time it will speak next in `quiet_until`.
        self.unanswered = None;
        loop {
            let msg = self.read_msg(&format!("done after sync t={t}"), deadline)?;
            match msg.str_or("type", "") {
                "uart_rx" => self.schedule_rx(&msg, cycle, promised)?,
                kind @ ("gpio_in" | "release") => self.schedule_gpio(kind, &msg, cycle, promised)?,
                "log" => eprintln!("[socket] {}: {}", if self.name.is_empty() { &self.peer } else { &self.name }, msg.str_or("line", "")),
                "done" => {
                    self.quiet_until = required_time(&msg, "quiet_until")?;
                    // "At any moment" (a time at or before this sync) promises only what follows it.
                    self.quiet_promise = self.quiet_until.map(|q| q.max(t));
                    if msg.get("latency").is_some() { self.latency = time_field(&msg, "latency")?; }
                    let min = t.saturating_add(MIN_QUIET_NS);
                    if let Some(q) = self.quiet_until.filter(|&q| q < min) {
                        if !self.warned_busy {
                            self.warned_busy = true;
                            eprintln!("[socket] peer {}: quiet_until {q} is earlier than {MIN_QUIET_NS} ns after the sync at t={t}: taken as t + {MIN_QUIET_NS} ns, an exchange every {} µs while it lasts", self.peer, MIN_QUIET_NS / 1000);
                        }
                        self.quiet_until = Some(min);
                    }
                    return Ok(());
                }
                other => return Err(format!("unexpected message {other:?} after sync t={t}")),
            }
        }
    }

    /// `uart_rx {t, pin, baud, data, bits?}`: byte i completes `(i + 1) * bits` bit times after
    /// its line is free, which is `t` or the end of what that pin already carries, and never
    /// before the sync that delivered it. A `t` before `promised` broke a promise: counted, and
    /// warned about once.
    fn schedule_rx(&mut self, msg: &Json, now: VirtualCycle, promised: u64) -> Result<(), String> {
        let t = time_field(msg, "t")?.ok_or("uart_rx without t")?;
        let pin = int_field(msg, "pin", 0..=i64::from(self.pins) - 1)? as u8;
        let baud = int_field(msg, "baud", 1..=20_000_000)? as u32;
        let bits = match msg.get("bits") { None => 10, Some(_) => int_field(msg, "bits", 1..=32)? as u8 };
        let mut data = msg.get("data").and_then(|d| d.as_str()).and_then(hex_decode).ok_or("uart_rx: data must be hex")?;
        self.note_late("uart_rx", t, now, promised);
        if data.is_empty() { return Ok(()); }
        let held = self.hold(data.len())?;
        data.shrink_to_fit();
        let start = cycle_of_ns(t, self.hz).max(self.line_free[pin as usize]).max(now);
        let run = RxRun { bits, baud, start, seq: self.rx_seq, data, next: 0 };
        self.rx_seq += 1;
        self.line_free[pin as usize] = run.due(run.data.len() - 1, self.hz);
        self.stats.rx_bytes += run.data.len() as u64;
        self.rx_held = held;
        self.rx[pin as usize].push_back(run);
        self.rx_pins |= 1 << pin;
        self.find_next_rx();
        Ok(())
    }
    /// A message stamped at `t`, before `promised`, broke a promise: counted, and warned about once.
    fn note_late(&mut self, kind: &str, t: u64, now: VirtualCycle, promised: u64) {
        if t >= promised { return; }
        self.stats.late_rx += 1;
        if !self.warned_late {
            self.warned_late = true;
            eprintln!("[socket] peer {}: {kind} at t={t} is earlier than its quiet_until/latency allowed (t={promised}); delivered from the sync at t={}", self.peer, self.ns(now));
        }
    }
    /// What the queues would hold with one more message of `bytes` bytes, if within the limit.
    fn hold(&self, bytes: usize) -> Result<usize, String> {
        let held = self.rx_held.saturating_add(bytes).saturating_add(RX_MESSAGE_COST);
        if held > self.rx_max {
            return Err(format!("would hold {held} bytes of received data not yet on the line ({RX_MESSAGE_COST} more per message); the limit is {}", self.rx_max));
        }
        Ok(held)
    }

    /// `gpio_in {t, pin, level}` or `release {t, pin}`: due at `t`, never before the sync that
    /// delivered it; queued in time order, a tie in arrival order.
    fn schedule_gpio(&mut self, kind: &str, msg: &Json, now: VirtualCycle, promised: u64) -> Result<(), String> {
        let t = time_field(msg, "t")?.ok_or_else(|| format!("{kind} without t"))?;
        let pin = int_field(msg, "pin", 0..=i64::from(self.pins) - 1)? as u8;
        let level = match (kind, msg.get("level")) {
            ("release", _) => None,
            (_, Some(Json::Int(0)) | Some(Json::Bool(false))) => Some(false),
            (_, Some(Json::Int(1)) | Some(Json::Bool(true))) => Some(true),
            (_, v) => return Err(format!("level: expected 0 or 1, got {v:?}")),
        };
        self.note_late(kind, t, now, promised);
        self.rx_held = self.hold(0)?;
        let due = cycle_of_ns(t, self.hz).max(now);
        self.gpio_q.push(Reverse(GpioEvent { due, seq: self.rx_seq, pin, level }));
        self.rx_seq += 1;
        self.stats.gpio_in += 1;
        Ok(())
    }
    /// Hand the bus the GPIO events due by `cycle`, in order. A pin the peer releases and drives
    /// again in one advance would come out in the wrong order (the bus takes the edges, then the
    /// releases), so the drive, and every event after it, waits for the bus's next delivery: its
    /// next GPIO access or device tick, at most a cycle later.
    fn take_due_gpio(&mut self, cycle: VirtualCycle) {
        while let Some(Reverse(e)) = self.gpio_q.peek().filter(|e| e.0.due <= cycle) {
            let (pin, bit) = (e.pin, 1u64 << e.pin);
            match e.level {
                Some(_) if self.releasing & bit != 0 => break,
                Some(level) => {
                    self.edges.push(BoardEdge { cycle: e.due, pin, level });
                    self.driven |= bit;
                    if level { self.driven_high |= bit; } else { self.driven_high &= !bit; }
                }
                None => { self.releases.push(pin); self.releasing |= bit; self.driven &= !bit; self.driven_high &= !bit; }
            }
            self.gpio_q.pop();
            self.rx_held -= RX_MESSAGE_COST;
        }
        if self.gpio_q.is_empty() { if self.gpio_q.capacity() > 0 { self.gpio_q = BinaryHeap::new(); } }
        else if self.gpio_q.capacity() > 4 * self.gpio_q.len().max(4) { let n = 2 * self.gpio_q.len(); self.gpio_q.shrink_to(n); }
    }

    /// The pin whose head byte is due first (the earlier message on a tie), and when.
    fn find_next_rx(&mut self) {
        let mut best: Option<(VirtualCycle, u64, u8)> = None;
        let mut pins = self.rx_pins;
        while pins != 0 {
            let pin = pins.trailing_zeros() as u8;
            pins &= pins - 1;
            if let Some(r) = self.rx[pin as usize].front() {
                let key = (r.due(r.next, self.hz), r.seq, pin);
                if best.is_none_or(|b| key < b) { best = Some(key); }
            }
        }
        self.rx_next = best.map(|(due, _, pin)| (pin, due));
    }

    /// Give up on the peer: the CLI ends the run, a test reads `report()`.
    fn fail(&mut self, e: String) {
        self.failed = Some(format!("[socket] peer {}: {e}", self.peer));
        if self.exit_on_error {
            // A board cannot stop the run, so the process ends here: no end-of-run report, and
            // output files (--vcd, --pcap, --wav, profiles) may be incomplete.
            eprintln!("{}", self.report());
            eprintln!("[emu] stop: the board's peer failed at t={} ns; output files may be incomplete", self.ns(self.now));
            std::process::exit(1);
        }
        self.quiet_until = None; self.quiet_promise = None; self.latency = None; self.unanswered = None; self.tx = None;
        for q in &mut self.rx { *q = VecDeque::new(); }
        self.rx_pins = 0; self.rx_next = None; self.rx_held = 0;
        self.gpio_q = BinaryHeap::new();
    }
    fn check(&mut self, r: Result<(), String>) { if let Err(e) = r { self.fail(e); } }
}

impl BoardModel for SocketBoard {
    fn name(&self) -> &'static str { "socket" }
    fn uses_uart_pins(&self) -> bool { true }
    fn uses_gpio_edges(&self) -> bool { true }
    fn gpio_output_at(&mut self, cycle: VirtualCycle, changes: &[(u8, bool)], enabled: u64, output: u64) {
        if self.failed.is_some() || self.gpio_watch == 0 { return; }
        let watch = self.gpio_watch;
        let watched = |&(pin, _): &(u8, bool)| pin < 64 && watch & (1 << pin) != 0;
        // An enable that changes no level (a low pin released or driven low again) is a change too.
        if !changes.iter().any(watched) && enabled & watch == self.gpio_enable { return; }
        let changes: Vec<(u8, bool)> = changes.iter().copied().filter(watched).collect();
        let t = self.ns(cycle);
        let r = self.send_gpio_out(t, &changes, enabled & watch, output & enabled & watch);
        self.check(r);
        self.note_event(t);
    }
    fn input_levels(&self) -> Vec<(u8, bool)> {
        (0..64u8).filter(|&p| self.driven & (1 << p) != 0).map(|p| (p, self.driven_high & (1 << p) != 0)).collect()
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
    fn released_inputs(&mut self) -> Vec<u8> { self.releasing = 0; std::mem::take(&mut self.releases) }
    fn uart_tx(&mut self, cycle: VirtualCycle, route: UartRoute, byte: u8) {
        if self.failed.is_some() || route.port >= 32 || self.uarts & (1 << route.port) == 0 { return; }
        let t = self.ns(cycle);
        self.stats.tx_bytes += 1;
        if let Some(run) = &mut self.tx {
            // Bytes written faster than the line drains them share a message; a byte written half
            // a character time or more after the last one starts a new one (no baud: a new time).
            let gap = t.saturating_sub(run.t_end) as u128;
            let together = route.baud.map_or(gap == 0, |b| gap * b as u128 * 2 < 10 * 1_000_000_000);
            if run.route == route && run.data.len() < TX_RUN_MAX && together { run.data.push(byte); run.t_end = t; self.note_event(t); return; }
        }
        let r = self.flush_tx();
        self.check(r);
        self.tx = Some(TxRun { route, t, t_end: t, data: vec![byte] });
        self.note_event(t);
    }
    fn uart_rx(&mut self, cycle: VirtualCycle) -> Vec<UartInput> {
        let mut out: Vec<UartInput> = Vec::new();
        while let Some((pin, due)) = self.rx_next {
            if due > cycle { break; }
            let q = &mut self.rx[pin as usize];
            let Some(run) = q.front_mut() else { break };
            let (baud, byte) = (run.baud, run.data[run.next]);
            run.next += 1;
            self.rx_held -= 1;
            if run.next == run.data.len() {
                q.pop_front();
                // Give back what a draining queue no longer needs (at most four slots per message
                // stay), and all of it once it is empty.
                if q.is_empty() { self.rx_pins &= !(1 << pin); *q = VecDeque::new(); }
                else if q.capacity() > 4 * q.len().max(4) { q.shrink_to(2 * q.len()); }
                self.rx_held -= RX_MESSAGE_COST;
            }
            self.find_next_rx();
            match out.last_mut() {
                Some(last) if last.pin == pin && last.baud == baud => last.data.push(byte),
                _ => out.push(UartInput::new(pin, baud, vec![byte])),
            }
        }
        out
    }
    fn next_deadline(&self) -> Option<VirtualCycle> {
        // A drive held back behind a release on its pin is due at the next cycle.
        let gpio = self.gpio_q.peek().map(|e| e.0.due.max(self.now.saturating_add(1)));
        earlier(earlier(self.rx_next.map(|(_, due)| due), gpio), self.horizon())
    }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        self.now = self.now.max(cycle);
        if self.horizon().is_some_and(|h| self.now >= h) { let r = self.sync(self.now); self.check(r); }
        if self.gpio_q.peek().is_some_and(|e| e.0.due <= self.now) { self.take_due_gpio(self.now); }
    }
    fn guest_reset(&mut self, cycle: VirtualCycle, cause: u32) {
        if self.failed.is_some() { return; }
        self.now = self.now.max(cycle);
        let t = self.ns(self.now);
        self.stats.resets += 1;
        // The reset leaves every GPIO undriven, which the bus reports to no board: tell the peer.
        let lows: Vec<(u8, bool)> = (0..64u8).filter(|&p| self.gpio_high & (1 << p) != 0).map(|p| (p, false)).collect();
        let r = if lows.is_empty() && self.gpio_enable == 0 { Ok(()) } else { self.send_gpio_out(t, &lows, 0, 0) };
        let r = r.and_then(|_| self.flush_tx()).and_then(|_| self.send(&format!("{{\"type\":\"reset\",\"t\":{t},\"cause\":{cause}}}")));
        self.check(r);
        self.note_event(t);
    }
    fn report(&self) -> String {
        let who = if self.name.is_empty() { self.peer.clone() } else { format!("{} ({})", self.peer, self.name) };
        let s = self.stats;
        let mut r = format!("[socket] peer {who}: {} syncs, {} bytes to it, {} from it, {} guest reset{}", s.syncs, s.tx_bytes, s.rx_bytes, s.resets, if s.resets == 1 { "" } else { "s" });
        if s.gpio_out + s.gpio_in > 0 { r.push_str(&format!(", {} gpio_out to it, {} gpio_in/release from it", s.gpio_out, s.gpio_in)); }
        if s.late_rx > 0 { r.push_str(&format!(", {} message{} stamped before the peer's promises allowed", s.late_rx, if s.late_rx == 1 { "" } else { "s" })); }
        if let Some(e) = &self.failed { r.push('\n'); r.push_str(e); }
        r
    }
}

/// Tell the peer the run is over (best effort: it may be gone already).
impl Drop for SocketBoard {
    fn drop(&mut self) {
        if self.failed.is_some() { return; }
        let t = self.ns(self.now);
        let _ = self.flush_tx().and_then(|_| self.send(&format!("{{\"type\":\"stop\",\"t\":{t}}}")));
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_parse() {
        assert_eq!(Endpoint::parse("cyd"), None);
        assert_eq!(Endpoint::parse("socket:/tmp/b.sock"), Some(Ok(Endpoint::Unix("/tmp/b.sock".into()))));
        assert_eq!(Endpoint::parse("tcp:127.0.0.1:7000"), Some(Ok(Endpoint::Tcp("127.0.0.1:7000".into()))));
        assert_eq!(Endpoint::parse("tcp:[::1]:7000"), Some(Ok(Endpoint::Tcp("[::1]:7000".into()))));
        for bad in ["socket:", "tcp:", "tcp:host", "tcp::7000", "tcp:host:0", "tcp:host:70000"] { assert!(matches!(Endpoint::parse(bad), Some(Err(_))), "{bad}"); }
        assert_eq!(Endpoint::Unix("/tmp/b.sock".into()).to_string(), "socket:/tmp/b.sock");
    }

    #[test]
    fn a_queued_message_holds_at_most_about_twice_what_it_counts() {
        // Four slots, and the smallest glibc allocation for a one-byte payload.
        assert!(4 * std::mem::size_of::<RxRun>() + 32 <= 2 * (RX_MESSAGE_COST + 1), "{}", std::mem::size_of::<RxRun>());
        assert!(4 * std::mem::size_of::<GpioEvent>() <= 2 * RX_MESSAGE_COST, "{}", std::mem::size_of::<GpioEvent>());
    }

    #[test]
    fn ns_cycle_mapping_rounds_toward_the_later_cycle() {
        let hz = 240_000_000;
        assert_eq!(cycle_of_ns(1_000_000_000, hz), hz);
        assert_eq!(cycle_of_ns(1, hz), 1);
        assert_eq!(ns_of_cycle(1, hz), 4);
        for ns in [0u64, 1, 5, 1_000_003, 1 << 50] { assert!(ns_of_cycle(cycle_of_ns(ns, hz), hz) >= ns); }
        assert_eq!(ns_of_cycle(u64::MAX, 1), u64::MAX);
    }
}
