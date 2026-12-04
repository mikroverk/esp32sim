//! The page's bounded GPIO trace (`gpio_trace` on the WebSocket) through an S3 machine and its page.
//!
//! A board toggles a pin through its edge queue (as a touch controller's interrupt line does) and
//! the page presses BOOT (`btn`, GPIO0) until the ring overflows on purpose. The trace keeps the
//! newest edges in time order, counts what it dropped, says so to the page and in the VCD, and the
//! VCD parses.
use esp_soc::board::{BoardEdge, BoardModel, VirtualCycle};
use esp_soc::web::WebServer;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const IRQ: u8 = 11;
const CPU_HZ: u64 = 240_000_000;
/// one edge of the interrupt line every 10 µs
const PERIOD: u64 = CPU_HZ / 100_000;
const LAST: u64 = 360;

/// A board whose interrupt line toggles every `PERIOD` from `PERIOD` on, `LAST` times; `taken`
/// counts the edges the chip has taken.
struct Toggler { next: VirtualCycle, level: bool, edges: Vec<BoardEdge>, taken: Arc<AtomicU64> }
impl BoardModel for Toggler {
    fn name(&self) -> &'static str { "toggler" }
    fn next_deadline(&self) -> Option<VirtualCycle> { (self.next <= LAST * PERIOD).then_some(self.next) }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        while self.next <= cycle.min(LAST * PERIOD) { self.level = !self.level; self.edges.push(BoardEdge { cycle: self.next, pin: IRQ, level: self.level }); self.next += PERIOD; }
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { self.taken.fetch_add(self.edges.len() as u64, Ordering::Relaxed); std::mem::take(&mut self.edges) }
}

fn fixture() -> (esp32s3::Machine, WebServer, Arc<AtomicU64>) {
    let mut machine = esp32s3::machine([1, 2, 3, 4, 5, 6]);
    let taken = Arc::new(AtomicU64::new(0));
    machine.bus.board = Box::new(Toggler { next: PERIOD, level: true, edges: Vec::new(), taken: taken.clone() });
    machine.cores[0].waiting = true;   // an idle guest: every edge is the board's or the page's
    machine.cores[0].ps = 0;
    machine.script.log = false;
    let web = WebServer::queued();
    machine.web = Some(web.clone());
    (machine, web, taken)
}

fn texts(web: &WebServer) -> Vec<String> {
    web.take_outbox().into_iter().filter(|(kind, _)| *kind == 1).map(|(_, m)| String::from_utf8(m).unwrap()).collect()
}
fn num(message: &str, key: &str) -> u64 {
    let v = esp_soc::web::json_str(message, key).unwrap_or_else(|| panic!("{key} in {message}"));
    v.parse().unwrap_or_else(|_| panic!("{key}={v}"))
}

