//! The C6 controller's host transports: the native NimBLE one, where guest allocators and mbuf
//! operations retain packet ownership, or Bluedroid's VHCI, which copies every packet.
use crate::bus::{SocBus, FLASH_HIGH, FLASH_LOW, SRAM_HIGH, SRAM_LOW};
use emu_core::{Bus, Core};
use esp_soc::ble::peer::Session;
use riscv_rv32::Cpu;
use std::collections::HashMap;

const INIT: u32 = 16;
const TASK: u32 = 64;
const FREE_CMD: u32 = 80;
const INIT_NEXT: u32 = 112;
const TASK_NEXT: u32 = 116;
const HEAP_SIZE: u32 = 512 + 16 * 288;
const INVALID_ARG: u32 = 0x102;
const INVALID_STATE: u32 = 0x103;
const ESP_FAIL: u32 = u32::MAX;
/// VHCI keeps the task name at +48 and one H4 receive buffer at +64: a type byte and 260 bytes.
const VHCI_HEAP_SIZE: u32 = 512;

#[derive(Clone, Copy)]
enum Hook {
    Init,
    InitNext,
    TaskNext,
    Enable,
    Disable,
    Deinit,
    Status,
    Release,
    Register,
    Alloc,
    Free,
    Command,
    Acl,
    PowerGet,
    PowerSet,
    VhciRegister,
    VhciSend,
}
/// The host transport the application ELF links (IDF v5.5.4 `components/bt/porting/transport`):
/// NimBLE's own (`ble_transport_to_ll_*`), or the VHCI functions Bluedroid calls
/// (`driver/vhci/hci_driver_standard.c`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Adapter {
    #[default]
    Native,
    Vhci,
}
// Native first is enough: on the C6 with IDF 5.5 a NimBLE ELF links no `esp_vhci_*`
// (`BT_NIMBLE_LEGACY_VHCI_ENABLE` defaults on only for the ESP32, C3 and S3, v5.5.4 host/nimble/Kconfig.in:66-69),
// so one that lacks a native symbol fails rather than falling through to VHCI.
const NATIVE_HOOKS: [(&str, Hook); 6] = [
    ("esp_bt_controller_enable", Hook::Enable),
    ("hci_transport_host_callback_register", Hook::Register),
    ("r_ble_hci_trans_buf_alloc", Hook::Alloc),
    ("r_ble_hci_trans_buf_free", Hook::Free),
    ("ble_transport_to_ll_cmd_impl", Hook::Command),
    ("ble_transport_to_ll_acl_impl", Hook::Acl),
];
const NATIVE_CALLS: [&str; 17] = [
    "npl_freertos_funcs_init",
    "npl_freertos_funcs_get",
    "esp_register_npl_funcs",
    "npl_freertos_mempool_init",
    "nimble_port_get_dflt_eventq",
    "npl_freertos_eventq_init",
    "calloc",
    "malloc",
    "free",
    "r_os_mempool_init",
    "r_os_mbuf_pool_init",
    "r_os_msys_register",
    "r_os_msys_get_pkthdr",
    "r_os_mbuf_append",
    "r_os_mbuf_free_chain",
    "xTaskCreatePinnedToCore",
    "vTaskDelay",
];
// The public VHCI entries replace the controller's whole path below them: hci_transport_init,
// which `esp_bt_controller_init` calls, is what gives that path its forward callback.
const VHCI_HOOKS: [(&str, Hook); 3] = [
    ("esp_bt_controller_enable", Hook::Enable),
    ("esp_vhci_host_register_callback", Hook::VhciRegister),
    ("esp_vhci_host_send_packet", Hook::VhciSend),
];
const VHCI_CALLS: [&str; 3] = ["calloc", "xTaskCreatePinnedToCore", "vTaskDelay"];
#[derive(Default)]
enum Receive {
    #[default]
    Poll,
    Retry(u8, Vec<u8>),
    Event(Vec<u8>),
    Acl(Vec<u8>),
    Appended(u32, u32),
    Delivered,
    Freed,
}

#[derive(Default)]
pub struct Ble {
    pub session: Session,
    /// The keys of `kinds`, sorted: `intercept` binary-searches it before it hashes (EX280).
    pub hooks: Vec<u32>,
    kinds: HashMap<u32, Hook>,
    symbols: HashMap<&'static str, u32>,
    adapter: Adapter,
    base: u32,
    init_step: u8,
    status: u32,
    heap: u32,
    callback: u32,
    task_created: bool,
    receive: Receive,
    pub(crate) original_flash: Option<(usize, Vec<u8>)>,
    /// `[ble]` lines: stderr, or kept for the browser build (`BleLog::keep`)
    pub lines: esp_soc::ble::log::BleLog,
}

impl Ble {
    /// New hooks over `symbols`; they keep no copy of a trampoline the old ones left in the flash, so
    /// put that back first (`SocBus::enable_ble` does, through `SocBus::restore_flash_patch`).
    pub fn enable(&mut self, symbols: &HashMap<String, u32>, init_size: u32, idf_version: &str) -> Result<(), String> {
        let get = |name: &str| symbols.get(name).copied().ok_or_else(|| format!("BLE requires ELF symbol {name}"));
        let entry = get("esp_bt_controller_init")?;
        let missing = |hooks: &[(&'static str, Hook)], calls: &[&'static str]| -> Vec<&'static str> {
            hooks.iter().map(|&(name, _)| name).chain(calls.iter().copied()).filter(|name| !symbols.contains_key(*name)).collect()
        };
        let (native, vhci) = (missing(&NATIVE_HOOKS, &NATIVE_CALLS), missing(&VHCI_HOOKS, &VHCI_CALLS));
        let (adapter, hooks, calls): (_, &[_], &[_]) = if native.is_empty() {
            (Adapter::Native, &NATIVE_HOOKS, &NATIVE_CALLS)
        } else if vhci.is_empty() {
            (Adapter::Vhci, &VHCI_HOOKS, &VHCI_CALLS)
        } else {
            return Err(format!("BLE requires the ELF symbols of the NimBLE transport (missing {}) or of Bluedroid's VHCI (missing {})",
                native.join(", "), vhci.join(", ")));
        };
        if !supported_idf(idf_version) { return Err(format!("C6 BLE requires esp_app_desc.idf_ver v5.5.x, got {idf_version:?}")); }
        let base = entry.checked_add(3).ok_or("BLE invalid init address")? & !3;
        if !(FLASH_LOW..FLASH_HIGH).contains(&entry)
            || entry.checked_add(init_size).is_none_or(|end| end.saturating_sub(base) < CODE.len() as u32)
        { return Err("BLE controller init has no room for the guest task trampoline".into()); }
        let mut next = Self { base, adapter, ..Self::default() };
        next.kinds.insert(entry, Hook::Init);
        for &(name, kind) in hooks { next.kinds.insert(symbols[name], kind); }
        for (name, kind) in [
            ("esp_bt_controller_disable", Hook::Disable),
            ("esp_bt_controller_deinit", Hook::Deinit),
            ("esp_bt_controller_get_status", Hook::Status),
            ("esp_bt_controller_mem_release", Hook::Release),
            ("esp_bt_mem_release", Hook::Release),
            ("esp_ble_tx_power_get", Hook::PowerGet),
            ("esp_ble_tx_power_set", Hook::PowerSet),
        ] { if let Some(&pc) = symbols.get(name) { next.kinds.insert(pc, kind); } }
        for &name in calls { next.symbols.insert(name, symbols[name]); }
        next.kinds.insert(base + INIT_NEXT, Hook::InitNext);
        next.kinds.insert(base + TASK_NEXT, Hook::TaskNext);
        next.hooks = next.kinds.keys().copied().collect();
        next.hooks.sort_unstable();
        next.lines = std::mem::take(&mut self.lines);
        *self = next;
        Ok(())
    }
    /// A guest reset at `cycles`: a link it ends is reported then (`Session::reset`).
    pub fn reset(&mut self, cycles: u64) {
        self.session.reset();
        self.log(cycles);
        self.status = 0;
        self.heap = 0;
        self.callback = 0;
        self.task_created = false;
        self.receive = Receive::Poll;
        self.init_step = 0;
    }
    pub fn command(&mut self, command: &str, cycles: u64) -> Result<(), String> {
        if self.hooks.is_empty() { return Err("BLE requires --ble and the application ELF".into()); }
        self.session.advance_to(cycles);
        let result = self.session.command(command);
        self.log(cycles);
        result
    }
    /// The devices around the station (`--ble-nearby`), replacing the ones there were.
    pub fn set_nearby(&mut self, list: Vec<esp_soc::ble::peer::Nearby>, cycles: u64) -> Result<(), String> {
        if self.hooks.is_empty() { return Err("BLE requires --ble and the application ELF".into()); }
        self.session.advance_to(cycles);
        self.session.set_nearby(list);
        self.log(cycles);
        Ok(())
    }
    fn log(&mut self, cycles: u64) {
        for line in self.session.drain_log() { self.lines.note(format!("t={:.6}s {line}", cycles as f64 / crate::periph::CPU_HZ as f64)); }
    }
}

