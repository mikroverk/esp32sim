//! `--uart1-link`: UART1 of two emulators wired to each other, in lock-step on emulated time.
//! Both run the same slice, then swap what their guests sent during it, so neither clock can leave the other behind
//! however different their loads are, and a run is reproducible. A byte reaches the far UART's wire at the next slice
//! boundary and its FIFO at the receiver's line rate, where it is lost if the FIFO is full (`Uart::link_input`). Only the
//! bytes cross: a baud mismatch garbles nothing. The socket has no authentication: it belongs on a loopback address.
//!
//! Every wait asks `stop` at least each `POLL` (a connection attempt each `CONNECT_WAIT`), so the run's time limit and a
//! signal end it while the peer hangs.
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Emulated time between two exchanges, and so the longest a byte waits to cross.
pub const SLICE_NS: u64 = 1_000_000;
const MAGIC: [u8; 8] = *b"ESPLINK1";
/// Longest wait (wall time) for the peer to appear, and for its next slice.
const PEER_WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);
const CONNECT_WAIT: Duration = Duration::from_millis(500);
/// A slice's bytes are a few hundred at any real baud; a longer one is not from an emulator.
const FRAME_MAX: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkSpec { Listen(String), Connect(String) }

impl std::str::FromStr for LinkSpec {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let (role, addr) = s.split_once(':').unwrap_or((s, ""));
        if !addr.contains(':') { return Err(format!("{s:?}: expected listen:HOST:PORT or connect:HOST:PORT")); }
        match role {
            "listen" => Ok(LinkSpec::Listen(addr.into())),
            "connect" => Ok(LinkSpec::Connect(addr.into())),
            _ => Err(format!("{s:?}: expected listen:HOST:PORT or connect:HOST:PORT")),
        }
    }
}

/// What an `exchange` came back with.
#[derive(Debug, PartialEq, Eq)]
pub enum Exchange {
    /// the peer's bytes of the same slice
    Got(Vec<u8>),
    /// the peer's run ended
    Ended,
    /// `stop` said to give up waiting
    Stopped,
}

/// `input` holds what has been read and not used, so a frame that arrives in pieces survives a wait.
pub struct UartLink { stream: TcpStream, input: Vec<u8> }

