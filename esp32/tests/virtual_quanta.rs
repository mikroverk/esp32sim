//! EX133 on the classic ESP32: a lone busy core runs over several quanta, and everything the guest
//! can see is as with one round per quantum. Every case runs with `vq_max` 1 and 1024, with the JIT
//! and the interpreter, at 40, 160 and 240 MHz (the bus counts 240 MHz cycles).
//!
//! Registers, IDF v5.5.5 components/soc/esp32/register/soc (the same in v4.4.8
//! components/soc/esp32/include/soc): dport_reg.h DPORT_APPCPU_CTRL_A/B 0x2c/0x30 (RESETTING, CLKGATE_EN
//! bit 0), DPORT_CPU_PER_CONF 0x3c, DPORT_CPU_INTR_FROM_CPU_0 0xdc, DPORT_PRO_MAC_INTR_MAP 0x104 and
//! DPORT_APP_MAC_INTR_MAP 0x218 (one word per source); rtc_cntl_reg.h RTC_CNTL_CLK_CONF 0x70, SOC_CLK_SEL
//! 28:27; timer_group_reg.h T0CONFIG 0x0, T0LO 0x4, T0UPDATE 0xc, T0ALARMLO 0x10; gpio_reg.h GPIO_OUT 0x4,
//! GPIO_ENABLE_W1TS 0x24, GPIO_FUNC0_IN_SEL_CFG 0x130 and GPIO_FUNC0_OUT_SEL_CFG 0x530 (one word per signal
//! and pin); io_mux_reg.h IO_MUX_GPIO18 0x70, FUN_IE bit 9; uart_reg.h UART_FIFO 0x0, INT_ENA 0xc (RXFIFO_TOUT
//! bit 8), CLKDIV 0x14, CONF1 0x24 (RX_TOUT_EN bit 31, RX_TOUT_THRHD 30:24); ledc_reg.h HSCH0_CONF0 0x0, DUTY
//! 0x8, CONF1 0xc, LSCH0_CONF0 0xa0, HSTIMER0_CONF 0x140, LSTIMER0_CONF 0x160, CONF 0x190.
use emu_core::{Bus as _, Core as _};
use esp32::{Machine, Stop};
use esp_soc::{board::BoardEdge, uart::UartInput, BoardModel, ScriptAction, SocBus as _};
use xtensa_lx7::state::{sr, vec, TIMER_INTERRUPT};

const CODE: u32 = 0x4008_0400;
const IDLE: u32 = 0x4008_0000;
const VECTORS: u32 = 0x4008_4000;
const DPORT: u32 = 0x3ff0_0000;
const TIMG0: u32 = 0x3ff5_f000;
const GPIO_OUT: u32 = 0x3ff4_4004;
const SPIN: [u8; 3] = [0x06, 0xff, 0xff];       // j .
const NOP: [u8; 2] = [0x3d, 0xf0];              // nop.n
const TIME_A2: [u8; 3] = [0x20, 0xea, 0x03];    // rsr a2, ccount
const WAITI: [u8; 3] = [0x00, 0x70, 0x00];
/// Interrupt sources: TIMG0 T0 level 14, CPU_INTR_FROM_CPU_0 24, UART1 35 (soc/esp32/include/soc/interrupts.h).
const SRC_T0: u32 = 14;
const SRC_IPI: u32 = 24;
const SRC_UART1: u32 = 35;
const UART1: u32 = 0x3ff5_0000;
const LEDC: u32 = 0x3ff5_9000;

/// `op a<t>, a<s>, imm8` with the major opcode's `r` field.
fn mem(r: u8, t: u8, s: u8, imm: u8) -> [u8; 3] { [t << 4 | 2, r << 4 | s, imm] }
fn after(nops: usize, tail: &[&[u8]]) -> Vec<u8> { let mut c = NOP.repeat(nops); for t in tail { c.extend_from_slice(t); } c.extend(SPIN); c }

#[derive(Clone, Copy, Debug)]
struct Mode { jit: bool, clock: u32, busy: usize }
fn modes() -> impl Iterator<Item = Mode> {
    [false, true].into_iter().flat_map(|jit| [0, 1, 2].into_iter().flat_map(move |clock| [0, 1].map(|busy| Mode { jit, clock, busy })))
}

