//! The page's bounded GPIO trace (`gpio_trace` on the WebSocket) through an S3 machine and its page.
//!
//! Boards toggle a pin through their edge queues (as a touch controller's interrupt line does),
//! some reporting each edge after its time, and the page presses BOOT and drives pins. The trace
//! places edges in time order, keeps the newest, counts what it dropped, numbers what it sends the
//! page so nothing is sent twice or skipped, survives lost messages, new starts and chip resets,
//! refuses bad starts, and its VCD parses.
use emu_core::Bus;
use esp_soc::board::{BoardEdge, BoardModel, VirtualCycle};
use esp_soc::json::{parse_json, Json};
use esp_soc::observers::gpio_trace::{GpioTrace, DEFAULT_CAPACITY, MAX_CAPACITY};
use esp_soc::web::WebServer;
use esp_soc::{Observer, Wants};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const IRQ: u8 = 11;
const CPU_HZ: u64 = 240_000_000;
const MS: u64 = CPU_HZ / 1000;
/// one edge of the interrupt line every 10 µs
const PERIOD: u64 = CPU_HZ / 100_000;
const LAST: u64 = 360;

/// A board whose `pin` toggles every `period` from `period` on, `count` times, each edge reported
/// `lag` after its time (a board that notices its line only at a later tick); `taken` counts the
/// edges the chip has taken.
struct Toggler { pin: u8, period: u64, count: u64, lag: u64, n: u64, level: bool, edges: Vec<BoardEdge>, taken: Arc<AtomicU64> }
impl Toggler {
    fn new(pin: u8, period: u64, count: u64, lag: u64) -> Self { Toggler { pin, period, count, lag, n: 0, level: true, edges: Vec::new(), taken: Arc::new(AtomicU64::new(0)) } }
    fn due(&self) -> u64 { (self.n + 1) * self.period + self.lag }
}
impl BoardModel for Toggler {
    fn name(&self) -> &'static str { "toggler" }
    fn next_deadline(&self) -> Option<VirtualCycle> { (self.n < self.count).then(|| self.due()) }
    fn advance_to(&mut self, cycle: VirtualCycle) {
        while self.n < self.count && self.due() <= cycle {
            self.n += 1;
            self.level = !self.level;
            self.edges.push(BoardEdge { cycle: self.n * self.period, pin: self.pin, level: self.level });
        }
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { self.taken.fetch_add(self.edges.len() as u64, Ordering::Relaxed); std::mem::take(&mut self.edges) }
}

/// Every GPIO report as observers get it, in arrival order.
struct Tap(Arc<Mutex<Vec<(u64, u8, bool)>>>);
impl Observer<esp32s3::S3> for Tap {
    fn name(&self) -> &'static str { "tap" }
    fn wants(&self) -> Wants { Wants::GPIO }
    fn on_gpio(&mut self, cycle: u64, pin: u8, level: bool) { self.0.lock().unwrap().push((cycle, pin, level)); }
}

fn fixture(board: Toggler) -> (esp32s3::Machine, WebServer, Arc<AtomicU64>) {
    let mut machine = esp32s3::machine([1, 2, 3, 4, 5, 6]);
    let taken = board.taken.clone();
    machine.bus.board = Box::new(board);
    idle(&mut machine);
    machine.script.log = false;
    let web = WebServer::queued();
    machine.web = Some(web.clone());
    (machine, web, taken)
}

/// An idle guest: every edge is the board's or the page's.
fn idle(machine: &mut esp32s3::Machine) { machine.cores[0].waiting = true; machine.cores[0].ps = 0; }

fn texts(web: &WebServer) -> Vec<String> {
    web.take_outbox().into_iter().filter(|(kind, _)| *kind == 1).map(|(_, m)| String::from_utf8(m).unwrap()).collect()
}
fn num(message: &str, key: &str) -> u64 {
    let v = esp_soc::web::json_str(message, key).unwrap_or_else(|| panic!("{key} in {message}"));
    v.parse().unwrap_or_else(|_| panic!("{key}={v}"))
}
fn of_type<'a>(messages: &'a [String], t: &str) -> Vec<&'a String> {
    let tag = format!(r#""t":"{t}""#);
    messages.iter().filter(|m| m.contains(&tag)).collect()
}
/// The `gpio_trace` state a `stat` carries: [gen, on, cap, len, total, dropped, late], or none.
fn stat_trace(stat: &str) -> Option<Vec<u64>> {
    let j = parse_json(stat).unwrap();
    j.get("gpio_trace").map(|a| a.as_arr().unwrap().iter().map(|v| v.as_i64().unwrap() as u64).collect())
}
fn last_stat(messages: &[String]) -> String { of_type(messages, "stat").last().expect("a stat").to_string() }