impl UartLink {
    /// Meet the peer: one side listens, the other retries until it does. `None`: `stop` said to give up.
    pub fn open(spec: &LinkSpec, stop: &mut dyn FnMut() -> bool) -> Result<Option<Self>> {
        let stream = match spec {
            LinkSpec::Listen(addr) => {
                let listener = TcpListener::bind(addr)?;
                eprintln!("[emu] UART1 link listening on {}", listener.local_addr()?);
                Self::accept(&listener, stop)
            }
            LinkSpec::Connect(addr) => {
                let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
                retry(stop, || connect(&addrs), |e| matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::TimedOut))
            }
        };
        stopped(stream.and_then(|stream| Self::greet(stream, stop)))
    }

    fn accept(listener: &TcpListener, stop: &mut dyn FnMut() -> bool) -> Result<TcpStream> {
        listener.set_nonblocking(true)?;
        retry(stop, || listener.accept().map(|(s, _)| s), |e| e.kind() == ErrorKind::WouldBlock)
    }

    fn greet(stream: TcpStream, stop: &mut dyn FnMut() -> bool) -> Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(POLL))?;
        let mut link = UartLink { stream, input: Vec::new() };
        link.transfer(&MAGIC, stop, |input| Ok((input.len() >= MAGIC.len()).then_some(MAGIC.len())))?;
        if link.input[..MAGIC.len()] != MAGIC { return Err(Error::new(ErrorKind::InvalidData, "the peer is not an esp32sim --uart1-link")); }
        link.input.drain(..MAGIC.len());
        Ok(link)
    }

    /// Give the peer this slice's bytes and wait for its own. `stop` is only asked while the peer keeps this side waiting.
    pub fn exchange(&mut self, sent: &[u8], stop: &mut dyn FnMut() -> bool) -> Result<Exchange> {
        match stopped(self.swap(sent, stop)) {
            Ok(Some(got)) => Ok(Exchange::Got(got)),
            Ok(None) => Ok(Exchange::Stopped),
            Err(e) if matches!(e.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe) => Ok(Exchange::Ended),
            Err(e) => Err(e),
        }
    }

    fn swap(&mut self, sent: &[u8], stop: &mut dyn FnMut() -> bool) -> Result<Vec<u8>> {
        if sent.len() > FRAME_MAX { return Err(Error::new(ErrorKind::InvalidInput, "the guest sent more than 1 MiB on UART1 in one slice")); }
        let mut frame = (sent.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(sent);
        let end = self.transfer(&frame, stop, |input| {
            let Some(len) = input.first_chunk::<4>() else { return Ok(None) };
            let len = u32::from_le_bytes(*len) as usize;
            if len > FRAME_MAX { return Err(Error::new(ErrorKind::InvalidData, "the peer sent a malformed slice")); }
            Ok((input.len() >= 4 + len).then_some(4 + len))
        })?;
        Ok(self.input.drain(..end).skip(4).collect())
    }

    /// Write `out` and read until `whole` finds a complete message at the front of `input`; its length. Both directions
    /// move together, so two long slices cannot block each other.
    fn transfer(&mut self, mut out: &[u8], stop: &mut dyn FnMut() -> bool, whole: impl Fn(&[u8]) -> Result<Option<usize>>) -> Result<usize> {
        let (mut until, mut buf) = (Instant::now() + PEER_WAIT, [0; 4096]);
        loop {
            let mut moved = false;
            if !out.is_empty() {
                if let Some(n) = ready(self.stream.write(out))? {
                    if n == 0 { return Err(ErrorKind::BrokenPipe.into()); }
                    out = &out[n..];
                    moved = true;
                }
            }
            let end = whole(&self.input)?;
            if let (Some(end), true) = (end, out.is_empty()) { return Ok(end); }
            if end.is_none() {
                if let Some(n) = ready(self.stream.read(&mut buf))? {
                    if n == 0 { return Err(Error::new(ErrorKind::UnexpectedEof, "the peer closed the link")); }
                    self.input.extend_from_slice(&buf[..n]);
                    moved = true;
                }
            }
            if moved { until = Instant::now() + PEER_WAIT; continue; }
            if stop() { return Err(ErrorKind::Interrupted.into()); }
            if Instant::now() >= until { return Err(Error::new(ErrorKind::TimedOut, "the peer stopped answering")); }
            if out.is_empty() { self.wait_readable()?; } else { std::thread::sleep(Duration::from_millis(1)); }
        }
    }

    /// Block until bytes (or the end of the stream) can be read, at most `POLL`. Peeking takes nothing from the stream,
    /// so a wait that times out loses nothing.
    fn wait_readable(&self) -> Result<()> {
        self.stream.set_nonblocking(false)?;
        let peeked = ready(self.stream.peek(&mut [0]));
        self.stream.set_nonblocking(true)?;
        peeked.map(drop)
    }
}

/// `None` where a socket call has nothing to do yet. Unix reports an expired read timeout as WouldBlock, Windows as TimedOut.
fn ready(result: Result<usize>) -> Result<Option<usize>> {
    match result {
        Ok(n) => Ok(Some(n)),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `ready` keeps a socket call's own Interrupted from getting out, so one that does is `stop`'s.
fn stopped<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(e),
    }
}

/// Try each address a name stands for (`localhost` is often ::1 and 127.0.0.1); a refusal, which may pass, is reported
/// before an error that will not.
fn connect(addrs: &[SocketAddr]) -> Result<TcpStream> {
    let mut error = Error::new(ErrorKind::NotFound, "the name has no address");
    for addr in addrs {
        match TcpStream::connect_timeout(addr, CONNECT_WAIT) {
            Ok(stream) => return Ok(stream),
            Err(e) => if !matches!(error.kind(), ErrorKind::ConnectionRefused | ErrorKind::TimedOut) { error = e; }
        }
    }
    Err(error)
}