/// `busy` at `code`, the other core asleep, both out of reset, a few rounds into a run.
fn machine(mode: Mode, vq: u64, code: &[u8]) -> Machine {
    let mut m = esp32::machine([0; 6], 4 << 20);
    m.console.capture = true;
    m.script.log = false;
    m.vq_max = 1;
    for c in &mut m.cores { c.set_jit(mode.jit); }
    m.bus.load_bytes(IDLE, &SPIN).unwrap();
    m.bus.load_bytes(0x4000_0400, &SPIN).unwrap();
    m.bus.load_bytes(CODE, code).unwrap();
    for v in [vec::KERNEL, vec::USER] { m.bus.load_bytes(VECTORS + v, &[TIME_A2, SPIN].concat()).unwrap(); }
    m.cores[0].pc = IDLE;
    m.cores[0].ps = 0;
    if mode.clock > 0 {
        m.bus.write32(DPORT + 0x3c, mode.clock).unwrap();
        m.bus.write32(0x3ff4_8070, 1 << 27).unwrap();
    }
    m.bus.write32(DPORT + 0x30, 1).unwrap();
    m.bus.write32(DPORT + 0x2c, 0).unwrap();
    assert!(matches!(m.run(192), Stop::MaxInsns));
    for (i, c) in m.cores.iter_mut().enumerate() {
        (c.pc, c.ps, c.vecbase, c.waiting) = (if i == mode.busy { CODE } else { IDLE }, 0, VECTORS, i != mode.busy);
    }
    m.vq_max = vq;
    m
}
fn route(m: &mut Machine, core: usize, source: u32) {
    m.bus.write32(DPORT + [0x104, 0x218][core] + 4 * source, 1).unwrap();
    m.cores[core].intenable = 1 << 1;
}
/// CPU cycles as the bus counts them.
fn bus_cycles(mode: Mode, cpu: u64) -> u64 { cpu * [12, 3, 2][mode.clock as usize] / 2 }

type Core = (u32, u64, u32, u32, u32, [u32; 8], Vec<u32>, bool);
#[derive(Debug, PartialEq)]
struct Seen { stop: String, cycles: u64, steps: u64, traps: (u64, u64), cores: Vec<Core>, gpio: Vec<(u64, u8, bool)>, console: Vec<u8>, device: Vec<u32>, script: usize, page: Vec<String> }
fn seen(m: &mut Machine, stop: Stop) -> Seen {
    let cores = m.cores.iter().map(|c| (c.ccount, c.insn_count, c.pc, c.ps, c.interrupt, std::array::from_fn(|i| c.epc[i]), c.ar.to_vec(), c.waiting)).collect();
    let (gpio, console) = (m.bus.take_gpio_events(), std::mem::take(&mut m.console.all));
    let steps = m.run_steps();
    let page = m.web.iter().flat_map(|w| w.take_outbox()).map(|(_, d)| String::from_utf8_lossy(&d).into_owned()).collect();
    m.bus.write32(TIMG0 + 0xc, 1).unwrap(); // latch T0
    let device = [TIMG0 + 0x4, 0x3ff4_001c, 0x3ff4_403c].map(|r| m.bus.read32(r).unwrap()).to_vec();
    Seen { stop: format!("{stop:?}"), cycles: m.bus.cycles, steps, traps: (m.exceptions, m.interrupts), cores, gpio, console, device, script: m.script.pos, page }
}
/// Run a case both ways; `check` sees the result once. `runs` says whether virtual runs must have happened.
fn same(what: &str, mode: Mode, code: &[u8], prepare: &dyn Fn(&mut Machine), cpu_cycles: u64, check: &dyn Fn(&Seen)) {
    let [one, many] = [1, 1024].map(|vq| {
        let mut m = machine(mode, vq, code);
        m.bus.observe_gpio(true);
        m.max_cycles = m.bus.cycles + bus_cycles(mode, cpu_cycles);
        prepare(&mut m);
        let stop = m.run(1 << 32);
        assert_eq!(m.vq_stats[1] > 1, vq > 1, "{what} {mode:?}: quanta run ahead {:?}", m.vq_stats);
        seen(&mut m, stop)
    });
    assert_eq!(one, many, "{what} {mode:?}");
    check(&one);
}
const OFFSETS: [usize; 8] = [1, 63, 64, 65, 129, 200, 320, 511];

