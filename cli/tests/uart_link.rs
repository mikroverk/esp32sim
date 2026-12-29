//! `--uart1-link` on the command line: two emulators whose UART1s are wired to each other, and what ends a linked run.
//! No ROM and no firmware: a C6 app of a few instructions, entered by `--boot app`.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};
#[path = "../../tests/common.rs"]
mod common;
use common::tmp;

const HELLO: &[u8; 8] = b"ESPLINK1";

/// Sends `message` on UART1, then prints on UART0 what UART1 receives.
fn app(name: &str, message: &str) -> String {
    let (a0, a1, a2, a3) = (10, 11, 12, 13);
    let lui = |rd: u32, page: u32| page << 12 | rd << 7 | 0x37;
    let load = |funct3: u32, rd: u32, base: u32, off: u32| off << 20 | base << 15 | funct3 << 12 | rd << 7 | 0x03;
    let store = |src: u32, base: u32| src << 20 | base << 15 | 2 << 12 | 0x23;
    let beqz = |rs: u32, off: i32| { let o = off as u32; (o >> 12 & 1) << 31 | (o >> 5 & 0x3f) << 25 | rs << 15 | (o >> 1 & 15) << 8 | (o >> 11 & 1) << 7 | 0x63 };
    let jump = |off: i32| { let o = off as u32; (o >> 20 & 1) << 31 | (o >> 1 & 0x3ff) << 21 | (o >> 11 & 1) << 20 | (o >> 12 & 0xff) << 12 | 0x6f };
    let code = [
        lui(a0, 0x60000), lui(a1, 0x60001), lui(a2, 0x40800),               // UART0, UART1, this program
        60 << 20 | a2 << 15 | a2 << 7 | 0x13,                                // addi a2, a2, 60: the message
        load(4, a3, a2, 0), beqz(a3, 16), store(a3, a1),                     // send: lbu, until the 0, to UART1's FIFO
        1 << 20 | a2 << 15 | a2 << 7 | 0x13, jump(-16),                      // the next byte
        load(2, a3, a1, 0x1c), 0xff << 20 | a3 << 15 | 7 << 12 | a3 << 7 | 0x13, beqz(a3, -8),   // poll: STATUS rxfifo_cnt
        load(2, a3, a1, 0), store(a3, a0), jump(-20),
    ];
    let mut data: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert_eq!(data.len(), 60);
    data.extend_from_slice(message.as_bytes());
    data.resize((data.len() + 4) & !3, 0);
    let mut image = vec![0xe9, 1, 0, 0];
    image.extend_from_slice(&0x4080_0000u32.to_le_bytes());
    image.resize(24, 0);
    for word in [0x4080_0000, data.len() as u32] { image.extend_from_slice(&word.to_le_bytes()); }
    image.extend_from_slice(&data);
    let path = tmp(name);
    std::fs::write(&path, image).unwrap();
    path.to_str().unwrap().to_string()
}

struct Side { child: Child, stderr: BufReader<ChildStderr>, seen: String }
impl Side {
    fn start(app: &str, link: &str, extra: &[&str]) -> Side {
        let mut child = Command::new(env!("CARGO_BIN_EXE_esp32sim"))
            .args(["--chip", "c6", "--boot", "app", "--app", app, "--flash-mb", "2", "--console", "uart0", "--no-dump", "--uart1-link", link]).args(extra)
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        Side { child, stderr, seen: String::new() }
    }
    /// The address `listen:127.0.0.1:0` bound.
    fn address(&mut self) -> String {
        loop {
            let from = self.seen.len();
            assert!(self.stderr.read_line(&mut self.seen).unwrap() > 0, "it never listened:\n{}", self.seen);
            if let Some(at) = self.seen[from..].strip_prefix("[emu] UART1 link listening on ") { return at.trim_end().to_string(); }
        }
    }
    /// Exit code, guest output, the emulator's messages.
    fn finish(mut self) -> (Option<i32>, String, String) {
        self.stderr.read_to_string(&mut self.seen).unwrap();
        let out = self.child.wait_with_output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap(), self.seen)
    }
}
/// An emulator that listens, and a test's own peer that has greeted it.
fn with_peer(app: &str, extra: &[&str]) -> (Side, TcpStream) {
    let mut side = Side::start(app, "listen:127.0.0.1:0", extra);
    let mut peer = TcpStream::connect(side.address()).unwrap();
    peer.write_all(HELLO).unwrap();
    (side, peer)
}