fn retry<T>(stop: &mut dyn FnMut() -> bool, mut attempt: impl FnMut() -> Result<T>, again: impl Fn(&Error) -> bool) -> Result<T> {
    let until = Instant::now() + PEER_WAIT;
    loop {
        match attempt() {
            Err(e) if e.kind() == ErrorKind::Interrupted || again(&e) => {
                if stop() { return Err(ErrorKind::Interrupted.into()); }
                if Instant::now() >= until { return Err(Error::new(ErrorKind::TimedOut, "no peer appeared")); }
                std::thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_names_a_role_and_an_address() {
        assert_eq!("listen:127.0.0.1:7000".parse(), Ok(LinkSpec::Listen("127.0.0.1:7000".into())));
        assert_eq!("connect:localhost:7000".parse(), Ok(LinkSpec::Connect("localhost:7000".into())));
        for bad in ["", "listen", "listen:7000", "127.0.0.1:7000", "serve:127.0.0.1:7000"] { assert!(bad.parse::<LinkSpec>().is_err(), "{bad}"); }
    }

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (near, listener.accept().unwrap().0)
    }
    fn greet(stream: TcpStream) -> Result<UartLink> { UartLink::greet(stream, &mut || false) }
    fn swap(link: &mut UartLink, sent: &[u8]) -> Exchange { link.exchange(sent, &mut || false).unwrap() }
    fn got(data: &[u8]) -> Exchange { Exchange::Got(data.to_vec()) }

    #[test]
    fn slices_cross_both_ways_and_a_finished_peer_is_not_an_error() {
        let (near, far) = pair();
        let peer = std::thread::spawn(move || {
            let mut link = greet(far).unwrap();
            [swap(&mut link, b"pong"), swap(&mut link, b"")]
        });
        let mut link = greet(near).unwrap();
        assert_eq!(swap(&mut link, b""), got(b"pong"));
        assert_eq!(swap(&mut link, b"ping"), got(b""));
        assert_eq!(peer.join().unwrap(), [got(b""), got(b"ping")]);
        assert_eq!(swap(&mut link, b""), Exchange::Ended);
    }

    #[test]
    fn the_longest_slices_cross_at_the_same_time() {
        let (near, far) = pair();
        let peer = std::thread::spawn(move || swap(&mut greet(far).unwrap(), &vec![1; FRAME_MAX]));
        let mut link = greet(near).unwrap();
        assert!(swap(&mut link, &vec![2; FRAME_MAX]) == Exchange::Got(vec![1; FRAME_MAX]));
        assert!(peer.join().unwrap() == Exchange::Got(vec![2; FRAME_MAX]));
        assert_eq!(link.exchange(&vec![0; FRAME_MAX + 1], &mut || false).unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn a_slice_in_pieces_survives_the_waits_between_them() {
        let (near, mut far) = pair();
        far.set_nodelay(true).unwrap();
        far.write_all(&MAGIC).unwrap();
        let mut link = greet(near).unwrap();
        let peer = std::thread::spawn(move || {
            for piece in [&[5, 0][..], &[0, 0, b'h'], b"ello\x01\0", b"\0\0!"] { std::thread::sleep(POLL * 3 / 2); far.write_all(piece).unwrap(); }
            far
        });
        assert_eq!(swap(&mut link, b""), got(b"hello"));
        assert_eq!(swap(&mut link, b""), got(b"!"));
        drop(peer.join().unwrap());
    }

    #[test]
    fn a_wait_for_the_peer_ends_when_told_to() {
        let mut asked = 0;
        let mut third = || { asked += 1; asked % 3 == 0 };
        let (near, _far) = pair();
        assert_eq!(stopped(UartLink::greet(near, &mut third)).unwrap().map(drop), None, "a peer that never greets");
        let (near, mut far) = pair();
        far.write_all(&MAGIC).unwrap();
        assert_eq!(greet(near).unwrap().exchange(b"x", &mut third).unwrap(), Exchange::Stopped, "a peer that hangs");
        assert!(UartLink::open(&LinkSpec::Listen("127.0.0.1:0".into()), &mut third).unwrap().is_none(), "nobody connects");
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(UartLink::open(&LinkSpec::Connect(free.to_string()), &mut third).unwrap().is_none(), "nobody listens");
    }

    #[test]
    fn a_peer_that_is_not_an_emulator_is_refused() {
        let (near, mut far) = pair();
        far.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(greet(near).err().unwrap().kind(), ErrorKind::InvalidData);
        let (near, mut far) = pair();
        far.write_all(&MAGIC).unwrap();
        far.write_all(&u32::MAX.to_le_bytes()).unwrap();
        assert_eq!(greet(near).unwrap().exchange(b"", &mut || false).unwrap_err().kind(), ErrorKind::InvalidData);
    }
}
