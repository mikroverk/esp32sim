//! `--uart-tcp` on a C3: a client that sends far more than the UART holds loses nothing, because the machine takes
//! only the room the UART has left (`SocBus::uart_input_room`) and the rest waits in the socket.
use emu_core::Bus;
use std::io::Write;
use std::net::TcpStream;

fn client_faster_than_the_line_loses_nothing(uart: usize, base: u32) {
    const TOTAL: usize = 256 << 10;
    let mut m = esp32c3::machine([0; 6], 4 << 20);
    let b = esp_soc::uart_tcp::UartTcp::bind("127.0.0.1:0", uart).unwrap();
    let addr = b.local_addr().unwrap();
    m.host.uart_tcp.push(b);
    let sent: Vec<u8> = (0..TOTAL).map(|i| (i * 7 + i / 256) as u8).collect();
    let writer = {
        let sent = sent.clone();
        std::thread::spawn(move || TcpStream::connect(addr).unwrap().write_all(&sent).is_ok())
    };
    // Firmware that reads every byte the moment it lands, and one poll per emulated millisecond.
    let mut got = Vec::with_capacity(TOTAL);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    // A lost byte is final (RXFIFO_OVF): stop there rather than wait for the deadline.
    while got.len() < TOTAL && std::time::Instant::now() < deadline && m.bus.read32(base + 0x4).unwrap() & (1 << 4) == 0 {
        m.poll_uart_tcp();
        m.bus.tick(160_000);
        while m.bus.read32(base + 0x1c).unwrap() & 0x3ff != 0 {
            got.push(m.bus.read32(base).unwrap() as u8);
        }
    }
    m.host.uart_tcp.clear();
    assert!(writer.join().unwrap(), "the client sent everything");
    assert_eq!(got.len(), TOTAL);
    assert!(got == sent, "every byte, in order");
    assert_eq!(m.bus.read32(base + 0x4).unwrap() & (1 << 4), 0, "no RXFIFO_OVF");
}

#[test]
fn uart_tcp_client_faster_than_the_line_loses_nothing() { client_faster_than_the_line_loses_nothing(0, 0x6000_0000); }

/// `--uart1-tcp`: the room asked is UART1's, not UART0's.
#[test]
fn uart1_tcp_client_faster_than_the_line_loses_nothing() { client_faster_than_the_line_loses_nothing(1, 0x6001_0000); }