#[test]
fn a_timer_alarm_inside_a_run_arrives_at_its_round() {
    for mode in modes() {
        for ticks in [70, 71, 96, 97, 160, 333] {
            same("alarm", mode, &SPIN, &|m| {
                route(m, mode.busy, SRC_T0);
                m.bus.write32(TIMG0 + 0x10, ticks).unwrap();
                m.bus.write32(TIMG0, 1 << 31 | 1 << 30 | 2 << 13 | 1 << 11 | 1 << 10).unwrap(); // EN, up, divider 2, level, alarm
            }, 4096, &|s| assert_eq!((s.traps.1, s.cores[mode.busy].2), (1, VECTORS + vec::KERNEL + 3), "{mode:?} {ticks}: the alarm was taken"));
        }
    }
}

#[test]
fn ccompare_of_either_core_arrives_at_its_instruction() {
    for mode in modes() {
        for core in 0..2 {
            for at in OFFSETS {
                same("ccompare", mode, &SPIN, &|m| {
                    let c = &mut m.cores[core];
                    c.intenable = 1 << TIMER_INTERRUPT[0];
                    c.write_sr(sr::CCOMPARE0, c.ccount.wrapping_add(at as u32 + 128));
                }, 2048, &|s| assert_eq!(s.traps.1, 1, "{mode:?} core {core} +{at}"));
            }
        }
    }
}

/// A cross-core interrupt: the store runs in the round it is due in, and wakes the sleeping core there.
#[test]
fn an_interrupt_for_the_sleeping_core_wakes_it_in_the_same_round() {
    for mode in modes() {
        for at in OFFSETS {
            same("ipi", mode, &after(192 + at, &[&mem(6, 5, 3, 0)]), &|m| {
                route(m, 1 - mode.busy, SRC_IPI);
                m.cores[mode.busy].set_ar(3, DPORT + 0xdc);
                m.cores[mode.busy].set_ar(5, 1);
            }, 2048, &|s| assert_eq!((s.traps.1, s.cores[1 - mode.busy].7), (1, false), "{mode:?} +{at}: the other core took it"));
        }
    }
}

/// Reads of a running timer and writes with a timestamp, of every width, on the APB and the AHB address.
#[test]
fn a_register_access_sees_settled_time() {
    let loads: [&[u8]; 6] = [&mem(2, 6, 3, 1), &mem(0, 6, 3, 5), &mem(1, 6, 3, 2), &mem(9, 6, 3, 2), &[0x68, 0x13], &[0x04, 0x03, 0x80]]; // T0LO
    assert_eq!(xtensa_lx7::decode(CODE, [0x68, 0x13, 0, 0]).op, xtensa_lx7::Op::L32iN);
    assert_eq!(xtensa_lx7::decode(CODE, [0x04, 0x03, 0x80, 0]).op, xtensa_lx7::Op::Mac16);
    let stores = [mem(6, 5, 4, 0), mem(4, 5, 4, 0), mem(5, 5, 4, 0)];
    for mode in modes() {
        for at in [1, 63, 64, 65, 200] {
            for alias in [0, 0x6000_0000u32.wrapping_sub(0x3ff4_0000)] {
                for (n, load) in loads.iter().enumerate() {
                    // latch T0; read it; time; drive GPIO; time; again after a while
                    let one = [&mem(6, 5, 3, 0xc / 4), *load, &TIME_A2, &stores[n % 3][..], &TIME_A2].concat();
                    let code = after(192 + at, &[&one, &NOP.repeat(150), &one]);
                    same("register", mode, &code, &|m| {
                        m.bus.write32(TIMG0, 1 << 31 | 1 << 30 | 1 << 13).unwrap();
                        m.bus.write32(0x3ff4_4020, 0xff).unwrap(); // GPIO_ENABLE
                        let c = &mut m.cores[mode.busy];
                        c.set_ar(3, TIMG0.wrapping_add(alias));
                        c.set_ar(4, GPIO_OUT.wrapping_add(alias));
                        c.set_ar(5, 0x20);
                    }, 2048, &|s| {
                        assert_eq!(s.traps, (0, 0), "{mode:?} load {n} +{at} alias {alias:#x}: no guest exception");
                        assert!(!s.gpio.is_empty(), "{mode:?} load {n} +{at}: the store reached GPIO");
                        if n == 0 { assert_ne!(s.cores[mode.busy].6[6], 0, "the timer runs"); }
                    });
                }
            }
        }
    }
}