/// The edges the page was sent for generation `gen`, put in place by their sequence numbers:
/// none may come twice, and none may be missing.
fn page_stream(messages: &[String], gen: u64) -> Vec<(u64, u8, bool)> {
    let mut by_seq = BTreeMap::new();
    for m in of_type(messages, "gpio_trace") {
        let j = parse_json(m).unwrap();
        if j.get("gen").and_then(Json::as_i64) != Some(gen as i64) { continue; }
        let first = j.get("first").and_then(Json::as_i64).unwrap() as u64;
        for (i, e) in j.get("edges").and_then(Json::as_arr).unwrap().iter().enumerate() {
            let e: Vec<i64> = e.as_arr().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
            assert!(by_seq.insert(first + i as u64, (e[0] as u64, e[1] as u8, e[2] != 0)).is_none(), "edge {} sent twice", first + i as u64);
        }
    }
    assert!(by_seq.keys().copied().eq(0..by_seq.len() as u64), "a sequence number was skipped: {:?}", by_seq.keys().collect::<Vec<_>>());
    by_seq.into_values().collect()
}

/// What a trace of `pins` should hold of `reports` (in arrival order): them in time order, arrival
/// order within a cycle, each that changes its pin's level.
fn expected(reports: &[(u64, u8, bool)], pins: &[u8]) -> Vec<(u64, u8, bool)> {
    let mut r: Vec<_> = reports.iter().copied().enumerate().filter(|(_, (_, p, _))| pins.contains(p)).collect();
    r.sort_by_key(|&(i, (cycle, _, _))| (cycle, i));
    let mut level = HashMap::new();
    r.into_iter().map(|(_, e)| e).filter(|&(_, p, l)| level.insert(p, l) != Some(l)).collect()
}
fn ns(cycle: u64) -> u64 { cycle * 1_000_000_000 / CPU_HZ }
fn ps(cycle: u64) -> u64 { (cycle as u128 * 1_000_000_000_000 / CPU_HZ as u128) as u64 }
fn held(trace: &Arc<Mutex<GpioTrace>>) -> Vec<(u64, u8, bool)> { trace.lock().unwrap().edges().map(|e| (e.cycle, e.pin, e.level)).collect() }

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
    let (mut machine, web, taken) = fixture(Toggler::new(IRQ, PERIOD, LAST, 0));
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
    // the line has stopped; run on to the page's push at 20 ms, which places what is 10 ms old
    machine.run_until_cycle(CPU_HZ / 40);
    let trace = machine.gpio_trace().unwrap().clone();
    let t = trace.lock().unwrap();
    let held: Vec<_> = t.edges().copied().collect();
    let recorded = taken.load(Ordering::Relaxed) - before + boot.len() as u64;
    assert!(recorded > 2 * cap);
    assert_eq!((t.total(), t.late()), (recorded, 0), "every interrupt-line edge and each BOOT change, none late");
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
    let last = *of_type(&pushed, "gpio_trace").last().expect("a trace message");
    assert_eq!((num(last, "gen"), num(last, "on"), num(last, "cap"), num(last, "len")), (machine.gpio_trace_generation(), 1, cap, cap));
    assert_eq!((num(last, "total"), num(last, "dropped"), num(last, "late")), (t.total(), t.dropped(), 0));
    let newest = held.last().unwrap();
    assert!(last.contains(&format!("[{},{},{}]]", ns(newest.cycle), newest.pin, newest.level as u8)), "{last}");
    assert_eq!(stat_trace(&last_stat(&pushed)), Some(vec![machine.gpio_trace_generation(), 1, cap, cap, t.total(), t.dropped(), 0]));

    // The VCD: the drop count in its comment, one wire per pin, the held edges in order at 1 ps,
    // and each pin's level before its first held edge where a dropped edge said it.
    let vcd = parse_vcd(&t.to_vcd());
    assert!(vcd.comment.contains(&format!("{cap} edges held of {} recorded, {} dropped", t.total(), t.dropped())), "{}", vcd.comment);
    assert_eq!(vcd.wires.values().cloned().collect::<Vec<_>>(), ["gpio0", "gpio11"]);
    assert_eq!(vcd.changes.len() as u64, cap);
    for ((time, id, value), e) in vcd.changes.iter().zip(&held) {
        assert_eq!(*time, ps(e.cycle));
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
    let saved = *of_type(&pushed, "gpio_trace_vcd").first().expect("the VCD");
    assert_eq!(num(saved, "dropped"), trace.lock().unwrap().dropped());
    let body = esp_soc::web::json_str(saved, "vcd").unwrap();
    assert_eq!(parse_vcd(&body).changes.len() as u64, cap);
    let state = *of_type(&pushed, "gpio_trace").last().expect("the stopped state");
    assert_eq!(num(state, "on"), 0);
}

