//! S3 windowed-Xtensa calling glue for the virtual VHCI controller.
use crate::bus::{SocBus, DRAM_HIGH, DRAM_LOW};
use emu_core::Bus;
use esp_soc::ble::vhci::{Abi, Ble, VhciBus, XTENSA_CODE as CODE};
use xtensa_lx7::decode::{decode, Op};

pub fn intercept(cpu: &mut xtensa_lx7::Cpu, bus: &mut SocBus) -> bool {
    esp_soc::ble::vhci::intercept(cpu, bus, |cpu, pc| {
        cpu.pc = pc;
        cpu.insn_count += 1;
        emu_core::Core::advance_cycles(cpu, 1);
    })
}

impl VhciBus for SocBus {
    fn abi() -> Abi { Abi { code: CODE, ram: DRAM_LOW..DRAM_HIGH, hz: crate::periph::CPU_HZ, config_mode: None } }
    fn ble(&mut self) -> &mut Ble { &mut self.ble }
    fn valid_callback(&mut self, pc: u32) -> bool { self.fetch(pc).is_ok_and(|bytes| decode(pc, bytes).op == Op::Entry) }
    fn flash_offset(&mut self, pc: u32) -> Option<usize> { self.flash_off(pc) }
    fn ble_debug(&self) -> bool { self.debug.has("ble") }
    fn valid_packet_range(&self, address: u32, len: usize) -> bool {
        use crate::bus::{DBUS_LOW, DBUS_HIGH, MMU_INVALID, MMU_SPIRAM};
        let Some(end) = address.checked_add(len as u32) else { return false };
        if address >= DRAM_LOW && end <= DRAM_HIGH { return true; }
        if len == 0 || address < DBUS_LOW || end > DBUS_HIGH { return false; }
        let first = ((address - DBUS_LOW) >> 16) as usize;
        let last = ((end - 1 - DBUS_LOW) >> 16) as usize;
        self.mmu[first..=last].iter().all(|entry| {
            entry & (MMU_INVALID | MMU_SPIRAM) == MMU_SPIRAM
                && ((entry & 0x3fff) as usize + 1) * 0x10000 <= self.psram.len()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::Core;
    use esp_soc::ble::vhci::{install, INIT, TASK};
    use std::collections::HashMap;
    use xtensa_lx7::Cpu;
    const INVALID_ARG: u32 = 0x102;
    use xtensa_lx7::state::ps;

    const BASE: u32 = 0x4038_8000;
    const RETURN: u32 = 0x4038_9000;
    const SEND_CB: u32 = BASE + 0x700;
    const RECV_CB: u32 = BASE + 0x710;

    fn fixture() -> (SocBus, HashMap<String, u32>) {
        let mut bus = SocBus::new(0x400000, 0, [0; 6]);
        let symbols: HashMap<String, u32> = [
            ("esp_bt_controller_init", BASE),
            ("xTaskCreatePinnedToCore", BASE + 0x400),
            ("vTaskDelay", BASE + 0x500),
            ("esp_bt_controller_get_status", BASE + 0x600),
            ("esp_bt_controller_enable", BASE + 0x610),
            ("esp_vhci_host_check_send_available", BASE + 0x620),
            ("esp_vhci_host_send_packet", BASE + 0x630),
            ("esp_vhci_host_register_callback", BASE + 0x640),
            ("esp_bt_controller_deinit", BASE + 0x650),
            ("_bt_controller_bss_start", 0x3fc9_0000),
            ("_bt_controller_bss_end", 0x3fc9_1000),
        ]
        .into_iter()
        .map(|(n, a)| (n.into(), a))
        .collect();
        for &pc in symbols.values().filter(|&&pc| pc >= BASE) { bus.load_bytes(pc, &[0x36, 0x41, 0, 0x90, 0, 0]).unwrap(); }
        for pc in [SEND_CB, RECV_CB] { bus.load_bytes(pc, &[0x36, 0x41, 0, 0x90, 0, 0]).unwrap(); }
        bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap();
        (bus, symbols)
    }

    fn caller(pc: u32, arg: u32) -> Cpu {
        let mut cpu = Cpu::new(0);
        cpu.ps = ps::WOE | ps::UM | (2 << ps::CALLINC_SHIFT);
        cpu.windowbase = 0;
        cpu.windowstart = 1;
        cpu.pc = pc;
        cpu.set_ar(1, 0x3fcf_0000);
        cpu.set_ar(8, (2 << 30) | (RETURN & 0x3fff_ffff));
        cpu.set_ar(10, arg);
        cpu
    }

    #[test]
    fn trampoline_creates_guest_task_with_windowed_abi_and_returns_esp_ok() {
        let (mut bus, _) = fixture();
        let mut cpu = caller(BASE, DRAM_LOW);
        assert!(intercept(&mut cpu, &mut bus));
        let mut created = false;
        for _ in 0..100 {
            if cpu.pc == RETURN { break; }
            if cpu.pc == bus.ble.create {
                let args: Vec<u32> = (0..6).map(|n| cpu.arg(&mut bus, n)).collect();
                assert_eq!(args, [BASE + TASK, bus.ble.buffer + 4, 4096, 0, 23, 0]);
                assert_eq!(bus.read32_unpriced(cpu.get_ar(1)).unwrap(), 0, "core ID is seventh stack argument");
                cpu.return_from_stub(&mut bus, 1);
                created = true;
            } else if !intercept(&mut cpu, &mut bus) { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert!(created);
        assert_eq!(cpu.pc, RETURN);
        assert_eq!(cpu.get_ar(10), 0);
        assert_eq!(cpu.windowbase, 0);
        assert_eq!(bus.ble.status, 1);
        assert!(bus.ble.task_created);
        let hooks = bus.ble.hooks.clone();
        bus.ble.reset(0, crate::periph::CPU_HZ);
        assert_eq!(bus.ble.status, 0);
        assert!(!bus.ble.task_created);
        assert_eq!(bus.ble.hooks, hooks);
    }

    /// A BLE-only chip's init takes BLE alone (IDF v5.3.6 components/bt/controller/esp32c3/bt.c:1823,
    /// which the S3 builds too), so its enable takes 1 and nothing else (bt.c:2073).
    #[test]
    fn enable_takes_ble_only() {
        let call = |bus: &mut SocBus, pc: u32, arg: u32| { let mut cpu = caller(pc, arg); assert!(intercept(&mut cpu, bus)); cpu.get_ar(10) };
        let (mut bus, symbols) = fixture();
        bus.ble.task_created = true;
        assert_eq!(call(&mut bus, BASE, DRAM_LOW), 0);
        assert_eq!(bus.ble.mode, 1);
        for mode in [0, 2, 3] { assert_eq!(call(&mut bus, symbols["esp_bt_controller_enable"], mode), INVALID_ARG, "enable {mode}"); }
        assert_eq!(bus.ble.status, 1);
        assert_eq!(call(&mut bus, symbols["esp_bt_controller_enable"], 1), 0);
        assert_eq!(bus.ble.status, 2);
    }

    #[test]
    fn guest_task_calls_receive_and_send_ready_then_delays() {
        let (mut bus, _) = fixture();
        install(&mut bus).unwrap();
        bus.ble.status = 2;
        bus.ble.callbacks = [SEND_CB, RECV_CB];
        bus.ble.send_ready = true;
        bus.ble.session.send(&[1, 3, 12, 0]);
        let mut cpu = caller(BASE + TASK, 0);
        let (mut received, mut ready, mut delayed) = (false, false, false);
        for _ in 0..100 {
            if cpu.pc == RECV_CB {
                let (ptr, len) = (cpu.arg(&mut bus, 0), cpu.arg(&mut bus, 1));
                let bytes: Vec<u8> = (0..len).map(|i| bus.read8_unpriced(ptr + i).unwrap()).collect();
                assert_eq!(bytes, [4, 14, 4, 1, 3, 12, 0]);
                cpu.return_from_stub(&mut bus, 0);
                received = true;
            } else if cpu.pc == SEND_CB {
                assert!(delayed, "host must run after receiving a packet");
                cpu.return_from_stub(&mut bus, 0);
                ready = true;
            } else if cpu.pc == bus.ble.delay {
                assert_eq!(cpu.arg(&mut bus, 0), 1);
                delayed = true;
                if ready { break; }
                cpu.return_from_stub(&mut bus, 0);
            } else if !intercept(&mut cpu, &mut bus) { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert!(received && ready && delayed);
    }

    #[test]
    fn invalid_guest_buffers_and_missing_symbols_are_rejected() {
        let (mut bus, mut symbols) = fixture();
        let mut cpu = caller(symbols["esp_vhci_host_register_callback"], 0xffff_fffc);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.get_ar(10), INVALID_ARG);
        let table = 0x3fc9_2000;
        bus.load_bytes(table, &SEND_CB.to_le_bytes()).unwrap();
        bus.load_bytes(table + 4, &RECV_CB.to_le_bytes()).unwrap();
        let mut cpu = caller(symbols["esp_vhci_host_register_callback"], table);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.get_ar(10), 0, "a static callback table can live in DROM");
        assert_eq!(bus.ble.callbacks, [SEND_CB, RECV_CB]);
        symbols.remove("vTaskDelay");
        assert!(bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap_err().contains("vTaskDelay"));
    }

    #[test]
    fn machine_dispatches_chip_hooks_as_function_boundaries() {
        struct SingleStep;
        impl esp_soc::Observer<crate::S3> for SingleStep {
            fn name(&self) -> &'static str { "single-step" }
            fn wants(&self) -> esp_soc::Wants { esp_soc::Wants::INSN }
        }
        for single_step in [false, true] {
            let (bus, symbols) = fixture();
            let mut m = esp_soc::Machine::<crate::S3>::new([0; 6], bus);
            m.quantum = 1;
            if single_step { m.add_observer(Box::new(SingleStep)); }
            m.bus.ble.status = 2;
            m.cores[0] = caller(symbols["esp_bt_controller_get_status"], 0);
            assert!(matches!(m.run(1), esp_soc::Stop::MaxInsns));
            assert_eq!(m.cores[0].pc, RETURN);
            assert_eq!(m.cores[0].get_ar(10), 2);
        }
    }

    /// The guest sends an H4 packet through `esp_vhci_host_send_packet`, as its host stack does;
    /// the hook drains the peer's log, as every guest send does.
    fn guest_sends(bus: &mut SocBus, symbols: &HashMap<String, u32>, packet: &[u8]) {
        let data = DRAM_LOW + 0x2000;
        bus.load_bytes(data, packet).unwrap();
        let mut cpu = caller(symbols["esp_vhci_host_send_packet"], data);
        cpu.set_ar(11, packet.len() as u32);
        assert!(intercept(&mut cpu, bus));
    }

    /// A page's first `att` makes it the raw session's host before the command runs: the guest's
    /// answer and its end of the link, both before the next push, reach the page as `ble-att`
    /// messages instead of the `[ble]` lines the guest's sends drain.
    #[test]
    fn a_web_page_hosts_raw_att_from_its_first_command() {
        use esp_soc::SocBus as _;
        const LOOP: u32 = BASE + 0x800;
        let (mut bus, symbols) = fixture();
        bus.ble_keep_log();
        bus.ble.status = 2;
        bus.ble.callbacks = [SEND_CB, RECV_CB];
        guest_sends(&mut bus, &symbols, &[1, 0x0a, 0x20, 1, 1]);
        bus.load_bytes(LOOP, &[0x06, 0xff, 0xff]).unwrap(); // j .
        let mut m = esp_soc::Machine::<crate::S3>::new([0; 6], bus);
        let web = esp_soc::web::WebServer::queued();
        m.web = Some(web.clone());
        m.cores[0] = caller(LOOP, 0);
        web.push_incoming(r#"{"t":"ble","command":"connect"}"#.into());
        web.push_incoming(r#"{"t":"ble","command":"att 0a0300"}"#.into());
        m.run(0);
        assert!(m.bus.ble.session.is_connected());
        while m.bus.ble.session.pop_packet().is_some() {}
        guest_sends(&mut m.bus, &symbols, &[2, 1, 0x20, 7, 0, 3, 0, 4, 0, 0x0b, b'h', b'i']);
        guest_sends(&mut m.bus, &symbols, &[1, 0x06, 0x04, 3, 1, 0, 0x13]);
        let lines: Vec<_> = std::iter::from_fn(|| m.bus.ble_log_take()).collect();
        assert!(lines.iter().any(|l| l.ends_with(" disconnected")), "{lines:?}");
        assert!(lines.iter().all(|l| !l.contains("att-rx")), "{lines:?}");
        m.bus.cycles += crate::periph::CPU_HZ;
        m.run(1);
        let texts: Vec<String> = web.take_outbox().into_iter().filter(|(kind, _)| *kind == 1).map(|(_, d)| String::from_utf8(d).unwrap()).collect();
        let att: Vec<&str> = texts.iter().map(String::as_str).filter(|t| t.contains("ble-att")).collect();
        assert_eq!(att, [r#"{"t":"ble-att","pdu":"0b6869"}"#, r#"{"t":"ble-att","event":"disconnected"}"#], "{texts:?}");
        assert_eq!(texts.iter().filter(|t| t.contains(r#""ok":true"#)).count(), 2, "{texts:?}");
    }

    /// A page's `att` refused at parsing makes it nothing: the raw events of a session a script
    /// line starts afterwards stay `[ble] att-rx` lines and reach no page.
    #[test]
    fn a_web_page_whose_att_is_malformed_does_not_become_the_host() {
        use esp_soc::SocBus as _;
        const LOOP: u32 = BASE + 0x800;
        let (mut bus, symbols) = fixture();
        bus.ble_keep_log();
        bus.ble.status = 2;
        bus.ble.callbacks = [SEND_CB, RECV_CB];
        guest_sends(&mut bus, &symbols, &[1, 0x0a, 0x20, 1, 1]);
        bus.load_bytes(LOOP, &[0x06, 0xff, 0xff]).unwrap(); // j .
        let mut m = esp_soc::Machine::<crate::S3>::new([0; 6], bus);
        let web = esp_soc::web::WebServer::queued();
        m.web = Some(web.clone());
        m.cores[0] = caller(LOOP, 0);
        web.push_incoming(r#"{"t":"ble","command":"connect"}"#.into());
        web.push_incoming(r#"{"t":"ble","command":"att zz"}"#.into());
        m.run(0);
        assert!(m.bus.ble.session.is_connected());
        m.bus.ble_command("att 0a0300").unwrap();
        while m.bus.ble.session.pop_packet().is_some() {}
        guest_sends(&mut m.bus, &symbols, &[2, 1, 0x20, 7, 0, 3, 0, 4, 0, 0x0b, b'h', b'i']);
        let lines: Vec<_> = std::iter::from_fn(|| m.bus.ble_log_take()).collect();
        assert!(lines.iter().any(|l| l.ends_with(" att-rx 0b6869")), "{lines:?}");
        m.bus.cycles += crate::periph::CPU_HZ;
        m.run(1);
        let texts: Vec<String> = web.take_outbox().into_iter().filter(|(kind, _)| *kind == 1).map(|(_, d)| String::from_utf8(d).unwrap()).collect();
        assert!(texts.iter().all(|t| !t.contains("ble-att")), "{texts:?}");
        let refused = r#"{"t":"ble-command","ok":false,"error":"ATT requires 1 to 517 bytes of hexadecimal data"}"#;
        assert!(texts.iter().any(|t| t == refused), "{texts:?}");
    }

    /// One ATT PDU from the guest's host on the buffers it holds, as a host honoring its credits
    /// sends: with none left, it takes what the controller returned, and with none returned, it is
    /// congested and sends nothing.
    fn guest_att(m: &mut esp_soc::Machine<crate::S3>, symbols: &HashMap<String, u32>, held: &mut usize, att: &[u8]) -> bool {
        if *held == 0 {
            let credits = std::iter::from_fn(|| m.bus.ble.session.pop_packet()).filter(|p| p[..2] == [4, 0x13]);
            *held = credits.map(|p| u16::from_le_bytes([p[6], p[7]]) as usize).sum();
            if *held == 0 { return false }
        }
        let mut packet = vec![2, 1, 0x20, att.len() as u8 + 4, 0, att.len() as u8, 0, 4, 0];
        packet.extend_from_slice(att);
        guest_sends(&mut m.bus, symbols, &packet);
        *held -= 1;
        true
    }

    /// A native page that cannot take the raw ATT events yet (none is connected now): 37 of an
    /// ended link wait across the reconnect. The next link's first answer joins them at once, not
    /// a `[ble]` line; the guest gets that link's whole window before its credits wait, so the
    /// backlog charges it nothing and nothing is lost; and a reboot ends it after its events. A
    /// page that takes them then receives every one, in order.
    #[test]
    fn a_native_page_gets_an_ended_links_backlog_and_the_next_link_in_order_with_nothing_lost() {
        use esp_soc::ble::peer::ATT_RX_WINDOW;
        use esp_soc::SocBus as _;
        const LOOP: u32 = BASE + 0x800;
        const ADVERTISE: [u8; 5] = [1, 0x0a, 0x20, 1, 1];
        let (mut bus, symbols) = fixture();
        bus.ble_keep_log();
        bus.ble.status = 2;
        bus.ble.callbacks = [SEND_CB, RECV_CB];
        guest_sends(&mut bus, &symbols, &ADVERTISE);
        bus.load_bytes(LOOP, &[0x06, 0xff, 0xff]).unwrap(); // j .
        let mut m = esp_soc::Machine::<crate::S3>::new([0; 6], bus);
        let web = esp_soc::web::WebServer::queued();
        web.shared.lock().unwrap().queue = false;
        m.web = Some(web.clone());
        m.cores[0] = caller(LOOP, 0);
        let push = |m: &mut esp_soc::Machine<crate::S3>| { m.bus.cycles += crate::periph::CPU_HZ; m.run(1); };
        let quiet = |m: &mut esp_soc::Machine<crate::S3>| {
            let lines: Vec<_> = std::iter::from_fn(|| m.bus.ble_log_take()).collect();
            assert!(lines.iter().all(|l| !l.contains("att-rx")), "{lines:?}");
            lines
        };
        // The first link: the page's first `att`, the guest's answer at once, 36 notifications.
        web.push_incoming(r#"{"t":"ble","command":"connect"}"#.into());
        web.push_incoming(r#"{"t":"ble","command":"att 0a0300"}"#.into());
        m.run(0);
        assert!(m.bus.ble.session.is_connected());
        while m.bus.ble.session.pop_packet().is_some() {}
        let mut held = 8;
        assert!(guest_att(&mut m, &symbols, &mut held, &[0x0b, b'h', b'i']));
        for i in 0..36 { assert!(guest_att(&mut m, &symbols, &mut held, &[0x1b, 5, 0, i])); }
        guest_sends(&mut m.bus, &symbols, &[1, 0x06, 0x04, 3, 1, 0, 0x13]);
        push(&mut m);
        assert!(quiet(&mut m).iter().any(|l| l.ends_with(" disconnected")));
        // The next link: its buffers are free again (Core 5.4 Vol 4 Part E 4.3).
        guest_sends(&mut m.bus, &symbols, &ADVERTISE);
        web.push_incoming(r#"{"t":"ble","command":"connect"}"#.into());
        web.push_incoming(r#"{"t":"ble","command":"att 0a0300"}"#.into());
        m.run(0);
        assert!(m.bus.ble.session.is_connected());
        while m.bus.ble.session.pop_packet().is_some() {}
        held = 8;
        assert!(guest_att(&mut m, &symbols, &mut held, &[0x0b, b'h', b'o']));
        quiet(&mut m);
        let mut sent = 1;
        while sent < 4 * ATT_RX_WINDOW && guest_att(&mut m, &symbols, &mut held, &[0x1b, 5, 0, sent as u8]) { sent += 1; }
        assert_eq!(sent, ATT_RX_WINDOW + 8, "the link's own window, then the guest's 8 buffers");
        push(&mut m);
        // The guest reboots with the link up and its events unread.
        m.reboot();
        assert!(quiet(&mut m).iter().any(|l| l.ends_with(" disconnected")));
        m.cores[0] = caller(LOOP, 0);
        web.shared.lock().unwrap().queue = true;
        push(&mut m);
        let att: Vec<String> = web.take_outbox().into_iter().filter(|(kind, _)| *kind == 1)
            .map(|(_, d)| String::from_utf8(d).unwrap()).filter(|t| t.contains("ble-att")).collect();
        let pdu = |hex: String| format!(r#"{{"t":"ble-att","pdu":"{hex}"}}"#);
        let end = r#"{"t":"ble-att","event":"disconnected"}"#.to_string();
        let mut expected = vec![pdu("0b6869".into())];
        expected.extend((0..36).map(|i| pdu(format!("1b0500{i:02x}"))));
        expected.extend([end.clone(), pdu("0b686f".into())]);
        expected.extend((1..sent).map(|i| pdu(format!("1b0500{i:02x}"))));
        expected.push(end);
        assert_eq!(att, expected);
    }

    /// A guest reboot, or the controller's deinit, ends a connected link: the kept lines say so at
    /// the time it happened, as for a disconnection, so a script or a page learns the link is down.
    #[test]
    fn a_reboot_or_a_deinit_ends_a_connected_link() {
        use esp_soc::SocBus as _;
        for deinit in [false, true] {
            let (mut bus, symbols) = fixture();
            bus.ble_keep_log();
            bus.ble.status = 2;
            bus.ble.callbacks = [SEND_CB, RECV_CB];
            guest_sends(&mut bus, &symbols, &[1, 0x0a, 0x20, 1, 1]);
            bus.ble_command("connect").unwrap();
            assert!(bus.ble.session.is_connected());
            while bus.ble_log_take().is_some() {}
            bus.cycles = 2 * crate::periph::CPU_HZ;
            if deinit {
                bus.ble.status = 1;
                let mut cpu = caller(symbols["esp_bt_controller_deinit"], 0);
                assert!(intercept(&mut cpu, &mut bus));
                assert_eq!(cpu.get_ar(10), 0);
            } else {
                esp_soc::SocBus::reboot(&mut bus, [0; 6]);
            }
            assert!(!bus.ble.session.is_connected());
            assert_eq!(bus.ble_log_take().as_deref(), Some("t=2.000000s disconnected"), "deinit={deinit}");
        }
    }

    #[test]
    fn host_writes_under_the_trampoline_survive_a_reboot_and_enable_puts_the_code_back() {
        use esp_soc::SocBus as _;
        let (mut bus, symbols) = fixture();
        let init = crate::bus::IBUS_LOW;
        let slot = ((init & 0x1ff_ffff) >> 16) as usize;
        let moved = |at: u32| -> HashMap<String, u32> {
            symbols.iter().map(|(name, &address)| (name.clone(), if address >= BASE { address - BASE + at } else { address })).collect()
        };
        let mut elf = esp_soc::elf::Elf { by_name: moved(init), ..Default::default() };
        elf.symbol_sizes.insert("esp_bt_controller_init".into(), 0x400);
        bus.enable_ble(&elf).unwrap();
        bus.mmu[slot] = 0;
        // A second app's controller init past this one's trampoline.
        const NEXT: usize = 0x800;
        let mut code: Vec<u8> = (0..NEXT + INIT as usize + CODE.len() + 8).map(|i| i as u8).collect();
        for at in [0, NEXT] { code[at..at + 3].copy_from_slice(&[0x36, 0x41, 0]); }
        let version = |bus: &mut SocBus, pc: u32| { let page = emu_core::Bus::code_page(bus, pc) as usize; emu_core::Bus::page_versions(bus)[page] };
        bus.write_flash(0, &code).unwrap();
        let mut guest = bus.flash.to_vec();
        install(&mut bus).unwrap();
        let (off, len) = bus.flash_patch().map(|(off, bytes)| (off, bytes.len())).unwrap();
        let patch = bus.flash[off..off + len].to_vec();
        assert_ne!(&patch[..], &guest[off..off + len]);
        let written = vec![0x5a; len + 2];
        let before = version(&mut bus, init);
        bus.write_flash(off - 1, &written).unwrap();
        assert_ne!(version(&mut bus, init), before, "the bytes around the trampoline are decoded again");
        guest[off - 1..off + len + 1].fill(0x5a);
        assert_eq!(&bus.flash[off..off + len], &patch[..], "the hooks are live: the trampoline stays");
        assert_eq!((bus.flash[off - 1], bus.flash[off + len]), (0x5a, 0x5a));
        assert_eq!(bus.flash_patch(), Some((off, &written[1..1 + len])));
        assert_eq!(bus.ble.original_flash.as_ref().map(|(_, bytes)| &bytes[..]), Some(&written[1..1 + len]), "the public field is the same copy");
        bus.reboot([0; 6]);
        assert_eq!(&bus.flash[..], &guest[..], "a reset puts the host's bytes under the trampoline in");
        bus.mmu[slot] = 0;
        install(&mut bus).unwrap();
        assert_eq!(bus.flash_patch(), Some((off, &written[1..1 + len])));
        // Another app, its controller init past the trampoline: the old trampoline goes first.
        let mut elf = esp_soc::elf::Elf { by_name: moved(init + NEXT as u32), ..Default::default() };
        elf.symbol_sizes.insert("esp_bt_controller_init".into(), 0x400);
        // Refused first (a missing symbol): that changes nothing.
        let state = |bus: &mut SocBus| (bus.flash.to_vec(), bus.flash_patch().map(|(at, bytes)| (at, bytes.to_vec())), bus.ble.hooks.clone(), version(bus, init));
        let before = state(&mut bus);
        let mut refused = esp_soc::elf::Elf { by_name: elf.by_name.clone(), symbol_sizes: elf.symbol_sizes.clone(), ..Default::default() };
        refused.by_name.remove("vTaskDelay");
        assert!(bus.enable_ble(&refused).unwrap_err().contains("vTaskDelay"));
        assert!(state(&mut bus) == before, "a refused ELF leaves the trampoline, its copy, the hooks and the decoded code");
        bus.enable_ble(&elf).unwrap();
        assert_eq!(&bus.flash[..], &guest[..], "no trampoline is left");
        assert_eq!(bus.flash_patch(), None);
        install(&mut bus).unwrap();
        assert_eq!(bus.flash_patch().map(|(at, bytes)| (at, bytes.to_vec())), Some((off + NEXT, guest[off + NEXT..off + NEXT + len].to_vec())));
        let next = init + NEXT as u32 + 4;
        let before = version(&mut bus, next);
        bus.restore_flash_patch();
        assert_eq!(&bus.flash[..], &guest[..]);
        assert_ne!(version(&mut bus, next), before, "the guest's code is decoded again");
        let before = version(&mut bus, next);
        bus.restore_flash_patch();
        assert_eq!(version(&mut bus, next), before, "nothing to put back, nothing to decode again");
    }
    #[test]
    fn reboot_restores_controller_flash_even_after_mmu_mapping_changes() {
        let (mut bus, symbols) = fixture();
        let init = crate::bus::IBUS_LOW;
        let symbols = symbols
            .into_iter()
            .map(|(name, address)| (name, if address >= BASE { address - BASE + init } else { address }))
            .collect();
        bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap();
        let slot = ((init & 0x1ff_ffff) >> 16) as usize;
        bus.mmu[slot] = 0;
        let mut original: Vec<u8> = (0..INIT as usize + CODE.len()).map(|i| i as u8).collect();
        original[..3].copy_from_slice(&[0x36, 0x41, 0]);
        bus.load_bytes(init, &original).unwrap();
        let guest = bus.flash.to_vec();
        install(&mut bus).unwrap();
        assert_ne!(&bus.flash[..original.len()], &original);
        assert_eq!(esp_soc::flash::guest_image(&bus).unwrap(), guest, "a saved image holds the guest's bytes, not the trampoline");
        bus.ble.status = 2;
        bus.ble.callbacks = [SEND_CB, RECV_CB];
        bus.ble.task_created = true;
        bus.ble.session.send(&[1, 0x0a, 0x20, 1, 1]);
        assert!(bus.ble.session.is_advertising());
        bus.mmu[slot] = 1;
        esp_soc::SocBus::reboot(&mut bus, [0; 6]);
        assert_eq!(&bus.flash[..original.len()], &original);
        assert_eq!(bus.ble.status, 0);
        assert_eq!(bus.ble.callbacks, [0; 2]);
        assert!(!bus.ble.task_created);
        assert!(!bus.ble.session.is_advertising());
        assert!(bus.ble.session.pop_packet().is_none());
        assert!(bus.ble.original_flash.is_none());
        assert!(!bus.ble.hooks.is_empty());
    }
    #[test]
    fn vhci_send_cap_rejects_readable_oversized_packet() {
        let (mut bus, symbols) = fixture();
        bus.ble.status = 2;
        let data = DRAM_LOW + 0x2000;
        // Both packets fit DRAM. A valid H4 prefix alone must not bypass the transport cap.
        let mut bytes = vec![0; 497];
        bytes[..4].copy_from_slice(&[1, 3, 12, 0]);
        bus.load_bytes(data, &bytes).unwrap();
        for len in [496, 497] {
            bus.ble.send_ready = false;
            let mut cpu = caller(symbols["esp_vhci_host_send_packet"], data);
            cpu.set_ar(11, len);
            assert!(intercept(&mut cpu, &mut bus));
            assert_eq!(bus.ble.send_ready, len == 496);
            assert_eq!(bus.ble.session.pop_packet().is_some(), len == 496);
        }
    }
    /// The browser build keeps the `[ble]` lines; keeping survives a new `enable` and a reset.
    #[test]
    fn kept_lines_go_to_ble_log_take_instead_of_stderr() {
        use esp_soc::SocBus as _;
        let (mut bus, symbols) = fixture();
        assert_eq!(bus.ble_log_take(), None);
        bus.ble_keep_log();
        bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap();
        bus.ble.reset(0, crate::periph::CPU_HZ);
        bus.ble.status = 2;
        let data = DRAM_LOW + 0x2000;
        bus.load_bytes(data, &[1, 3, 12, 0]).unwrap();
        let mut cpu = caller(symbols["esp_vhci_host_send_packet"], data);
        cpu.set_ar(11, 497);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(bus.ble_log_take().as_deref(), Some("rejected invalid VHCI packet pointer, length or controller state"));
        assert_eq!(bus.ble_log_take(), None);
    }
    #[test]
    fn vhci_accepts_mapped_psram_packets_without_accepting_flash_or_unmapped_pages() {
        use crate::bus::{DBUS_LOW, MMU_INVALID, MMU_SPIRAM};
        let (mut bus, symbols) = fixture();
        esp_soc::SocBus::set_psram_size(&mut bus, 2 << 20).unwrap();
        bus.ble.status = 2;
        let data = DBUS_LOW + 0xfffe;
        for (first, second, accepted) in [
            (MMU_SPIRAM, MMU_SPIRAM | 1, true),
            (MMU_SPIRAM, MMU_INVALID, false),
            (0, 1, false),
            (MMU_SPIRAM, MMU_SPIRAM | 32, false),
        ] {
            bus.write32(crate::bus::MMU_TABLE, first).unwrap();
            bus.write32(crate::bus::MMU_TABLE + 4, second).unwrap();
            if accepted { bus.load_bytes(data, &[1, 3, 12, 0]).unwrap(); }
            bus.ble.send_ready = false;
            let mut cpu = caller(symbols["esp_vhci_host_send_packet"], data);
            cpu.set_ar(11, 4);
            assert!(intercept(&mut cpu, &mut bus));
            assert_eq!(bus.ble.send_ready, accepted);
            assert_eq!(bus.ble.session.pop_packet().is_some(), accepted);
        }
        assert!(!bus.valid_packet_range(u32::MAX - 1, 4));
        assert!(!bus.valid_packet_range(0x6000_0000, 4));
        assert!(!bus.valid_packet_range(DRAM_HIGH - 2, 4));
    }
    #[test]
    fn trampoline_extent_uses_symbol_size_including_alignment() {
        let (mut bus, mut symbols) = fixture();
        symbols.insert("esp_bt_controller_init".into(), BASE + 2);
        let required = INIT + CODE.len() as u32 + 2;
        assert!(bus.ble.enable(&symbols, required - 1, &SocBus::abi()).is_err());
        assert!(bus.ble.enable(&symbols, 0, &SocBus::abi()).is_err());
        assert!(bus.ble.enable(&symbols, required, &SocBus::abi()).is_ok());
    }

    const DATA: u32 = 0x3fca_0000;
    /// `j .`
    const LOOP: u32 = BASE + 0x900;
    const SPIN: [u8; 3] = [0x06, 0xff, 0xff];

    /// Notes the cycle of each packet the guest's host sends and, given a handle, asks the run to
    /// stop there, as a host that forwards the packets does (`Machine::stop_request`).
    struct StopOnSend { now: u64, sent: std::rc::Rc<std::cell::RefCell<Vec<u64>>>, stop: Option<esp_soc::StopRequest> }
    impl esp_soc::ble::HciController for StopOnSend {
        fn send_h4(&mut self, _packet: &[u8]) { self.sent.borrow_mut().push(self.now); if let Some(stop) = &self.stop { stop.request(); } }
        fn poll_h4(&mut self) -> Option<Vec<u8>> { None }
        fn reset(&mut self) {}
        fn advance_to(&mut self, cycles: u64) { self.now = cycles; }
        fn next_deadline(&self) -> Option<u64> { None }
    }

    /// `send_h4` asks for a stop: `run` returns at the end of the round in which the guest's host
    /// sent the packet, the packet keeps its cycle, and the run goes on as one never stopped.
    #[test]
    fn a_controller_that_asks_ends_the_run_in_the_round_the_guest_sent() {
        // EX133 virtual quanta as well (wasm32's default; natively with ESP32SIM_VQ_NATIVE and the
        // interpreter): the hook runs inside a multi-quantum run, which a request cuts at its round.
        // With frontiers the hook runs inside a batch, whose rest the core runs before the stop: one
        // quantum, or with virtual quanta EX139's solo batch of up to 4096 instructions.
        for (vq, frontiers, bound) in [(1, false, 64), (1024, false, 64), (1, true, 64), (1024, true, 4096)] {
            if vq > 1 { std::env::set_var("ESP32SIM_VQ_NATIVE", "1"); }
            let run = |ask: bool| {
                let (mut bus, symbols) = fixture();
                bus.ble.status = 2;
                bus.load_bytes(DATA, &[1, 3, 12, 0]).unwrap();
                bus.load_bytes(LOOP, &SPIN).unwrap();
                let mut m = crate::soc::Machine::new([0; 6], bus);
                m.console.capture = true;
                m.vq_max = vq;
                if vq > 1 { for core in &mut m.cores { core.set_jit(false); } }
                if frontiers { m.set_approximate_jit_timing(1, 64).unwrap(); m.set_approximate_jit_frontiers(true).unwrap(); }
                let sent = std::rc::Rc::default();
                let stop = ask.then(|| m.stop_request());
                m.bus.ble.session.controller = Box::new(StopOnSend { now: 0, sent: std::rc::Rc::clone(&sent), stop });
                // a few rounds first, so that the call is not the run's first dispatch (on the S3 a
                // multi-quantum run starts once the bus has a deadline)
                m.cores[0].set_pc(LOOP);
                m.max_cycles = 4 * m.quantum;
                assert!(matches!(m.run(u64::MAX), esp_soc::Stop::Halted));
                let mut cpu = caller(symbols["esp_vhci_host_send_packet"], DATA);
                cpu.set_ar(11, 4);
                cpu.set_ar(8, (2 << 30) | (LOOP & 0x3fff_ffff));
                cpu.ccount = m.cores[0].ccount;
                m.cores[0] = cpu;
                m.max_cycles = esp_soc::SocBus::cycles(&m.bus) + 64 * m.quantum;
                let mut stops = Vec::new();
                loop {
                    match m.run(u64::MAX) {
                        esp_soc::Stop::Requested => {
                            let (now, at) = (esp_soc::SocBus::cycles(&m.bus), *sent.borrow().last().expect("a stop with no packet"));
                            assert!(now >= at, "sent at {at}, stopped at {now}");
                            // how far the core ran past the packet: device time, or its own clock
                            // where it runs ahead of device time (frontier batches)
                            let ran = u64::from(m.cores[0].ccount).max(esp_soc::SocBus::cpu_cycles_for_bus(&m.bus, now));
                            stops.push(ran - esp_soc::SocBus::cpu_cycles_for_bus(&m.bus, at));
                        }
                        esp_soc::Stop::Halted => break,
                        s => panic!("{s:?}"),
                    }
                }
                if vq > 1 && !frontiers { assert!(m.vq_stats[0] > 0, "no virtual quanta ran"); }
                (stops, sent.take(), bound, esp_soc::SocBus::cycles(&m.bus), m.cores[0].insn_count(), m.cores[0].pc())
            };
            let (none, free, _, cycles, insns, pc) = run(false);
            let (stops, sent, round, cycles2, insns2, pc2) = run(true);
            assert!(none.is_empty());
            assert_eq!(sent.len(), 1, "the guest sent one packet");
            assert_eq!(sent, free, "at the same cycle");
            assert_eq!(stops.len(), 1);
            println!("vq {vq}, frontiers {frontiers}: the core ran {} CPU cycles past the packet", stops[0]);
            assert!(stops[0] <= round, "vq {vq}, frontiers {frontiers}: the core ran {} CPU cycles past the packet, more than {round}", stops[0]);
            assert_eq!((cycles2, insns2, pc2), (cycles, insns, pc), "the stopped run is the same run");
        }
        std::env::remove_var("ESP32SIM_VQ_NATIVE");
    }
}