fn supported_idf(version: &str) -> bool {
    let Some(patch) = version.strip_prefix("v5.5.").or_else(|| version.strip_prefix("5.5.")) else { return false };
    let end = patch.find(|c: char| !c.is_ascii_digit()).unwrap_or(patch.len());
    end > 0 && (end == patch.len() || patch[end..].starts_with('-'))
}
fn ram(addr: u32, len: usize) -> bool { addr >= SRAM_LOW && addr.checked_add(len as u32).is_some_and(|end| end <= SRAM_HIGH) }
fn packet(bus: &mut SocBus, addr: u32, len: usize) -> Result<Vec<u8>, String> {
    if len > 260 || !ram(addr, len) { return Err("BLE invalid packet pointer or length".into()); }
    (0..len).map(|i| bus.read8_unpriced(addr + i as u32).map_err(|_| "BLE unmapped packet".into())).collect()
}
fn acl(bus: &mut SocBus, mut mbuf: u32) -> Result<Vec<u8>, String> {
    let mut bytes = vec![2];
    let mut seen = Vec::new();
    let mut total = 0;
    while mbuf != 0 {
        if !ram(mbuf, 24) || seen.contains(&mbuf) || seen.len() == 16 { return Err("BLE invalid mbuf chain".into()); }
        if seen.is_empty() {
            if bus.read8_unpriced(mbuf + 5).map_err(|_| "BLE mbuf header")? < 8 { return Err("BLE ACL requires a packet header".into()); }
            total = bus.read16_unpriced(mbuf + 16).map_err(|_| "BLE mbuf length")? as usize;
            if total > 260 { return Err("BLE ACL exceeds controller packet size".into()); }
        }
        seen.push(mbuf);
        let data = bus.read32_unpriced(mbuf).map_err(|_| "BLE mbuf data")?;
        let len = bus.read16_unpriced(mbuf + 6).map_err(|_| "BLE mbuf length")? as usize;
        if len > total.saturating_sub(bytes.len() - 1) { return Err("BLE inconsistent mbuf lengths".into()); }
        bytes.extend(packet(bus, data, len)?);
        mbuf = bus.read32_unpriced(mbuf + 12).map_err(|_| "BLE mbuf next")?;
    }
    if bytes.len() != total + 1 || total < 4 { return Err("BLE incomplete ACL packet".into()); }
    Ok(bytes)
}
fn redirect(cpu: &mut Cpu, pc: u32) {
    cpu.pc = pc;
    cpu.insn_count += 1;
    cpu.retired_count += 1;
    cpu.cycle_count += 1;
}
// The trampoline owns its guest stack frame, so callees may block or switch tasks.
fn call(cpu: &mut Cpu, bus: &mut SocBus, name: &'static str, args: &[u32]) {
    cpu.x[5] = bus.ble.symbols[name];
    cpu.x[10..10 + args.len()].copy_from_slice(args);
    redirect(cpu, cpu.x[1]);
}
fn finish(cpu: &mut Cpu, bus: &mut SocBus, result: u32) {
    cpu.x[5] = 0;
    cpu.return_from_stub(bus, result);
}
fn install(bus: &mut SocBus) -> Result<(), String> {
    let base = bus.ble.base;
    let off = bus.flash_off(base).ok_or("BLE init is not mapped to flash")?;
    if bus.flash_off(base + CODE.len() as u32 - 1) != Some(off + CODE.len() - 1) {
        return Err("BLE init crosses a noncontiguous flash mapping".into());
    }
    if bus.ble.original_flash.is_none() { bus.ble.original_flash = Some((off, bus.flash[off..off + CODE.len()].to_vec())); }
    bus.flash[off..off + CODE.len()].copy_from_slice(CODE);
    bus.invalidate_flash_code();
    Ok(())
}
fn init_next(cpu: &mut Cpu, bus: &mut SocBus) {
    let step = bus.ble.init_step;
    let result = cpu.x[10];
    // VHCI runs steps 6, 7 and 11 only: the others call native functions it never looked up, and a
    // guest can reach this hook at any step (a stray jump into the patched controller init).
    if bus.ble.adapter == Adapter::Vhci && !matches!(step, 6 | 7 | 11) {
        bus.ble.lines.note(format!("VHCI initialization reached step {step}, which it does not run"));
        finish(cpu, bus, 0x101);
        return;
    }
    if matches!(step, 3 | 4 | 8 | 9 | 10) && result != 0 {
        bus.ble.lines.note(format!("native initialization step {step} failed: {result:#x}"));
        finish(cpu, bus, result);
        return;
    }
    bus.ble.init_step += 1;
    let heap = bus.ble.heap;
    match step {
        0 => call(cpu, bus, "npl_freertos_funcs_init", &[]),
        1 => call(cpu, bus, "npl_freertos_funcs_get", &[]),
        2 if result != 0 => call(cpu, bus, "esp_register_npl_funcs", &[result]),
        3 => call(cpu, bus, "npl_freertos_mempool_init", &[]),
        4 => call(cpu, bus, "nimble_port_get_dflt_eventq", &[]),
        5 if ram(result, 4) => call(cpu, bus, "npl_freertos_eventq_init", &[result]),
        6 => call(cpu, bus, "calloc", &[1, heap_size(bus.ble.adapter)]),
        7 if ram(result, heap_size(bus.ble.adapter) as usize) && result & 3 == 0 => {
            bus.ble.heap = result;
            bus.load_bytes(result + 48, b"ble\0").unwrap();
            if bus.ble.adapter == Adapter::Vhci {
                bus.ble.init_step = 11;
                create_task(cpu, bus);
            } else { call(cpu, bus, "r_os_mempool_init", &[result, 16, 288, result + 512, result + 48]); }
        }
        8 => {
            // ESP-IDF's r_os_msys_get_pkthdr selects pools with mp_flags bit 1 set.
            bus.load_bytes(heap + 10, &[2]).unwrap();
            call(cpu, bus, "r_os_mbuf_pool_init", &[heap + 32, heap, 288, 16]);
        }
        9 => call(cpu, bus, "r_os_msys_register", &[heap + 32]),
        10 => create_task(cpu, bus),
        11 if result == 1 => {
            bus.ble.task_created = true;
            bus.ble.status = 1;
            finish(cpu, bus, 0);
        }
        _ => {
            bus.ble.lines.note(format!("{} initialization step {step} returned invalid result {result:#x}", bus.ble.adapter.name()));
            finish(cpu, bus, 0x101);
        }
    }
}
fn heap_size(adapter: Adapter) -> u32 { if adapter == Adapter::Vhci { VHCI_HEAP_SIZE } else { HEAP_SIZE } }
fn create_task(cpu: &mut Cpu, bus: &mut SocBus) {
    let heap = bus.ble.heap;
    call(cpu, bus, "xTaskCreatePinnedToCore", &[bus.ble.base + TASK, heap + 48, 4096, 0, 23, 0, 0]);
}
impl Adapter {
    fn name(self) -> &'static str { if self == Adapter::Vhci { "VHCI" } else { "native" } }
}
fn receive(cpu: &mut Cpu, bus: &mut SocBus, kind: u8, bytes: Vec<u8>) {
    if bytes.len() > 260 {
        bus.ble.lines.note("native packet exceeds 260 bytes; dropping".into());
        bus.ble.receive = Receive::Poll;
        call(cpu, bus, "vTaskDelay", &[1]);
        return;
    }
    if kind == 4 {
        bus.ble.receive = Receive::Event(bytes);
        call(cpu, bus, "malloc", &[260]);
    } else {
        bus.ble.receive = Receive::Acl(bytes);
        call(cpu, bus, "r_os_msys_get_pkthdr", &[260, 0]);
    }
}
fn task_next(cpu: &mut Cpu, bus: &mut SocBus) {
    let state = std::mem::take(&mut bus.ble.receive);
    let result = cpu.x[10];
    if bus.ble.status != 2 || bus.ble.callback == 0 {
        let owned = match &state {
            Receive::Event(_) if ram(result, 260) => Some(("free", result)),
            Receive::Acl(_) if ram(result, 24) => Some(("r_os_mbuf_free_chain", result)),
            Receive::Appended(mbuf, _) => Some(("r_os_mbuf_free_chain", *mbuf)),
            _ => None,
        };
        if let Some((name, ptr)) = owned {
            bus.ble.receive = Receive::Freed;
            call(cpu, bus, name, &[ptr]);
        } else { call(cpu, bus, "vTaskDelay", &[1]); }
        return;
    }
    match state {
        Receive::Poll if bus.ble.status == 2 && bus.ble.callback != 0 => {
            if let Some(mut bytes) = bus.ble.session.pop_packet() {
                let kind = bytes.remove(0);
                receive(cpu, bus, kind, bytes);
                return;
            }
        }
        Receive::Event(bytes) if ram(result, 260) => {
            bus.load_bytes(result, &bytes).unwrap();
            cpu.x[5] = bus.ble.callback;
            cpu.x[10] = 4;
            cpu.x[11] = result;
            cpu.x[12] = bytes.len() as u32;
            bus.ble.receive = Receive::Delivered;
            redirect(cpu, cpu.x[1]);
            return;
        }
        Receive::Acl(bytes) if ram(result, 24) && bytes.len() <= 260 => {
            let scratch = bus.ble.heap + 64;
            bus.load_bytes(scratch, &bytes).unwrap();
            bus.ble.receive = Receive::Appended(result, bytes.len() as u32);
            call(cpu, bus, "r_os_mbuf_append", &[result, scratch, bytes.len() as u32]);
            return;
        }
        Receive::Appended(mbuf, len) => {
            if result == 0 {
                cpu.x[5] = bus.ble.callback;
                cpu.x[10] = 2;
                cpu.x[11] = mbuf;
                cpu.x[12] = len;
                bus.ble.receive = Receive::Delivered;
                redirect(cpu, cpu.x[1]);
            } else {
                bus.ble.lines.note(format!("native ACL append failed: {result}"));
                bus.ble.receive = Receive::Freed;
                call(cpu, bus, "r_os_mbuf_free_chain", &[mbuf]);
            }
            return;
        }
        Receive::Retry(kind, bytes) => {
            receive(cpu, bus, kind, bytes);
            return;
        }
        Receive::Event(bytes) => {
            bus.ble.lines.note("native event allocation failed; retrying".into());
            bus.ble.receive = Receive::Retry(4, bytes);
        }
        Receive::Acl(bytes) => {
            bus.ble.lines.note("native ACL allocation failed; retrying".into());
            bus.ble.receive = Receive::Retry(2, bytes);
        }
        Receive::Delivered if result != 0 => bus.ble.lines.note(format!("native receive callback failed: {result}")),
        _ => {}
    }
    // Let the host finish command processing before the next asynchronous event.
    call(cpu, bus, "vTaskDelay", &[1]);
}
/// One H4 packet a turn into the callback `esp_vhci_host_register_callback` took, then a tick's
/// delay, as on the S3/C3. IDF v5.5.4 hands `notify_host_recv` the type byte and the packet in a
/// buffer it frees on return (`hci_driver_vhci_controller_tx`), and Bluedroid copies it
/// (`hci_hal_h4.c` `host_recv_pkt_cb`), so one buffer serves every packet.
fn vhci_task_next(cpu: &mut Cpu, bus: &mut SocBus) {
    let result = cpu.x[10];
    match std::mem::take(&mut bus.ble.receive) {
        Receive::Delivered => if result != 0 { bus.ble.lines.note(format!("VHCI receive callback failed: {result}")) },
        _ if bus.ble.status == 2 && bus.ble.callback != 0 => {
            if let Some(bytes) = bus.ble.session.pop_packet() {
                if vhci_deliver(cpu, bus, &bytes) { return; }
            }
        }
        _ => {}
    }
    call(cpu, bus, "vTaskDelay", &[1]);
}
/// Calls the host's callback with one H4 packet, or drops it with a log line and returns false.
fn vhci_deliver(cpu: &mut Cpu, bus: &mut SocBus, bytes: &[u8]) -> bool {
    // Only events and ACL: Bluedroid frees an ISO packet's buffer itself (v5.5.4
    // `hci_hal_h4.c:631-639`), and this one is the middle of the task's heap.
    if !matches!(bytes.first(), Some(2 | 4)) {
        bus.ble.lines.note(format!("VHCI packet type {:#04x} is not an event or ACL; dropping", bytes.first().copied().unwrap_or(0)));
        return false;
    }
    if bytes.len() > 261 {
        bus.ble.lines.note("VHCI packet exceeds 261 bytes; dropping".into());
        return false;
    }
    let buffer = bus.ble.heap + 64;
    bus.load_bytes(buffer, bytes).unwrap();
    if bus.debug.has("ble") { eprintln!("[ble] rx {bytes:02x?}"); }
    cpu.x[5] = bus.ble.callback;
    cpu.x[10] = buffer;
    cpu.x[11] = bytes.len() as u32;
    bus.ble.receive = Receive::Delivered;
    redirect(cpu, cpu.x[1]);
    true
}
fn code(bus: &mut SocBus, pc: u32) -> bool {
    pc & 1 == 0 && ((FLASH_LOW..FLASH_HIGH).contains(&pc) || (SRAM_LOW..SRAM_HIGH).contains(&pc)) && bus.fetch(pc).is_ok()
}

