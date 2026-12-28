//! The machine without a ROM: the scheduler's idle skipping, a second core released from reset,
//! what a chip reset keeps, action-script parsing against the board, console capture. Programs
//! are two instructions long; the goldens cover real firmware.
use emu_core::{Bus, Core};
use esp32s3::board::{make_board, NoBoard};
use esp_soc::{ScriptAction, Stop};

const IRAM: u32 = 0x4037_0000;
const RESET: u32 = 0x4000_0400;
const WAITI_LOOP: [u8; 6] = [0x00, 0x70, 0x00, 0x06, 0xff, 0xff];   // waiti 0 ; j .
const SPIN: [u8; 3] = [0x06, 0xff, 0xff];                             // j .   (objdump: ffff06)

fn machine() -> esp32s3::Machine { let mut m = esp32s3::machine([1, 2, 3, 4, 5, 6]); m.console.capture = true; m }
/// q256: for tests written in 64-instruction rounds, whatever the target's default quantum.
fn machine64() -> esp32s3::Machine { let mut m = machine(); m.quantum = 64; m }
fn park(m: &mut esp32s3::Machine, core: usize, at: u32, prog: &[u8]) { esp_soc::SocBus::load_bytes(&mut m.bus, at, prog).unwrap(); m.cores[core].pc = at; m.cores[core].ps = 0; }

#[test]
fn peripheral_block_names_cover_aes_neighbors() {
    use esp32s3::periph::Peripherals;
    assert_eq!(Peripherals::block_name_pub(0x39), "USB_WRAP");
    assert_eq!(Peripherals::block_name_pub(0x3a), "AES");
    assert_eq!(Peripherals::block_name_pub(0x3b), "SHA");
}

/// A core in `waiti` with nothing pending costs no instructions: a millisecond of emulated time
/// passes in a few hundred scheduling steps.
#[test]
fn idle_cores_skip_time() {
    let mut m = machine();
    park(&mut m, 0, IRAM, &WAITI_LOOP);
    m.max_cycles = 240_000;                                   // 1 ms
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    assert!(m.bus.cycles >= 240_000);
    assert!(m.insns() < 1000, "{} instructions for 1 ms of sleep", m.insns());
    assert!(m.cores[0].waiting());
}

#[test]
fn idle_stops_at_requested_cycle_and_instruction_limits() {
    for (max_cycles, max_insns, expected, halted) in [(1, u64::MAX, 1, true), (1000, 3, 3, false)] {
        let mut m = machine();
        m.cores[0].waiting = true;
        m.cores[0].ps = 0;
        m.max_cycles = max_cycles;
        let stop = m.run(max_insns);
        assert_eq!(matches!(stop, Stop::Halted), halted);
        assert_eq!(m.bus.cycles, expected);
    }
}

#[test]
fn idle_scripts_fire_at_their_deadlines_in_both_entry_paths() {
    for until in [false, true] {
        let mut m = machine();
        m.cores[0].waiting = true;
        m.cores[0].ps = 0;
        m.script.events = vec![(5, ScriptAction::Serial("A".into())), (7, ScriptAction::Stop)];
        if until {
            assert!(matches!(m.run_until_cycle(100), esp_soc::RunUntil::Stop(Stop::Halted)));
        } else {
            assert!(matches!(m.run(u64::MAX), Stop::Halted));
        }
        assert_eq!(m.bus.cycles, 7);
        assert_eq!(m.script.pos, 2);
        assert_eq!(m.bus.periph.usb.rx.iter().copied().collect::<Vec<_>>(), b"A");
    }
}

#[test]
fn idle_cut_includes_each_enabled_cores_timer() {
    use esp_soc::observe::{Ctx, Observer, Wants};
    use std::sync::{Arc, Mutex};
    struct Rounds(Arc<Mutex<Vec<u64>>>);
    impl Observer<esp32s3::S3> for Rounds {
        fn name(&self) -> &'static str { "round-cuts" }
        fn wants(&self) -> Wants { Wants::ROUND }
        fn on_round(&mut self, cx: &Ctx) { self.0.lock().unwrap().push(cx.cycles); }
    }
    for (core, until) in [(0, false), (1, false), (0, true)] {
        let mut m = machine();
        if core == 1 {
            park(&mut m, 0, IRAM, &SPIN);
            esp_soc::SocBus::load_bytes(&mut m.bus, RESET, &SPIN).unwrap();
            m.bus.write32(0x600c_0000, 0b010).unwrap();
            m.run(64); // release and initialize core 1 before arming its timer
        }
        for c in &mut m.cores { c.waiting = true; c.ps = 0; }
        let now = m.bus.cycles;
        m.cores[core].intenable = 1 << xtensa_lx7::state::TIMER_INTERRUPT[0];
        let at = m.cores[core].ccount.wrapping_add(3);
        m.cores[core].write_sr(xtensa_lx7::state::sr::CCOMPARE0, at);
        let rounds = Arc::new(Mutex::new(Vec::new()));
        m.add_observer(Box::new(Rounds(rounds.clone())));
        m.max_cycles = now + 9;
        if until { m.run_until_cycle(now + 9); } else { m.run(u64::MAX); }
        let cuts = rounds.lock().unwrap();
        assert!(cuts.contains(&(now + 3)), "core {core}, until={until}, cuts={cuts:?}");
    }
}

#[test]
fn mixed_idle_rounds_end_at_the_sleeping_cores_timer() {
    for vq in [1, 8] {
        for sleeping in [0, 1] {
            for wake in [3, 67, 131] {
                let mut m = machine();
                m.vq_max = vq;
                for core in &mut m.cores { core.set_jit(false); }
                park(&mut m, 0, IRAM, &SPIN);
                esp_soc::SocBus::load_bytes(&mut m.bus, RESET, &SPIN).unwrap();
                m.bus.write32(0x600c_0000, 0b010).unwrap();
                m.run(64);
                m.cores[sleeping].waiting = true;
                m.cores[sleeping].ps = 0;
                m.cores[sleeping].intenable = 1 << xtensa_lx7::state::TIMER_INTERRUPT[0];
                let before: Vec<_> = m.cores.iter().map(|c| c.ccount).collect();
                m.cores[sleeping].write_sr(xtensa_lx7::state::sr::CCOMPARE0, before[sleeping].wrapping_add(wake));
                let now = m.bus.cycles;
                m.max_cycles = now + u64::from(wake);
                assert!(matches!(m.run(u64::MAX), Stop::Halted));
                assert_eq!(m.bus.cycles, now + u64::from(wake), "vq={vq}, sleeping={sleeping}");
                for (core, before) in m.cores.iter().zip(before) {
                    assert_eq!(core.ccount.wrapping_sub(before), wake, "both core clocks stay at the device horizon");
                }
                assert!(m.cores[sleeping].irq_pending());
                if std::env::var_os("ESP32SIM_VQ_NATIVE").is_some() && vq > 1 && wake == 131 {
                    assert!(m.vq_stats[0] > 0, "exercise the deferred multi-quantum path");
                }
            }
        }
    }
}

#[test]
fn software_reset_stops_before_the_siblings_store_and_charges_only_executed_time() {
    use esp_soc::observers::PcHist;
    const STORE: [u8; 3] = [0x22, 0x63, 0x00]; // s32i a2,a3,0
    const SRAM: u32 = 0x3fc9_0000;
    for (mode, cpi) in [(0, 1), (1, 1), (2, 1), (2, 3), (3, 1), (3, 3)] {
        let mut m = machine();
        m.vq_max = 1;
        if mode == 1 { m.add_observer(Box::new(PcHist::new(1))); }
        if mode >= 2 { m.set_approximate_jit_timing(cpi, 64).unwrap(); }
        if mode == 3 { m.set_approximate_jit_frontiers(true).unwrap(); }
        park(&mut m, 0, IRAM, &SPIN);
        esp_soc::SocBus::load_bytes(&mut m.bus, RESET, &SPIN).unwrap();
        m.bus.write32(0x600c_0000, 0b010).unwrap();
        m.max_cycles = 64 * u64::from(cpi);
        m.run(u64::MAX);
        m.max_cycles = u64::MAX;
        park(&mut m, 0, IRAM + 16, &STORE);
        park(&mut m, 1, IRAM + 32, &STORE);
        m.cores[0].set_ar(2, 1 << 31);
        m.cores[0].set_ar(3, 0x6000_8000); // RTC_CNTL_OPTIONS0.SW_SYS_RST
        m.cores[1].set_ar(2, 0xdead_beef);
        m.cores[1].set_ar(3, SRAM);
        let before = (m.bus.cycles, m.cores[1].insn_count(), m.run_steps(), m.cores[0].ccount);
        assert!(matches!(m.run(128), Stop::SwReset), "mode={mode}");
        assert_eq!(m.bus.read32(SRAM).unwrap(), 0, "core 1 must not store after core 0 resets, mode={mode}");
        assert_eq!((m.bus.cycles, m.cores[1].insn_count()), (before.0 + u64::from(cpi), before.1), "only the reset instruction's time, mode={mode}");
        assert_eq!(m.cores[0].ccount - before.3, cpi);
        assert_eq!(m.run_steps() - before.2, 1);
        m.reboot();
        assert_eq!(m.run_steps(), before.2 + 1, "run budget survives chip reset");
    }
}

