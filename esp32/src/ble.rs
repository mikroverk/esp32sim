//! Classic ESP32 windowed-Xtensa calling glue for the virtual VHCI controller.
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
    fn abi() -> Abi {
        Abi {
            code: CODE,
            ram: DRAM_LOW..DRAM_HIGH,
            hz: crate::periph::CPU_HZ,
            // `esp_bt_controller_config_t.mode`, at 20 from IDF v4.3 to v6.0
            // (components/bt/include/esp32/include/esp_bt.h)
            config_mode: Some(20),
        }
    }
    fn ble(&mut self) -> &mut Ble {
        &mut self.ble
    }
    fn valid_callback(&mut self, pc: u32) -> bool {
        self.fetch(pc)
            .is_ok_and(|bytes| decode(pc, bytes).op == Op::Entry)
    }
    fn flash_offset(&mut self, pc: u32) -> Option<usize> {
        self.flash_off(pc)
    }
    fn ble_debug(&self) -> bool {
        self.debug.has("ble")
    }
    // Bluedroid built with CONFIG_BT_ALLOCATION_FROM_SPIRAM_FIRST takes its HCI buffers from
    // PSRAM first (IDF v5.3.6 components/bt/common/osi/include/osi/allocator.h:38), so the
    // packets it sends lie in the external RAM window when there is PSRAM. The controller BSS,
    // which holds the receive buffer, stays in DRAM (IDF v5.3.6
    // components/bt/controller/linker_rw_bt_controller.lf:31; in v5.5.4 the file is
    // components/bt/linker_rw_bt_controller.lf).
    fn valid_packet_range(&self, address: u32, len: usize) -> bool {
        let Some(end) = address.checked_add(len as u32) else { return false };
        (address >= DRAM_LOW && end <= DRAM_HIGH) || self.psram_readable(address, len)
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

    const BASE: u32 = 0x4008_0000;
    const RETURN: u32 = 0x4008_1000;
    const SEND_CB: u32 = BASE + 0x700;
    const RECV_CB: u32 = BASE + 0x710;

    fn fixture() -> (SocBus, HashMap<String, u32>) {
        fixture_on(SocBus::new(0x400000, [0; 6]))
    }

    fn fixture_on(mut bus: SocBus) -> (SocBus, HashMap<String, u32>) {
        let symbols: HashMap<String, u32> = [
            ("esp_bt_controller_init", BASE),
            ("xTaskCreatePinnedToCore", BASE + 0x400),
            ("vTaskDelay", BASE + 0x500),
            ("esp_bt_controller_get_status", BASE + 0x600),
            ("esp_bt_controller_enable", BASE + 0x610),
            ("esp_vhci_host_check_send_available", BASE + 0x620),
            ("esp_vhci_host_send_packet", BASE + 0x630),
            ("esp_vhci_host_register_callback", BASE + 0x640),
            ("_bt_controller_bss_start", 0x3ffc_7104),
            ("_bt_controller_bss_end", 0x3ffc_7c7c),
        ]
        .into_iter()
        .map(|(n, a)| (n.into(), a))
        .collect();
        for &pc in symbols.values().filter(|&&pc| pc >= BASE) {
            bus.load_bytes(pc, &[0x36, 0x41, 0, 0x90, 0, 0]).unwrap();
        }
        for pc in [SEND_CB, RECV_CB] {
            bus.load_bytes(pc, &[0x36, 0x41, 0, 0x90, 0, 0]).unwrap();
        }
        bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap();
        (bus, symbols)
    }

    fn caller(pc: u32, arg: u32) -> Cpu {
        let mut cpu = Cpu::new(0);
        cpu.lx6 = true;
        cpu.ps = ps::WOE | ps::UM | (2 << ps::CALLINC_SHIFT);
        cpu.windowbase = 0;
        cpu.windowstart = 1;
        cpu.pc = pc;
        cpu.set_ar(1, 0x3ffe_0000);
        cpu.set_ar(8, (2 << 30) | (RETURN & 0x3fff_ffff));
        cpu.set_ar(10, arg);
        cpu
    }

    #[test]
    fn trampoline_creates_guest_task_with_windowed_abi_and_returns_esp_ok() {
        let (mut bus, _) = fixture();
        // a config at DRAM_LOW whose `mode` is BLE
        bus.load_bytes(DRAM_LOW + 20, &[1]).unwrap();
        let mut cpu = caller(BASE, DRAM_LOW);
        let before = cpu.ccount;
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.ccount, before + 1);
        assert_eq!(cpu.insn_count, 1);
        let mut created = false;
        for _ in 0..100 {
            if cpu.pc == RETURN {
                break;
            }
            if cpu.pc == bus.ble.create {
                let args: Vec<u32> = (0..6).map(|n| cpu.arg(&mut bus, n)).collect();
                assert_eq!(args, [BASE + TASK, bus.ble.buffer + 4, 4096, 0, 23, 0]);
                assert_eq!(
                    bus.read32_unpriced(cpu.get_ar(1)).unwrap(),
                    0,
                    "core ID is seventh stack argument"
                );
                cpu.return_from_stub(&mut bus, 1);
                created = true;
            } else if !intercept(&mut cpu, &mut bus) {
                assert!(cpu.step(&mut bus).trap().is_none());
            }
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

    /// Init's config names the mode, and enable takes that one only, as IDF's bt.c does (v5.3.6
    /// components/bt/controller/esp32/bt.c:1918); the classic ESP32's config may name 1, 2 or 3.
    #[test]
    fn enable_takes_the_mode_of_the_config_init_took() {
        const INVALID_STATE: u32 = 0x103;
        let call = |bus: &mut SocBus, pc: u32, arg: u32| {
            let mut cpu = caller(pc, arg);
            assert!(intercept(&mut cpu, bus));
            cpu.get_ar(10)
        };
        for mode in 1..=3u32 {
            let (mut bus, symbols) = fixture();
            // the task exists already: init returns at once, as after a deinit
            bus.ble.task_created = true;
            bus.load_bytes(DRAM_LOW + 20, &[mode as u8]).unwrap();
            assert_eq!(call(&mut bus, BASE, DRAM_LOW), 0);
            assert_eq!((bus.ble.status, bus.ble.mode), (1, mode));
            for other in (1..=3).filter(|&m| m != mode) {
                assert_eq!(
                    call(&mut bus, symbols["esp_bt_controller_enable"], other),
                    INVALID_ARG,
                    "mode {mode}, enable {other}"
                );
                assert_eq!(bus.ble.status, 1);
            }
            assert_eq!(call(&mut bus, symbols["esp_bt_controller_enable"], mode), 0);
            assert_eq!(bus.ble.status, 2);
        }
        for mode in [0u8, 4, 0xff] {
            let (mut bus, _) = fixture();
            bus.ble.task_created = true;
            bus.load_bytes(DRAM_LOW + 20, &[mode]).unwrap();
            assert_eq!(call(&mut bus, BASE, DRAM_LOW), INVALID_ARG, "config mode {mode}");
            assert_eq!(bus.ble.status, 0);
        }
        // an init refused for its state leaves the mode of the one that was taken
        let (mut bus, symbols) = fixture();
        bus.ble.task_created = true;
        bus.load_bytes(DRAM_LOW + 20, &[2]).unwrap();
        assert_eq!(call(&mut bus, BASE, DRAM_LOW), 0);
        bus.load_bytes(DRAM_LOW + 20, &[1]).unwrap();
        assert_eq!(call(&mut bus, BASE, DRAM_LOW), INVALID_STATE);
        assert_eq!(call(&mut bus, symbols["esp_bt_controller_enable"], 2), 0);
        // a config that cannot be read, and one whose mode would wrap the address space
        let (mut bus, _) = fixture();
        bus.ble.task_created = true;
        assert_eq!(call(&mut bus, BASE, 0x1000), INVALID_ARG);
        assert_eq!(bus.last_fault, Some((0x1014, false)), "the mode's read missed");
        let (mut bus, _) = fixture();
        bus.ble.task_created = true;
        assert_eq!(call(&mut bus, BASE, 0xffff_fff0), INVALID_ARG);
        assert_eq!(bus.last_fault, None);
        // init(NULL) is refused without reading the guest's memory
        let (mut bus, _) = fixture();
        assert_eq!(call(&mut bus, BASE, 0), INVALID_ARG);
        assert_eq!(bus.last_fault, None);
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
                let bytes: Vec<u8> = (0..len)
                    .map(|i| bus.read8_unpriced(ptr + i).unwrap())
                    .collect();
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
                if ready {
                    break;
                }
                cpu.return_from_stub(&mut bus, 0);
            } else if !intercept(&mut cpu, &mut bus) {
                assert!(cpu.step(&mut bus).trap().is_none());
            }
        }
        assert!(received && ready && delayed);
    }

    #[test]
    fn invalid_guest_buffers_and_missing_symbols_are_rejected() {
        let (mut bus, mut symbols) = fixture();
        let mut cpu = caller(symbols["esp_vhci_host_register_callback"], 0xffff_fffc);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.get_ar(10), INVALID_ARG);
        let table = 0x3ff9_1000;
        bus.load_bytes(table, &SEND_CB.to_le_bytes()).unwrap();
        bus.load_bytes(table + 4, &RECV_CB.to_le_bytes()).unwrap();
        let mut cpu = caller(symbols["esp_vhci_host_register_callback"], table);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(
            cpu.get_ar(10),
            0,
            "a static callback table can live in DROM"
        );
        assert_eq!(bus.ble.callbacks, [SEND_CB, RECV_CB]);
        let start = symbols["_bt_controller_bss_start"];
        let end = symbols["_bt_controller_bss_end"];
        symbols.insert("_bt_controller_bss_start".into(), 0x1000);
        symbols.insert("_bt_controller_bss_end".into(), 0x2000);
        assert!(bus.ble.enable(&symbols, 0x400, &SocBus::abi()).is_err());
        symbols.insert("_bt_controller_bss_start".into(), start);
        symbols.insert("_bt_controller_bss_end".into(), bus.ble.buffer + 511);
        assert!(bus.ble.enable(&symbols, 0x400, &SocBus::abi()).is_err());
        symbols.insert("_bt_controller_bss_end".into(), end);
        symbols.remove("vTaskDelay");
        assert!(bus
            .ble
            .enable(&symbols, 0x400, &SocBus::abi())
            .unwrap_err()
            .contains("vTaskDelay"));
    }

    /// Bluedroid built with CONFIG_BT_ALLOCATION_FROM_SPIRAM_FIRST sends from PSRAM. A packet
    /// there reaches the controller when PSRAM is installed and every page the packet touches is
    /// mapped and readable, as a load would find it; otherwise it is refused.
    #[test]
    fn vhci_accepts_packets_in_mapped_psram_and_refuses_them_without_psram() {
        use crate::psram::tests::{configured, map};
        use crate::psram::{HIGH, LOW};
        // HCI_Reset, across the boundary of the window's first two 32 KiB pages
        let data = LOW + 0x7ffe;
        let send = |bus: &mut SocBus, symbols: &HashMap<String, u32>| {
            bus.ble.status = 2;
            bus.ble.send_ready = false;
            bus.ble.lines.keep();
            while bus.ble.lines.take().is_some() {}
            let mut cpu = caller(symbols["esp_vhci_host_send_packet"], data);
            cpu.set_ar(11, 4);
            assert!(intercept(&mut cpu, bus));
            let sent = bus.ble.send_ready;
            // a packet not taken was refused, not lost to a failed read
            let rejected =
                bus.ble.lines.take().is_some_and(|l| l.contains("rejected invalid VHCI"));
            assert_eq!(rejected, !sent);
            assert_eq!(bus.ble.session.pop_packet().is_some(), sent);
            // the hook takes a packet exactly when the read of its last byte, in its second page,
            // succeeds
            assert_eq!(bus.read8_unpriced(data + 3).is_ok(), sent);
            sent
        };
        let (mut bus, symbols) = fixture_on(configured());
        map(&mut bus, 0, 5);
        map(&mut bus, 1, 9);
        bus.load_bytes(data, &[1, 3, 12, 0]).unwrap();
        assert!(send(&mut bus, &symbols), "mapped PSRAM");
        // the packet's second page unmapped, then mapped past the 4 MiB installed
        map(&mut bus, 1, 0x100);
        assert!(!send(&mut bus, &symbols), "invalid entry");
        map(&mut bus, 1, 128);
        assert!(!send(&mut bus, &symbols), "past the installed PSRAM");
        map(&mut bus, 1, 9);
        // the PRO cache, which IDF enables before PSRAM is used, off
        bus.write32(0x3ff0_0040, 0).unwrap();
        assert!(!send(&mut bus, &symbols), "cache disabled");
        // no PSRAM installed, with the same pages mapped
        let (mut bus, symbols) = fixture();
        map(&mut bus, 0, 5);
        map(&mut bus, 1, 9);
        assert!(!send(&mut bus, &symbols), "no PSRAM");
        let bus = configured();
        assert!(!bus.valid_packet_range(HIGH - 2, 4), "crosses the window's end");
        assert!(!bus.valid_packet_range(LOW - 2, 4), "crosses the window's start");
        assert!(!bus.valid_packet_range(u32::MAX - 1, 4));
        assert!(bus.valid_packet_range(DRAM_LOW, 4) && !bus.valid_packet_range(DRAM_HIGH - 2, 4));
    }

    #[test]
    fn machine_dispatches_chip_hooks_as_function_boundaries() {
        let (bus, symbols) = fixture();
        let mut m = esp_soc::Machine::<crate::Esp32>::new([0; 6], bus);
        m.quantum = 1;
        m.bus.ble.status = 2;
        m.cores[0] = caller(symbols["esp_bt_controller_get_status"], 0);
        assert!(matches!(m.run(1), esp_soc::Stop::MaxInsns));
        assert_eq!(m.cores[0].pc, RETURN);
        assert_eq!(m.cores[0].get_ar(10), 2);
    }
    /// A second enable's hooks, a stub added or removed between runs and the hooks kept by
    /// `restore_flash_patch` are what the machine dispatches; `intercept` tests the sorted `hooks`
    /// exactly, so a pc beside a hook at a halfword is no hook (EX280).
    #[test]
    fn machine_follows_a_second_enable_restore_flash_patch_and_stubs_between_runs() {
        use esp_soc::{Soc as _, SocBus as _};
        let (bus, symbols) = fixture();
        let mut m = esp_soc::Machine::<crate::Esp32>::new([0; 6], bus);
        m.quantum = 1;
        // One instruction from a function entry: true when it returned to the caller with `a10`.
        let call = |m: &mut esp_soc::Machine<crate::Esp32>, pc: u32| -> Option<u32> {
            m.cores[0] = caller(pc, 0);
            assert!(matches!(m.run(1), esp_soc::Stop::MaxInsns));
            (m.cores[0].pc == RETURN).then(|| m.cores[0].get_ar(10))
        };
        let status = symbols["esp_bt_controller_get_status"];
        m.bus.ble.status = 2;
        assert_eq!(call(&mut m, status), Some(2));

        const MOVED: u32 = 0x1002;
        let moved: HashMap<String, u32> = symbols.iter().map(|(name, &pc)| (name.clone(), if pc >= BASE { pc + MOVED } else { pc })).collect();
        for &pc in moved.values().filter(|&&pc| pc >= BASE) { m.bus.load_bytes(pc, &[0x36, 0x41, 0, 0x90, 0, 0]).unwrap(); }
        m.bus.ble.enable(&moved, 0x400, &SocBus::abi()).unwrap();
        let hooks = crate::Esp32::function_hooks(&m.bus);
        assert!(hooks.contains(&(status + MOVED)) && !hooks.contains(&status));
        m.bus.ble.status = 2;
        assert_eq!(call(&mut m, status), None, "the first enable's entry runs the guest's code");
        assert_eq!(call(&mut m, status + MOVED), Some(2));
        for pc in [(status + MOVED) & !3, status + MOVED + 1] {
            let mut cpu = caller(pc, 0);
            assert!(!intercept(&mut cpu, &mut m.bus), "{pc:#x} is no hook");
        }
        m.bus.restore_flash_patch();
        assert_eq!(call(&mut m, status + MOVED), Some(2), "restore_flash_patch keeps the hooks");

        let stub = SEND_CB;
        m.stubs.insert(stub, 5);
        assert_eq!(call(&mut m, stub), Some(5));
        m.stubs.clear();
        assert_eq!(call(&mut m, stub), None, "a removed stub runs the guest's code");
    }
    #[test]
    fn host_writes_under_the_trampoline_survive_a_reboot_and_enable_puts_the_code_back() {
        use esp_soc::SocBus as _;
        let (mut bus, symbols) = fixture();
        let init = crate::bus::IBUS_LOW;
        let slot = 64 + ((init - 0x4000_0000) >> 16) as usize;
        let moved = |at: u32| -> HashMap<String, u32> {
            symbols.iter().map(|(name, &address)| (name.clone(), if address >= BASE { address - BASE + at } else { address })).collect()
        };
        let mut elf = esp_soc::elf::Elf { by_name: moved(init), ..Default::default() };
        elf.symbol_sizes.insert("esp_bt_controller_init".into(), 0x400);
        bus.enable_ble(&elf).unwrap();
        bus.mmu[0][slot] = 0;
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
        bus.mmu[0][slot] = 0;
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
            .map(|(name, address)| {
                (
                    name,
                    if address >= BASE {
                        address - BASE + init
                    } else {
                        address
                    },
                )
            })
            .collect();
        bus.ble.enable(&symbols, 0x400, &SocBus::abi()).unwrap();
        let slot = 64 + ((init - 0x4000_0000) >> 16) as usize;
        bus.mmu[0][slot] = 0;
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
        bus.mmu[0][slot] = 1;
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
    fn callback_requires_readable_windowed_function_entry() {
        let (mut bus, _) = fixture();
        assert!(bus.valid_callback(SEND_CB));
        bus.load_bytes(SEND_CB, &[0, 0, 0]).unwrap();
        assert!(!bus.valid_callback(SEND_CB));
        assert!(!bus.valid_callback(u32::MAX));
    }

    #[test]
    fn host_enable_uses_elf_extent_and_reports_enabled_state() {
        use esp_soc::SocBus as _;
        let (_, symbols) = fixture();
        let mut bus = SocBus::new(0, [0; 6]);
        let mut elf = esp_soc::elf::Elf { by_name: symbols, ..Default::default() };
        assert!(!bus.ble_enabled());
        assert!(bus.enable_ble(&elf).is_err());
        elf.symbol_sizes.insert("esp_bt_controller_init".into(), 0x400);
        bus.enable_ble(&elf).unwrap();
        assert!(bus.ble_enabled());
        assert_eq!(bus.ble_pending_commands(), 0);
    }

    const DATA: u32 = 0x3ffc_0000;
    /// `j .`
    const LOOP: u32 = BASE + 0x800;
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
        let run = |ask: bool| {
            let (mut bus, symbols) = fixture();
            bus.ble.status = 2;
            bus.load_bytes(DATA, &[1, 3, 12, 0]).unwrap();
            bus.load_bytes(LOOP, &SPIN).unwrap();
            let mut m = crate::soc::Machine::new([0; 6], bus);
            m.console.capture = true;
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
            m.cores[0] = cpu;
            m.max_cycles = esp_soc::SocBus::cycles(&m.bus) + 64 * m.quantum;
            let mut stops = Vec::new();
            loop {
                match m.run(u64::MAX) {
                    esp_soc::Stop::Requested => {
                        let (now, at) = (esp_soc::SocBus::cycles(&m.bus), *sent.borrow().last().expect("a stop with no packet"));
                        assert!(now >= at, "sent at {at}, stopped at {now}");
                        stops.push(esp_soc::SocBus::cpu_cycles_for_bus(&m.bus, now - at));
                    }
                    esp_soc::Stop::Halted => break,
                    s => panic!("{s:?}"),
                }
            }
            (stops, sent.take(), m.quantum, esp_soc::SocBus::cycles(&m.bus), m.cores[0].insn_count(), m.cores[0].pc())
        };
        let (none, free, _, cycles, insns, pc) = run(false);
        let (stops, sent, round, cycles2, insns2, pc2) = run(true);
        assert!(none.is_empty());
        assert_eq!(sent.len(), 1, "the guest sent one packet");
        assert_eq!(sent, free, "at the same cycle");
        assert_eq!(stops.len(), 1);
        assert!(stops[0] <= round, "stopped {} CPU cycles after the packet, more than one round", stops[0]);
        assert_eq!((cycles2, insns2, pc2), (cycles, insns, pc), "the stopped run is the same run");
    }

    /// Notes the cycle of each packet the guest's host sends.
    struct SendTimes(u64, std::rc::Rc<std::cell::RefCell<Vec<u64>>>);
    impl esp_soc::ble::HciController for SendTimes {
        fn send_h4(&mut self, _packet: &[u8]) { self.1.borrow_mut().push(self.0); }
        fn poll_h4(&mut self) -> Option<Vec<u8>> { None }
        fn reset(&mut self) {}
        fn advance_to(&mut self, cycles: u64) { self.0 = cycles; }
        fn next_deadline(&self) -> Option<u64> { None }
    }

    /// EX133: a hook reads the clock, so a run over several quanta stops in front of it and the packet
    /// has the cycle it has with single rounds; the call still costs its one instruction.
    #[test]
    fn a_hook_inside_a_run_over_several_quanta_sees_settled_time() {
        const DATA: u32 = 0x3ffb_0000;
        const CALL: u32 = BASE + 0x2000;
        const LOOP: u32 = BASE + 0x1800;
        for (jit, nops) in [false, true].into_iter().flat_map(|jit| [0u32, 63, 64, 200, 511].map(|n| (jit, n))) {
            let [one, many] = [1, 1024].map(|vq| {
                let (mut bus, symbols) = fixture();
                let hook = symbols["esp_vhci_host_send_packet"];
                bus.ble.status = 2;
                bus.load_bytes(DATA, &[1, 3, 12, 0]).unwrap();
                bus.load_bytes(LOOP, &[0x06, 0xff, 0xff]).unwrap();                          // j .
                let at = CALL + 2 * (192 + nops);
                let j = 0x06 | (hook.wrapping_sub(at + 4) & 0x3_ffff) << 6;                    // j hook
                bus.load_bytes(CALL, &[&[0x3d, 0xf0].repeat(192 + nops as usize)[..], &j.to_le_bytes()[..3]].concat()).unwrap();
                let mut m = crate::Machine::new([0; 6], bus);
                m.console.capture = true;
                m.vq_max = vq;
                let sent = std::rc::Rc::default();
                m.bus.ble.session.controller = Box::new(SendTimes(0, std::rc::Rc::clone(&sent)));
                let mut cpu = caller(CALL, DATA);
                cpu.set_ar(11, 4);
                cpu.set_ar(8, (2 << 30) | (LOOP & 0x3fff_ffff));
                m.cores[0] = cpu;
                m.cores[0].set_jit(jit);
                m.max_cycles = 6 * 4096;
                assert!(matches!(m.run(u64::MAX), esp_soc::Stop::Halted));
                assert_eq!(m.vq_stats[1] > 1, vq > 1, "{:?}", m.vq_stats);
                assert_eq!(m.cores[0].pc, LOOP, "the hook returned");
                (sent.take(), m.bus.cycles, m.run_steps(), m.cores[0].insn_count, m.cores[0].ccount, m.cores[0].ar)
            });
            assert_eq!(one.0.len(), 1, "one packet");
            assert_eq!(one, many, "jit {jit}, {nops} nops");
        }
    }
}
