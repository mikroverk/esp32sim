//! `--uart1-link`: UART1 of two emulators wired to each other, in lock-step on emulated time.
//! Both run the same slice, then swap what their guests sent during it, so neither clock can leave the other behind
//! however different their loads are, and a run is reproducible. A byte reaches the far UART at the next slice
//! boundary; that UART's host queue then releases it at the line rate. Only the bytes cross: a baud mismatch garbles
//! nothing.
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// Emulated time between two exchanges, and so the longest a byte waits to cross.
pub const SLICE_NS: u64 = 1_000_000;
const MAGIC: [u8; 8] = *b"ESPLINK1";
/// Longest wait (wall time) for the peer to appear, and for its next slice.
const PEER_WAIT: Duration = Duration::from_secs(60);
/// A slice's bytes are a few hundred at any real baud; a longer one is not from an emulator.
const FRAME_MAX: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkSpec { Listen(String), Connect(String) }

impl std::str::FromStr for LinkSpec {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (role, addr) = s.split_once(':').unwrap_or((s, ""));
        if !addr.contains(':') { return Err(format!("{s:?}: expected listen:HOST:PORT or connect:HOST:PORT")); }
        match role {
            "listen" => Ok(LinkSpec::Listen(addr.into())),
            "connect" => Ok(LinkSpec::Connect(addr.into())),
            _ => Err(format!("{s:?}: expected listen:HOST:PORT or connect:HOST:PORT")),
        }
    }
}

pub struct UartLink { stream: TcpStream }

impl UartLink {
    /// Meet the peer: one side listens, the other retries until it does.
    pub fn open(spec: &LinkSpec) -> std::io::Result<Self> {
        let until = Instant::now() + PEER_WAIT;
        let stream = match spec {
            LinkSpec::Listen(addr) => {
                let listener = TcpListener::bind(addr)?;
                listener.set_nonblocking(true)?;
                retry(until, || listener.accept().map(|(s, _)| s), |e| e.kind() == ErrorKind::WouldBlock)?
            }
            LinkSpec::Connect(addr) => retry(until, || TcpStream::connect(addr), |e| e.kind() == ErrorKind::ConnectionRefused)?,
        };
        Self::greet(stream)
    }

    fn greet(mut stream: TcpStream) -> std::io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(PEER_WAIT))?;
        stream.set_write_timeout(Some(PEER_WAIT))?;
        stream.write_all(&MAGIC)?;
        let mut magic = [0; 8];
        stream.read_exact(&mut magic)?;
        if magic != MAGIC { return Err(Error::new(ErrorKind::InvalidData, "the peer is not an esp32sim --uart1-link")); }
        Ok(UartLink { stream })
    }

    /// Give the peer this slice's bytes and wait for its own. `None`: the peer's run ended.
    pub fn exchange(&mut self, sent: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
        match self.swap(sent) {
            Ok(got) => Ok(Some(got)),
            Err(e) if matches!(e.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn swap(&mut self, sent: &[u8]) -> std::io::Result<Vec<u8>> {
        if sent.len() > FRAME_MAX { return Err(Error::new(ErrorKind::InvalidInput, "too many bytes in one slice")); }
        let mut frame = (sent.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(sent);
        self.stream.write_all(&frame)?;
        let mut len = [0; 4];
        self.stream.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len > FRAME_MAX { return Err(Error::new(ErrorKind::InvalidData, "the peer sent a malformed slice")); }
        let mut got = vec![0; len];
        self.stream.read_exact(&mut got)?;
        Ok(got)
    }
}

fn retry<T>(until: Instant, mut attempt: impl FnMut() -> std::io::Result<T>, again: impl Fn(&Error) -> bool) -> std::io::Result<T> {
    loop {
        match attempt() {
            Err(e) if again(&e) => {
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

    #[test]
    fn slices_cross_both_ways_and_a_finished_peer_is_not_an_error() {
        let (near, far) = pair();
        let peer = std::thread::spawn(move || {
            let mut link = UartLink::greet(far).unwrap();
            [link.exchange(b"pong").unwrap(), link.exchange(b"").unwrap()]
        });
        let mut link = UartLink::greet(near).unwrap();
        assert_eq!(link.exchange(b"").unwrap().as_deref(), Some(&b"pong"[..]));
        assert_eq!(link.exchange(b"ping").unwrap().as_deref(), Some(&b""[..]));
        assert_eq!(peer.join().unwrap(), [Some(b"".to_vec()), Some(b"ping".to_vec())]);
        assert_eq!(link.exchange(b"").unwrap(), None);
    }

    #[test]
    fn a_peer_that_is_not_an_emulator_is_refused() {
        let (near, mut far) = pair();
        far.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(UartLink::greet(near).err().unwrap().kind(), ErrorKind::InvalidData);
        let (near, mut far) = pair();
        far.write_all(&MAGIC).unwrap();
        far.write_all(&u32::MAX.to_le_bytes()).unwrap();
        assert_eq!(UartLink::greet(near).unwrap().exchange(b"").unwrap_err().kind(), ErrorKind::InvalidData);
    }
}