#[test]
fn what_one_chip_sends_on_uart1_the_other_receives() {
    let (ping, pong) = (app("ping.bin", "ping from the listener\n"), app("pong.bin", "pong from the other side\n"));
    let limit = ["--max-seconds", "0.05"];
    let mut near = Side::start(&ping, "listen:127.0.0.1:0", &limit);
    let far = Side::start(&pong, &format!("connect:{}", near.address()), &limit);
    let (near, far) = (near.finish(), far.finish());
    assert_eq!((near.0, near.1.as_str()), (Some(0), "pong from the other side\n"), "{}", near.2);
    assert_eq!((far.0, far.1.as_str()), (Some(0), "ping from the listener\n"), "{}", far.2);
}

#[test]
fn a_run_whose_peer_ended_goes_on_alone() {
    let (ping, pong) = (app("ping.bin", "ping\n"), app("pong.bin", "pong\n"));
    let mut near = Side::start(&ping, "listen:127.0.0.1:0", &["--max-seconds", "0.1"]);
    let far = Side::start(&pong, &format!("connect:{}", near.address()), &["--max-seconds", "0.02"]);
    let (near, far) = (near.finish(), far.finish());
    assert_eq!((near.0, near.1.as_str(), far.0, far.1.as_str()), (Some(0), "pong\n", Some(0), "ping\n"), "{}\n{}", near.2, far.2);
    assert!(near.2.contains("the peer's run ended at t=0.02"), "{}", near.2);
    assert!(near.2.contains("emulated 0.100s"), "it ran to its own limit: {}", near.2);
}

#[test]
fn the_time_limit_holds_while_waiting_for_the_peer() {
    let app = app("ping.bin", "ping\n");
    let started = Instant::now();
    let nobody = Side::start(&app, "listen:127.0.0.1:0", &["--timeout", "1"]);
    let (hung, peer) = with_peer(&app, &["--timeout", "1"]);
    for (case, side) in [("no peer", nobody), ("a peer that hangs", hung)] {
        let (code, _, stderr) = side.finish();
        assert_eq!(code, Some(124), "{case}: {stderr}");
        assert!(stderr.contains("--timeout: the wall-clock time ran out"), "{case}: {stderr}");
    }
    assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
    drop(peer);
}

#[test]
fn a_broken_link_ends_the_run_with_its_files_written() {
    let app = app("ping.bin", "ping\n");
    let full = [&(1u32 << 20).to_le_bytes()[..], &vec![0; 1 << 20]].concat();
    for (name, sent, want) in [("malformed.bin", u32::MAX.to_le_bytes().to_vec(), "the peer sent a malformed slice"), ("flood.bin", full.repeat(2), "the peer sends faster than UART1's baud")] {
        let flash = tmp(name);
        let (side, mut peer) = with_peer(&app, &["--flash-file", flash.to_str().unwrap(), "--max-seconds", "600"]);
        let _ = peer.write_all(&sent);
        let (code, _, stderr) = side.finish();
        assert_eq!(code, Some(1), "{name}: {stderr}");
        assert!(stderr.contains(want) && stderr.contains("[emu] stop:"), "{name}: {stderr}");
        assert_eq!(std::fs::metadata(&flash).unwrap().len(), 2 << 20, "{name}");
    }
}

/// A signal saves the flash while the run waits for its peer too.
#[cfg(unix)]
#[test]
fn a_signal_while_the_peer_hangs_writes_the_flash_file() {
    let (app, flash) = (app("ping.bin", "ping\n"), tmp("signal.bin"));
    let (side, peer) = with_peer(&app, &["--flash-file", flash.to_str().unwrap(), "--max-seconds", "600"]);
    std::thread::sleep(Duration::from_millis(1200));
    assert!(Command::new("kill").args(["-INT", &side.child.id().to_string()]).status().unwrap().success());
    let (code, _, stderr) = side.finish();
    assert_eq!(code, Some(130), "{stderr}");
    assert_eq!(std::fs::metadata(&flash).unwrap().len(), 2 << 20);
    drop(peer);
}

#[test]
fn options_and_chips_it_does_not_work_with_are_refused() {
    let refused = |args: &[&str], want: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_esp32sim")).args(["--uart1-link", "listen:127.0.0.1:0"]).args(args).output().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.trim_end().ends_with(want), "{args:?}: {stderr}");
    };
    for flag in [&["--uart1-tcp", "127.0.0.1:0"][..], &["--usb-host", "script"], &["--cooja"], &["--coproc", "c6.bin"]] {
        refused(flag, &format!("--uart1-link is not available with {}", flag[0]));
    }
    refused(&["--chip", "s31"], "--uart1-link: --chip s31 has no UART1 that takes input");
}
