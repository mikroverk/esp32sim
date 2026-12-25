//! What slicing a run costs a host that must answer the guest's events within a latency, as an
//! external test runner does: it sets `max_cycles` to the slice's end and calls `run(u64::MAX)`.
//!
//!   slice_cost ROM_ELF BUILD_DIR APP_NAME MODE WARM_S MEASURE_S [traffic]
//!
//! BUILD_DIR is an ESP-IDF build directory (`bootloader/bootloader.bin`,
//! `partition_table/partition-table.bin`, `APP_NAME.bin`, `APP_NAME.elf`); the app runs with `--ble`
//! (the VHCI controller). The guest boots in 1 ms slices to WARM_S, then runs MEASURE_S more, timed:
//! - `slice<US>`: slices of US µs, what a host without a stop must do to meet a US µs latency;
//! - `event<US>`: slices end at each whole emulated millisecond, and a packet the guest's host
//!   sends asks the run to stop (`Machine::stop_request`); the host then ends the next slice at
//!   the packet's cycle + US µs, where its peer's answer would be due;
//! - `empty<N>`: N calls with nothing to run (`max_cycles` at the current cycle).
//!
//! `traffic`: the virtual peer connects at WARM_S and reads handle 0x002a every 50 ms, so the
//! guest's host sends packets; otherwise the guest only advertises.
//! Prints thread CPU time, the calls, the packets, each core's instructions and a console hash.
use esp_soc::{Soc, SocBus as _, Stop, StopRequest};
use std::time::Instant;