/// A VCD reader for what the trace writes and what tools need of it: header sections closed by
/// `$end`, `$var` declarations, `#time` lines that never go back, and scalar changes of declared
/// ids. Returns the comment, the wires (id -> name), the initial values and the changes.
struct Vcd { comment: String, wires: BTreeMap<String, String>, initial: BTreeMap<String, char>, changes: Vec<(u64, String, char)> }
fn parse_vcd(text: &str) -> Vcd {
    let mut tokens = text.split_whitespace();
    let (mut comment, mut wires, mut initial, mut changes) = (String::new(), BTreeMap::new(), BTreeMap::new(), Vec::new());
    // a header section's words up to its `$end`
    let section = |tokens: &mut std::str::SplitWhitespace| {
        let mut body = Vec::new();
        for t in tokens.by_ref() { if t == "$end" { return body.join(" "); } body.push(t); }
        panic!("unterminated section")
    };
    let mut timescale = String::new();
    let mut defined = false;
    let mut time: Option<u64> = None;
    let mut dumpvars = false;
    while let Some(t) = tokens.next() {
        match t {
            "$comment" => comment = section(&mut tokens),
            "$timescale" => timescale = section(&mut tokens),
            "$scope" | "$upscope" => { section(&mut tokens); }
            "$var" => {
                let body = section(&mut tokens);
                let f: Vec<&str> = body.split(' ').collect();
                assert_eq!((f.len(), f[0], f[1]), (4, "wire", "1"), "$var {body}");
                assert!(wires.insert(f[2].to_string(), f[3].to_string()).is_none(), "id {} declared twice", f[2]);
            }
            "$enddefinitions" => { section(&mut tokens); defined = true; }
            "$dumpvars" => { assert!(defined); dumpvars = true; }
            "$end" => { assert!(dumpvars, "stray $end"); dumpvars = false; }
            _ if t.starts_with('#') => {
                assert!(defined, "time before $enddefinitions");
                let now: u64 = t[1..].parse().expect("time");
                assert!(time.is_none_or(|before| now > before), "time goes back or repeats at {now}");
                time = Some(now);
            }
            _ => {
                let (value, id) = t.split_at(1);
                let value = value.chars().next().unwrap();
                assert!("01xz".contains(value), "value {t}");
                assert!(wires.contains_key(id), "undeclared id in {t}");
                if dumpvars { initial.insert(id.to_string(), value); } else { changes.push((time.expect("change before a time"), id.to_string(), value)); }
            }
        }
    }
    assert_eq!(timescale, "1ps");
    assert!(defined && !dumpvars);
    Vcd { comment, wires, initial, changes }
}