/// The substitution at the core's pc, if there is one. The machine asks at every pc in a bucket of
/// its 64-bit bloom, nearly all of them no hook (EX280): the sorted `hooks` answer those without
/// hashing the pc.
#[inline(always)]
pub fn intercept(cpu: &mut Cpu, bus: &mut SocBus) -> bool {
    bus.ble.hooks.binary_search(&cpu.pc).is_ok() && hit(cpu, bus)
}

#[inline(never)]
fn hit(cpu: &mut Cpu, bus: &mut SocBus) -> bool {
    let Some(&hook) = bus.ble.kinds.get(&cpu.pc) else {
        return false;
    };
    bus.ble.session.advance_to(bus.cycles);
    let arg = cpu.x[10];
    let mut result = 0;
    match hook {
        Hook::Init => {
            if bus.ble.status != 0 {
                result = INVALID_STATE;
            } else if !ram(arg, 4) {
                result = INVALID_ARG;
            } else if bus.ble.task_created {
                bus.ble.status = 1;
            } else if bus.ble.init_step != 0 {
                result = INVALID_STATE;
            } else if let Err(error) = install(bus) {
                bus.ble.lines.note(error);
                result = INVALID_ARG;
            } else {
                // Bluedroid's VHCI needs neither NPL nor an mbuf pool: it starts at the heap.
                bus.ble.init_step = if bus.ble.adapter == Adapter::Vhci { 6 } else { 0 };
                cpu.flush_caches();
                redirect(cpu, bus.ble.base + INIT);
                return true;
            }
        }
        Hook::InitNext => {
            init_next(cpu, bus);
            return true;
        }
        Hook::TaskNext => {
            if bus.ble.adapter == Adapter::Vhci { vhci_task_next(cpu, bus) } else { task_next(cpu, bus) }
            return true;
        }
        Hook::Enable => {
            if bus.ble.status != 1 {
                result = INVALID_STATE;
            } else if arg != 1 {
                result = INVALID_ARG;
            } else { bus.ble.status = 2; }
        }
        Hook::Disable => {
            if bus.ble.status != 2 {
                result = INVALID_STATE;
            } else { bus.ble.status = 1; }
        }
        Hook::Deinit => {
            if bus.ble.status != 1 {
                result = INVALID_STATE;
            } else {
                bus.ble.status = 0;
                bus.ble.callback = 0;
                bus.ble.session.reset();
                let cycles = bus.cycles;
                bus.ble.log(cycles);
            }
        }
        Hook::Status => result = bus.ble.status,
        // retain the guest task and pool until reboot; teardown needs a guest task join.
        Hook::Release => { if bus.ble.status != 0 { result = INVALID_STATE; } }
        Hook::Register => {
            if code(bus, arg) { bus.ble.callback = arg; } else { result = INVALID_ARG; }
        }
        // ESP_FAIL unless enabled, as IDF v5.5.4's; the table's second entry is notify_host_recv.
        Hook::VhciRegister => {
            let recv = if bus.ble.status == 2 { arg.checked_add(4).and_then(|at| bus.read32_unpriced(at).ok()) } else { None };
            match recv {
                Some(recv) if code(bus, recv) => bus.ble.callback = recv,
                _ => result = ESP_FAIL,
            }
        }
        // IDF v5.5.4 returns nothing and drops the packet unless enabled; the caller keeps the buffer.
        Hook::VhciSend => {
            let len = cpu.x[11] as u16 as usize;
            if bus.ble.status == 2 {
                let bytes = if len == 0 { Err("BLE invalid packet pointer or length".to_string()) } else {
                    packet(bus, arg, 1).and_then(|kind| Ok([kind, packet(bus, arg + 1, len - 1)?].concat()))
                };
                match bytes {
                    Ok(bytes) => {
                        if bus.debug.has("ble") { eprintln!("[ble] tx {bytes:02x?}"); }
                        bus.ble.session.send(&bytes);
                        bus.ble.log(bus.cycles);
                    }
                    Err(error) => bus.ble.lines.note(error),
                }
            }
        }
        Hook::Alloc => {
            if (1..=3).contains(&arg) {
                cpu.x[10] = 260;
                redirect(cpu, bus.ble.symbols["malloc"]);
                return true;
            }
            result = 0;
        }
        Hook::Free => {
            redirect(cpu, bus.ble.symbols["free"]);
            return true;
        }
        Hook::Command | Hook::Acl => {
            let bytes = if matches!(hook, Hook::Command) {
                packet(bus, arg, 3).and_then(|header| packet(bus, arg, 3 + header[2] as usize)).map(|mut p| {
                    p.insert(0, 1);
                    p
                })
            } else {
                acl(bus, arg)
            };
            match bytes {
                Ok(bytes) if bus.ble.status == 2 => {
                    if bus.debug.has("ble") { eprintln!("[ble] tx {bytes:02x?}"); }
                    bus.ble.session.send(&bytes);
                    bus.ble.log(bus.cycles);
                }
                Err(error) => {
                    bus.ble.lines.note(error);
                    result = INVALID_ARG;
                }
                _ => result = INVALID_STATE,
            }
            // Both transport entry points consume the caller's allocation, even on failure.
            if ram(arg, if matches!(hook, Hook::Command) { 3 } else { 24 }) {
                cpu.x[5] = bus.ble.symbols[if matches!(hook, Hook::Command) { "free" } else { "r_os_mbuf_free_chain" }];
                cpu.x[11] = result;
                redirect(cpu, bus.ble.base + FREE_CMD);
                return true;
            }
        }
        Hook::PowerGet => result = 5,
        Hook::PowerSet => {}
    }
    cpu.return_from_stub(bus, result);
    true
}