/// The host's side: script events, a cycle limit and an instruction limit fall inside a run.
#[test]
fn host_events_and_limits_fall_in_their_rounds() {
    for mode in modes() {
        for at in OFFSETS {
            let now = |m: &Machine, cpu: u64| m.bus.cycles + bus_cycles(mode, cpu);
            same("script", mode, &SPIN, &|m| {
                m.script.events = vec![(now(m, 200 + at as u64), ScriptAction::Serial("event".into())), (now(m, 900 + at as u64), ScriptAction::Stop)];
            }, 1 << 20, &|s| assert_eq!((s.script, s.device[1] & 0xff), (2, 5), "{mode:?}: the bytes wait in the UART"));
            same("cycles", mode, &SPIN, &|m| m.max_cycles = now(m, 300 + at as u64) + at as u64 % 7, 1, &|s| assert_eq!(s.stop, "Halted"));
        }
        // the budget of `run`, in pieces
        let [one, many] = [1, 1024].map(|vq| {
            let mut m = machine(mode, vq, &SPIN);
            let stops: Vec<_> = [100, 1000, 64, 333, 5000].map(|n| { assert!(matches!(m.run(n), Stop::MaxInsns)); (m.bus.cycles, m.run_steps(), m.insns()) }).to_vec();
            (stops, seen(&mut m, Stop::MaxInsns))
        });
        assert_eq!(one, many, "{mode:?}");
    }
}

/// `--exit-on` ends a run where the console is drained: at a 64Ki boundary of the scheduling counter.
#[test]
fn exit_on_ends_the_run_at_the_same_drain() {
    for mode in modes() {
        for at in OFFSETS {
            let start = std::cell::Cell::new(0);
            same("exit-on", mode, &after(at, &[&mem(6, 5, 3, 0)]), &|m| { // UART0 FIFO
                m.host.exit_on = Some(b"3".to_vec());
                m.cores[mode.busy].set_ar(3, 0x3ff4_0000);
                m.cores[mode.busy].set_ar(5, 0x33);
                start.set(m.bus.cycles);
            }, 1 << 20, &|s| assert_eq!((s.cycles - start.get(), &s.console[..]), (bus_cycles(mode, 1 << 16), &b"3"[..]), "{mode:?} +{at}"));
        }
    }
}

#[test]
fn a_stop_or_waiti_inside_a_run_keeps_its_round() {
    for mode in modes() {
        for at in OFFSETS {
            same("illegal", mode, &after(192 + at, &[&[0, 0, 0]]), &|m| m.dbg.stop_after_exceptions = 1, 4096, &|s| assert_eq!(s.stop, "Exceptions(1)"));
            for wake in [1, 2, 63, 65] {
                same("waiti", mode, &after(192 + at, &[&WAITI]), &|m| {
                    let c = &mut m.cores[mode.busy];
                    c.intenable = 1 << TIMER_INTERRUPT[0];
                    c.write_sr(sr::CCOMPARE0, c.ccount.wrapping_add((193 + at + wake) as u32));
                }, 4096, &|s| assert_eq!(s.traps.1, 1, "{mode:?} +{at}+{wake}"));
            }
        }
    }
}