/// A board that reports each edge 3 ms after its time, and the page driving the same pin and BOOT
/// in between, over several pushes: reports reach the trace out of order, also across pushes and
/// on one pin. The page gets every edge once, numbered in its place, in time order, and the ring
/// holds the same; a repeat is judged in time order.
#[test]
fn edges_reported_late_reach_the_page_once_in_time_order() {
    let (mut machine, web, _) = fixture(Toggler::new(IRQ, MS, 60, 3 * MS));
    let tap = Arc::new(Mutex::new(Vec::new()));
    machine.add_observer(Box::new(Tap(tap.clone())));
    web.push_incoming(format!(r#"{{"t":"gpio_trace","cmd":"start","pins":"0,{IRQ}"}}"#));
    let mut pushed = Vec::new();
    for k in 0..80u64 {
        if k % 7 == 3 { web.push_incoming(format!(r#"{{"t":"btn","pin":0,"v":"{}"}}"#, (k / 7) % 2)); }
        if k % 11 == 5 { web.push_incoming(format!(r#"{{"t":"btn","pin":{IRQ},"v":"{}"}}"#, (k / 11) % 2)); }
        machine.run_until_cycle(k * MS + MS / 3);
        pushed.extend(texts(&web));
    }
    machine.run_until_cycle(100 * MS);   // the push at 100 ms places everything (all before 90 ms)
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"stop"}"#.into());
    machine.run_until_cycle(101 * MS);
    pushed.extend(texts(&web));

    let reports = tap.lock().unwrap().clone();
    let out_of_order = |pin: u8| reports.iter().filter(|r| r.1 == pin).collect::<Vec<_>>().windows(2).any(|w| w[1].0 < w[0].0);
    assert!(out_of_order(IRQ), "the line's own reports arrive out of time order");
    let pushes: Vec<u64> = (1..=5).map(|k| k * 20 * MS).collect();
    assert!(reports.iter().any(|r| r.1 == IRQ && pushes.iter().any(|&p| r.0 < p && r.0 + 3 * MS > p)), "some arrive after a push that passed their time");

    let want = expected(&reports, &[0, IRQ]);
    let trace = machine.gpio_trace().unwrap().clone();
    let t = trace.lock().unwrap();
    assert_eq!((t.total(), t.dropped(), t.late(), t.waiting()), (want.len() as u64, 0, 0, 0));
    drop(t);
    assert_eq!(held(&trace), want, "the ring is the reports in time order, repeats judged in that order");
    let gen = machine.gpio_trace_generation();
    let page = page_stream(&pushed, gen);
    assert_eq!(page, want.iter().map(|&(c, p, l)| (ns(c), p, l)).collect::<Vec<_>>(), "the page got each edge once, in its place");
    assert!(of_type(&pushed, "gpio_trace").len() >= 5, "over several pushes");
}

/// A chip reset sets the outputs low without a report: the firmware driving the LED high again
/// after it is an edge the page gets.
#[test]
fn a_chip_reset_lets_the_next_output_change_through() {
    // GPIO_ENABLE_W1TS_REG (0x0024) and GPIO_OUT_W1TS_REG (0x0008) of DR_REG_GPIO_BASE 0x60004000:
    // IDF v5.5.4 components/soc/esp32s3/register/soc/gpio_reg.h.
    const ENABLE_W1TS: u32 = 0x6000_4024;
    const OUT_W1TS: u32 = 0x6000_4008;
    const LED: u8 = 5;
    let drive_high = |m: &mut esp32s3::Machine| { m.bus.write32(ENABLE_W1TS, 1 << LED).unwrap(); m.bus.write32(OUT_W1TS, 1 << LED).unwrap(); };
    let (mut machine, web, _) = fixture(Toggler::new(IRQ, MS, 0, 0));
    web.push_incoming(format!(r#"{{"t":"gpio_trace","cmd":"start","pins":"{LED}"}}"#));
    machine.run_until_cycle(MS);
    drive_high(&mut machine);
    machine.run_until_cycle(25 * MS);
    let reset_at = machine.bus.cycles;
    machine.reboot();
    idle(&mut machine);
    machine.run_until_cycle(26 * MS);
    drive_high(&mut machine);
    machine.run_until_cycle(45 * MS);   // the push at 40 ms places it
    let edges = held(machine.gpio_trace().unwrap());
    assert_eq!(edges.iter().map(|&(_, p, l)| (p, l)).collect::<Vec<_>>(), [(LED, true), (LED, true)], "high before the reset and high again after it");
    assert!(edges[0].0 < reset_at && reset_at <= edges[1].0, "{edges:?}, reset at {reset_at}");
    let page = page_stream(&texts(&web), machine.gpio_trace_generation());
    assert_eq!(page, edges.iter().map(|&(c, p, l)| (ns(c), p, l)).collect::<Vec<_>>());
}

/// Every `stat` carries the trace's state, so a page that lost the answers to its commands, or a
/// new connection, has it again; every command is answered, a stop as often as it is sent; a new
/// start (from any tab) is a new generation, numbered from 0, that a page tells from the old one.
#[test]
fn the_trace_state_survives_lost_messages_repeated_stops_and_new_starts() {
    let (mut machine, web, _) = fixture(Toggler::new(IRQ, PERIOD, 5000, 0));   // the line toggles until 50 ms
    machine.run_until_cycle(21 * MS);
    let pushed = texts(&web);
    assert_eq!(stat_trace(&last_stat(&pushed)), None, "no trace, no field");
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"vcd"}"#.into());
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"stop"}"#.into());
    machine.run_until_cycle(22 * MS);
    let pushed = texts(&web);
    assert!(of_type(&pushed, "gpio_trace_error")[0].contains("no trace"), "{pushed:?}");
    assert!(of_type(&pushed, "gpio_trace").is_empty() && machine.gpio_trace().is_none());

    web.push_incoming(format!(r#"{{"t":"gpio_trace","cmd":"start","cap":"64","pins":"{IRQ}"}}"#));
    machine.run_until_cycle(41 * MS);
    let first = machine.gpio_trace_generation();
    let pushed = texts(&web);
    assert_eq!(num(of_type(&pushed, "gpio_trace")[0], "gen"), first, "the start is answered at once");
    let state = stat_trace(&last_stat(&pushed)).unwrap();
    assert_eq!(state[..3], [first, 1, 64]);

    web.push_incoming(r#"{"t":"gpio_trace","cmd":"stop"}"#.into());
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"stop"}"#.into());
    machine.run_until_cycle(42 * MS);
    let answers: Vec<u64> = of_type(&texts(&web), "gpio_trace").iter().map(|m| num(m, "on")).collect();
    assert_eq!(answers, [0, 0], "each stop is answered");
    let (total, dropped) = { let t = machine.gpio_trace().unwrap().lock().unwrap(); (t.total(), t.dropped()) };
    assert!(dropped > 0);

    // a page that lost all of that, or a new connection, has the stopped trace from the next stat
    let fresh = WebServer::queued();
    machine.web = Some(fresh.clone());
    machine.run_until_cycle(61 * MS);
    assert_eq!(stat_trace(&last_stat(&texts(&fresh))), Some(vec![first, 0, 64, 64, total, dropped, 0]));

    // another tab starts afresh: a new generation, its edges numbered from 0
    fresh.push_incoming(r#"{"t":"gpio_trace","cmd":"start","cap":"16","pins":"0"}"#.into());
    fresh.push_incoming(r#"{"t":"btn","pin":0,"v":"1"}"#.into());
    machine.run_until_cycle(81 * MS);
    let second = machine.gpio_trace_generation();
    assert!(second > first);
    let pushed = texts(&fresh);
    let page = page_stream(&pushed, second);
    assert_eq!(page.len(), 1, "the press, as edge 0 of the new trace");
    assert_eq!(stat_trace(&last_stat(&pushed)).unwrap()[..5], [second, 1, 16, 1, 1]);
}

/// The page sends what was typed; the emulator refuses what is not a size or not a GPIO of the
/// chip (a list of only bad pins used to trace every pin), and clamps a size in 64 bits, so the
/// 32-bit browser build clamps alike.
#[test]
fn bad_starts_are_refused_and_sizes_clamped() {
    let all: Vec<u8> = Vec::new();
    for (cap, pins, want) in [
        ("99999999999", "11", Ok((MAX_CAPACITY, vec![11]))),
        ("123456789012345678901234567890", "11", Ok((MAX_CAPACITY, vec![11]))),
        ("0", " 0  11 ", Ok((1, vec![0, 11]))),
        ("", "all", Ok((DEFAULT_CAPACITY, all.clone()))),
        ("4096", "", Ok((4096, all.clone()))),
        ("-1", "11", Err("cap")),
        ("12x", "11", Err("cap")),
        ("64", "999", Err("pins")),
        ("64", "11,x", Err("pins")),
        ("64", "-1", Err("pins")),
        ("64", "22", Err("pins")),   // the S3 has no GPIO22-25
    ] {
        let (mut machine, web, _) = fixture(Toggler::new(IRQ, PERIOD, 10, 0));
        web.push_incoming(format!(r#"{{"t":"gpio_trace","cmd":"start","cap":"{cap}","pins":"{pins}"}}"#));
        machine.run_until_cycle(10 * PERIOD);
        let pushed = texts(&web);
        match want {
            Ok((capacity, traced)) => {
                let t = machine.gpio_trace().unwrap_or_else(|| panic!("{cap:?} {pins:?}: {pushed:?}")).lock().unwrap();
                assert_eq!(t.capacity(), capacity, "{cap:?}");
                for p in 0..=48 { assert_eq!(t.traces(p), traced.is_empty() || traced.contains(&p), "{pins:?} pin {p}"); }
            }
            Err(field) => {
                assert!(machine.gpio_trace().is_none() && machine.observers.is_empty(), "{cap:?} {pins:?} started");
                let error = of_type(&pushed, "gpio_trace_error");
                assert!(error.len() == 1 && error[0].contains(field), "{cap:?} {pins:?}: {pushed:?}");
            }
        }
    }
}

/// Saving delivers what the bus has seen first, a press in the same batch of messages included,
/// and includes what still waits to be placed.
#[test]
fn saving_includes_what_the_bus_has_seen_and_what_waits() {
    let (mut machine, web, _) = fixture(Toggler::new(IRQ, MS, 0, 0));
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"start","pins":"0"}"#.into());
    machine.run_until_cycle(25 * MS);
    let pressed_at = machine.bus.cycles;
    web.push_incoming(r#"{"t":"btn","pin":0,"v":"1"}"#.into());
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"vcd"}"#.into());
    machine.run_until_cycle(26 * MS);
    let pushed = texts(&web);
    let saved = *of_type(&pushed, "gpio_trace_vcd").first().expect("the VCD");
    assert_eq!(num(saved, "total"), 1);
    let vcd = parse_vcd(&esp_soc::web::json_str(saved, "vcd").unwrap());
    assert_eq!(vcd.changes, [(ps(pressed_at), "g0".to_string(), '0')]);
    let t = machine.gpio_trace().unwrap().lock().unwrap();
    assert_eq!((t.total(), t.waiting()), (0, 1), "the press still waits to be placed");
}

/// An edge at power-on (cycle 0) goes under the VCD's one `#0`.
#[test]
fn an_edge_at_power_on_gives_a_vcd_that_parses() {
    let mut t = GpioTrace::new(8, &[], CPU_HZ);
    t.record(0, 3, true); t.record(0, 4, false); t.record(1, 3, false);
    let vcd = parse_vcd(&t.to_vcd());
    assert_eq!(vcd.changes, [(0, "g3".into(), '1'), (0, "g4".into(), '0'), (ps(1), "g3".into(), '0')]);
    // and through the machine: a trace started at power-on, BOOT pressed then
    let (mut machine, web, _) = fixture(Toggler::new(IRQ, MS, 0, 0));
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"start","pins":"0"}"#.into());
    web.push_incoming(r#"{"t":"btn","pin":0,"v":"1"}"#.into());
    web.push_incoming(r#"{"t":"gpio_trace","cmd":"vcd"}"#.into());
    machine.run_until_cycle(MS);
    let pushed = texts(&web);
    let vcd = parse_vcd(&esp_soc::web::json_str(of_type(&pushed, "gpio_trace_vcd")[0], "vcd").unwrap());
    assert_eq!(vcd.changes, [(0, "g0".into(), '0')]);
}