const CODE: &[u8] = &[
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x13, 0x01, 0x01,
    0xff, 0x23, 0x26, 0x11, 0x00, 0xef, 0x00, 0x80, 0x05, 0x63, 0x86, 0x02, 0x00, 0xe7, 0x80, 0x02, 0x00, 0x6f, 0xf0,
    0x5f, 0xff, 0x83, 0x20, 0xc1, 0x00, 0x13, 0x01, 0x01, 0x01, 0x67, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xef, 0x00, 0x40, 0x03, 0xe7, 0x80, 0x02, 0x00, 0x6f, 0xf0, 0x9f, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x13, 0x01, 0x01, 0xff, 0x23, 0x26, 0x11, 0x00, 0x23, 0x24, 0xb1, 0x00, 0xe7, 0x80, 0x02,
    0x00, 0x03, 0x25, 0x81, 0x00, 0x83, 0x20, 0xc1, 0x00, 0x13, 0x01, 0x01, 0x01, 0x67, 0x80, 0x00, 0x00, 0x67, 0x80,
    0x00, 0x00, 0x67, 0x80, 0x00, 0x00,
];

#[cfg(test)]
mod tests {
    use super::*;
    const ENTRY: u32 = FLASH_LOW + 2;
    const RETURN: u32 = FLASH_LOW + 0x1000;
    const HEAP: u32 = SRAM_LOW + 0x4000;
    const CALLBACK: u32 = FLASH_LOW + 0x1800;

    fn fixture() -> (SocBus, HashMap<String, u32>) {
        let mut bus = SocBus::new(4 << 20, [0; 6]);
        bus.mmu[0] = crate::bus::MMU_VALID;
        let names = [
            "esp_bt_controller_enable",
            "hci_transport_host_callback_register",
            "r_ble_hci_trans_buf_alloc",
            "r_ble_hci_trans_buf_free",
            "ble_transport_to_ll_cmd_impl",
            "ble_transport_to_ll_acl_impl",
            "npl_freertos_funcs_init",
            "npl_freertos_funcs_get",
            "esp_register_npl_funcs",
            "npl_freertos_mempool_init",
            "nimble_port_get_dflt_eventq",
            "npl_freertos_eventq_init",
            "calloc",
            "malloc",
            "free",
            "r_os_mempool_init",
            "r_os_mbuf_pool_init",
            "r_os_msys_register",
            "r_os_msys_get_pkthdr",
            "r_os_mbuf_append",
            "r_os_mbuf_free_chain",
            "xTaskCreatePinnedToCore",
            "vTaskDelay",
        ];
        let mut symbols: HashMap<String, u32> =
            names.into_iter().enumerate().map(|(i, name)| (name.into(), FLASH_LOW + 0x200 + i as u32 * 4)).collect();
        symbols.insert("esp_bt_controller_init".into(), ENTRY);
        bus.ble.enable(&symbols, 0x200, "v5.5.4").unwrap();
        (bus, symbols)
    }
    fn caller(pc: u32, arg: u32) -> Cpu {
        let mut cpu = Cpu::new_rv32imac();
        cpu.pc = pc;
        cpu.x[1] = RETURN;
        cpu.x[2] = SRAM_HIGH - 0x100;
        cpu.x[10] = arg;
        cpu
    }

    /// Bluedroid's v5.5.4 gatt_server ELF: VHCI and the shared lifecycle, no NimBLE transport.
    fn vhci_fixture() -> (SocBus, HashMap<String, u32>) {
        let mut bus = SocBus::new(4 << 20, [0; 6]);
        bus.mmu[0] = crate::bus::MMU_VALID;
        let names = ["esp_bt_controller_enable", "esp_vhci_host_register_callback", "esp_vhci_host_send_packet",
            "esp_vhci_host_check_send_available", "hci_transport_host_callback_register", "r_ble_hci_trans_buf_alloc",
            "r_ble_hci_trans_buf_free", "calloc", "malloc", "free", "xTaskCreatePinnedToCore", "vTaskDelay"];
        let mut symbols: HashMap<String, u32> =
            names.into_iter().enumerate().map(|(i, name)| (name.into(), FLASH_LOW + 0x200 + i as u32 * 4)).collect();
        symbols.insert("esp_bt_controller_init".into(), ENTRY);
        bus.ble.enable(&symbols, 0x200, "v5.5.4").unwrap();
        (bus, symbols)
    }