fn read(p: &str) -> Vec<u8> { std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")) }

/// This thread's CPU time in seconds (64-bit macOS and Linux; elsewhere 0, and only wall time
/// means anything).
#[cfg(all(any(target_os = "macos", target_os = "linux"), target_pointer_width = "64"))]
fn cpu_s() -> f64 {
    #[repr(C)] struct Ts { s: i64, ns: i64 }
    unsafe extern "C" { fn clock_gettime(id: i32, t: *mut Ts) -> i32; }
    // CLOCK_THREAD_CPUTIME_ID: 16 on macOS, 3 on Linux
    let id = if cfg!(target_os = "macos") { 16 } else { 3 };
    let mut t = Ts { s: 0, ns: 0 };
    unsafe { clock_gettime(id, &mut t) };
    t.s as f64 + t.ns as f64 * 1e-9
}
#[cfg(not(all(any(target_os = "macos", target_os = "linux"), target_pointer_width = "64")))]
fn cpu_s() -> f64 { 0.0 }

/// The machine's own controller, with the cycle of each packet the guest sends noted and, when
/// `stop` is set, a stop asked for there.
struct Forwarding { inner: Box<dyn esp_soc::ble::HciController>, now: u64, sent: std::rc::Rc<std::cell::RefCell<Vec<u64>>>, stop: Option<StopRequest> }
impl esp_soc::ble::HciController for Forwarding {
    fn send_h4(&mut self, packet: &[u8]) {
        self.sent.borrow_mut().push(self.now);
        if let Some(stop) = &self.stop { stop.request(); }
        self.inner.send_h4(packet);
    }
    fn poll_h4(&mut self) -> Option<Vec<u8>> { self.inner.poll_h4() }
    fn reset(&mut self) { self.inner.reset(); }
    fn advance_to(&mut self, cycles: u64) { self.now = cycles; self.inner.advance_to(cycles); }
    fn next_deadline(&self) -> Option<u64> { self.inner.next_deadline() }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (rom, dir, app, mode) = (&a[1], &a[2], &a[3], a[4].as_str());
    let (warm, measure): (f64, f64) = (a[5].parse().unwrap(), a[6].parse().unwrap());
    let traffic = a.get(7).is_some_and(|t| t == "traffic");
    let hz = esp32::Esp32::CPU_HZ;
    let ms = hz / 1000;
    let mut m = esp32::machine([0x24, 0x0a, 0xc4, 0, 0, 1], 4 << 20);
    m.console.capture = true;
    m.load_rom(&read(rom)).unwrap();
    m.write_flash(0x1000, &read(&format!("{dir}/bootloader/bootloader.bin"))).unwrap();
    m.write_flash(0x8000, &read(&format!("{dir}/partition_table/partition-table.bin"))).unwrap();
    m.write_flash(0x10000, &read(&format!("{dir}/{app}.bin"))).unwrap();
    let elf = read(&format!("{dir}/{app}.elf"));
    m.add_symbols(&elf).unwrap();
    m.bus.enable_ble(&esp_soc::elf::parse(&elf).unwrap()).unwrap();
    let sent = std::rc::Rc::default();
    let event_us = mode.strip_prefix("event").map(|us| us.parse::<u64>().unwrap());
    let stop = event_us.map(|_| m.stop_request());
    let inner = std::mem::replace(&mut m.bus.ble.session.controller, Box::new(esp_soc::ble::Controller::new(esp_soc::ble::Link::default())));
    m.bus.ble.session.controller = Box::new(Forwarding { inner, now: 0, sent: std::rc::Rc::clone(&sent), stop: stop.clone() });
    m.boot_rom();
    let run = |m: &mut esp32::Machine| -> bool {
        match m.run(u64::MAX) { Stop::Halted => false, Stop::Requested => true, s => panic!("stop {s:?} at {}", m.bus.cycles()) }
    };
    let warm_end = (warm * hz as f64) as u64;
    while m.bus.cycles() < warm_end { m.max_cycles = (m.bus.cycles() / ms + 1) * ms; while run(&mut m) {} }
    if let Some(stop) = &stop { stop.clear(); }
    let (insns0, sent0) = (m.cores.iter().map(emu_core::Core::insn_count).collect::<Vec<_>>(), sent.borrow().len());
    let end = ((warm + measure) * hz as f64) as u64;
    let command = |m: &mut esp32::Machine| {
        if !traffic { return; }
        let now = m.bus.cycles();
        if now == warm_end { m.bus.ble_command("connect").unwrap(); }
        else if now > warm_end && (now - warm_end).is_multiple_of(50 * ms) { m.bus.ble_command("read 0x002a").unwrap(); }
    };
    let (w, c) = (Instant::now(), cpu_s());
    let mut calls = 0u64;
    if let Some(n) = mode.strip_prefix("empty") {
        let n: u64 = n.parse().unwrap();
        for _ in 0..n { m.max_cycles = m.bus.cycles(); assert!(!run(&mut m)); }
        calls = n;
    } else if let Some(us) = mode.strip_prefix("slice") {
        let step = hz * us.parse::<u64>().unwrap() / 1_000_000;
        while m.bus.cycles() < end {
            command(&mut m);
            m.max_cycles = (m.bus.cycles() + step).min(end);
            calls += 1;
            assert!(!run(&mut m));
        }
    } else {
        let latency = hz * event_us.unwrap() / 1_000_000;
        // the slice ends at the next whole millisecond, or where the peer's answer to a packet
        // sent in it is due, whichever is first
        let mut due: Option<u64> = None;
        while m.bus.cycles() < end {
            if due.is_some_and(|b| m.bus.cycles() >= b) { due = None; }
            command(&mut m);
            let ms_end = (m.bus.cycles() / ms + 1) * ms;
            m.max_cycles = due.map_or(ms_end, |b| b.min(ms_end)).min(end);
            calls += 1;
            if run(&mut m) {
                let t = *sent.borrow().last().unwrap();
                due = Some(due.map_or(t + latency, |b| b.min(t + latency)));
            }
        }
    }
    let (wall, cpu) = (w.elapsed().as_secs_f64(), cpu_s() - c);
    let insns: Vec<u64> = m.cores.iter().zip(&insns0).map(|(c, i)| emu_core::Core::insn_count(c) - i).collect();
    let hash = m.console.all.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let packets = sent.borrow().len() - sent0;
    println!("mode={mode}{} calls={calls} packets={packets} wall_s={wall:.4} cpu_s={cpu:.4} cpu_per_call_us={:.3} insns={insns:?} console_bytes={} console_fnv={hash:016x}",
        if traffic { "+traffic" } else { "" }, cpu / calls as f64 * 1e6, m.console.all.len());
}
