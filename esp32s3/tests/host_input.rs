//! Host messages are untrusted even when a browser normally sends small inputs.
use esp_soc::{board::BoardModel, picture::Picture, soc::SocBus, web::WebServer, ScriptAction, Stop};
use std::sync::{Arc, Mutex};

struct InputBoard(Arc<Mutex<Vec<Picture>>>);

impl BoardModel for InputBoard {
    fn name(&self) -> &'static str { "input-test" }
    fn encoder(&self) -> Option<(u8, u8)> { Some((1, 2)) }
    fn set_camera_picture(&mut self, picture: Picture) -> Result<(), &'static str> { self.0.lock().unwrap().push(picture); Ok(()) }
}

fn fixture() -> (esp32s3::Machine, WebServer, Arc<Mutex<Vec<Picture>>>) {
    let mut machine = esp32s3::machine([1, 2, 3, 4, 5, 6]);
    let pictures = Arc::new(Mutex::new(Vec::new()));
    machine.bus.board = Box::new(InputBoard(pictures.clone()));
    let web = WebServer::queued();
    machine.web = Some(web.clone());
    (machine, web, pictures)
}

fn camera_message(width: u16, height: u16, rgba: &[u8]) -> Vec<u8> {
    let mut message = vec![3];
    message.extend_from_slice(&width.to_le_bytes());
    message.extend_from_slice(&height.to_le_bytes());
    message.extend_from_slice(rgba);
    message
}

#[test]
fn camera_input_rejects_invalid_sizes_and_preserves_valid_rgb() {
    let (mut machine, web, pictures) = fixture();
    for message in [
        vec![],
        vec![3],
        camera_message(0, 1, &[1, 2, 3, 4]),
        camera_message(1, 0, &[1, 2, 3, 4]),
        camera_message(2, 1, &[1, 2, 3, 4]),
        camera_message(32768, 32768, &[]),
        camera_message(u16::MAX, u16::MAX, &[]),
    ] {
        web.push_incoming_bin(message);
    }
    web.push_incoming_bin(camera_message(2, 1, &[10, 20, 30, 0, 40, 50, 60, 255]));
    assert!(matches!(machine.run(0), Stop::MaxInsns));
    let pictures = pictures.lock().unwrap();
    assert_eq!(pictures.len(), 1);
    assert_eq!((pictures[0].w, pictures[0].h), (2, 1));
    assert_eq!(pictures[0].rgb, [10, 20, 30, 40, 50, 60]);
    assert_eq!(machine.bus.cycles, 0);
    assert!(web.poll_incoming_bin().is_empty());
}

fn microphone_message(port: u8, channels: u8, rate: u32, samples: &[i16]) -> Vec<u8> {
    let mut message = vec![7, port, channels];
    message.extend_from_slice(&rate.to_le_bytes());
    message.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    message
}

/// The next frame a receiver on `port` hears.
fn heard(machine: &mut esp32s3::Machine, port: usize) -> Vec<u8> {
    let mut i2s = esp_periph::i2s::I2s::new(160_000_000);
    std::mem::swap(i2s.rx_input(), machine.bus.i2s_input(port).unwrap());
    // a two-slot 16-bit receiver at 8 kHz, so 20000 cycles are one frame
    i2s.write(0x30, (1 << 26) | (2 << 27) | 25);
    i2s.write(0x28, (24 << 7) | (15 << 13) | (15 << 18) | (15 << 24));
    i2s.write(0x50, (1 << 16) | 3);
    i2s.write(0x20, 4);
    i2s.receive_input(20000, false)
}

#[test]
fn microphone_input_rejects_invalid_messages_and_reaches_the_receiver() {
    let (mut machine, web, _) = fixture();
    let message = microphone_message;
    let voice: Vec<i16> = [321, -45].repeat(960);
    for message in [vec![7], message(9, 2, 16000, &voice), message(0, 0, 16000, &voice), message(0, 3, 16000, &voice), message(0, 2, 0, &voice)] { web.push_incoming_bin(message); }
    web.push_incoming_bin(message(0, 2, 16000, &voice));
    web.push_incoming_bin(message(1, 1, 16000, &voice[..1920]));
    assert!(matches!(machine.run(0), Stop::MaxInsns));
    assert_eq!(heard(&mut machine, 0), [321i16.to_le_bytes(), (-45i16).to_le_bytes()].concat());
    assert_eq!(heard(&mut machine, 1), [321i16.to_le_bytes(); 2].concat(), "mono goes to both lanes");
}

/// 64 pieces of 20 ms arrive while the emulator does not poll: the newest 240 ms are pieces 53 to 64.
#[test]
fn microphone_input_after_a_stall_starts_at_the_newest_240_ms() {
    let (mut machine, web, _) = fixture();
    for piece in 1..=64 { web.push_incoming_bin(microphone_message(0, 1, 16000, &[piece; 320])); }
    assert!(matches!(machine.run(0), Stop::MaxInsns));
    assert_eq!(heard(&mut machine, 0), [53i16.to_le_bytes(); 2].concat());
}

