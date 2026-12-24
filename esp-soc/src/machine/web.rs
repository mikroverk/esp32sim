//! Browser input validation and publication of machine state.
use super::*;
use crate::observers::{gpio_trace, GpioTrace};
use crate::web::{frame, json_escape};

/// `[[r,g,b],…]` for the web protocol.
fn leds_json(leds: &[[u8; 3]]) -> String {
    leds.iter().map(|c| format!("[{},{},{}]", c[0], c[1], c[2])).collect::<Vec<_>>().join(",")
}

fn display_message(width: u32, height: u32, pixels: &[u16]) -> Vec<u8> {
    let mut message = Vec::with_capacity(5 + pixels.len() * 2);
    message.extend_from_slice(&[1, width as u8, (width >> 8) as u8, height as u8, (height >> 8) as u8]);
    message.extend(pixels.iter().flat_map(|pixel| pixel.to_le_bytes()));
    message
}

/// A frame for display slot `index` (1 and up): a bare board can show several panels at once and
/// the page draws them side by side. Type 1 stays slot 0 so single-panel boards are unchanged.
fn display_indexed_message(index: usize, width: u32, height: u32, pixels: &[u16]) -> Vec<u8> {
    let mut message = Vec::with_capacity(6 + pixels.len() * 2);
    message.extend_from_slice(&[6, index as u8, width as u8, (width >> 8) as u8, height as u8, (height >> 8) as u8]);
    message.extend(pixels.iter().flat_map(|pixel| pixel.to_le_bytes()));
    message
}

fn camera_message(rgb: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(5 + rgb.len());
    message.extend_from_slice(&[4, 64, 1, 240, 0]); // 320 by 240 preview, little-endian u16
    message.extend_from_slice(rgb);
    message
}

/// The samples to push of a capture that has produced `frames` in all and still holds the last
/// `held`, when `sent` had been produced at the last push. The capture keeps only its recent
/// samples (unless `--wav` asked for all), so what is new is counted in frames, as far as it is
/// still held. A count below `sent` is a stream that started again from zero, all of it new: no
/// chip's does today (the S3, P4 and S31 carry the capture across a chip reset, and the S3 shows
/// whichever of its two streams has produced more), but a chip that rebuilds its I2S without the
/// capture would otherwise stay silent until it passed the old count.
fn audio_new(frames: u64, sent: u64, held: usize) -> usize { frames.checked_sub(sent).unwrap_or(frames).min(held as u64) as usize }

/// A raw ATT event for the page: `{"t":"ble-att","pdu":"HEX"}`, `{"t":"ble-att","event":"disconnected"}`
/// or `{"t":"ble-att","event":"dropped","count":N}`.
fn ble_att_message(event: &crate::ble::peer::AttEvent) -> String {
    use crate::ble::peer::AttEvent;
    match event {
        AttEvent::Pdu(p) => format!("{{\"t\":\"ble-att\",\"pdu\":\"{}\"}}", crate::web::hex_encode(p)),
        AttEvent::Disconnected => "{\"t\":\"ble-att\",\"event\":\"disconnected\"}".into(),
        AttEvent::Dropped(n) => format!("{{\"t\":\"ble-att\",\"event\":\"dropped\",\"count\":{n}}}"),
    }
}

/// `gpio_trace` for the page: the trace's generation and counts, and `edges` (`[ns,pin,level]`,
/// joined), the first numbered `first`.
fn trace_message(t: &GpioTrace, gen: u64, on: bool, first: u64, edges: &str) -> String {
    format!("{{\"t\":\"gpio_trace\",\"gen\":{gen},\"on\":{},\"cap\":{},\"len\":{},\"total\":{},\"dropped\":{},\"late\":{},\"first\":{first},\"edges\":[{edges}]}}",
            on as u8, t.capacity(), t.len(), t.total(), t.dropped(), t.late())
}

/// `stat`'s `display` field: `[on,sleeping,brightness]` (0/1, 0/1, the `0x51` value), or nothing
/// on a board without a display state.
fn display_state_field(state: Option<(bool, bool, u8)>) -> String {
    state.map_or_else(String::new, |(on, sleeping, brightness)| format!(",\"display\":[{},{},{brightness}]", on as u8, sleeping as u8))
}