#[test]
fn precise_trap_observer_reports_fault_after_resumed_hardware_loop() {
    use esp_soc::observe::{Ctx, Observer, Wants};
    use std::sync::{Arc, Mutex};
    struct Traps {
        traps: Arc<Mutex<Vec<(u32, emu_core::Trap)>>>,
        fragments: Arc<Mutex<Vec<(u32, u32)>>>,
        combined: bool,
    }
    impl Observer<esp32s3::S3> for Traps {
        fn name(&self) -> &'static str { "precise-traps" }
        fn wants(&self) -> Wants { if self.combined { Wants::TRAP_PC | Wants::BLOCK } else { Wants::TRAP_PC } }
        fn on_trap(&mut self, _: &Ctx, _: usize, _: &xtensa_lx7::Cpu, pc: u32, trap: &emu_core::Trap) {
            self.traps.lock().unwrap().push((pc, *trap));
        }
        fn on_block(&mut self, _: &Ctx, _: usize, pc: u32, used: u32) { self.fragments.lock().unwrap().push((pc, used)); }
    }
    for (until, combined) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut m = machine();
        // Independently assembled: addi.n a3,a3,-1 ; quou a2,a4,a3.
        park(&mut m, 0, IRAM, &[0x0b, 0x33, 0x30, 0x24, 0xc2]);
        m.cores[0].pc = IRAM + 2;
        m.cores[0].lbeg = IRAM;
        m.cores[0].lend = IRAM + 5;
        m.cores[0].lcount = 3;
        m.cores[0].set_ar(3, 2);
        m.cores[0].set_ar(4, 12);
        m.dbg.stop_after_exceptions = 1;
        let traps = Arc::new(Mutex::new(Vec::new()));
        let fragments = Arc::new(Mutex::new(Vec::new()));
        m.add_observer(Box::new(Traps { traps: traps.clone(), fragments: fragments.clone(), combined }));
        if until {
            assert!(matches!(m.run_until_cycle(64), esp_soc::RunUntil::Stop(Stop::Exceptions(1))));
        } else { assert!(matches!(m.run(64), Stop::Exceptions(1))); }
        assert_eq!(*traps.lock().unwrap(), [(IRAM + 2, emu_core::Trap::Exception(6))]);
        assert_eq!(m.cores[0].get_ar(3), 0);
        if combined {
            assert_eq!(*fragments.lock().unwrap(), [(IRAM + 2, 1), (IRAM, 1), (IRAM + 2, 1), (IRAM, 1), (IRAM + 2, 1)]);
        } else { assert!(fragments.lock().unwrap().is_empty()); }
    }
}

#[test]
fn ordinary_trap_observers_keep_block_execution_and_post_trap_state() {
    use esp_soc::observe::{Ctx, Observer, Wants};
    use std::sync::{Arc, Mutex};
    struct Traps { seen: Arc<Mutex<Vec<(u32, u32)>>>, combined: bool }
    impl Observer<esp32s3::S3> for Traps {
        fn name(&self) -> &'static str { "ordinary-traps" }
        fn wants(&self) -> Wants { if self.combined { Wants::TRAP | Wants::BLOCK } else { Wants::TRAP } }
        fn on_trap(&mut self, _: &Ctx, _: usize, cpu: &xtensa_lx7::Cpu, pc: u32, _: &emu_core::Trap) {
            self.seen.lock().unwrap().push((pc, cpu.epc[1]));
        }
    }
    for until in [false, true] {
        for combined in [false, true] {
            let mut m = machine();
            // Three addi.n a3,a3,-1 instructions, then quou a2,a4,a3 traps.
            park(&mut m, 0, IRAM, &[0x0b, 0x33, 0x0b, 0x33, 0x0b, 0x33, 0x30, 0x24, 0xc2]);
            m.cores[0].set_ar(3, 3);
            m.cores[0].set_ar(4, 12);
            m.dbg.stop_after_exceptions = 1;
            let seen = Arc::new(Mutex::new(Vec::new()));
            m.add_observer(Box::new(Traps { seen: seen.clone(), combined }));
            if until { m.run_until_cycle(64); } else { m.run(64); }
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].1, IRAM + 6);
            assert!((IRAM..IRAM + 6).contains(&seen[0].0), "trap follows earlier instructions in the same run: {seen:?}");
            assert_eq!(m.cores[0].blocks.observed, combined, "ordinary TRAP alone permits retained loops");
        }
    }
}

#[test]
fn quiet_display_publication_remains_live_during_continuous_changes() {
    use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
    struct Display(Arc<AtomicU64>);
    impl esp_soc::board::BoardModel for Display {
        fn name(&self) -> &'static str { "continuous-display" }
        fn display_version(&self) -> u64 { self.0.load(Ordering::Relaxed) }
        fn display_quiet_push(&self) -> bool { true }
        fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> {
            let version = self.display_version();
            Some((1, 1, vec![version as u16], version))
        }
    }
    const PUSH: u64 = 240_000_000 / 50;   // one page-push interval at the default display_push_hz
    let mut m = machine();
    let version = Arc::new(AtomicU64::new(0));
    m.bus.board = Box::new(Display(version.clone()));
    m.cores[0].waiting = true;
    m.cores[0].ps = 0;
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    for push in 1..=6 {
        version.store(push, Ordering::Relaxed);
        m.run_until_cycle(push * PUSH);
        let frames: Vec<_> = web.take_outbox().into_iter().filter(|(kind, data)| *kind == 2 && data[0] == 1).collect();
        if push % 2 == 0 {
            assert_eq!(frames, [(2, vec![1, 1, 0, 1, 0, push as u8, 0])]);
        } else { assert!(frames.is_empty()); }
    }
    version.store(7, Ordering::Relaxed);
    m.run_until_cycle(7 * PUSH);
    web.take_outbox();
    m.run_until_cycle(8 * PUSH); // a quiet interval publishes the pending version
    assert!(web.take_outbox().iter().any(|(kind, data)| *kind == 2 && data == &[1, 1, 0, 1, 0, 7, 0]));
}

/// DISPOFF draws nothing, yet the glass goes black. The panel's change counter moves with it, so
/// the page gets the black frame at the next push instead of keeping the last picture, and gets
/// frame memory back on DISPON.
#[test]
fn the_page_gets_the_glass_after_display_off_and_on_without_a_drawing() {
    const PUSH: u64 = 240_000_000 / 50;
    let mut m = machine();
    m.bus.board = Box::new(esp32s3::board::WaveshareAmoled175::new());
    m.cores[0].waiting = true;
    m.cores[0].ps = 0;
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    /// The QSPI transfers the firmware makes, the first pixel of each frame the page gets at the
    /// next push, and why.
    type Step = (&'static [&'static [u8]], &'static [u16], &'static str);
    let steps: [Step; 4] = [
        (&[&[0x02, 0, 0x11, 0], &[0x02, 0, 0x29, 0], &[0x02, 0, 0x2a, 0, 0, 6, 0, 6], &[0x02, 0, 0x2b, 0, 0, 0, 0, 0],
           &[0x02, 0, 0x2c, 0, 0x12, 0x34]], &[0x1234], "a drawing on a panel that is on and awake"),
        (&[&[0x02, 0, 0x51, 0, 0x80]], &[], "brightness is not drawn"),
        (&[&[0x02, 0, 0x28, 0]], &[0], "display off: black, with nothing drawn"),
        (&[&[0x02, 0, 0x29, 0]], &[0x1234], "display on: frame memory again"),
    ];
    for (i, (transfers, firsts, why)) in steps.into_iter().enumerate() {
        for tx in transfers { m.bus.board.spi_transfer(2, tx, 0); }
        m.run_until_cycle((i as u64 + 1) * PUSH);
        let out = web.take_outbox();
        let sent: Vec<u16> = out.iter().filter(|(kind, data)| *kind == 2 && data[0] == 1).map(|(_, data)| u16::from_le_bytes([data[5], data[6]])).collect();
        assert_eq!(sent, firsts, "{why}");
    }
}