#[test]
fn knob_extreme_deltas_have_bounded_work_and_keep_their_direction() {
    for delta in [i32::MIN, i32::MAX] {
        let (mut machine, web, _) = fixture();
        web.push_incoming(format!(r#"{{"t":"knob","d":{delta}}}"#));
        assert!(matches!(machine.run(0), Stop::MaxInsns));
        assert_eq!(machine.script.events.len(), 64 * 4);
        let first_pin = if delta > 0 { 1 } else { 2 };
        assert!(matches!(machine.script.events[0].1, ScriptAction::Gpio(pin, false) if pin == first_pin));
        assert_eq!(machine.bus.cycles, 0);
        assert!(web.poll_incoming().is_empty());
    }
}

#[test]
fn ordinary_knob_deltas_preserve_edges_spacing_and_queue_order() {
    let (mut machine, web, _) = fixture();
    for delta in [2, 0, -1] {
        web.push_incoming(format!(r#"{{"t":"knob","d":{delta}}}"#));
    }
    assert!(matches!(machine.run(0), Stop::MaxInsns));
    let step = 240_000_000 / 500;
    let expected = [
        (1, 1, false), (2, 2, false), (3, 1, true), (4, 2, true),
        (9, 1, false), (10, 2, false), (11, 1, true), (12, 2, true),
        (17, 2, false), (18, 1, false), (19, 2, true), (20, 1, true),
    ];
    assert_eq!(machine.script.events.len(), expected.len());
    for ((cycle, action), (phase, expected_pin, expected_level)) in machine.script.events.iter().zip(expected) {
        assert_eq!(*cycle, phase * step);
        assert!(matches!(action, ScriptAction::Gpio(pin, level) if *pin == expected_pin && *level == expected_level));
    }
}

/// A knob turned for a long time: the applied detents are dropped as new ones come, so the
/// action list stays bounded, and every detent still reaches the pins in order.
#[test]
fn a_long_knob_turn_keeps_the_action_list_bounded() {
    let (mut machine, web, _) = fixture();
    machine.cores[0].waiting = true;
    machine.cores[0].ps = 0;
    machine.script.log = false;
    esp_soc::SocBus::observe_gpio(&mut machine.bus, true);
    let mut most = 0;
    for i in 1..=2000u64 {
        web.push_incoming(r#"{"t":"knob","d":1}"#.into());
        machine.run_until_cycle(i * 240_000_000 / 10);   // one message per 100 ms, as the page sends them
        most = most.max(machine.script.events.len());
    }
    assert!(most <= esp_soc::Script::COMPACT_AT + 4, "{most} actions held");
    let events = &machine.script.events[machine.script.pos..];
    assert!(events.len() <= 4, "nothing applied is left behind the turn: {} pending", events.len());
    let edges = esp_soc::SocBus::take_gpio_events(&mut machine.bus);
    assert_eq!(edges.len(), 2000 * 4, "every detent's four edges");
    assert!(edges.chunks(4).all(|d| d.iter().map(|&(_, pin, level)| (pin, level)).eq([(1, false), (2, false), (1, true), (2, true)])), "each a detent clockwise");
    assert!(edges.windows(2).all(|w| w[0].0 < w[1].0), "in time order");
}

/// `--inject` adding to a script that has run a long way drops the applied actions too.
#[test]
fn injections_drop_the_applied_actions() {
    let (mut machine, _, _) = fixture();
    let n = esp_soc::Script::COMPACT_AT + 10;
    machine.script.events = (0..n as u64).map(|t| (t, ScriptAction::Gpio(1, true))).collect();
    machine.script.pos = n - 2;
    machine.add_injections(&[(None, "x".into())]);
    assert_eq!(machine.script.pos, 0);
    assert!(matches!(&machine.script.events[..], [(0, ScriptAction::Uart(0, x)), (t1, ScriptAction::Gpio(1, true)), (t2, _)] if x == "x" && *t1 as usize == n - 2 && *t2 as usize == n - 1),
        "{:?}", machine.script.events);
}

#[test]
fn camera_plain_input_channel_needs_no_web_server() {
    let (mut machine, _, pictures) = fixture();
    machine.web = None;
    machine.camera_input = Some(Arc::new(Mutex::new(Some(Picture { w: 1, h: 1, rgb: vec![1, 2, 3] }))));
    machine.run(0);
    assert_eq!(pictures.lock().unwrap()[0].rgb, [1, 2, 3]);
    assert!(machine.camera_input.as_ref().unwrap().lock().unwrap().is_none());
    assert!(machine.web.is_none());
}