    /// `intercept` binary-searches `hooks`: they are the sorted keys of `kinds` for both adapters, and
    /// a hook at a halfword pc (as in IDF v5.5.4 `gatt_server`, `esp_bt_controller_get_status` at
    /// 0x4200ddf6) is hit while the pcs beside it are not (EX280).
    #[test]
    fn hooks_are_the_sorted_keys_and_a_halfword_hook_is_hit_exactly() {
        for (mut bus, mut symbols) in [fixture(), vhci_fixture()] {
            let mut keys: Vec<u32> = bus.ble.kinds.keys().copied().collect();
            keys.sort_unstable();
            assert_eq!(bus.ble.hooks, keys, "{}", bus.ble.adapter.name());
            const STATUS: u32 = FLASH_LOW + 0xf6;
            symbols.insert("esp_bt_controller_get_status".into(), STATUS);
            bus.ble.enable(&symbols, 0x200, "v5.5.4").unwrap();
            assert!(bus.ble.hooks.windows(2).all(|w| w[0] < w[1]) && bus.ble.hooks.contains(&STATUS));
            bus.ble.status = 2;
            for pc in [STATUS & !3, STATUS + 2, STATUS - 1] {
                let mut cpu = caller(pc, 0);
                assert!(!intercept(&mut cpu, &mut bus), "{pc:#x} is no hook");
                assert_eq!(cpu.pc, pc);
            }
            let mut cpu = caller(STATUS, 0);
            assert!(intercept(&mut cpu, &mut bus));
            assert_eq!((cpu.pc, cpu.x[10]), (RETURN, 2));
        }
    }

    #[test]
    fn enable_picks_the_transport_the_elf_links_and_names_what_each_lacks() {
        let (bus, symbols) = fixture();
        assert_eq!(bus.ble.adapter, Adapter::Native);
        assert!(bus.ble.kinds.contains_key(&symbols["ble_transport_to_ll_cmd_impl"]));
        let (bus, symbols) = vhci_fixture();
        assert_eq!(bus.ble.adapter, Adapter::Vhci);
        assert!(matches!(bus.ble.kinds[&symbols["esp_vhci_host_send_packet"]], Hook::VhciSend));
        assert!(matches!(bus.ble.kinds[&symbols["esp_vhci_host_register_callback"]], Hook::VhciRegister));
        // The controller path below the public VHCI entries stays the guest's own and unreached.
        for name in ["hci_transport_host_callback_register", "r_ble_hci_trans_buf_alloc", "esp_vhci_host_check_send_available"] {
            assert!(!bus.ble.kinds.contains_key(&symbols[name]), "{name}");
        }
        assert_eq!(bus.ble.symbols.keys().copied().collect::<std::collections::BTreeSet<_>>(), VHCI_CALLS.into());
        let mut ble = Ble::default();
        let mut partial = symbols.clone();
        partial.remove("esp_vhci_host_send_packet");
        partial.remove("vTaskDelay");
        let error = ble.enable(&partial, 0x200, "v5.5.4").unwrap_err();
        assert!(error.starts_with("BLE requires the ELF symbols of the NimBLE transport (missing "), "{error}");
        assert!(error.ends_with("or of Bluedroid's VHCI (missing esp_vhci_host_send_packet, vTaskDelay)"), "{error}");
        for name in ["ble_transport_to_ll_cmd_impl", "nimble_port_get_dflt_eventq", "r_os_mbuf_append", "vTaskDelay"] {
            assert!(error.contains(name), "{name}: {error}");
        }
        assert!(ble.hooks.is_empty(), "a refused enable installs nothing");
        // Both complete: the native transport, as before.
        let (_, mut both) = fixture();
        both.insert("esp_vhci_host_register_callback".into(), FLASH_LOW + 0x100);
        both.insert("esp_vhci_host_send_packet".into(), FLASH_LOW + 0x104);
        ble.enable(&both, 0x200, "v5.5.4").unwrap();
        assert_eq!(ble.adapter, Adapter::Native);
        assert!(!ble.kinds.contains_key(&(FLASH_LOW + 0x104)));
        assert!(vhci_fixture().0.ble.enable(&symbols, 0x200, "v5.4.2").unwrap_err().contains("idf_ver"));
    }

    #[test]
    fn vhci_init_allocates_a_heap_and_creates_the_task_without_npl() {
        let (mut bus, symbols) = vhci_fixture();
        let mut cpu = caller(ENTRY, SRAM_LOW + 0x100);
        let mut calls = Vec::new();
        for _ in 0..100 {
            if cpu.pc == RETURN { break; }
            if !intercept(&mut cpu, &mut bus) {
                if let Some((name, _)) = symbols.iter().find(|(_, pc)| **pc == cpu.pc) {
                    calls.push(name.as_str());
                    let result = match name.as_str() {
                        "calloc" => {
                            assert_eq!(&cpu.x[10..12], &[1, VHCI_HEAP_SIZE]);
                            HEAP
                        }
                        "xTaskCreatePinnedToCore" => {
                            assert_eq!(&cpu.x[10..17], &[bus.ble.base + TASK, HEAP + 48, 4096, 0, 23, 0, 0]);
                            assert_eq!(packet(&mut bus, HEAP + 48, 4).unwrap(), b"ble\0");
                            1
                        }
                        _ => 0,
                    };
                    cpu.return_from_stub(&mut bus, result);
                } else { assert!(cpu.step(&mut bus).trap().is_none()); }
            }
        }
        assert_eq!(calls, ["calloc", "xTaskCreatePinnedToCore"]);
        assert_eq!((cpu.pc, cpu.x[2], cpu.x[10]), (RETURN, SRAM_HIGH - 0x100, 0));
        assert!(bus.ble.task_created);
        assert_eq!(bus.ble.status, 1);
        let (mut bus, _) = vhci_fixture();
        let mut cpu = caller(ENTRY, SRAM_LOW + 0x100);
        assert!(intercept(&mut cpu, &mut bus));
        let mut cpu = caller(bus.ble.base + INIT_NEXT, 0);
        bus.ble.init_step = 7;
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!((cpu.x[5], cpu.x[10]), (0, 0x101), "a failed calloc fails init as ESP_ERR_NO_MEM");
        // A guest that reaches the init hook at a step VHCI does not run (after enable or a reboot,
        // step 0) fails init rather than calling a native function VHCI never looked up.
        for step in [0, 1, 5, 8, 10, 12] {
            let (mut bus, _) = vhci_fixture();
            bus.ble.init_step = step;
            let mut cpu = caller(bus.ble.base + INIT_NEXT, 0);
            assert!(intercept(&mut cpu, &mut bus));
            assert_eq!((cpu.x[5], cpu.x[10], bus.ble.init_step), (0, 0x101, step), "step {step}");
        }
    }