/// The `board` message a page gets on connect. `display_rotate` (degrees) only with `--display-rotate`,
/// 0 included: the page starts with that turn instead of the board's usual one.
fn board_message(name: &str, chip: &str, rotate: Option<Rotation>) -> String {
    let rotate = rotate.map_or_else(String::new, |r| format!(",\"display_rotate\":{}", r.degrees()));
    format!("{{\"t\":\"board\",\"name\":\"{name}\",\"chip\":\"{chip}\"{rotate}}}")
}

/// Most trace edges one push carries to the page (50 pushes a second); the ring keeps the rest.
const TRACE_LIVE_MAX: u64 = 512;

/// The `cap` of a `gpio_trace` start: none for the default, else a whole number of edges, clamped
/// to 1..=`MAX_CAPACITY` in 64 bits (so alike on the 32-bit browser build); more digits than 64
/// bits hold is the most.
fn trace_capacity(text: Option<&str>) -> Result<usize, String> {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else { return Ok(gpio_trace::DEFAULT_CAPACITY) };
    if !text.bytes().all(|b| b.is_ascii_digit()) { return Err(format!("cap: {} is not a number of edges", text.chars().take(16).collect::<String>())); }
    Ok(text.parse::<u64>().unwrap_or(u64::MAX).clamp(1, gpio_trace::MAX_CAPACITY as u64) as usize)
}

/// The `pins` of a `gpio_trace` start: GPIO numbers separated by commas or spaces, or none (or
/// `all`) for every pin. Anything that is not a GPIO of the chip (`exists`) refuses the start.
fn trace_pins(text: &str, exists: impl Fn(u8) -> bool) -> Result<Vec<u8>, String> {
    if text.trim().eq_ignore_ascii_case("all") { return Ok(Vec::new()); }
    let mut pins = Vec::new();
    for word in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        match word.parse::<u8>() {
            Ok(p) if exists(p) => if !pins.contains(&p) { pins.push(p); },
            _ => return Err(format!("pins: {} is not a GPIO of this chip", word.chars().take(16).collect::<String>())),
        }
    }
    Ok(pins)
}