/// The Wi-Fi MAC writes a beacon into guest memory. A core that polls the descriptor there, with no
/// register access, sees it in the same round. The receive descriptor and registers as in
/// `esp32/src/wifi.rs`; DPORT_WIFI_CLK_EN 0xcc (IDF v5.5.5 dport_reg.h:1031, 1039-1043).
#[test]
fn a_frame_written_to_memory_is_seen_in_its_round() {
    const DESC: u32 = 0x3ffb_0000;
    // l32i a2,a3,0; bbci a2,30,-3-4; rsr a2,ccount; j .
    let code = [&mem(2, 2, 3, 0)[..], &[0xe7, 0x72, 0xf9], &TIME_A2, &SPIN].concat();
    assert_eq!(xtensa_lx7::decode(CODE + 3, [0xe7, 0x72, 0xf9, 0]).op, xtensa_lx7::Op::Bbci);
    for mode in modes().filter(|m| m.clock == 1) {
        same("beacon", mode, &code, &|m| {
            m.bus.attach_wifi(esp_soc::wifi::ApConfig::parse("").unwrap(), None).unwrap();
            m.bus.write32(DPORT + 0xcc, 0x406).unwrap();
            for (i, w) in [1 << 31 | 1600, DESC + 0x100, 0].into_iter().enumerate() { m.bus.write32(DESC + 4 * i as u32, w).unwrap(); }
            esp_periph::Device::write(&mut m.bus.periph.wifi, 0x088, DESC);
            esp_periph::Device::write(&mut m.bus.periph.wifi, 0x084, 1 << 31);
            m.cores[mode.busy].set_ar(3, DESC);
        }, 200_000 * 160, &|s| assert_eq!(s.cores[mode.busy].2, CODE + 9, "{mode:?}: the core saw the frame"));
    }
}