#[test]
fn an_overflowing_trace_keeps_the_newest_edges_in_order_and_counts_the_rest() {
    let (mut machine, web, taken) = fixture();
    // Off by default: no observer, nothing sent, the bus records no edges.
    machine.run_until_cycle(100 * PERIOD);
    assert!(machine.observers.is_empty() && machine.gpio_trace().is_none());
    assert!(texts(&web).iter().all(|m| !m.contains("gpio_trace")));

    let cap = 64u64;
    web.push_incoming(format!(r#"{{"t":"gpio_trace","cmd":"start","cap":{cap},"pins":"0,{IRQ}"}}"#));
    let before = taken.load(Ordering::Relaxed);
    let start = 200 * PERIOD;
    machine.run_until_cycle(start);   // the page's start is taken first, at 100 periods
    assert!(machine.has_observer("gpio-trace"));
    // about 250 interrupt-line edges and 10 BOOT presses and releases: far more than fit
    let mut boot = Vec::new();
    for i in 0..150u64 {
        if i % 15 == 7 {
            let down = boot.len() % 2 == 0;
            web.push_incoming(format!(r#"{{"t":"btn","pin":0,"v":"{}"}}"#, down as u8));
            web.push_incoming(format!(r#"{{"t":"btn","pin":0,"v":"{}"}}"#, down as u8));   // a repeat is no edge
            boot.push(down);
        }
        machine.run_until_cycle(start + (i + 1) * PERIOD + PERIOD / 2);
    }
    // the line has stopped; run on to the page's next push (every 20 ms emulated)
    machine.run_until_cycle(CPU_HZ / 40);
    let trace = machine.gpio_trace().unwrap().clone();
    let t = trace.lock().unwrap();
    let held: Vec<_> = t.edges().copied().collect();
    let recorded = taken.load(Ordering::Relaxed) - before + boot.len() as u64;
    assert!(recorded > 2 * cap);
    assert_eq!(t.total(), recorded, "every interrupt-line edge and each BOOT change");
    assert_eq!(t.dropped(), t.total() - cap);
    assert_eq!(held.len() as u64, cap);
    assert!(held.windows(2).all(|w| w[0].cycle <= w[1].cycle), "time order");
    assert!(held.iter().all(|e| e.pin == 0 || e.pin == IRQ));
    let irq: Vec<_> = held.iter().filter(|e| e.pin == IRQ).collect();
    assert!(irq.windows(2).all(|w| w[1].cycle - w[0].cycle == PERIOD && w[0].level != w[1].level), "the line's edges, one period apart, alternating");
    assert_eq!(held.last().unwrap().cycle, irq.last().unwrap().cycle, "the newest edge is kept");
    let boot_held: Vec<bool> = held.iter().filter(|e| e.pin == 0).map(|e| e.level).collect();
    assert!(boot_held.windows(2).all(|w| w[0] != w[1]), "BOOT alternates: repeats are no edges");
    assert_eq!(boot_held.last(), Some(&!boot.last().unwrap()), "BOOT is active low: pressed reads 0");

    // The page got the counts, and the newest edges in whole ns since power-on.
    let pushed = texts(&web);
    let last = pushed.iter().rev().find(|m| m.contains(r#""t":"gpio_trace""#)).expect("a trace message");
    assert_eq!((num(last, "on"), num(last, "cap"), num(last, "len")), (1, cap, cap));
    assert_eq!((num(last, "total"), num(last, "dropped")), (t.total(), t.dropped()));
    let newest = held.last().unwrap();
    assert!(last.contains(&format!("[{},{},{}]]", newest.cycle * 1_000_000_000 / CPU_HZ, newest.pin, newest.level as u8)), "{last}");

    // The VCD: the drop count in its comment, one wire per pin, the held edges in order at 1 ps,
    // and each pin's level before its first held edge where a dropped edge said it.
    let vcd = parse_vcd(&t.to_vcd());
    assert!(vcd.comment.contains(&format!("{cap} edges held of {} recorded, {} dropped", t.total(), t.dropped())), "{}", vcd.comment);
    assert_eq!(vcd.wires.values().cloned().collect::<Vec<_>>(), ["gpio0", "gpio11"]);
    assert_eq!(vcd.changes.len() as u64, cap);
    for ((time, id, value), e) in vcd.changes.iter().zip(&held) {
        assert_eq!(*time, (e.cycle as u128 * 1_000_000_000_000 / CPU_HZ as u128) as u64);
        assert_eq!((vcd.wires[id].as_str(), *value), (format!("gpio{}", e.pin).as_str(), if e.level { '1' } else { '0' }));
    }
    let first_irq = irq[0];
    assert_eq!(vcd.initial["g11"], if first_irq.level { '0' } else { '1' }, "the dropped edge before it set the line's start");
    drop(t);

    // Stop detaches the observer; the ring stays for saving, and the page can still ask for it.
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"stop"}"#.into());
    machine.run_until_cycle(CPU_HZ / 40 + 10 * PERIOD);
    assert!(machine.observers.is_empty(), "nothing watches the run once stopped");
    assert_eq!(trace.lock().unwrap().total(), recorded, "no edges after stop");
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"vcd"}"#.into());
    machine.run_until_cycle(CPU_HZ / 10);
    let pushed = texts(&web);
    let saved = pushed.iter().find(|m| m.contains(r#""t":"gpio_trace_vcd""#)).expect("the VCD");
    assert_eq!(num(saved, "dropped"), trace.lock().unwrap().dropped());
    let body = esp_soc::web::json_str(saved, "vcd").unwrap();
    assert_eq!(parse_vcd(&body).changes.len() as u64, cap);
    let state = pushed.iter().rev().find(|m| m.contains(r#""t":"gpio_trace""#)).expect("the stopped state");
    assert_eq!(num(state, "on"), 0);
}

#[test]
fn a_bad_start_is_bounded() {
    let (mut machine, web, _) = fixture();
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"start","cap":"99999999999","pins":"999,-1,x,11"}"#.into());
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"nonsense"}"#.into());
    machine.run_until_cycle(10 * PERIOD);
    let t = machine.gpio_trace().unwrap().lock().unwrap();
    assert_eq!(t.capacity(), esp_soc::observers::gpio_trace::MAX_CAPACITY);
    assert!(t.traces(IRQ) && !t.traces(0), "bad pins are ignored, the good one kept");
    assert!(t.total() > 0);
}