    #[test]
    fn vhci_register_send_and_receive_follow_idf_and_yield_after_each_packet() {
        let (mut bus, symbols) = vhci_fixture();
        install(&mut bus).unwrap();
        bus.ble.heap = HEAP;
        let table = SRAM_LOW + 0x9000;
        bus.load_bytes(table, &(FLASH_LOW + 0x1700).to_le_bytes()).unwrap();
        bus.load_bytes(table + 4, &CALLBACK.to_le_bytes()).unwrap();
        let call = |bus: &mut SocBus, name: &str, args: &[u32]| {
            let mut cpu = caller(symbols[name], args[0]);
            cpu.x[11..10 + args.len()].copy_from_slice(&args[1..]);
            assert!(intercept(&mut cpu, bus));
            assert_eq!(cpu.pc, RETURN);
            cpu.x[10]
        };
        bus.ble.status = 1;
        assert_eq!(call(&mut bus, "esp_vhci_host_register_callback", &[table]), ESP_FAIL, "IDF refuses before enable");
        bus.ble.status = 2;
        assert_eq!(call(&mut bus, "esp_vhci_host_register_callback", &[SRAM_HIGH - 2]), ESP_FAIL);
        // A readable table whose notify_host_recv is no callable code.
        let bad = SRAM_LOW + 0x9100;
        for recv in [0, CALLBACK + 1, SRAM_HIGH] {
            bus.load_bytes(bad + 4, &recv.to_le_bytes()).unwrap();
            assert_eq!(call(&mut bus, "esp_vhci_host_register_callback", &[bad]), ESP_FAIL, "{recv:#x}");
            assert_eq!(bus.ble.callback, 0);
        }
        assert_eq!(call(&mut bus, "esp_vhci_host_register_callback", &[table]), 0);
        assert_eq!(bus.ble.callback, CALLBACK);
        // HCI Reset as Bluedroid sends it: H4 type first, the buffer stays the caller's.
        bus.load_bytes(HEAP + 0x200, &[1, 3, 12, 0]).unwrap();
        call(&mut bus, "esp_vhci_host_send_packet", &[HEAP + 0x200, 4]);
        for (address, len) in [(HEAP + 0x200, 0), (HEAP + 0x200, 262), (SRAM_HIGH - 2, 4)] {
            call(&mut bus, "esp_vhci_host_send_packet", &[address, len]);
        }
        let mut cpu = caller(bus.ble.base + TASK, 0);
        let (mut delivered, mut yielded) = (false, false);
        for _ in 0..40 {
            if cpu.pc == CALLBACK {
                let len = cpu.x[11];
                assert_eq!(packet(&mut bus, cpu.x[10], len as usize).unwrap(), [4, 14, 4, 1, 3, 12, 0]);
                assert_eq!(cpu.x[10], HEAP + 64);
                cpu.return_from_stub(&mut bus, 0);
                delivered = true;
            } else if cpu.pc == symbols["vTaskDelay"] {
                assert!(delivered);
                assert_eq!(cpu.x[10], 1);
                yielded = true;
                break;
            } else if !intercept(&mut cpu, &mut bus) { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert!(delivered && yielded, "one Command Complete for the one valid packet, then a tick's delay");
        assert!(bus.ble.session.pop_packet().is_none(), "none of the invalid packets reached the controller");
        // A disabled controller drops what the host sends and delivers nothing.
        bus.ble.status = 1;
        call(&mut bus, "esp_vhci_host_send_packet", &[HEAP + 0x200, 4]);
        assert!(bus.ble.session.pop_packet().is_none());
        let mut cpu = caller(bus.ble.base + TASK_NEXT, 0);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["vTaskDelay"]);
    }

    #[test]
    fn vhci_task_delays_a_tick_between_packets() {
        let (mut bus, symbols) = vhci_fixture();
        install(&mut bus).unwrap();
        bus.ble.heap = HEAP;
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        // Two Read Local Version Information commands: two Command Completes queued at once.
        bus.ble.session.send(&[1, 1, 0x10, 0]);
        bus.ble.session.send(&[1, 1, 0x10, 0]);
        let mut cpu = caller(bus.ble.base + TASK, 0);
        let mut events = Vec::new();
        for _ in 0..80 {
            if cpu.pc == CALLBACK {
                events.push("packet");
                cpu.return_from_stub(&mut bus, 0);
            } else if cpu.pc == symbols["vTaskDelay"] {
                events.push("delay");
                if events.iter().filter(|e| **e == "packet").count() == 2 { break; }
                cpu.return_from_stub(&mut bus, 0);
            } else if !intercept(&mut cpu, &mut bus) { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert_eq!(events, ["packet", "delay", "packet", "delay"]);
    }

    #[test]
    fn vhci_delivers_only_events_and_acl_that_fit_the_buffer() {
        let (mut bus, _) = vhci_fixture();
        bus.ble.heap = HEAP;
        bus.ble.callback = CALLBACK;
        for (bytes, delivered) in [
            (vec![4, 14, 4, 1, 3, 12, 0], true),
            (vec![2, 1, 0x20, 0, 0], true),
            (vec![5, 1, 0, 0, 0], false),
            (vec![1, 3, 12, 0], false),
            (vec![], false),
            ([vec![2], vec![0; 260]].concat(), true),
            ([vec![2], vec![0; 261]].concat(), false),
        ] {
            bus.ble.receive = Receive::Poll;
            let mut cpu = caller(bus.ble.base + TASK_NEXT, 0);
            assert_eq!(vhci_deliver(&mut cpu, &mut bus, &bytes), delivered, "{:?}", bytes.first());
            assert_eq!(cpu.x[5] == CALLBACK, delivered);
            assert_eq!(matches!(bus.ble.receive, Receive::Delivered), delivered);
            if delivered { assert_eq!(&cpu.x[10..12], &[HEAP + 64, bytes.len() as u32]); }
        }
    }

    #[test]
    fn vhci_reboot_restores_flash_and_keeps_the_adapter() {
        let (mut bus, _) = vhci_fixture();
        let original = bus.flash[..256].to_vec();
        install(&mut bus).unwrap();
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        bus.ble.task_created = true;
        let hooks = bus.ble.hooks.clone();
        bus.mmu[0] = crate::bus::MMU_VALID | 1;
        esp_soc::SocBus::reboot(&mut bus, [0; 6]);
        assert_eq!(&bus.flash[..256], &original);
        assert_eq!((bus.ble.status, bus.ble.callback, bus.ble.task_created), (0, 0, false));
        assert_eq!(bus.ble.hooks, hooks);
        assert_eq!(bus.ble.adapter, Adapter::Vhci);
    }

    #[test]
    fn oversized_acl_is_dropped_before_allocation_without_retry() {
        let (mut bus, symbols) = fixture();
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        let mut cpu = caller(bus.ble.base + TASK_NEXT, 0);
        receive(&mut cpu, &mut bus, 2, vec![0; 261]);
        assert_eq!(cpu.x[5], symbols["vTaskDelay"]);
        assert!(matches!(bus.ble.receive, Receive::Poll));
        for _ in 0..3 {
            task_next(&mut cpu, &mut bus);
            assert_eq!(cpu.x[5], symbols["vTaskDelay"]);
            assert!(!matches!(bus.ble.receive, Receive::Retry(..)));
        }
        receive(&mut cpu, &mut bus, 2, vec![0; 260]);
        assert_eq!(cpu.x[5], symbols["r_os_msys_get_pkthdr"]);
        assert!(matches!(bus.ble.receive, Receive::Acl(_)));
    }

    #[test]
    fn missing_ble_symbols_precede_version_errors() {
        let mut ble = Ble::default();
        for version in ["", "v5.5.4"] {
            assert_eq!(ble.enable(&HashMap::new(), 0, version).unwrap_err(), "BLE requires ELF symbol esp_bt_controller_init");
        }
    }

    #[test]
    fn native_init_calls_guest_npl_allocators_and_creates_task_without_bss() {
        let (mut bus, symbols) = fixture();
        let mut cpu = caller(ENTRY, SRAM_LOW + 0x100);
        let mut calls = Vec::new();
        for _ in 0..150 {
            if cpu.pc == RETURN { break; }
            if !intercept(&mut cpu, &mut bus) {
                if let Some((name, _)) = symbols.iter().find(|(_, pc)| **pc == cpu.pc) {
                    calls.push(name.as_str());
                    let result = match name.as_str() {
                        "npl_freertos_funcs_get" | "nimble_port_get_dflt_eventq" => SRAM_LOW + 0x200,
                        "calloc" => {
                            assert_eq!(&cpu.x[10..12], &[1, HEAP_SIZE]);
                            HEAP
                        }
                        "r_os_mempool_init" => {
                            assert_eq!(&cpu.x[10..15], &[HEAP, 16, 288, HEAP + 512, HEAP + 48]);
                            0
                        }
                        "r_os_mbuf_pool_init" => {
                            assert_eq!(bus.read8_unpriced(HEAP + 10).unwrap(), 2);
                            assert_eq!(&cpu.x[10..14], &[HEAP + 32, HEAP, 288, 16]);
                            0
                        }
                        "xTaskCreatePinnedToCore" => {
                            assert_eq!(&cpu.x[10..17], &[bus.ble.base + TASK, HEAP + 48, 4096, 0, 23, 0, 0]);
                            1
                        }
                        _ => 0,
                    };
                    cpu.return_from_stub(&mut bus, result);
                } else { assert!(cpu.step(&mut bus).trap().is_none()); }
            }
        }
        assert_eq!(
            calls,
            [
                "npl_freertos_funcs_init",
                "npl_freertos_funcs_get",
                "esp_register_npl_funcs",
                "npl_freertos_mempool_init",
                "nimble_port_get_dflt_eventq",
                "npl_freertos_eventq_init",
                "calloc",
                "r_os_mempool_init",
                "r_os_mbuf_pool_init",
                "r_os_msys_register",
                "xTaskCreatePinnedToCore"
            ]
        );
        assert_eq!(cpu.pc, RETURN);
        assert_eq!(cpu.x[2], SRAM_HIGH - 0x100);
        assert_eq!(cpu.x[10], 0);
        assert!(bus.ble.task_created);
        assert_eq!(bus.ble.status, 1);
    }

    #[test]
    fn receive_task_allocates_event_transfers_ownership_and_yields() {
        let (mut bus, symbols) = fixture();
        install(&mut bus).unwrap();
        bus.ble.heap = HEAP;
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        bus.ble.session.send(&[1, 3, 12, 0]);
        let mut cpu = caller(bus.ble.base + TASK, 0);
        let event = SRAM_LOW + 0x8000;
        let mut delivered = false;
        let mut yielded = false;
        for _ in 0..40 {
            if cpu.pc == symbols["malloc"] {
                assert_eq!(cpu.x[10], 260);
                cpu.return_from_stub(&mut bus, event);
            } else if cpu.pc == CALLBACK {
                assert_eq!(&cpu.x[10..13], &[4, event, 6]);
                assert_eq!(packet(&mut bus, event, 6).unwrap(), [14, 4, 1, 3, 12, 0]);
                cpu.return_from_stub(&mut bus, 0);
                delivered = true;
            } else if cpu.pc == symbols["vTaskDelay"] {
                assert!(delivered);
                assert_eq!(cpu.x[10], 1);
                yielded = true;
                break;
            } else if !intercept(&mut cpu, &mut bus) { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert!(delivered && yielded);
        bus.ble.receive = Receive::Acl(vec![1, 0x20, 0, 0]);
        cpu = caller(bus.ble.base + TASK_NEXT, event);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["r_os_mbuf_append"]);
        assert_eq!(&cpu.x[10..13], &[event, HEAP + 64, 4]);
        cpu = caller(bus.ble.base + TASK_NEXT, 1);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["r_os_mbuf_free_chain"]);
        assert_eq!(cpu.x[10], event, "failed append must return mbuf to its guest pool");
    }

    #[test]
    fn native_tx_frees_commands_and_chained_acl_and_rejects_bad_chains() {
        let (mut bus, symbols) = fixture();
        install(&mut bus).unwrap();
        bus.ble.status = 2;
        bus.load_bytes(HEAP, &[3, 12, 0]).unwrap();
        let mut cpu = caller(symbols["ble_transport_to_ll_cmd_impl"], HEAP);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.pc, bus.ble.base + FREE_CMD);
        let mut freed = false;
        for _ in 0..12 {
            if cpu.pc == symbols["free"] {
                assert_eq!(cpu.x[10], HEAP);
                freed = true;
                cpu.return_from_stub(&mut bus, 0xdeadbeef);
            } else if cpu.pc == RETURN {
                break;
            } else { assert!(cpu.step(&mut bus).trap().is_none()); }
        }
        assert!(freed);
        assert_eq!(cpu.x[10], 0, "free's return register is not an HCI status");
        for (addr, next, data) in [(HEAP, HEAP + 32, HEAP + 64), (HEAP + 32, 0, HEAP + 66)] {
            bus.load_bytes(addr, &data.to_le_bytes()).unwrap();
            bus.load_bytes(addr + 4, &[0, 8, 2, 0]).unwrap();
            bus.load_bytes(addr + 12, &next.to_le_bytes()).unwrap();
        }
        bus.load_bytes(HEAP + 16, &4u16.to_le_bytes()).unwrap();
        bus.load_bytes(HEAP + 64, &[1, 0x20, 0, 0]).unwrap();
        assert_eq!(acl(&mut bus, HEAP).unwrap(), [2, 1, 0x20, 0, 0]);
        cpu = caller(symbols["ble_transport_to_ll_acl_impl"], HEAP);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.pc, bus.ble.base + FREE_CMD);
        assert_eq!(cpu.x[5], symbols["r_os_mbuf_free_chain"]);
        assert_eq!(cpu.x[10], HEAP);
        bus.load_bytes(HEAP + 32 + 12, &HEAP.to_le_bytes()).unwrap();
        assert!(acl(&mut bus, HEAP).unwrap_err().contains("chain"));
        assert!(packet(&mut bus, SRAM_HIGH - 1, 3).is_err());
    }

    #[test]
    fn receive_allocation_retries_and_shutdown_frees_untransferred_packets() {
        let (mut bus, symbols) = fixture();
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        bus.ble.receive = Receive::Event(vec![14, 4, 1, 3, 12, 0]);
        let mut cpu = caller(bus.ble.base + TASK_NEXT, 0);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["vTaskDelay"]);
        assert!(matches!(bus.ble.receive, Receive::Retry(4, _)));
        cpu = caller(bus.ble.base + TASK_NEXT, 0);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["malloc"]);
        bus.ble.status = 0;
        bus.ble.callback = 0;
        cpu = caller(bus.ble.base + TASK_NEXT, HEAP);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["free"]);
        assert_eq!(cpu.x[10], HEAP);
        bus.ble.receive = Receive::Appended(HEAP, 4);
        cpu = caller(bus.ble.base + TASK_NEXT, 0);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], symbols["r_os_mbuf_free_chain"]);
    }

    #[test]
    fn reboot_restores_physical_flash_and_keeps_hook_configuration() {
        let (mut bus, _) = fixture();
        let original = bus.flash[..256].to_vec();
        let flash_code = |bus: &mut SocBus| { let i = emu_core::Bus::code_page(bus, crate::bus::FLASH_LOW); emu_core::Bus::page_versions(bus)[i as usize] };
        let before = flash_code(&mut bus);
        let guest = bus.flash.to_vec();
        install(&mut bus).unwrap();
        assert_ne!(&bus.flash[..256], &original);
        assert_eq!(esp_soc::flash::guest_image(&bus).unwrap(), guest, "a saved image holds the guest's bytes, not the trampoline");
        assert_ne!(flash_code(&mut bus), before, "patched flash code must be decoded again");
        let hooks = bus.ble.hooks.clone();
        bus.mmu[0] = crate::bus::MMU_VALID | 1;
        esp_soc::SocBus::reboot(&mut bus, [0; 6]);
        assert_eq!(&bus.flash[..256], &original);
        assert_eq!(bus.ble.hooks, hooks);
        assert_eq!(bus.ble.heap, 0);
        assert!(!bus.ble.task_created);
        assert!(bus.ble.original_flash.is_none());
    }
    /// An ELF over `symbols` for `SocBus::enable_ble`: an IDF v5.5.4 app descriptor and a 0x200-byte controller init.
    fn elf(symbols: &HashMap<String, u32>) -> esp_soc::elf::Elf {
        const DESC: u32 = 0x4200_8000;
        let mut elf = esp_soc::elf::Elf { by_name: symbols.clone(), ..Default::default() };
        elf.by_name.insert("esp_app_desc".into(), DESC);
        elf.symbol_sizes.insert("esp_bt_controller_init".into(), 0x200);
        let mut data = vec![0; 256];
        data[..4].copy_from_slice(&0xabcd5432u32.to_le_bytes());
        data[112..118].copy_from_slice(b"v5.5.4");
        elf.sections.push(esp_soc::elf::Section { name: ".flash.appdesc".into(), addr: DESC, data, is_bss: false });
        elf
    }
    /// The guest's code at flash 0..256 and the VHCI trampoline over it: (guest image, trampoline's offset).
    fn patched_vhci() -> (SocBus, HashMap<String, u32>, Vec<u8>, usize) {
        let (mut bus, symbols) = vhci_fixture();
        let code: Vec<u8> = (0..=255).collect();
        esp_soc::SocBus::write_flash(&mut bus, 0, &code).unwrap();
        let guest = bus.flash.to_vec();
        install(&mut bus).unwrap();
        let off = bus.flash_off(bus.ble.base).unwrap();
        assert_eq!(&bus.flash[off..off + CODE.len()], CODE);
        (bus, symbols, guest, off)
    }

    #[test]
    fn host_writes_under_the_trampoline_are_what_the_next_boot_runs() {
        use esp_soc::SocBus as _;
        let (mut bus, _, mut guest, off) = patched_vhci();
        let flash_code = |bus: &mut SocBus| { let i = emu_core::Bus::code_page(bus, crate::bus::FLASH_LOW); emu_core::Bus::page_versions(bus)[i as usize] };
        let before = flash_code(&mut bus);
        // From two bytes before the trampoline to two after it: an app image written over the running one.
        let written: Vec<u8> = (0..CODE.len() + 4).map(|i| 0x80 ^ i as u8).collect();
        bus.write_flash(off - 2, &written).unwrap();
        guest[off - 2..off - 2 + written.len()].copy_from_slice(&written);
        assert_ne!(flash_code(&mut bus), before, "the bytes around the trampoline are decoded again");
        assert_eq!(&bus.flash[off..off + CODE.len()], CODE, "the hooks are live: the trampoline stays");
        assert_eq!(&bus.flash[off - 2..off], &written[..2]);
        assert_eq!(&bus.flash[off + CODE.len()..off + CODE.len() + 2], &written[written.len() - 2..]);
        assert_eq!(bus.flash_patch(), Some((off, &written[2..2 + CODE.len()])), "the copy holds the host's bytes");
        assert_eq!(bus.read_flash(off, CODE.len()), Some(CODE));
        assert_eq!(esp_soc::flash::guest_image(&bus).unwrap(), guest);
        bus.reboot([0; 6]);
        assert_eq!(&bus.flash[..], &guest[..], "a reset puts the host's bytes under the trampoline in");
        assert_eq!(bus.flash_patch(), None);
        bus.mmu[0] = crate::bus::MMU_VALID;
        install(&mut bus).unwrap();
        assert_eq!(bus.flash_patch(), Some((off, &written[2..2 + CODE.len()])), "the next boot's patch keeps them as the guest's");
    }

    #[test]
    fn enable_puts_the_code_back_before_new_hooks_so_no_trampoline_is_left() {
        use esp_soc::SocBus as _;
        let (mut bus, mut symbols, mut guest, off) = patched_vhci();
        bus.write_flash(off + 4, &[0xa5; 4]).unwrap();
        guest[off + 4..off + 8].fill(0xa5);
        // Another app: its controller init 0x100 further on.
        let entry = ENTRY + 0x100;
        symbols.insert("esp_bt_controller_init".into(), entry);
        // Refused first, for a missing symbol and for another IDF release: that changes nothing.
        let state = |bus: &mut SocBus| {
            let page = emu_core::Bus::code_page(bus, crate::bus::FLASH_LOW) as usize;
            (bus.flash.to_vec(), bus.flash_patch().map(|(at, bytes)| (at, bytes.to_vec())), bus.ble.hooks.clone(), emu_core::Bus::page_versions(bus)[page])
        };
        let before = state(&mut bus);
        let mut missing = elf(&symbols);
        missing.by_name.remove("vTaskDelay");
        assert!(bus.enable_ble(&missing).unwrap_err().contains("vTaskDelay"));
        let mut other_idf = elf(&symbols);
        other_idf.sections[0].data[112..118].copy_from_slice(b"v5.4.0");
        assert!(bus.enable_ble(&other_idf).unwrap_err().contains("v5.5.x"));
        assert!(state(&mut bus) == before, "a refused ELF leaves the trampoline, its copy, the hooks and the decoded code");
        bus.enable_ble(&elf(&symbols)).unwrap();
        assert_eq!(&bus.flash[..], &guest[..], "the old trampoline is gone, with the host's bytes under it");
        assert_eq!(bus.flash_patch(), None);
        assert_eq!(bus.ble.base, (entry + 3) & !3);
        install(&mut bus).unwrap();
        let moved = bus.flash_off(bus.ble.base).unwrap();
        assert_eq!(moved, off + 0x100);
        assert_eq!(bus.flash_patch(), Some((moved, &guest[moved..moved + CODE.len()])), "the new patch saves the guest's bytes");
        bus.reboot([0; 6]);
        assert_eq!(&bus.flash[..], &guest[..], "a reset leaves no trampoline, old or new");
    }

    #[test]
    fn restore_flash_patch_puts_the_guest_code_back_and_keeps_the_hooks() {
        use esp_soc::SocBus as _;
        let (mut bus, _, guest, off) = patched_vhci();
        let flash_code = |bus: &mut SocBus| { let i = emu_core::Bus::code_page(bus, crate::bus::FLASH_LOW); emu_core::Bus::page_versions(bus)[i as usize] };
        let (before, hooks) = (flash_code(&mut bus), bus.ble.hooks.clone());
        bus.restore_flash_patch();
        assert_eq!(&bus.flash[..], &guest[..]);
        assert_ne!(flash_code(&mut bus), before, "the guest's code is decoded again");
        assert_eq!((bus.flash_patch(), &bus.ble.hooks), (None, &hooks));
        let after = flash_code(&mut bus);
        bus.restore_flash_patch();
        assert_eq!(flash_code(&mut bus), after, "nothing to put back, nothing to decode again");
        install(&mut bus).unwrap();
        assert_eq!(bus.flash_patch(), Some((off, &guest[off..off + CODE.len()])));
    }

    #[test]
    fn native_mbuf_bounds_precede_data_reads() {
        let (mut bus, _) = fixture();
        bus.load_bytes(HEAP, &SRAM_HIGH.to_le_bytes()).unwrap();
        bus.load_bytes(HEAP + 4, &[0, 8, 5, 0]).unwrap();
        bus.load_bytes(HEAP + 16, &4u16.to_le_bytes()).unwrap();
        assert_eq!(acl(&mut bus, HEAP).unwrap_err(), "BLE inconsistent mbuf lengths");
        bus.load_bytes(HEAP + 16, &261u16.to_le_bytes()).unwrap();
        assert_eq!(acl(&mut bus, HEAP).unwrap_err(), "BLE ACL exceeds controller packet size");
    }
    #[test]
    fn native_tx_errors_free_owned_buffers_and_preserve_status() {
        let (mut bus, symbols) = fixture();
        install(&mut bus).unwrap();
        bus.load_bytes(HEAP, &[3, 12, 0]).unwrap();
        for (name, free, status, expected) in [
            ("ble_transport_to_ll_cmd_impl", "free", 0, INVALID_STATE),
            ("ble_transport_to_ll_acl_impl", "r_os_mbuf_free_chain", 2, INVALID_ARG),
        ] {
            bus.ble.status = status;
            let mut cpu = caller(symbols[name], HEAP);
            assert!(intercept(&mut cpu, &mut bus));
            let mut frees = 0;
            for _ in 0..12 {
                if cpu.pc == RETURN { break; }
                if cpu.pc == symbols[free] {
                    assert_eq!(cpu.x[10], HEAP);
                    frees += 1;
                    cpu.return_from_stub(&mut bus, 0xdeadbeef);
                } else { assert!(cpu.step(&mut bus).trap().is_none()); }
            }
            assert_eq!(frees, 1);
            assert_eq!(cpu.pc, RETURN);
            assert_eq!(cpu.x[10], expected);
            assert_eq!(cpu.x[2], SRAM_HIGH - 0x100);
        }
    }
    #[test]
    fn native_acl_callback_receives_length() {
        let (mut bus, _) = fixture();
        bus.ble.status = 2;
        bus.ble.callback = CALLBACK;
        bus.ble.receive = Receive::Appended(HEAP, 19);
        let mut cpu = caller(bus.ble.base + TASK_NEXT, 0);
        assert!(intercept(&mut cpu, &mut bus));
        assert_eq!(cpu.x[5], CALLBACK);
        assert_eq!(&cpu.x[10..13], &[2, HEAP, 19]);
    }
    #[test]
    fn native_enable_checks_version_and_symbol_extent() {
        let (mut bus, symbols) = fixture();
        for version in ["", "v4.4.7", "v5.4.1", "v5.50.0", "v5.5.", "v5.5.x", "v5.5.4garbage", "v6.0.0"] {
            assert!(bus.ble.enable(&symbols, 512, version).unwrap_err().contains("idf_ver"));
        }
        for version in ["v5.5.0", "v5.5.4", "5.5.4", "v5.5.4-12-gabcd"] {
            assert!(bus.ble.enable(&symbols, CODE.len() as u32 + 2, version).is_ok());
        }
        assert!(bus.ble.enable(&symbols, CODE.len() as u32 + 1, "v5.5.4").unwrap_err().contains("room"));
    }

    const DATA: u32 = SRAM_LOW + 0x2000;
    /// `j .`
    const LOOP: u32 = SRAM_LOW + 0x1000;
    const SPIN: [u8; 2] = [0x01, 0xa0];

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
            let (mut bus, symbols) = vhci_fixture();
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
            cpu.x[11] = 4;
            cpu.x[1] = LOOP;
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
}