impl<S: Soc> Machine<S> {
    // ------------------------------------------------------------------ web UI
    /// Send display / audio / ring updates to the browser (called ~50x per emulated second).
    pub(super) fn web_push(&mut self) {
        if self.rt.log {
            let now = std::time::Instant::now();
            let (i0, i1) = (self.cores[0].insn_count(), self.cores.get(1).map_or(0, |c| c.insn_count()));
            if let Some(last) = self.rt.log_last {
                let dt = now.duration_since(last).as_secs_f64() * 1e3;
                if dt > 40.0 {
                    let (p0, p1) = (self.cores[0].pc(), self.cores.get(1).map_or(0, |c| c.pc()));
                    eprintln!("[rt] t={:.2}s window took {:.0} ms: core0 {} insns (pc {:08x} {}), core1 {} insns (pc {:08x} {})", self.seconds(), dt,
                              i0 - self.rt.log_insns.0, p0, self.sym(p0), i1 - self.rt.log_insns.1, p1, self.sym(p1));
                }
            }
            self.rt.log_last = Some(now); self.rt.log_insns = (i0, i1);
        }
        let Some(w) = self.web.clone() else { return };
        self.drain_console();
        // A raw ATT event leaves the peer only once every page has a place for it: a slow or
        // absent page congests the guest as a busy link does, and no event is lost.
        if self.web_ble_att { self.bus.ble_att_deliver(&mut |event| w.send_text_all(&ble_att_message(event))); }
        let board = self.bus.board_ref();
        let ver = board.display_version();
        // Prefer one quiet push interval for pixel streams, but never defer a changed frame
        // twice: continuous drawing must remain visible. This is a UI snapshot, not scanout.
        let changed = ver != self.ws.px_sent;
        let due = changed && (!board.display_quiet_push() || ver == self.ws.px_pending || self.ws.px_deferred);
        self.ws.px_pending = ver;
        self.ws.px_deferred = changed && !due;
        if due {
            if let Some((w_, h_, px, _)) = board.display() {
                self.ws.px_sent = ver;
                w.send_binary(&display_message(w_, h_, &px));
            }
        }
        // A bare board can carry several panels: name each slot once so the page can caption them,
        // then push the extra ones on their own counters. A preset board reports none, so none of
        // this costs it a framebuffer copy.
        let board = self.bus.board_ref();
        let slots = board.extra_displays() + 1;
        if slots > 1 || board.name() == "custom" {
            if self.ws.panels_announced != slots {
                self.ws.panels_announced = slots;
                for i in 0..slots {
                    let geometry = if i == 0 { board.display() } else { board.extra_display(i - 1, u64::MAX) };
                    if let Some((w_, h_, _, _)) = geometry {
                        w.send_text(&format!("{{\"t\":\"panel\",\"idx\":{i},\"label\":\"{}\",\"w\":{w_},\"h\":{h_}}}", json_escape(board.display_label(i))));
                    }
                }
            }
            if self.ws.px_sent_extra.len() != slots - 1 { self.ws.px_sent_extra = vec![u64::MAX; slots - 1]; }
            for (i, sent) in self.ws.px_sent_extra.iter_mut().enumerate() {
                let Some((w_, h_, px, version)) = board.extra_display(i, *sent) else { continue };
                *sent = version;
                w.send_binary(&display_indexed_message(i + 1, w_, h_, &px));
            }
        }
        let board = self.bus.board_ref();
        if self.ws.cam_pushed != self.bus.camera_frames() / 20 || !self.ws.cam_sent {
            if let Some(rgb) = board.camera_preview(320, 240) {
                w.send_binary(&camera_message(&rgb)); self.ws.cam_sent = true;
            }
            self.ws.cam_pushed = self.bus.camera_frames() / 20;
        }
        let ((pcm, rate), frames) = (self.bus.audio(), self.bus.audio_frames());
        let new = audio_new(frames, self.ws.audio_sent, pcm.len());
        if new > 0 {
            let mut b = vec![2u8];
            b.extend_from_slice(&rate.to_le_bytes());
            for s in &pcm[pcm.len() - new..] { b.extend_from_slice(&s.to_le_bytes()); }
            w.send_binary(&b);
        }
        self.ws.audio_sent = frames;
        if let Some(tap) = &self.net_tap {
            let live = tap.lock().unwrap().take_live();
            // nobody to show them to: a page that connects later sees the frames from then on
            if w.needs_hello() && w.clients() == 0 { drop(live); } else { for m in live { w.send_binary(&m); } }
        }
        let board = self.bus.board_ref();
        let grids: Vec<(&'static str, Vec<[u8; 3]>, u64)> =
            board.led_grids().into_iter().map(|(id, leds, updates)| (id, leds.to_vec(), updates)).collect();
        self.ws.grid_updates.resize(grids.len(), u64::MAX);
        for (i, (id, leds, updates)) in grids.iter().enumerate() {
            if self.ws.grid_updates[i] == *updates { continue; }
            self.ws.grid_updates[i] = *updates;
            w.send_text(&format!("{{\"t\":\"grid\",\"id\":\"{}\",\"leds\":[{}]}}", id, leds_json(leds)));
        }
        let board = self.bus.board_ref();
        if let Some((leds, updates)) = board.leds() { if updates != self.ws.ring_updates {
            self.ws.ring_updates = updates;
            w.send_text(&format!("{{\"t\":\"ring\",\"leds\":[{}]}}", leds_json(leds)));
        } }
        self.web_push_gpio_trace(&w);
        let board = self.bus.board_ref();
        // snapshot for late-joining clients: backlog, frame, ring
        if w.needs_hello() {
            let mut hello: Vec<Vec<u8>> = Vec::new();
            hello.push(frame(1, format!("{{\"t\":\"serial\",\"src\":\"uart0\",\"data\":\"{}\"}}", json_escape(&String::from_utf8_lossy(&self.console.uart0))).as_bytes()));
            hello.push(frame(1, format!("{{\"t\":\"serial\",\"src\":\"usb\",\"data\":\"{}\"}}", json_escape(&String::from_utf8_lossy(&self.console.usb))).as_bytes()));
            hello.push(frame(1, board_message(board.name(), S::NAME, self.display_rotate).as_bytes()));
            if self.net_tap.as_ref().is_some_and(|t| t.lock().unwrap().live_enabled()) { hello.push(frame(1, b"{\"t\":\"netmon\",\"linktype\":1}")); }
            if let Some((w_, h_, px, _)) = board.display() { hello.push(frame(2, &display_message(w_, h_, &px))); }
            // several panels on one bare board: caption each slot, then hand over every frame
            let slots = board.extra_displays() + 1;
            if slots > 1 || board.name() == "custom" {
                for i in 0..slots {
                    let geometry = if i == 0 { board.display() } else { board.extra_display(i - 1, u64::MAX) };
                    if let Some((w_, h_, _, _)) = geometry {
                        hello.push(frame(1, format!("{{\"t\":\"panel\",\"idx\":{i},\"label\":\"{}\",\"w\":{w_},\"h\":{h_}}}", json_escape(board.display_label(i))).as_bytes()));
                    }
                }
                for i in 0..slots - 1 {
                    if let Some((w_, h_, px, _)) = board.extra_display(i, u64::MAX) { hello.push(frame(2, &display_indexed_message(i + 1, w_, h_, &px))); }
                }
            }
            if let Some(rgb) = board.camera_preview(320, 240) { hello.push(frame(2, &camera_message(&rgb))); }
            if let Some((leds, _)) = board.leds() { hello.push(frame(1, format!("{{\"t\":\"ring\",\"leds\":[{}]}}", leds_json(leds)).as_bytes())); }
            for (id, leds, _) in board.led_grids() { hello.push(frame(1, format!("{{\"t\":\"grid\",\"id\":\"{}\",\"leds\":[{}]}}", id, leds_json(leds)).as_bytes())); }
            w.set_hello(hello);
        }
        // the trace's state in every `stat`: a page that lost a message, joined late or reconnected
        // has it again within a push, and one whose trace is gone (a new machine) sees no field
        let trace = match self.ws.gpio_trace.as_ref().and_then(|t| t.lock().ok()) {
            Some(t) => format!(",\"gpio_trace\":[{},{},{},{},{},{},{}]", self.ws.trace_gen, self.has_observer("gpio-trace") as u8, t.capacity(), t.len(), t.total(), t.dropped(), t.late()),
            None => String::new(),
        };
        // the panel's display state in every `stat` too, for the page's caption and dimming
        let display = display_state_field(board.display_state());
        w.send_text(&format!("{{\"t\":\"stat\",\"time\":{:.2},\"insns\":{},\"frames\":{},\"behind\":{:.2},\"resyncs\":{},\"speed\":{},\"cam\":{},\"gpio_in\":\"{:x}\"{trace}{display}}}", self.seconds(), self.insns(), board.display_frames(), self.rt.behind, self.rt.resyncs, self.rt.speed.map_or_else(|| "null".to_string(), |s| format!("{:.3}", s)), self.bus.camera_frames(), self.bus.gpio_input()));
    }

    /// The page's GPIO trace, when it has new edges or the page has not had its state: the
    /// generation and counts, and the newest edges placed since the last push (at most
    /// `TRACE_LIVE_MAX`; `first` numbers the first, so the page sees what it missed). While the
    /// trace is on, what has waited `SETTLE_NS` is placed first. Nothing until a trace is started.
    fn web_push_gpio_trace(&mut self, w: &WebServer) {
        let Some(trace) = self.ws.gpio_trace.clone() else { return };
        let on = self.has_observer("gpio-trace");
        if on { self.deliver_events(); }
        let Ok(mut t) = trace.lock() else { return };
        if on { t.settle(self.bus.cycles()); }
        if t.total() == self.ws.trace_sent && self.ws.trace_state { return; }
        let (first, edges) = t.since(self.ws.trace_sent.max(t.total().saturating_sub(TRACE_LIVE_MAX)));
        let edges = edges.map(|e| format!("[{},{},{}]", t.ns(e.cycle), e.pin, e.level as u8)).collect::<Vec<_>>().join(",");
        w.send_text(&trace_message(&t, self.ws.trace_gen, on, first, &edges));
        self.ws.trace_sent = t.total();
        self.ws.trace_state = true;
    }

    /// `gpio_trace` from the page: `cmd` `start` (optional `cap`, `pins` as `"0,11"`), `stop`, or
    /// `vcd`. A start the emulator cannot take, or a `vcd` with no trace, answers
    /// `gpio_trace_error`. Once there is a trace, every command is answered with its state.
    fn web_gpio_trace(&mut self, w: &WebServer, cmd: &str, cap: Option<String>, pins: Option<String>) {
        match cmd {
            "start" => {
                // the chips that describe their pins (`gpio_state`) refuse the numbers they lack
                let described = (0..gpio_trace::PINS as u8).any(|p| self.bus.gpio_state(p).is_some());
                let exists = |p: u8| (p as usize) < gpio_trace::PINS && (!described || self.bus.gpio_state(p).is_some());
                match (trace_capacity(cap.as_deref()), trace_pins(pins.as_deref().unwrap_or_default(), exists)) {
                    (Ok(cap), Ok(pins)) => { self.start_gpio_trace(cap, &pins); }
                    (Err(e), _) | (_, Err(e)) => w.send_text(&format!("{{\"t\":\"gpio_trace_error\",\"error\":\"{}\"}}", json_escape(&e))),
                }
            }
            "stop" => self.stop_gpio_trace(),
            "vcd" => {
                // what the bus has seen up to now, this message's own batch included, and what waits
                if self.has_observer("gpio-trace") { self.deliver_events(); }
                match self.ws.gpio_trace.as_ref().and_then(|t| t.lock().ok()) {
                    Some(t) => {
                        let t = t.settled();
                        w.send_text(&format!("{{\"t\":\"gpio_trace_vcd\",\"gen\":{},\"total\":{},\"dropped\":{},\"late\":{},\"vcd\":\"{}\"}}",
                                             self.ws.trace_gen, t.total(), t.dropped(), t.late(), json_escape(&t.to_vcd())));
                    }
                    None => w.send_text("{\"t\":\"gpio_trace_error\",\"error\":\"no trace to save: start one first\"}"),
                }
            }
            _ => {}
        }
        self.ws.trace_state = false;
        self.web_push_gpio_trace(w);
    }

    pub(super) fn poll_camera_input(&mut self) {
        if let Some(input) = &self.camera_input {
            let picture = input.lock().unwrap().take();
            if let Some(picture) = picture {
                if let Err(error) = self.bus.board().set_camera_picture(picture) { eprintln!("[camera] {error}"); }
            }
        }
    }

    // Host input is accepted at run boundaries without advancing device time. The periodic
    // poll remains necessary for native callers that run continuously rather than in slices.
    pub(super) fn web_poll_input(&mut self) {
        self.poll_camera_input();
        let Some(w) = self.web.clone() else { return };
        use crate::json::{parse_json, Json};
        for b in w.poll_incoming_bin() {
            // type 7: live microphone audio — [7][I2S controller][channels 1|2][rate u32 le][int16le samples], mono to both lanes
            if let [7, port, channels @ (1 | 2), r0, r1, r2, r3, pcm @ ..] = b.as_slice() {
                let word = |at: &[u8]| i16::from_le_bytes([at[0], at[1]]);
                let frames: Vec<[i16; 2]> = pcm.chunks_exact(2 * *channels as usize).map(|f| [word(f), word(&f[f.len() - 2..])]).collect();
                if let Some(input) = self.bus.i2s_input(*port as usize) { let _ = input.stream(&frames, u32::from_le_bytes([*r0, *r1, *r2, *r3])); }
            }
            // type 3: camera picture from the browser — [3][w u16 le][h u16 le][RGBA...]
            if b.len() >= 5 && b[0] == 3 {
                let wd = u16::from_le_bytes([b[1], b[2]]) as u32;
                let ht = u16::from_le_bytes([b[3], b[4]]) as u32;
                if let Some(picture) = crate::picture::Picture::from_rgba(wd, ht, &b[5..]) {
                    if let Err(error) = self.bus.board().set_camera_picture(picture) {
                        w.send_text(&format!("{{\"t\":\"camera-error\",\"message\":\"{error}\"}}"));
                    }
                }
            }
        }
        for m in w.poll_incoming() {
            let Ok(message) = parse_json(&m) else { continue };
            let field = |key| message.get(key).and_then(Json::scalar_text);
            let t = field("t").unwrap_or_default();
            match t.as_str() {
                "btn" => { let pin: u8 = field("pin").and_then(|x| x.parse().ok()).unwrap_or(0); let v = field("v").unwrap_or_default() == "1";
                           self.bus.gpio_set_input(pin, !v); *self.bus.irq_dirty() = true; }
                "knobpress" => { let v = field("v").unwrap_or_default() == "1"; if let Some(sw) = self.bus.board_ref().named_pin("sw") { self.bus.gpio_set_input(sw, !v); *self.bus.irq_dirty() = true; } }
                "knob" => {
                    // Bound each browser message to about one second of encoder motion.
                    let d = field("d").and_then(|x| x.parse::<i32>().ok()).unwrap_or(1).clamp(-64, 64);
                    let Some((clk, dt)) = self.bus.board_ref().encoder() else { continue };
                    let step = S::CPU_HZ / 500;   // 2 ms per phase
                    let mut tc = (self.bus.cycles() + step).max(self.script.knob_next);   // queue detents back to back, never overlapping
                    self.script.compact();
                    for _ in 0..d.unsigned_abs() { for (pn, l) in Self::quadrature(clk, dt, d > 0) { self.script.events.push((tc, ScriptAction::Gpio(pn, l))); tc += step; } tc += step * 4; }
                    self.script.knob_next = tc;
                    // Keep already consumed events before the cursor; pending events at the
                    // current horizon have not necessarily run when input arrives at run entry.
                    self.script.events[self.script.pos..].sort_by_key(|e| e.0);
                }
                // a line with its newline, or `key`: bytes exactly as typed (a terminal on the console)
                "serial" | "key" => {
                    let data = if t == "key" { field("data").unwrap_or_default() } else { format!("{}\n", field("line").unwrap_or_default()) };
                    match field("src").as_deref() {
                        Some("uart0") => self.bus.uart_input(0, data.as_bytes()),
                        Some("uart1") => self.bus.uart_input(1, data.as_bytes()),
                        _ => self.bus.serial_input(data.as_bytes()),
                    }
                }
                // Raw bytes, hex-encoded, for binary protocols (esptool's SLIP over the ROM's UART download mode).
                // `key` carries a JSON string, which cannot hold arbitrary bytes: a byte >= 0x80 would arrive as
                // two UTF-8 bytes. At most 64 KiB per message; malformed hex is ignored.
                "bytes" => {
                    let Some(raw) = crate::web::hex_decode(&field("hex").unwrap_or_default()) else { continue };
                    if raw.len() > 64 << 10 { continue; }
                    match field("src").as_deref() {
                        Some("uart0") => self.bus.uart_input(0, &raw),
                        Some("uart1") => self.bus.uart_input(1, &raw),
                        _ => self.bus.serial_input(&raw),
                    }
                }
                // The boot-mode pins (GPIO_STRAP_REG) the ROM samples at the next reset: what a board's auto-reset
                // circuit sets with DTR/RTS. "v" is a number or 0x-prefixed hex (classic ESP32: 0x13 = SPI flash boot,
                // 0x3 = UART download boot).
                "strap" => {
                    let v = field("v").unwrap_or_default();
                    let n = v.strip_prefix("0x").map(|h| u32::from_str_radix(h, 16).ok()).unwrap_or_else(|| v.parse().ok());
                    if let Some(n) = n { self.bus.set_strap(n); }
                }
                // the page's Restart on a native run: the board's reset button
                "reset" if self.web_restart => { self.button_reset = true; self.bus.request_reset(esp_periph::RST_POWERON); *self.bus.irq_dirty() = true; }
                "keypad" => {
                    let (Some(name), Some(level)) = (field("key"), field("down")) else { continue };
                    let Some(key) = self.bus.board_ref().keypad_key(&name) else { continue };
                    match level.as_str() {
                        "1" => self.bus.keypad_input(key, true),
                        "0" => self.bus.keypad_input(key, false),
                        _ => {}
                    }
                }
                // A virtual peer command, as a script's `ble` line; a valid `att HEX` makes this page the
                // host of the raw ATT session (`ble-att` messages) before it runs, so the guest's answer
                // or its end of the link finds the host. One refused at parsing claims nothing. Each
                // command is answered with its result.
                "ble" => {
                    let command = field("command").unwrap_or_default();
                    if matches!(command.parse(), Ok(crate::ble::peer::Command::Att(_))) {
                        self.bus.ble_att_claim();
                        self.web_ble_att = true;
                    }
                    let result = self.bus.ble_command(&command);
                    w.send_text(&format!("{{\"t\":\"ble-command\",\"ok\":{},\"error\":\"{}\"}}", result.is_ok(), json_escape(result.err().as_deref().unwrap_or(""))));
                }
                "touch" => { let x: u16 = field("x").and_then(|v| v.parse().ok()).unwrap_or(0); let y: u16 = field("y").and_then(|v| v.parse().ok()).unwrap_or(0);
                             let down = field("down").unwrap_or_default() == "1";
                             let id: u8 = match message.get("id") { Some(v) => match v.scalar_text().and_then(|s| s.parse().ok()) { Some(id) => id, None => continue }, None => 0 };
                             self.bus.touch_contact_input(id, x, y, down); }
                // the words of the script's `power`: "battery 3700 40", "usb 1", "key 1"
                "power" => { if let Ok(input) = field("input").unwrap_or_default().parse() { self.bus.power_input(input); } }
                "gpio_trace" => self.web_gpio_trace(&w, &field("cmd").unwrap_or_default(), field("cap"), field("pins")),
                _ => {}
            }
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_att_events_become_ble_att_messages() {
        use crate::ble::peer::AttEvent;
        assert_eq!(ble_att_message(&AttEvent::Pdu(vec![3, 0xf7, 0])), r#"{"t":"ble-att","pdu":"03f700"}"#);
        assert_eq!(ble_att_message(&AttEvent::Disconnected), r#"{"t":"ble-att","event":"disconnected"}"#);
        assert_eq!(ble_att_message(&AttEvent::Dropped(2)), r#"{"t":"ble-att","event":"dropped","count":2}"#);
    }

    /// What the page gets of the audio: what was produced since the last push, as far as the
    /// capture still holds it; a stream that started again from zero, from its start.
    #[test]
    fn audio_push_sends_what_is_new_and_still_held() {
        assert_eq!(audio_new(1000, 1000, 500), 0, "nothing new");
        assert_eq!(audio_new(1300, 1000, 65536), 300);
        assert_eq!(audio_new(300_000, 1000, 65536), 65536, "more than is held: what is held");
        assert_eq!(audio_new(200, 1000, 200), 200, "a restarted stream is sent from its start");
        assert_eq!(audio_new(200, 1000, 150), 150, "as far as it is held");
        assert_eq!(audio_new(0, 1000, 0), 0);
    }

    /// Without `--display-rotate` the message is what it always was; 0 is a rotation like the others.
    #[test]
    fn the_board_message_carries_a_rotation_only_when_one_was_given() {
        assert_eq!(board_message("cyd", "esp32", None), r#"{"t":"board","name":"cyd","chip":"esp32"}"#);
        assert_eq!(board_message("cyd", "esp32", Some(Rotation::R0)), r#"{"t":"board","name":"cyd","chip":"esp32","display_rotate":0}"#);
        assert_eq!(board_message("cyd", "esp32", Some(Rotation::R270)), r#"{"t":"board","name":"cyd","chip":"esp32","display_rotate":270}"#);
    }

    /// The page's decoder reads the slot at byte 1, the geometry at 2 and 4, the pixels at 6:
    /// this test is what keeps those offsets honest.
    #[test]
    fn an_indexed_frame_carries_its_slot_and_geometry() {
        let message = display_indexed_message(1, 128, 64, &[0x1234, 0xabcd]);
        assert_eq!(&message[..6], &[6, 1, 128, 0, 64, 0]);
        assert_eq!(message.len(), 6 + 2 * 2);
        assert_eq!(u16::from_le_bytes([message[6], message[7]]), 0x1234);
    }

    #[test]
    fn the_display_state_field_is_on_sleeping_and_brightness() {
        assert_eq!(display_state_field(Some((true, false, 128))), r#","display":[1,0,128]"#);
        assert_eq!(display_state_field(Some((false, true, 0))), r#","display":[0,1,0]"#);
        assert_eq!(display_state_field(None), "", "a board without one sends no field");
    }

    #[test]
    fn slot_zero_keeps_the_long_standing_message() {
        let message = display_message(128, 64, &[0xffff]);
        assert_eq!(&message[..5], &[1, 128, 0, 64, 0]);
        assert_eq!(message.len(), 5 + 2);
    }
}