/// Host-side watchers of rounds keep single rounds: observers, real-time pacing, function probes. The
/// page's display push does not, and comes at the same cycle.
#[test]
fn hosts_that_watch_rounds_keep_them() {
    struct Each(u32);
    impl esp_soc::Observer<esp32::Esp32> for Each { fn name(&self) -> &'static str { "each" } fn wants(&self) -> esp_soc::Wants { esp_soc::Wants(self.0) } }
    let mode = Mode { jit: true, clock: 1, busy: 0 };
    let ahead = |prepare: &dyn Fn(&mut Machine)| { let mut m = machine(mode, 1024, &SPIN); prepare(&mut m); m.run(10_000); m.vq_stats[0] };
    assert!(ahead(&|_| {}) > 0);
    for w in [esp_soc::Wants::ROUND, esp_soc::Wants::INSN, esp_soc::Wants::BLOCK, esp_soc::Wants::TRAP, esp_soc::Wants::IRQ] {
        assert_eq!(ahead(&|m| m.add_observer(Box::new(Each(w.0)))), 0, "observer {w:?}");
    }
    assert_eq!(ahead(&|m| m.rt.enabled = true), 0, "real-time pacing");
    assert_eq!(ahead(&|m| { m.fn_probes.insert(CODE, "spin".into()); }), 0, "function probes");
    same("web", mode, &SPIN, &|m| m.web = Some(esp_soc::web::WebServer::queued()), 20_000_000, &|s| assert!(s.page.len() > 3, "pushes were due: {:?}", s.page));
}

/// One byte on GPIO18 at a cycle the board names as its deadline.
struct Wire { at: u64, sent: bool }
impl BoardModel for Wire {
    fn name(&self) -> &'static str { "wire" }
    fn uses_uart_pins(&self) -> bool { true }
    fn next_deadline(&self) -> Option<u64> { Some(self.at + if self.sent { 1 << 40 } else { 0 }) }
    fn uart_rx(&mut self, cycle: u64) -> Vec<UartInput> {
        if self.sent || cycle < self.at { return Vec::new(); }
        self.sent = true;
        vec![UartInput::new(18, 1_000_000, vec![0x55])]
    }
}
/// The receive timeout counts from the round a board's byte arrives in, not from the start of the run that ends there.
#[test]
fn a_byte_from_a_board_starts_its_own_idle_count() {
    const TOUT: u64 = 80 * 240; // 10 units of eight bit times at 1 Mbaud
    for mode in modes() {
        for at in OFFSETS {
            let arrives = std::cell::Cell::new(0);
            same("board byte", mode, &SPIN, &|m| {
                route(m, mode.busy, SRC_UART1);
                m.bus.write32(0x3ff4_9070, 1 << 9).unwrap();
                m.bus.write32(0x3ff4_4130 + 4 * 17, 0x80 | 18).unwrap(); // U1RXD from GPIO18
                m.bus.write32(UART1 + 0x14, 80).unwrap(); // the model takes APB as 80 MHz here at every clock
                m.bus.write32(UART1 + 0x24, 1 << 31 | 10 << 24 | 0x60).unwrap();
                m.bus.write32(UART1 + 0xc, 1 << 8).unwrap();
                arrives.set(m.bus.cycles + bus_cycles(mode, 4096 + at as u64));
                m.bus.board = Box::new(Wire { at: arrives.get(), sent: false });
                m.bus.attach_board_devices();
                m.cores[mode.busy].ccount = 0;
            }, 4096 + 1024 + TOUT, &|s| {
                assert_eq!(s.traps.1, 1, "{mode:?} +{at}: the timeout was taken");
                let taken = bus_cycles(mode, u64::from(s.cores[mode.busy].6[2]));
                let due = bus_cycles(mode, 4096 + at as u64) + TOUT;
                assert!((due..due + bus_cycles(mode, 256)).contains(&taken), "{mode:?} +{at}: the timeout at {taken}, due at {due}");
            });
        }
    }
}

/// A PWM channel on `pin`, ten bits at 1 MHz (REF_TICK): `duty`, or a fade from it by `CONF1`.
fn pwm(m: &mut Machine, pin: u32, low_speed: bool, duty: u32, conf1: u32) {
    let (channel, timer, signal, latch) = if low_speed { (0xa0, 0x160, 79, 1 << 4) } else { (0, 0x140, 71, 0) };
    let on = m.bus.read32(DPORT + 0xc0).unwrap();
    m.bus.write32(DPORT + 0xc0, on | 1 << 11).unwrap(); // DPORT_LEDC_CLK_EN
    m.bus.write32(LEDC + timer, 10 | 256 << 5 | if low_speed { 1 << 26 } else { 0 }).unwrap();
    m.bus.write32(0x3ff4_4530 + 4 * pin, signal).unwrap();
    m.bus.write32(0x3ff4_4024, 1 << pin).unwrap();
    m.bus.write32(LEDC + channel, 1 << 2 | latch).unwrap(); // SIG_OUT_EN
    m.bus.write32(LEDC + channel + 0x8, duty << 4).unwrap();
    m.bus.write32(LEDC + channel + 0xc, 1 << 31 | conf1).unwrap();
    m.bus.write32(LEDC + channel, 1 << 2 | latch).unwrap();
}
const PERIOD: u64 = 1024 * 240; // of `pwm`, in bus cycles
/// HSCH0_CONF1 below DUTY_START: DUTY_INC 30, DUTY_NUM 29:20, DUTY_CYCLE 19:10, DUTY_SCALE 9:0.
const PLAIN: u32 = 1 << 30 | 1 << 20 | 1 << 10;
const FADE_UP: u32 = 1 << 30 | 3 << 20 | 2 << 10 | 100;
const FADE_DOWN: u32 = 3 << 20 | 2 << 10 | 100;
/// (channel duty, CONF1, periods to run)
const CHANGES: [(u32, u32, u64); 3] = [(400, PLAIN, 3), (0, FADE_UP, 9), (300, FADE_DOWN, 9)];

/// A new duty takes effect at its timer's wrap, with no interrupt enabled for it.
#[test]
fn a_pwm_duty_reaches_the_pin_at_its_wrap() {
    for mode in modes() {
        for low_speed in [false, true] {
            for (duty, conf1, periods) in CHANGES {
                same("duty", mode, &SPIN, &|m| pwm(m, 18, low_speed, duty, conf1), PERIOD * periods / bus_cycles(mode, 2) * 2,
                    &|s| assert!(s.gpio.iter().any(|&(_, pin, level)| pin == 18 && level), "{mode:?} {duty} {conf1:#x}: the pin rises {:?}", s.gpio));
            }
        }
    }
}

/// A wheel that turns with the duty on GPIO18 and gives encoder edges on GPIO19. Standing still it names no time.
#[derive(Default)]
struct Wheel { duty: u32, level: bool, next: Option<u64>, edges: Vec<BoardEdge> }
impl BoardModel for Wheel {
    fn name(&self) -> &'static str { "wheel" }
    fn next_deadline(&self) -> Option<u64> { self.next }
    fn advance_inputs_with_clock(&mut self, cycle: u64, clock: &dyn Fn(u8) -> Option<(f64, u32)>) {
        while let Some(at) = self.next.filter(|&at| at <= cycle) {
            self.level = !self.level;
            self.edges.push(BoardEdge { cycle: at, pin: 19, level: self.level });
            self.next = (self.duty > 0).then(|| at + 100_000 - u64::from(self.duty));
        }
        self.duty = clock(18).map_or(0, |(_, duty)| duty);
        if self.duty > 0 && self.next.is_none() { self.next = Some(cycle + 10_000); }
    }
    fn take_edges(&mut self) -> Vec<BoardEdge> { std::mem::take(&mut self.edges) }
}
/// A board sees a new duty in the round after the one it took effect in.
#[test]
fn a_board_sees_a_new_duty_in_its_round() {
    for mode in modes() {
        for (duty, conf1, periods) in CHANGES {
            same("wheel", mode, &SPIN, &|m| {
                pwm(m, 18, false, duty, conf1);
                m.bus.board = Box::<Wheel>::default();
                m.bus.attach_board_devices();
            }, PERIOD * periods / bus_cycles(mode, 2) * 2, &|s| {
                let edges = s.gpio.iter().filter(|e| e.1 == 19).count();
                assert!(edges > 3, "{mode:?} {duty} {conf1:#x}: the wheel turns, {edges} edges");
            });
        }
    }
}

type Start = fn(&mut esp32::bus::SocBus);/// The rover's wheel model steps every millisecond; the duty of its left motor rises at every wrap.
#[test]
fn the_rover_board_turns_its_wheel_the_same() {
    for mode in modes().filter(|m| m.clock == 2 && m.busy == 0) {
        same("rover", mode, &SPIN, &|m| {
            m.bus.board = esp32::board::make_board("waveshare-ros-driver").unwrap();
            m.bus.attach_board_devices();
            m.bus.write32(GPIO_OUT, 1 << 21).unwrap(); // AIN1 high, AIN2 low: forward
            m.bus.write32(0x3ff4_4024, 1 << 21 | 1 << 17).unwrap();
            pwm(m, 25, false, 300, 1 << 30 | 40 << 20 | 1 << 10 | 15);
        }, 60 * PERIOD, &|s| {
            let edges = s.gpio.iter().filter(|e| matches!(e.1, 34 | 35)).count();
            assert!(edges > 20, "{mode:?}: {edges} encoder edges");
        });
    }
}

struct Silent;
impl BoardModel for Silent { fn name(&self) -> &'static str { "silent" } fn uses_uart_pins(&self) -> bool { true } }
/// A device that names no time keeps single rounds; the Wi-Fi link names its own.
#[test]
fn a_bus_with_an_untimed_device_does_not_run_ahead() {
    let wifi: Start = |b| { b.write32(DPORT + 0xcc, 0x406).unwrap(); b.attach_wifi(esp_soc::wifi::ApConfig::parse("").unwrap(), None).unwrap(); };
    // the same register writes as in tests/idle_skip.rs
    let cases: [(&str, Start); 6] = [
        ("RTC watchdog", |b| { b.write32(0x3ff4_80a4, 0x50d8_3aa1).unwrap(); b.write32(0x3ff4_8090, 1000).unwrap(); b.write32(0x3ff4_808c, 1 << 31 | 3 << 28).unwrap(); }),
        ("I2S DMA", |b| { b.write32(DPORT + 0xc0, 1 << 4).unwrap(); b.write32(0x3ff4_f034, 1 << 29).unwrap(); }),
        ("MCPWM", |b| b.write32(DPORT + 0xc0, 1 << 17).unwrap()),
        ("deep sleep", |b| { b.write32(0x3ff4_8084, 1 << 31).unwrap(); b.write32(0x3ff4_8018, 1 << 31).unwrap(); }),
        ("a held UART interrupt", |b| b.write32(0x3ff4_000c, 1).unwrap()),
        ("a board on the UART pins that names no time", |b| { b.board = Box::new(Silent); b.attach_board_devices(); }),
    ];
    for (name, start) in cases {
        let mut b = esp32::bus::SocBus::new(4 << 20, [0; 6]);
        assert!(b.run_ahead_limit() > 1 << 16, "a quiet bus");
        start(&mut b);
        assert!(b.run_ahead_limit() <= 1, "{name}: {}", b.run_ahead_limit());
    }
    let mut b = esp32::bus::SocBus::new(4 << 20, [0; 6]);
    wifi(&mut b);
    b.tick(64);
    assert!(b.run_ahead_limit() > 64, "between beacons");
    b.periph.wifi.tx_pending.push((0, 0));
    assert_eq!(b.run_ahead_limit(), 0, "a frame to send");
}