/// Without `--wav` the capture keeps only its recent samples, so hours of audio cost no memory, and
/// the page still gets every sample once, in order; with it (`keep_audio`) every sample stays.
#[test]
fn captured_audio_stays_bounded_and_the_page_gets_every_sample() {
    use esp_periph::i2s::PCM_TAIL;
    const PUSH: u64 = 240_000_000 / 50;
    for keep in [false, true] {
        let mut m = machine();
        if keep { esp_soc::SocBus::keep_audio(&mut m.bus); }
        m.cores[0].waiting = true;
        m.cores[0].ps = 0;
        let web = esp_soc::web::WebServer::queued();
        m.web = Some(web.clone());
        let (mut made, mut heard) = (0i16, Vec::new());
        for push in 1..=100 {
            let burst: Vec<i16> = (0..3000).map(|_| { made = made.wrapping_add(1); made }).collect();
            m.bus.periph.i2s0.capture(&burst);
            m.run_until_cycle(push * PUSH);
            for (_, data) in web.take_outbox().into_iter().filter(|(kind, data)| *kind == 2 && data[0] == 2) {
                assert_eq!(&data[1..5], &44_100u32.to_le_bytes());
                heard.extend(data[5..].as_chunks::<2>().0.iter().map(|&s| i16::from_le_bytes(s)));
            }
            let i2s = &m.bus.periph.i2s0;
            if !keep { assert!(i2s.pcm.len() <= 2 * PCM_TAIL && i2s.pcm.capacity() <= 4 * PCM_TAIL, "{} samples kept, capacity {}", i2s.pcm.len(), i2s.pcm.capacity()); }
        }
        assert_eq!(m.bus.periph.i2s0.frames_out, 300_000);
        assert_eq!(heard.len(), 300_000, "every sample reaches the page once");
        assert!(heard.iter().enumerate().all(|(i, &s)| s == (i as i16).wrapping_add(1)), "in order");
        let pcm = &m.bus.periph.i2s0.pcm;
        assert!(if keep { pcm.len() == 300_000 } else { pcm.len() >= PCM_TAIL }, "{} samples kept", pcm.len());
        assert_eq!(pcm[..], heard[heard.len() - pcm.len()..], "the most recent samples, for --wav all of them");
    }
}

#[test]
fn queued_display_output_does_not_build_an_unused_socket_snapshot() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct Display(Arc<AtomicUsize>);
    impl esp_soc::board::BoardModel for Display {
        fn name(&self) -> &'static str { "counted-display" }
        fn display_version(&self) -> u64 { 1 }
        fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some((1, 1, vec![0x1234], 1))
        }
    }
    let mut m = machine();
    let calls = Arc::new(AtomicUsize::new(0));
    m.bus.board = Box::new(Display(calls.clone()));
    m.cores[0].waiting = true;
    m.cores[0].ps = 0;
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    m.run_until_cycle(4_800_000);
    assert_eq!(calls.load(Ordering::Relaxed), 1, "only the live frame needs serialization");
    assert!(web.take_outbox().iter().any(|(kind, data)| *kind == 2 && data == &[1, 1, 0, 1, 0, 0x34, 0x12]));
    m.run_until_cycle(9_600_000);
    assert_eq!(calls.load(Ordering::Relaxed), 1, "unchanged queued display needs no snapshot");
}

/// A panel of any size, each pixel its own number, that records the touches it gets: contact, x, y, down.
type Touches = std::sync::Arc<std::sync::Mutex<Vec<(u8, u16, u16, bool)>>>;
#[derive(Clone, Default)]
struct TouchPanel { size: std::sync::Arc<std::sync::Mutex<(u32, u32)>>, touches: Touches }
impl TouchPanel {
    fn new(width: u32, height: u32) -> Self { let p = Self::default(); *p.size.lock().unwrap() = (width, height); p }
    fn frame(&self) -> (u32, u32, Vec<u16>) { let (w, h) = *self.size.lock().unwrap(); (w, h, (1..=(w * h) as u16).collect()) }
    fn take(&self) -> Vec<(u8, u16, u16, bool)> { std::mem::take(&mut *self.touches.lock().unwrap()) }
}
impl esp_soc::board::BoardModel for TouchPanel {
    fn name(&self) -> &'static str { "touch-panel" }
    fn display_version(&self) -> u64 { 1 }
    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)> { let (w, h, px) = self.frame(); Some((w, h, px, 1)) }
    fn gram(&self) -> Option<(Vec<u16>, usize, usize)> { let (w, h, px) = self.frame(); Some((px, w as usize, h as usize)) }
    fn touch(&mut self, x: u16, y: u16, down: bool) { self.touches.lock().unwrap().push((0, x, y, down)); }
    fn touch_contact(&mut self, _cycle: esp_soc::board::VirtualCycle, id: u8, x: u16, y: u16, down: bool) { self.touches.lock().unwrap().push((id, x, y, down)); }
}
/// The machine around a `TouchPanel`, idle, with the panel mounted as `--display-rotate` says.
fn panel_machine(panel: &TouchPanel, rotate: Option<&str>) -> esp32s3::Machine {
    let mut m = machine();
    m.bus.board = Box::new(panel.clone());
    m.cores[0].waiting = true;
    m.cores[0].ps = 0;
    m.display_rotate = rotate.map(|r| r.parse().unwrap());
    m
}
/// What a capture writes: `write` with a file of this test's own.
fn capture(name: &str, write: impl Fn(&str) -> std::io::Result<()>) -> Vec<u8> {
    let path = std::env::temp_dir().join(format!("esp32sim-{}-{name}.png", std::process::id()));
    write(path.to_str().unwrap()).unwrap();
    let png = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    png
}

/// `--display-rotate`: a script touches what `--tft-png` shows. Every point of the view reaches the
/// panel at the pixel the picture has there, whichever contact it is; without the option, and at 0,
/// both are the panel's own.
#[test]
fn a_script_touches_the_pixel_the_turned_picture_shows() {
    for (rotate, view) in [
        (None, [[1, 2, 3], [4, 5, 6]].concat()),
        (Some("0"), [[1, 2, 3], [4, 5, 6]].concat()),
        (Some("90"), [[4, 1], [5, 2], [6, 3]].concat()),
        (Some("180"), [[6, 5, 4], [3, 2, 1]].concat()),
        (Some("270"), [[3, 6], [2, 5], [1, 4]].concat()),
    ] {
        let panel = TouchPanel::new(3, 2);
        let mut m = panel_machine(&panel, rotate);
        let (w, h) = if matches!(rotate, Some("90" | "270")) { (2, 3) } else { (3, 2) };
        let saved = capture("view", |path| m.write_tft_png(path, 3).map(drop));
        assert_eq!(saved, capture("want", |path| esp_soc::png::write_png_rgb565(path, &view, w, h, 3)), "{rotate:?}");
        assert_eq!(capture("gram", |path| m.write_gram_png(path)), capture("raw", |path| esp_soc::png::write_png_rgb565(path, &panel.frame().2, 3, 2, 2)), "{rotate:?}: GRAM as it is");
        let points: Vec<(usize, usize)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).collect();
        let script: String = points.iter().map(|(x, y)| format!("0 touch {x} {y} 1\n0 touch {x} {y} 0 1\n")).collect();
        m.load_script(&script).unwrap();
        m.run_until_cycle(100);
        let touches = panel.take();
        assert_eq!(touches.len(), 2 * points.len());
        for (&(x, y), touch) in points.iter().zip(touches.as_chunks::<2>().0) {
            let [(0, px, py, true), (1, qx, qy, false)] = *touch else { panic!("{rotate:?}: {touch:?}") };
            assert_eq!((px, py), (qx, qy), "{rotate:?}: both contacts");
            assert_eq!(panel.frame().2[py as usize * 3 + px as usize], view[y * w + x], "{rotate:?}: the view's ({x}, {y}) is the panel's ({px}, {py})");
        }
    }
}

/// A frame whose size follows MADCTL can change under a loaded script: a touch is turned within the
/// frame shown when it is applied, as the page turns one.
#[test]
fn a_script_touch_is_turned_within_the_frame_shown_at_that_time() {
    let panel = TouchPanel::new(3, 2);
    let mut m = panel_machine(&panel, Some("90"));
    m.script.events = vec![(5, ScriptAction::Touch(0, 0, true)), (20, ScriptAction::Touch(0, 0, true))];
    m.run_until_cycle(10);
    *panel.size.lock().unwrap() = (2, 3);
    m.run_until_cycle(30);
    assert_eq!(panel.take(), [(0, 0, 1, true), (0, 0, 2, true)], "the bottom left of 3x2, then of 2x3");
}

/// Small panels are saved enlarged. The panel's own width decides that, so a turn changes neither the
/// scale of a narrow, tall panel nor that of a wide, low one.
#[test]
fn a_turned_picture_keeps_the_panels_scale() {
    for (panel, rotate, size) in [((2, 201), None, (6, 603)), ((2, 201), Some("90"), (603, 6)), ((201, 2), None, (201, 2)), ((201, 2), Some("270"), (2, 201))] {
        let png = capture("scale", |path| panel_machine(&TouchPanel::new(panel.0, panel.1), rotate).write_tft_png(path, 3).map(drop));
        let field = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());   // IHDR's width and height
        assert_eq!((field(16), field(20)), size, "{panel:?} {rotate:?}");
    }
}

/// A board with two panels: `--tft-png NAME.png` writes the second one's picture to NAME-2.png, at its own scale.
#[test]
fn the_second_panel_is_saved_next_to_the_first() {
    use esp_soc::board::{BoardModel, ConfigurableBoard, DeviceSpec, SpiPins};
    let specs = ["1:2:47:14:gc9d01", "1:2:13:14:gc9a01"].map(|s| DeviceSpec::parse(s).unwrap()).into();
    let mut board = ConfigurableBoard::new(specs, esp32s3::periph::CPU_HZ);
    for (cs, pixel) in [(1 << 47, [0xf8, 0x00]), (1 << 13, [0x00, 0x1f])] {
        let pins = SpiPins { sclk: 1 << 1, mosi: 1 << 2, miso: None, cs };
        board.gpio_changes(&[(14, false)]);
        board.spi_transfer_pins(2, pins, &[0x11, 0x29, 0x2c], 0);           // SLPOUT, DISPON, RAMWR
        board.gpio_changes(&[(14, true)]);
        board.spi_transfer_pins(2, pins, &pixel, 0);
    }
    let picture = |colour: u16, side: usize, at: usize| { let mut px = vec![0u16; side * side]; px[at] = colour; px };
    let mut m = machine();
    m.bus.board = Box::new(board);
    let dir = std::env::temp_dir().join(format!("esp32sim-{}-two-panels", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("eyes.png"), dir.join("eyes-2.png"));
    let written = m.write_tft_png(first.to_str().unwrap(), 3).unwrap();
    assert_eq!(written, [first.to_str().unwrap(), second.to_str().unwrap()]);
    let saved = [&first, &second].map(|path| std::fs::read(path).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(saved[0] == capture("left", |path| esp_soc::png::write_png_rgb565(path, &picture(0xf800, 160, 0), 160, 160, 3)), "the GC9D01, three times its size");
    assert!(saved[1] == capture("right", |path| esp_soc::png::write_png_rgb565(path, &picture(0x001f, 240, 239), 240, 240, 1)), "the GC9A01, at its own size, its columns from the right until B6h or MX");
}

/// The page turns the frames it gets and maps its touches back, so with `--display-rotate` the socket
/// carries what it does without: the panel's frame, live and in the snapshot for a page that joins,
/// and the page's touch as it came. Only the snapshot's `board` message says how to start.
#[test]
fn the_socket_stays_in_panel_coordinates_when_the_panel_is_turned() {
    const PUSH: u64 = 240_000_000 / 50;
    let frame = [1, 3, 0, 2, 0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0];
    for (rotate, field) in [(None, ""), (Some("0"), r#","display_rotate":0"#), (Some("90"), r#","display_rotate":90"#), (Some("180"), r#","display_rotate":180"#), (Some("270"), r#","display_rotate":270"#)] {
        let panel = TouchPanel::new(3, 2);
        let mut m = panel_machine(&panel, rotate);
        let web = esp_soc::web::WebServer::queued();
        m.web = Some(web.clone());
        web.push_incoming(r#"{"t":"touch","x":2,"y":0,"down":1}"#.into());
        web.push_incoming(r#"{"t":"touch","x":2,"y":1,"down":1,"id":1}"#.into());
        m.run_until_cycle(PUSH);
        assert_eq!(panel.take(), [(0, 2, 0, true), (1, 2, 1, true)], "{rotate:?}");
        assert_eq!(web.take_outbox().into_iter().filter(|(kind, data)| *kind == 2 && data[0] == 1).map(|(_, data)| data).collect::<Vec<_>>(), [frame], "{rotate:?}");

        let mut m = panel_machine(&panel, rotate);
        let web = esp_soc::web::WebServer::start(0, String::new()).unwrap();
        m.web = Some(web.clone());
        m.run_until_cycle(PUSH);
        // Short server frames: two bytes of header, then the payload.
        let hello: Vec<Vec<u8>> = web.shared.lock().unwrap().hello.iter().map(|f| f[2..].to_vec()).collect();
        let board = format!(r#"{{"t":"board","name":"touch-panel","chip":"esp32s3"{field}}}"#);
        assert!(hello.contains(&board.clone().into_bytes()), "{rotate:?}: no {board}");
        assert!(hello.iter().any(|f| f[..] == frame), "{rotate:?}: the panel's frame");
    }
}

/// Every `stat` carries the display state of a board that has one, for the page's caption and
/// dimming, and the frame that shows it comes at the same push: black after display off or sleep
/// in with nothing drawn, frame memory again after display on or sleep out. A brightness change
/// sends no frame.
#[test]
fn every_stat_carries_the_display_state_with_the_frame_it_shows() {
    const PUSH: u64 = 240_000_000 / 50;
    let mut m = machine();
    m.bus.board = Box::new(esp32s3::board::WaveshareAmoled175::new());
    m.cores[0].waiting = true;
    m.cores[0].ps = 0;
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    /// The QSPI transfers the firmware makes, the first pixel of each frame the page gets at the
    /// next push, the (display on, asleep, brightness) state its `stat` carries, and why.
    type Step = (&'static [&'static [u8]], &'static [u16], (bool, bool, u8), &'static str);
    let steps: [Step; 6] = [
        (&[&[0x02, 0, 0x11, 0], &[0x02, 0, 0x29, 0], &[0x02, 0, 0x51, 0, 0x80], &[0x02, 0, 0x2a, 0, 0, 6, 0, 6],
           &[0x02, 0, 0x2b, 0, 0, 0, 0, 0], &[0x02, 0, 0x2c, 0, 0x12, 0x34]], &[0x1234], (true, false, 128), "a drawing with the panel on and awake"),
        (&[&[0x02, 0, 0x51, 0, 0x40]], &[], (true, false, 64), "a brightness change draws nothing"),
        (&[&[0x02, 0, 0x28, 0]], &[0], (false, false, 64), "display off: the black frame with the state"),
        (&[&[0x02, 0, 0x29, 0]], &[0x1234], (true, false, 64), "display on: frame memory again"),
        (&[&[0x02, 0, 0x10, 0]], &[0], (true, true, 64), "sleep in: black"),
        (&[&[0x02, 0, 0x11, 0]], &[0x1234], (true, false, 64), "sleep out: frame memory again"),
    ];
    for (i, (transfers, firsts, (on, sleeping, brightness), why)) in steps.into_iter().enumerate() {
        for tx in transfers { m.bus.board.spi_transfer(2, tx, 0); }
        m.run_until_cycle((i as u64 + 1) * PUSH);
        let out = web.take_outbox();
        let sent: Vec<u16> = out.iter().filter(|(kind, data)| *kind == 2 && data[0] == 1).map(|(_, data)| u16::from_le_bytes([data[5], data[6]])).collect();
        assert_eq!(sent, firsts, "{why}");
        let field = format!(r#","display":[{},{},{brightness}]}}"#, on as u8, sleeping as u8);
        assert!(out.iter().any(|(kind, data)| *kind == 1 && data.starts_with(br#"{"t":"stat""#) && data.ends_with(field.as_bytes())), "{why}: no stat ending {field}");
    }
}

/// Core 1 sits in reset until SYSTEM_CORE_1_CONTROL_0 releases it, then runs from the reset vector.
#[test]
fn core1_runs_when_released() {
    let mut m = machine();
    park(&mut m, 0, IRAM, &SPIN);
    esp_soc::SocBus::load_bytes(&mut m.bus, RESET, &SPIN).unwrap();
    m.max_cycles = 64 * 100;
    m.run(u64::MAX);
    assert_eq!(m.cores[1].insn_count(), 0, "held in reset");
    m.bus.write32(0x600c_0000, 0b010).unwrap();                // clock on, not stalled, not in reset
    m.max_cycles = 64 * 300;
    m.run(u64::MAX);
    assert!(m.cores[1].insn_count() > 0, "core 1 ran");
    assert_eq!(m.cores[1].pc(), RESET);
    assert_eq!(m.cores[1].prid, 0xABAB);
}

#[test]
fn browser_offchip_blocks_are_single_core_scheduler_transactions() {
    let mut m = machine64();
    park(&mut m, 0, IRAM, &SPIN);
    assert_eq!(m.browser_external_block_budget(0), None);
    assert_eq!(m.browser_external_block_budget(1), None);
    assert_eq!(m.browser_external_block_budget(63), None);
    assert_eq!(m.browser_external_block_budget(64), Some(64));
    assert_eq!(m.browser_external_block_budget(128), Some(64));
    assert!(m.finish_browser_external_quantum().is_none());
    assert_eq!(m.bus.cycles, 64);

    m.bus.write32(0x600c_0000, 0b010).unwrap();
    assert_eq!(m.browser_external_block_budget(7), None, "core 1 is running");
}

#[test]
fn browser_offchip_finish_honors_halt_and_drains_console() {
    for halt in [false, true] {
        let mut m = machine64();
        park(&mut m, 0, IRAM, &SPIN);
        m.max_cycles = if halt { 64 } else { 128 };
        m.bus.periph.usb.tx_out.extend_from_slice(b"finish-output");
        assert_eq!(m.browser_external_block_budget(64), Some(64));
        let stop = m.finish_browser_external_quantum();
        assert_eq!(matches!(stop, Some(Stop::Halted)), halt);
        assert!(m.bus.periph.usb.tx_out.is_empty());
        assert_eq!(m.console.all, b"finish-output");
    }
}

/// A chip reset re-creates the digital peripherals but keeps the efuses, the straps, the RTC
/// domain and the captured audio, and publishes the cause where the ROM reads it.
#[test]
fn reboot_keeps_what_silicon_keeps() {
    let mut m = machine();
    m.bus.periph.efuse.ram.write(0x44, 0xdead_beef);
    m.bus.periph.gpio.strap = 0x7;
    m.bus.periph.rtc.ram.write(0x120, 0x1234);
    m.bus.periph.rtc.slow_ticks = 999;
    m.bus.periph.i2s0.pcm = vec![1, 2, 3]; m.bus.periph.i2s0.frames_out = 3; m.bus.periph.i2s1.keep_pcm = true;
    m.bus.periph.uart[0].tx_out = b"gone".to_vec();
    m.bus.periph.systimer.conf = 0xffff;
    m.bus.periph.spi0.jedec[2] = 0x18; m.bus.periph.spi1.jedec[2] = 0x18;   // a 16 MB flash chip
    m.cores[0].pc = IRAM;
    m.bus.periph.rtc.reset_cause = esp_periph::RST_SW_CPU;
    m.bus.periph.usb.connected = false;
    let cause = m.reboot();
    assert_eq!(cause, esp_periph::RST_SW_CPU);
    let p = &m.bus.periph;
    assert_eq!(p.efuse.ram.read(0x44), 0xdead_beef); assert_eq!(p.gpio.strap, 0x7);
    assert_eq!(p.rtc.ram.read(0x120), 0x1234); assert_eq!(p.rtc.slow_ticks, 999);
    assert_eq!(p.rtc.ram.read(0x38), cause | (cause << 6));
    assert_eq!(p.rtc.reset_cause, cause, "reset_cause() reports the cause, not POWERON");
    assert!(!p.usb.connected, "an unplugged USB cable stays unplugged");
    assert_eq!((&p.i2s0.pcm[..], p.i2s0.frames_out, p.i2s0.keep_pcm, p.i2s1.keep_pcm), (&[1, 2, 3][..], 3, false, true), "--wav's keep-everything survives too");
    assert_eq!((p.spi0.jedec[2], p.spi1.jedec[2]), (0x18, 0x18), "the flash chip keeps its capacity, or IDF finds it smaller than the image header");
    assert!(p.uart[0].tx_out.is_empty() && p.systimer.conf == 0x4600_0000, "digital peripherals are fresh");
    assert_eq!(m.cores[0].pc(), RESET); assert_eq!(m.reboots, 1);
    assert!(!m.dump_regs().contains("core1:"), "core 1 is back in reset");
}

/// The PSRAM array size sets MR2's density (ESP-IDF sizes the octal PSRAM from
/// it alone), in the bus constructor and in `set_psram_size`; 2 MB (quad PSRAM) has no octal code
/// and keeps the reset value.
#[test]
fn psram_size_sets_the_mr2_density() {
    let mut m = machine();
    assert_eq!(m.bus.periph.spi1.psram_mr[2], 0x8b, "the default 2 MB array: MR2 unchanged");
    esp_soc::SocBus::set_psram_size(&mut m.bus, 16 << 20).unwrap();
    assert_eq!((m.bus.psram.len(), m.bus.periph.spi0.psram_mr[2], m.bus.periph.spi1.psram_mr[2]), (16 << 20, 0x8d, 0x8d));
    esp_soc::SocBus::set_psram_size(&mut m.bus, 8 << 20).unwrap();
    assert_eq!(m.bus.periph.spi1.psram_mr[2], 0x8b, "64 Mbit again");
    let bus = esp32s3::bus::SocBus::new(8 << 20, 32 << 20, [0; 6]);
    assert_eq!(bus.periph.spi1.psram_mr[2], 0x8f, "the constructor's size: 256 Mbit");
}

/// An octal flash module. The JEDEC ID is Macronix octal with the capacity
/// plus 0x20 (also when the size changes afterwards), efuse FLASH_TYPE says octal, and a chip reset
/// keeps the flash's protocol (the ROM resets it) and the PSRAM's MR2 (read-only).
#[test]
fn octal_flash_module_survives_a_reboot() {
    let mut m = machine();
    m.bus.set_flash_octal(true);
    esp_soc::SocBus::set_flash_size(&mut m.bus, 32 << 20);
    esp_soc::SocBus::set_psram_size(&mut m.bus, 16 << 20).unwrap();
    assert_eq!((m.bus.periph.spi0.jedec, m.bus.periph.spi1.jedec), ([0xc2, 0x80, 0x39], [0xc2, 0x80, 0x39]));
    assert_eq!(m.bus.periph.efuse.ram.read(0x3c) & (1 << 9), 1 << 9, "EFUSE_FLASH_TYPE: octal");
    m.bus.periph.spi1.flash_cr2 = 2;
    m.bus.periph.rtc.reset_cause = esp_periph::RST_SW_CPU;
    m.reboot();
    let p = &m.bus.periph;
    assert!(p.spi0.octal_flash && p.spi1.octal_flash);
    assert_eq!(p.spi1.flash_cr2, 2, "still in DTR OPI: the flash is not reset with the chip");
    assert_eq!(p.spi1.jedec, [0xc2, 0x80, 0x39]);
    assert_eq!((p.spi0.psram_mr[2], p.spi1.psram_mr[2]), (0x8d, 0x8d), "the PSRAM keeps its density, or ESP-IDF maps half of it after a restart");
    assert_eq!(p.efuse.ram.read(0x3c) & (1 << 9), 1 << 9);
    m.bus.set_flash_octal(false);
    assert_eq!((m.bus.periph.spi1.jedec, m.bus.periph.efuse.ram.read(0x3c) & (1 << 9)), ([0x20, 0x40, 0x19], 0), "back to quad");
}

/// Host touch keeps its intended board-edge timestamp and is applied at the fast scheduler's next
/// existing bus tick, which is bounded by one instruction quantum.
#[test]
fn host_touch_is_delivered_on_the_next_fast_path_bus_tick() {
    let mut m = machine64();
    park(&mut m, 0, IRAM, &SPIN);
    m.bus.board = Box::new(esp32s3::board::WaveshareAmoled18V2::new());
    m.bus.attach_board_devices();
    m.bus.periph.gpio.write(0x74 + 4 * u32::from(esp32s3::board::PIN_AMOLED_TOUCH_INT), (2 << 7) | (1 << 13));
    m.max_cycles = 64;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let horizon = m.bus.cycles;
    esp_soc::SocBus::observe_gpio(&mut m.bus, true);
    esp_soc::SocBus::touch_input(&mut m.bus, 100, 200, true);
    assert!(esp_soc::SocBus::take_gpio_events(&mut m.bus).is_empty());

    m.max_cycles = horizon + 64;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));

    assert!((horizon + 1..=horizon + 64).contains(&m.bus.cycles));
    assert_eq!(esp_soc::SocBus::take_gpio_events(&mut m.bus),
               [(horizon + 1, esp32s3::board::PIN_AMOLED_TOUCH_INT, false)]);
}

/// Scripts resolve the board's pin names and expand an encoder detent into its quadrature.
#[test]
fn scripts_use_the_board() {
    let mut m = machine();
    m.load_script("1.0 press btn1 50\n2.0 knob cw 2\n3.0 serial hello\n# comment\n4.0 stop\n").unwrap();
    let ev = &m.script.events;
    assert_eq!(ev.len(), 2 + 8 + 1 + 1);
    assert!(ev[0].0 == 240_000_000 && matches!(ev[0].1, ScriptAction::Gpio(17, false)), "{:?}", ev[0]);
    assert_eq!(ev[1].0, 240_000_000 + 12_000_000, "released 50 ms later");
    assert!(matches!(ev[2].1, ScriptAction::Gpio(5, false)), "a CW detent starts with CLK falling");
    assert!(matches!(ev.last().unwrap().1, ScriptAction::Stop));
    assert!(m.load_script("1.0 press nosuchpin").is_err());
    assert!(m.load_script("1.0 frobnicate").is_err());
    m.bus.board = Box::new(NoBoard);
    assert!(m.load_script("1.0 press btn1").is_err(), "no such name on a bare module");
    assert!(m.load_script("1.0 knob cw").is_err(), "no encoder on a bare module");
    assert!(make_board("waveshare-lcd4b").is_some() && make_board("nope").is_none());
}

#[test]
fn browser_touch_with_a_contact_id_reaches_the_second_cst9217_contact() {
    let mut m = machine();
    let board = esp32s3::board::WaveshareAmoled175::new();
    let touch = board.touch_state.clone();
    m.bus.board = Box::new(board);
    let web = esp_soc::web::WebServer::queued();
    web.push_incoming(r#"{"t":"touch","x":"183","y":"233","down":"1"}"#.to_string());
    web.push_incoming(r#"{"t":"touch","x":"283","y":"233","down":"1","id":"1"}"#.to_string());
    web.push_incoming(r#"{"t":"touch","x":"10","y":"20","down":"1","id":"300"}"#.to_string());
    web.push_incoming(r#"{"t":"touch","x":"10","y":"20","down":"0","id":"bad"}"#.to_string());
    web.push_incoming(r#"{"t":"touch","x":"10","y":"20","down":"0","id":null}"#.to_string());
    m.web = Some(web);
    park(&mut m, 0, IRAM, &SPIN);
    m.max_cycles = 64;

    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let state = *touch.lock().expect("AMOLED 1.75 touch state mutex poisoned");
    assert_eq!(state.map(|contact| (contact.down, contact.x, contact.y)), [(true, 282, 232), (true, 182, 232)]);
}

#[test]
fn browser_touch_reaches_the_amoled_controller_and_gpio() {
    let mut m = machine();
    let board = esp32s3::board::WaveshareAmoled18V2::new();
    let touch = board.touch_state.clone();
    m.bus.board = Box::new(board);
    let web = esp_soc::web::WebServer::queued();
    web.push_incoming(r#"{"t":"touch","x":"123","y":"234","down":"1"}"#.to_string());
    m.web = Some(web);
    park(&mut m, 0, IRAM, &SPIN);
    m.max_cycles = 64;

    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    let state = *touch.lock().expect("AMOLED touch state mutex poisoned");
    assert!(state.down);
    assert_eq!((state.x, state.y), (123, 234));

    m.max_cycles = m.bus.cycles + 256;
    assert!(matches!(m.run(u64::MAX), Stop::Halted));
    assert!(!m.bus.periph.gpio.level(esp32s3::board::PIN_AMOLED_TOUCH_INT));
}

/// Console bytes from every stream go to the backlogs and the aggregate; the mask only chooses
/// what stdout gets, and capture keeps stdout out of it entirely.
#[test]
fn console_capture_and_backlog() {
    let mut m = machine();
    m.console.mask = 2;
    m.bus.periph.usb.tx_out = b"usb\n".to_vec();
    m.bus.periph.uart[0].tx_out = b"uart0\n".to_vec();
    m.bus.periph.uart[2].tx_out = b"uart2\n".to_vec();
    m.drain_console();
    assert_eq!(m.console.all, b"usb\nuart0\nuart2\n");
    assert_eq!(m.console.usb, b"usb\n"); assert_eq!(m.console.uart0, b"uart0\n");
    assert!(m.bus.periph.usb.tx_out.is_empty());
}

/// The aggregate keeps the most recent output, between half of `CONSOLE_ALL_MAX` and all of it,
/// without growing past it: a guest printing for hours costs no more.
#[test]
fn console_aggregate_stays_bounded() {
    use esp_soc::CONSOLE_ALL_MAX;
    let mut m = machine();
    let chunk = |n: u8| -> Vec<u8> { (0..925_000).map(|i: u32| n.wrapping_add((i >> 12) as u8)).collect() };
    for n in 0..48u8 {
        m.bus.periph.usb.tx_out = chunk(n);
        m.drain_console();
        let all = &m.console.all;
        assert!(all.len() <= CONSOLE_ALL_MAX && all.capacity() <= CONSOLE_ALL_MAX, "{} bytes kept, capacity {}", all.len(), all.capacity());
        assert!(all.ends_with(&chunk(n)));
        if n >= 19 { assert!(all.len() >= CONSOLE_ALL_MAX / 2, "{} bytes kept after {} chunks", all.len(), n + 1); }
    }
    let all = &m.console.all;
    assert!(all.len() >= CONSOLE_ALL_MAX / 2, "{} bytes kept", all.len());
    let tail: Vec<u8> = (0..48u8).flat_map(chunk).collect();
    assert_eq!(all[..], tail[tail.len() - all.len()..], "the latest bytes, in order");
}

/// With an observer that wants every instruction the machine single-steps; the block observer
/// runs on the fast path and sees the same instruction total.
#[test]
fn observers_count_the_same_instructions_either_way() {
    use esp_soc::observers::{BlockProfile, PcHist};
    for slow in [false, true] {
        let mut m = machine();
        park(&mut m, 0, IRAM, &[0x0c, 0x03, 0x1b, 0x33, 0x86, 0xfe, 0xff]);   // movi.n a3,0 ; addi.n a3,a3,1 ; j back to the addi (objdump: 030c 331b fffe86)
        if slow { m.add_observer(Box::new(PcHist::new(4))); } else { m.add_observer(Box::new(BlockProfile::new(4))); }
        m.max_cycles = 64 * 50;
        m.run(u64::MAX);
        let r = m.reports();
        assert!(r.contains(&format!("of {} instructions", m.insns())), "{}", r);
    }
}

#[test]
fn block_observers_keep_working_with_instruction_observers() {
    use esp_soc::observers::{BlockProfile, Coverage, PcHist};
    for until in [false, true] {
        let mut m = machine64();
        park(&mut m, 0, IRAM, &[0x0c, 0x03, 0x1b, 0x33, 0x86, 0xfe, 0xff]);
        m.add_observer(Box::new(BlockProfile::new(4)));
        m.add_observer(Box::new(Coverage::new(None)));
        m.add_observer(Box::new(PcHist::new(4)));
        if until { m.run_until_cycle(128); } else { m.run(128); }
        let report = m.reports();
        assert!(report.contains("[profile-blocks] top 4 functions of 128 instructions"), "{report}");
        assert!(report.contains("[coverage] 3 block starts"), "{report}");
    }
}

#[test]
fn breakpoints_stop_at_first_fetch_and_at_a_sleeping_pc() {
    use esp_soc::observers::Breakpoints;
    for asleep in [false, true] {
        let mut m = machine();
        park(&mut m, 0, IRAM, &WAITI_LOOP);
        m.cores[0].waiting = asleep;
        m.add_observer(Box::new(Breakpoints { pcs: vec![IRAM] }));
        assert!(matches!(m.run(64), Stop::Breakpoint(IRAM)));
        assert_eq!(m.cores[0].insn_count(), 0);
        assert_eq!(m.bus.cycles, 0);
    }
}

#[test]
fn queued_web_input_is_ordered_and_does_not_advance_guest_time() {
    let mut m = machine();
    let board = esp32s3::board::WaveshareAmoled18V2::new();
    let touch = board.touch_state.clone();
    m.bus.board = Box::new(board);
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    for (x, down) in [(10, 1), (20, 1), (30, 0)] {
        web.push_incoming(format!(r#"{{"t":"touch","x":"{x}","y":"40","down":"{down}"}}"#));
    }
    let cycles = m.bus.cycles;
    let insns = m.insns();
    assert!(matches!(m.run(0), Stop::MaxInsns));
    let state = *touch.lock().unwrap();
    assert_eq!((state.x, state.y, state.down), (30, 40, true));
    assert!(state.release_pending, "controller retains an unread press until the guest reads it");
    assert_eq!(m.bus.cycles, cycles);
    assert_eq!(m.insns(), insns);
    assert!(web.poll_incoming().is_empty());
    assert!(web.take_outbox().is_empty(), "input must not force a display publication");

    web.push_incoming(r#"{"t":"touch","x":"50","y":"60","down":"1"}"#.into());
    assert!(matches!(m.run_until_cycle(cycles), esp_soc::RunUntil::Reached));
    let state = *touch.lock().unwrap();
    assert_eq!((state.x, state.y, state.down), (50, 60, true));
    assert!(!state.release_pending, "the next press clears the earlier queued release");
    assert_eq!(m.bus.cycles, cycles);
    assert_eq!(m.insns(), insns);
}


#[test]
fn knob_input_preserves_pending_scripts_at_the_current_horizon() {
    let mut m = machine();
    park(&mut m, 0, IRAM, &SPIN);
    let web = esp_soc::web::WebServer::queued();
    m.web = Some(web.clone());
    m.load_script("0 serial first\n").unwrap();
    web.push_incoming(r#"{"t":"knob","d":"1"}"#.into());
    assert!(matches!(m.run(0), Stop::MaxInsns));
    assert_eq!(m.script.pos, 0);
    assert!(matches!(&m.script.events[0].1, ScriptAction::Serial(s) if s == "first\n"));
    m.max_cycles = 64;
    m.run(u64::MAX);
    assert_eq!(m.script.pos, 1, "the time-zero script executes once");

    let horizon = m.bus.cycles;
    m.script.events.insert(m.script.pos, (horizon, ScriptAction::Serial("second".into())));
    web.push_incoming(r#"{"t":"knob","d":"-1"}"#.into());
    assert!(matches!(m.run(0), Stop::MaxInsns));
    assert_eq!(m.script.pos, 1, "neither skip pending events nor replay consumed ones");
    assert!(matches!(&m.script.events[1].1, ScriptAction::Serial(s) if s == "second"));
    m.max_cycles = horizon + 64;
    m.run(u64::MAX);
    assert_eq!(m.script.pos, 2);
}


#[test]
fn due_script_stop_precedes_execution_and_observes_edits_between_runs() {
    for until in [false, true] {
        let mut m = machine64();
        park(&mut m, 0, IRAM, &SPIN);
        m.script.log = false;
        // A future action must stay pending when the first run completes.
        m.script.events = vec![(128, ScriptAction::Serial("later".into()))];
        if until { m.run_until_cycle(64); } else { m.run(64); }
        assert_eq!(m.bus.cycles, 64);
        assert_eq!(m.script.pos, 0);
        let insns = m.insns();
        // Public host edits must take effect at the next entry boundary, even though the
        // previous check found only a future event. Both due actions precede execution.
        m.script.events.insert(0, (64, ScriptAction::Stop));
        m.script.events.insert(0, (64, ScriptAction::Serial("now".into())));
        if until {
            assert!(matches!(m.run_until_cycle(128), esp_soc::RunUntil::Stop(Stop::Halted)));
        } else {
            assert!(matches!(m.run(64), Stop::Halted));
        }
        assert_eq!(m.bus.cycles, 64);
        assert_eq!(m.insns(), insns);
        assert_eq!(m.script.pos, 2);
        assert_eq!(m.bus.periph.usb.rx.iter().copied().collect::<Vec<_>>(), b"now");
    }
}

/// The Light Grid's chain is column-serpentine on the glass: down the left column, up the middle,
/// down the right. Measured one LED at a time on the board with the `grid-selftest` firmware,
/// motherboard upright. Port 11 holds the same module turned 90° clockwise — the slot decides —
/// so it needs its own map. A frame written in chain order therefore scatters: one chain column
/// per voice puts every voice's lowest step in the right column of the glass.
#[test]
fn light_grid_reports_the_glass_not_the_chain() {
    use esp32s3::board::{GRID_PHYSICAL_PORT7, GRID_PHYSICAL_PORT11};
    use esp_soc::devices::Ws2812Chain;
    let px = |r: u8, g: u8, b: u8| -> Vec<bool> { let v = (g as u32) << 16 | (r as u32) << 8 | b as u32; (0..24).map(|i| v >> (23 - i) & 1 != 0).collect() };
    // chain 0, 1 and 3 were read off the board; 5 and 8 follow from the serpentine, pinned too
    for (chain, cell, name) in [(0usize, (0usize, 0usize), "top-left"), (1, (1, 0), "middle-left"), (3, (2, 1), "bottom-centre"), (5, (0, 1), "top-centre"), (8, (2, 2), "bottom-right")] {
        let mut bits = Vec::new();
        for i in 0..9 { if i == chain { bits.extend(px(51, 0, 0)); } else { bits.extend(px(0, 0, 0)); } }
        let mut g = Ws2812Chain::mapped(&GRID_PHYSICAL_PORT7); g.from_bits(&bits);
        let lit: Vec<usize> = (0..9).filter(|&k| g.leds[k] != [0, 0, 0]).collect();
        assert_eq!(lit, vec![cell.0 * 3 + cell.1], "chain {} lights the {} cell", chain, name);
    }
    // the SID low-on-all frame: chain row 2 = blue, magenta, orange (one per voice column)
    let (blue, magenta, orange) = ((0, 38, 51), (51, 0, 34), (51, 26, 0));
    let mut bits = Vec::new();
    for _ in 0..6 { bits.extend(px(0, 0, 0)); }
    for (r, g, b) in [blue, magenta, orange] { bits.extend(px(r, g, b)); }
    let mut g = Ws2812Chain::mapped(&GRID_PHYSICAL_PORT7); g.from_bits(&bits);
    let cell = |row: usize, col: usize| g.leds[row * 3 + col];
    assert_eq!(cell(0, 2), [0, 38, 51], "voice 0's lowest step (chain 6) is top-right");
    assert_eq!(cell(1, 2), [51, 0, 34], "voice 1's lowest step (chain 7) is middle-right");
    assert_eq!(cell(2, 2), [51, 26, 0], "voice 2's lowest step (chain 8) is bottom-right");
    assert_eq!((0..9).filter(|&k| g.leds[k] != [0, 0, 0]).count(), 3);
    let mut chain = Ws2812Chain::new(9); chain.from_bits(&bits); assert_eq!(chain.leds[6], [0, 38, 51], "an unmapped chain keeps chain order");

    // Port 11 is the same module in a right-column slot: 90 degrees clockwise, so cell
    // (row, col) of port 7 is (col, 2 - row) there. Measured with both grids lit at once.
    for (chain_i, cell7, cell11) in [(0usize, (0usize, 0usize), (0usize, 2usize)), (1, (1, 0), (0, 1)), (3, (2, 1), (1, 0))] {
        let mut b = Vec::new();
        for i in 0..9 { if i == chain_i { b.extend(px(51, 0, 0)); } else { b.extend(px(0, 0, 0)); } }
        let mut g7 = Ws2812Chain::mapped(&GRID_PHYSICAL_PORT7); g7.from_bits(&b);
        let mut g11 = Ws2812Chain::mapped(&GRID_PHYSICAL_PORT11); g11.from_bits(&b);
        assert_eq!(g7.leds[cell7.0 * 3 + cell7.1], [51, 0, 0], "chain {} on port 7", chain_i);
        assert_eq!(g11.leds[cell11.0 * 3 + cell11.1], [51, 0, 0], "chain {} on port 11", chain_i);
    }
}

#[test]
fn zero_display_rate_is_safe_and_virtual_rounds_reuse_the_interval() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct DisplayRate(Arc<AtomicUsize>);
    impl esp_soc::board::BoardModel for DisplayRate {
        fn name(&self) -> &'static str { "zero-rate" }
        fn display_push_hz(&self) -> u64 { self.0.fetch_add(1, Ordering::Relaxed); 0 }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let mut m = machine();
    m.bus.board = Box::new(DisplayRate(calls.clone()));
    m.web = Some(esp_soc::web::WebServer::queued());
    m.vq_max = 1024;
    for core in &mut m.cores { core.set_jit(false); }
    park(&mut m, 0, IRAM, &SPIN);
    assert!(matches!(m.run(8192), Stop::MaxInsns));
    assert_eq!(calls.load(Ordering::Relaxed), 1, "one configuration read, no per-round division");
}

#[test]
fn unmatched_breakpoints_preserve_idle_timeline() {
    use esp_soc::observers::Breakpoints;
    for until in [false, true] {
        let mut results = Vec::new();
        for observed in [false, true] {
            let mut m = machine64();
            park(&mut m, 0, IRAM, &WAITI_LOOP);
            m.script.events = vec![(71, ScriptAction::Stop)];
            if observed { m.add_observer(Box::new(Breakpoints { pcs: vec![IRAM + 100] })); }
            if until { m.run_until_cycle(1000); } else { m.run(1000); }
            results.push((m.bus.cycles, m.insns(), m.cores[0].pc, m.cores[0].ccount));
        }
        assert_eq!(results[0], results[1], "until={until}");
        assert_eq!(results[1].0, 71);
    }
}

#[test]
fn block_profile_does_not_count_idle_single_steps() {
    use esp_soc::observers::{BlockProfile, PcHist};
    let mut m = machine();
    park(&mut m, 0, IRAM, &WAITI_LOOP);
    m.add_observer(Box::new(PcHist::new(4)));
    m.add_observer(Box::new(BlockProfile::new(4)));
    m.run(128);
    assert!(m.reports().contains("[profile-blocks] top 4 functions of 1 instructions"));
}

#[test]
fn reset_partial_round_delivers_mmio_and_round_observations() {
    use esp_soc::observe::{Ctx, Observer, Wants};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Events { writes: Vec<u32>, rounds: Vec<u64> }
    struct Watch(Arc<Mutex<Events>>);
    impl Observer<esp32s3::S3> for Watch {
        fn name(&self) -> &'static str { "reset-observer" }
        fn wants(&self) -> Wants { Wants::MMIO | Wants::ROUND }
        fn on_mmio(&mut self, _: &Ctx, _: u32, addr: u32, _: u32, write: bool) {
            if write { self.0.lock().unwrap().writes.push(addr); }
        }
        fn on_round(&mut self, cx: &Ctx) { self.0.lock().unwrap().rounds.push(cx.cycles); }
    }
    for until in [false, true] {
        let mut m = machine();
        park(&mut m, 0, IRAM, &[0x22, 0x63, 0]); // s32i a2,a3,0
        m.cores[0].set_ar(2, 1 << 31);
        m.cores[0].set_ar(3, 0x6000_8000);
        let events = Arc::new(Mutex::new(Events::default()));
        m.add_observer(Box::new(Watch(events.clone())));
        if until { assert!(matches!(m.run_until_cycle(64), esp_soc::RunUntil::Stop(Stop::SwReset))); }
        else { assert!(matches!(m.run(64), Stop::SwReset)); }
        let events = events.lock().unwrap();
        assert_eq!(events.writes, [0x6000_8000]);
        assert_eq!(events.rounds, [1]);
    }
}

#[test]
fn zero_display_rate_is_safe() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct DisplayRate(Arc<AtomicUsize>);
    impl esp_soc::board::BoardModel for DisplayRate {
        fn name(&self) -> &'static str { "zero-rate" }
        fn display_push_hz(&self) -> u64 { self.0.fetch_add(1, Ordering::Relaxed); 0 }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let mut m = machine();
    m.bus.board = Box::new(DisplayRate(calls.clone()));
    m.web = Some(esp_soc::web::WebServer::queued());
    m.vq_max = 1024;
    for core in &mut m.cores { core.set_jit(false); }
    park(&mut m, 0, IRAM, &SPIN);
    assert!(matches!(m.run(8192), Stop::MaxInsns));
    assert!(calls.load(Ordering::Relaxed) > 0);
}

/// A waveform after `waituart0` plays from when it is applied: the wait moves its event, and the
/// first sample has to move with it instead of starting at the cycle the script was parsed for.
#[test]
fn waveform_after_waituart0_starts_at_the_shifted_time() {
    let mut m = machine();
    park(&mut m, 0, IRAM, &SPIN);
    m.script.log = false;
    let ramp: Vec<f32> = (0..1000).map(|i| i as f32 / 1000.0).collect();
    let wave = esp_periph::AnalogSource::Wave { samples: std::sync::Arc::new(ramp), rate_hz: 100_000.0, start_cycles: 0 };
    m.script.events = vec![(0, ScriptAction::WaitUart0("never printed".into(), 1000, 0)), (0, ScriptAction::Analog(1, wave))];
    m.max_cycles = 2_000_000;   // past the 1 ms recheck that ends the timed-out wait
    m.run(u64::MAX);
    assert_eq!(m.script.pos, 2, "the wait timed out and the waveform was applied");
    let applied = m.script.events[1].0;
    assert!(applied > 0, "the wait moved the waveform's event");
    assert_eq!(m.bus.periph.rtc.analog.volts(1, applied), 0.0, "the first sample plays at the moved start");
    assert_eq!(m.bus.periph.rtc.analog.volts(1, applied + 2400), 0.001, "and advances one sample per 10 µs (2400 cycles) from there");
}

#[test]
fn reboot_preserves_camera_host_settings_and_stream_but_resets_capture() {
    use std::sync::{Arc, Mutex};
    use esp_soc::picture::Picture;
    let mut m = machine();
    m.bus.board = make_board("waveshare-cam").unwrap();
    m.bus.attach_board_devices();
    m.bus.board.set_camera_picture(Picture { w: 2, h: 1, rgb: vec![1, 2, 3, 4, 5, 6] }).unwrap();
    let input = Arc::new(Mutex::new(None));
    m.camera_input = Some(input.clone());
    let period = esp32s3::periph::CPU_HZ / 25;
    let mut debug = esp_soc::DebugFlags::default();
    debug.parse("lcd_cam,wifi,spi,mmio");
    m.set_debug(&debug);
    m.bus.periph.misc.log_unknown = true;
    let cam = &mut m.bus.periph.lcd_cam;
    cam.frame_cycles = period;
    cam.acc = 17;
    cam.frames = 9;
    cam.dropped = 3;
    cam.int_raw = 7;
    cam.set_cam_frame(Some(Arc::new(vec![10, 11])));
    let preview = m.bus.board.camera_preview(2, 1).unwrap();
    m.reboot();
    let cam = &mut m.bus.periph.lcd_cam;
    assert_eq!(cam.frame_cycles, period);
    assert!(cam.lcd_log);
    assert_eq!((cam.acc, cam.frames, cam.dropped, cam.int_raw), (0, 0, 0, 0));
    assert!(cam.cam_frame().is_none());
    assert!(!cam.running());
    assert!(!cam.cam_clock_active());
    assert!(!cam.frame_due(period - 1));
    assert!(cam.frame_due(1));
    assert_eq!(m.bus.board.camera_preview(2, 1).unwrap(), preview);
    assert!(Arc::ptr_eq(m.camera_input.as_ref().unwrap(), &input));
    *input.lock().unwrap() = Some(Picture { w: 2, h: 1, rgb: vec![7, 8, 9, 10, 11, 12] });
    assert!(matches!(m.run(0), Stop::MaxInsns));
    assert_eq!(m.bus.board.camera_preview(2, 1).unwrap(), [7, 8, 9, 10, 11, 12]);
    assert!(input.lock().unwrap().is_none());
    assert!(m.bus.periph.wifi.log);
    assert!(m.bus.periph.spi1.log);
    assert!(m.bus.periph.spi2.log);
    assert!(m.bus.periph.misc.log_all);
    assert!(m.bus.periph.misc.log_unknown);
}

#[test]
fn busy_runs_honor_cycle_ceiling_with_virtual_and_batched_rounds() {
    for peer in [false, true] {
        for batching in [false, true] {
            let mut m = machine();
            m.quantum = 256;
            for core in &mut m.cores { core.set_jit(false); }
            m.vq_max = if batching { 16 } else { 1 };
            m.bb_max = if batching { 16 } else { 1 };
            park(&mut m, 0, IRAM, &SPIN);
            if peer {
                esp_soc::SocBus::load_bytes(&mut m.bus, RESET, &SPIN).unwrap();
                // IDF v5.5.5 components/soc/esp32s3/register/soc/system_reg.h:15-33:
                // CORE_1_CONTROL_0 enables its clock and clears reset/stall.
                m.bus.write32(0x600c_0000, 0b010).unwrap();
            }
            for cycles in [1, 255, 256, 257, 1025, 1] {
                m.max_cycles = m.bus.cycles + cycles;
                assert!(matches!(m.run(u64::MAX), Stop::Halted));
                assert_eq!(m.bus.cycles, m.max_cycles);
            }
            if batching && esp_soc::SocBus::can_defer(&m.bus) {
                assert!(if peer { m.bb_stats[0] } else { m.vq_stats[0] } > 0);
            }
        }
    }
}
