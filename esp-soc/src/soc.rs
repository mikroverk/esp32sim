//! What a chip provides to `Machine`: its cores, and a bus that also answers the machine's
//! questions about console output, reset, boot, the board, audio and interrupt routing.
use crate::board::BoardModel;
use emu_core::{Bus, Core, LifecycleKind};
use esp_periph::Misc;

/// Why `Machine::run` returned.
#[derive(Clone, Debug)]
pub enum Stop {
    MaxInsns,
    Halted,
    Breakpoint(u32),
    Unimplemented(u32, u32),
    /// a chip reset was requested (software, watchdog): `reboot()` and run again
    SwReset,
    /// `simcall` — Xtensa semihosting. The address is where the run of blocks started, up to a scheduling
    /// round before the `simcall`, which is at the core's `pc - 3`.
    Simcall(u32),
    /// `ebreak` with no handler installed — a panic or an assert in a RISC-V guest
    Ebreak(u32),
    /// `--watch`: a word changed value (addr, old, new)
    Watch(u32, u32, u32),
    Exceptions(u64),
    /// The model could not price an execution event. Its effects remain committed.
    CostModel { core: usize, pc: u32, reason: String },
    /// A timing configuration or lifecycle event was rejected.
    CostModelLifecycle { kind: LifecycleKind, reason: String },
    /// The host asked for the run to end ([`StopRequest`]): at the end of the scheduling round or
    /// batch in which it asked. Run again to go on; the run continues as if it had not stopped.
    Requested,
}

/// A host's request to end `Machine::run` (`Machine::stop_request`). A board or BLE controller
/// callback holds a clone and calls [`request`](Self::request) when it records something the host
/// must act on before the guest runs much further; `run` returns `Stop::Requested` at the end of
/// the scheduling round or batch in which the request was made; `run_until_cycle` returns
/// `RunUntil::Requested`. How far a core can run past the event that asked, by its own clock:
/// - rounds (`run`, `run_until_cycle`, EX133 virtual quanta, EX177 round batches): one quantum,
///   64 instructions natively and 256 on wasm32, each at one cycle. A request from another host
///   thread during a virtual-quantum run is seen where the core comes back to the machine, which
///   natively can be the end of the run, up to `Machine::vq_max` quanta later;
/// - approximate timing, with or without frontiers: one quantum of instructions times the CPI,
///   plus memory stalls; with frontiers and virtual quanta a core running alone batches up to 4096
///   instructions (EX139), so a request from a function hook (VHCI's `send_h4`) can land that
///   late. A device register access ends such a batch before it, so a board's GPIO or UART
///   callback is not delayed by it;
/// - a cost model: the priced instruction that made it.
///
/// Device time (`cycles`) may stand behind the core at the stop: on the frontier path it has not
/// yet caught up with the core's batch. A request made between runs ends the next run before it
/// executes anything. When the run reaches `max_cycles` or the `max_insns` budget at the same
/// round's end, or resets, that stop is returned first and the request ends the next run (once
/// `max_cycles` allows one) before it executes anything; [`clear`](Self::clear) withdraws it. The
/// machine clears the request when it returns for it. A run that is stopped and run again goes on
/// with the same schedule, instruction for instruction, as one that was not; each console stream
/// is the same, but the merged console (`console.all`, and stdout with more than one console on)
/// orders the streams by when they were drained, as any slicing of a run does. `request` releases
/// and the machine's `take` acquires, so what another thread wrote before `request` is visible to
/// the host once the run returns for it.
#[derive(Clone, Default, Debug)]
pub struct StopRequest(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl StopRequest {
    /// Ask the run to end at its next round boundary.
    pub fn request(&self) { self.0.store(true, std::sync::atomic::Ordering::Release); }
    /// Whether a request is pending.
    #[inline]
    pub fn is_requested(&self) -> bool { self.0.load(std::sync::atomic::Ordering::Relaxed) }
    /// Whether a request was pending; clears it.
    #[inline]
    pub fn take(&self) -> bool { self.is_requested() && self.0.swap(false, std::sync::atomic::Ordering::Acquire) }
    /// Withdraw a pending request.
    pub fn clear(&self) { self.0.store(false, std::sync::atomic::Ordering::Relaxed); }
}

/// Why `Machine::run_until_cycle` returned.
#[derive(Debug)]
pub enum RunUntil {
    /// device time is at (or, by the last instruction, just past) the target cycle
    Reached,
    /// the bus flagged a host event (`SocBus::take_host_event`): time stands at the instruction that
    /// caused it
    Yield,
    /// a [`StopRequest`] was made in the round that ended here, or before the call; a host event in
    /// the same round is returned first as `Yield`, and the request then ends the next call at once
    Requested,
    Stop(Stop),
}

/// A secondary core's state as its SoC registers say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoreState { Running, Held, Reset }

pub trait Soc: 'static {
    type Core: Core;
    type Bus: SocBus;
    const NAME: &'static str;
    /// Flash offset for a separately supplied bootloader image.
    const BOOTLOADER_OFFSET: usize = 0;
    /// The mask ROM ELF's file name in espressif/esp-rom-elfs.
    const ROM_ELF: &'static str;
    const CPU_HZ: u64;
    const CORES: usize;
    /// How far time jumps when every core sleeps (at most, unless the bus's `idle_skip_limit` allows
    /// more; deadlines and limits cut it).
    const IDLE_CHUNK: u64;
    /// The quanta a lone busy core may run in one go (EX133, `Machine::vq_max`) unless told otherwise.
    const VQ_DEFAULT: u64 = crate::machine::VQ_DEFAULT;
    /// Whether a run boots from the mask ROM and shows UART0 unless told otherwise; the others
    /// default to `--boot app` and both consoles.
    const ROM_BOOT_DEFAULT: bool = Self::CORES == 1;
    /// Symbols, in order of preference, that start the ROM's RAM-initialiser table.
    const ROM_DATA_TABLE: &'static [&'static str];
    /// Symbols, in order of preference, that end it.
    const ROM_DATA_TABLE_END: &'static [&'static str] = &["_data_end"];
    /// Bytes per table entry: (dst_start, dst_end, rom_src[, 0]) — 16 on the S3 and C3, 12 on the C6.
    const ROM_DATA_TABLE_STRIDE: u32 = 16;
    fn new_core(i: usize) -> Self::Core;
    /// Connect core-local state to resources owned by this machine's bus.
    fn new_core_with_bus(i: usize, _bus: &Self::Bus) -> Self::Core { Self::new_core(i) }
    /// Bring core `i` back to its reset state (after a chip reset or a release from reset).
    fn reset_core(core: &mut Self::Core, i: usize);
    /// Reset a core and invalidate any bus-owned presentation state erased by that reset.
    /// The default only resets the core; event-driven buses must specialize it to invalidate IRQs.
    #[inline]
    fn reset_core_with_bus(core: &mut Self::Core, _bus: &mut Self::Bus, i: usize) { Self::reset_core(core, i); }
    /// Set a core up to start the app image at `entry` as the 2nd-stage bootloader would have.
    fn boot_core(core: &mut Self::Core, entry: u32);
    /// The interrupt input of every core, from the bus's current source state.
    fn irqs(bus: &Self::Bus, out: &mut [<Self::Core as Core>::Irq]);
    /// Cold peripheral-change boundary, after interrupt presentation. A chip that powers
    /// its CPUs off can park them here without adding a sleep poll to instruction dispatch.
    #[inline]
    fn peripheral_event(_bus: &Self::Bus, _cores: &mut [Self::Core]) {}
    /// Optional function-entry substitutions, resolved from a guest ELF by the chip.
    fn function_hooks(_bus: &Self::Bus) -> &[u32] { &[] }
    fn function_hook(_core: &mut Self::Core, _bus: &mut Self::Bus) -> bool { false }
    fn core_state(_bus: &Self::Bus, _core: usize) -> CoreState { CoreState::Running }
    /// Core `core` took interrupt `irq` (the number its `Trap::Interrupt` carries): the place for
    /// what the interrupt controller does on acceptance, such as clearing an edge-triggered
    /// pending bit.
    #[inline(always)]
    fn interrupt_taken(_bus: &mut Self::Bus, _core: usize, _irq: u32) {}
    /// The machine is about to run core `core`: the place for a bus that decodes core-local
    /// addresses to learn whose they are.
    #[inline(always)]
    fn select_core(_bus: &mut Self::Bus, _core: usize) {}
    /// Refuse a bootloader or application image (an `esp_image_header_t` first) this model cannot
    /// run, such as one built for another silicon revision; the error completes "the image ...".
    /// The front ends call it for the images they load, before the first instruction.
    fn check_image(_image: &[u8]) -> Result<(), String> { Ok(()) }
}

/// Programmed GPIO state, not the resolved electrical level or peripheral-matrix output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpioState {
    pub output: bool,
    pub output_enable: bool,
    pub pull_up: bool,
    pub pull_down: bool,
}

impl GpioState {
    /// Construct a snapshot of the output latch, output enable and programmed pulls.
    pub const fn new(output: bool, output_enable: bool, pull_up: bool, pull_down: bool) -> Self {
        Self { output, output_enable, pull_up, pull_down }
    }
}

pub trait SocBus: Bus {
    /// Install the virtual controller's hooks over `elf`'s symbols (`--ble`). Once the ELF is
    /// accepted, a patch the previous hooks left in the flash is put back
    /// ([`restore_flash_patch`](Self::restore_flash_patch)): a new app's trampoline may sit
    /// elsewhere, and its hooks keep no copy of the old one's code. An ELF that is refused changes
    /// nothing: the old hooks, their patch and its copy stay. Call it before a boot or between a reset
    /// and the next one, not while a guest runs the old hooks: the trampoline also holds their
    /// controller task's code.
    fn enable_ble(&mut self, _elf: &crate::elf::Elf) -> Result<(), String> { Err("BLE is unsupported on this chip".into()) }
    fn enable_ble_full(&mut self, _observe: bool) -> Result<(), String> { Err("full BLE requires C3".into()) }
    fn ble_enabled(&self) -> bool { false }
    fn ble_pending_commands(&self) -> usize { 0 }
    fn ble_command(&mut self, _command: &str) -> Result<(), String> { Err("BLE is not enabled".into()) }
    /// Keep the virtual controller's `[ble]` lines for `ble_log_take` instead of printing them (a
    /// host without stderr, the browser). A chip without the virtual controller has none.
    fn ble_keep_log(&mut self) {}
    /// The oldest kept `[ble]` line, without the prefix.
    fn ble_log_take(&mut self) -> Option<String> { None }
    /// Make the caller the host of the virtual peer's raw ATT events (`ble::peer::Session::claim_att`),
    /// before its first `att`: they wait for it instead of appearing as `[ble] att-rx` lines.
    fn ble_att_claim(&mut self) {}
    /// Hand the raw ATT events to their host in order while `deliver` accepts them
    /// (`ble::peer::Session::deliver_att`); one it refuses waits, and the guest's credits with it.
    fn ble_att_deliver(&mut self, _deliver: &mut dyn FnMut(&crate::ble::peer::AttEvent) -> bool) {}
    /// The Bluetooth devices around the station (`--ble-nearby`) the virtual controller's scans report.
    fn ble_nearby(&mut self, _list: Vec<crate::ble::peer::Nearby>) -> Result<(), String> { Err("BLE is not enabled".into()) }
    /// Put a virtual access point (`--wifi`) and the network behind it, with `nat` to the host if
    /// given, on the air the chip's WiFi MAC hears, logging as the bus's debug flags say. They
    /// survive a guest reboot. A second call replaces them and restarts the link's queues, pacing
    /// and counts; the relay mode stays.
    fn attach_wifi(&mut self, _cfg: crate::wifi::ApConfig, _nat: Option<crate::nat::Nat>) -> Result<(), String> { Err("this chip has no WiFi".into()) }
    /// The networks around the access point `attach_wifi` put up (the CLI's `--wifi-nearby`),
    /// replacing the ones there were (`StationLink::set_beacons`); the ones left out come back with
    /// the reason. An error without the access point.
    fn wifi_nearby(&mut self, _list: Vec<crate::wifi::BeaconAp>) -> Result<Vec<(crate::wifi::BeaconAp, &'static str)>, String> { Err("this chip has no WiFi".into()) }
    /// One more joinable access point (a further `--wifi`) beside the one `attach_wifi` put on the
    /// air, behind the same network (`StationLink::add_ap`).
    fn add_wifi_ap(&mut self, _cfg: crate::wifi::ApConfig) -> Result<(), String> { Err("this chip has no WiFi".into()) }
    /// Put a virtual station (`--wifi-sta`) on the air the chip's WiFi MAC hears, to join the
    /// guest's own access point (`StationLink::attach_station`), logging as the bus's debug flags
    /// say. It survives a guest reboot, which sends it back to listening for the access point.
    fn attach_wifi_station(&mut self, _cfg: crate::wifi::sta::StaConfig) -> Result<(), String> { Err("this chip has no virtual station for a SoftAP yet".into()) }
    /// Record every Ethernet frame the WiFi station sends and receives into `tap` (`--pcap`, the
    /// board page's Network panel). It survives `attach_wifi` and a guest reboot.
    fn set_net_tap(&mut self, _tap: crate::netcap::NetTap) -> Result<(), String> { Err("this chip has no WiFi".into()) }
    /// Select host Ethernet transport instead of the built-in virtual network. Off by default.
    /// Changing modes clears queued Ethernet frames; the selection survives chip reset.
    fn set_ethernet_relay(&mut self, _enabled: bool) -> Result<(), String> { Err("this chip has no Ethernet transport".into()) }
    /// Replace the NAT of the network `attach_wifi` put up (`StationLink::set_nat`), keeping the
    /// access point and the lease: the browser build hands it a `QueueTransport`. With the virtual
    /// station of `attach_wifi_station` attached, the NAT goes behind it instead and carries the
    /// `--hostfwd` forwards to the guest's own access point.
    fn attach_nat(&mut self, _nat: Option<crate::nat::Nat>, _local_ntp: bool) -> Result<(), String> { Err("this chip has no WiFi".into()) }
    /// Drain complete Ethernet frames without FCS, in transmit order. Empty outside relay mode.
    fn take_ethernet_frames(&mut self) -> Vec<Vec<u8>> { Vec::new() }
    /// Queue a 14..=1518-byte Ethernet frame without FCS. Requires relay mode and an AP.
    /// At most 64 frames may await delivery; a full queue returns an error without changing it.
    fn receive_ethernet_frame(&mut self, _frame: &[u8]) -> Result<(), String> { Err("this chip has no Ethernet transport".into()) }
    fn cycles(&self) -> u64;
    /// Convert a positive bus-reference interval to CPU clocks, rounding up to
    /// the first CPU boundary at/after it. Fixed-clock chips compile to identity.
    #[inline]
    fn cpu_cycles_for_bus(&self, cycles: u64) -> u64 { cycles }
    /// CPU cycles from the current device horizon to the next transition that may wake a core.
    fn next_deadline(&self) -> Option<u64> { None }
    /// How many CPU cycles a machine whose cores all sleep may skip in one step, when that is more
    /// than `Soc::IDLE_CHUNK`: nonzero only while `next_deadline` or the limit itself bounds every
    /// timed change of the bus, and no further than they can see. The limit bounds what a round does
    /// when it finds it due, in whole chunks (`esp_periph::whole_chunks_before`, EX283). 0 (the
    /// default, for a bus nobody has audited) keeps the chunk.
    fn idle_skip_limit(&self) -> u64 { 0 }
    fn irq_dirty(&mut self) -> &mut bool;
    /// Arm or disarm device-register deferral for a multi-quantum run (EX133); clears the flag.
    /// Whether `set_defer` is honoured; without it a multi-quantum run is never attempted.
    fn can_defer(&self) -> bool { false }
    fn set_defer(&mut self, on: bool) { let _ = on; }
    /// Whether the unmodeled path may run a lone busy core over several quanta (EX133) with this
    /// bus. A bus can allow that alone: `can_defer` also admits round batches (EX177) and the
    /// modeled path's solo batches (EX139), which take their bound from `next_deadline`.
    fn can_run_ahead(&self) -> bool { self.can_defer() }
    /// CPU cycles such a run may cover before anything timed on the bus may fall due; the round that
    /// reaches it delivers. 0 keeps single rounds, as while a device runs that names no deadline.
    fn run_ahead_limit(&self) -> u64 { self.next_deadline().unwrap_or(0) }
    /// Whether the last dispatch stopped in front of a device-register access; clears it.
    fn take_deferred(&mut self) -> bool { false }
    /// Re-derive the interrupt lines after a device change; true if a core's input may differ.
    fn refresh_irq(&mut self) -> bool;
    /// Deliver deferred device time now (a bus that defers it).
    fn flush_ticks(&mut self) {}
    /// A device event the host must see at the instruction that caused it (a radio
    /// transmission starting): `Machine::run_until_cycle` stops its round there and returns
    /// `RunUntil::Yield`. Reading it clears it.
    fn take_host_event(&mut self) -> bool { false }
    fn misc(&mut self) -> &mut Misc;
    fn load_bytes(&mut self, addr: u32, data: &[u8]) -> Result<(), String>;
    /// Write straight into the flash (a host: image loaders, a test writing a partition). Bytes
    /// that fall under [`flash_patch`](Self::flash_patch) go into its copy of the guest's bytes,
    /// not the array: the patch stays in the flash while its hooks are live, and the next reset puts
    /// the written bytes there, so the next boot runs them. A write over the patch therefore changes
    /// what the guest gets back, not the code running now; `read_flash` still shows the patch.
    fn write_flash(&mut self, offset: usize, data: &[u8]) -> Result<(), String>;
    /// `len` bytes of flash from `offset`, or `None` when that range is not inside the array.
    /// Reads what the guest's erases and programs left there, not the image the run started with.
    fn read_flash(&self, offset: usize, len: usize) -> Option<&[u8]>;
    /// The flash array's size in bytes (the `--flash-mb` capacity).
    fn flash_len(&self) -> usize;
    /// Bytes the emulator itself wrote over the guest's flash, as the guest had them: (offset,
    /// original). `--ble` puts its VHCI trampoline over the controller init in a flash-mapped app;
    /// a saved image ([`crate::flash::guest_image`]) puts the guest's bytes back. A reset puts them
    /// back in the flash, and the hooks install the patch again when the guest reaches them.
    fn flash_patch(&self) -> Option<(usize, &[u8])> { None }
    /// Put the guest's bytes under [`flash_patch`](Self::flash_patch) back in the flash now, as a
    /// reset does, and forget the copy. For a host that starts another app without a reset
    /// (`enable_ble` already does it before it installs new hooks). The hooks stay: one the guest
    /// reaches again patches the flash again. A guest still running the patched code runs its own
    /// from then on, so call it between apps, not under a running controller.
    fn restore_flash_patch(&mut self) {}
    /// Map and copy the app image at flash `app_off` as the bootloader would; returns the entry point.
    fn boot_app(&mut self, app_off: usize) -> Result<u32, String>;
    /// Where each core was when a chip reset took effect, just before `reboot` (a chip that records
    /// it for its ROM, as the P4's ASSIST_DEBUG does, keeps it).
    fn note_core_pcs(&mut self, _pcs: &[u32]) {}
    /// Chip reset: re-create the digital peripherals, keep what survives on silicon. Returns the cause.
    fn reboot(&mut self, mac: [u8; 6]) -> u32;
    fn sw_reset(&self) -> bool;
    /// The board's reset button: the chip resets with this cause at the next scheduling round,
    /// through the same path as a reset the firmware asked for.
    fn request_reset(&mut self, cause: u32);
    fn reset_cause(&self) -> u32;
    fn last_fault(&self) -> Option<(u32, bool)>;
    /// Console bytes since the last call: USB-Serial/JTAG, UART0, UART1, UART2.
    fn console_take(&mut self) -> [Vec<u8>; 4];
    /// Bytes from the host into the USB-Serial/JTAG console.
    fn serial_input(&mut self, data: &[u8]);
    /// Bytes from the host into UART `n`'s receive FIFO (a terminal on the chip's UART0 pins).
    fn uart_input(&mut self, n: usize, data: &[u8]);
    /// How many bytes `uart_input` takes for UART `n` now without dropping any (`Uart::input_room`). A host that can
    /// wait, such as `--uart-tcp`'s socket, sends no more and keeps the rest. Unbounded where the chip doesn't queue.
    fn uart_input_room(&self, _n: usize) -> usize { usize::MAX }
    /// Bytes another chip's transmitter sent to UART `n` (`--uart1-link`): each arrives at the line rate and overflows a
    /// full FIFO (`Uart::link_input`). How many were taken, or None where the chip has no such UART.
    fn uart_link_input(&mut self, _n: usize, _data: &[u8]) -> Option<usize> { None }
    /// Release a host drive so the chip can resolve its pad pulls again.
    fn gpio_release_input(&mut self, _pin: u8) {}
    fn gpio_set_input(&mut self, pin: u8, level: bool);
    /// Drive an analog pad (script `adc` / `adcwave`); chips without an ADC model ignore it.
    fn analog_set(&mut self, _pin: u8, _src: esp_periph::AnalogSource) {}
    /// Set a post-attenuation 12-bit ADC input; false for unsupported pins or counts above 4095.
    fn adc_set_raw(&mut self, _pin: u8, _raw: u16) -> bool { false }
    /// Completed conversions for an ADC pad, or None for an unsupported pin. Generation wraps at u64::MAX.
    fn adc_observation(&self, _pin: u8) -> Option<esp_periph::AdcObservation> { None }
    /// Touch or release a capacitive GPIO pad, separate from the board touch panel.
    fn set_touch_input(&mut self, _pin: u8, _touched: bool) {}
    /// True for a GPIO with a capacitive touch pad; the script rejects `touchpad` elsewhere.
    fn has_touch_pad(&self, _pin: u8) -> bool { false }
    /// Deliver host keypad input at the bus's current time horizon.
    fn keypad_input(&mut self, key: u8, down: bool) {
        let cycle = self.cycles();
        self.board().keypad_at(cycle, key, down);
    }
    /// Deliver host touch at the bus's current time horizon.
    fn touch_input(&mut self, x: u16, y: u16, down: bool) { self.board().touch(x, y, down); }
    /// Deliver one of several host contacts (`BoardModel::touch_contact`); contact 0 is `touch_input`.
    fn touch_contact_input(&mut self, id: u8, x: u16, y: u16, down: bool) { if id == 0 { self.touch_input(x, y, down); } }
    /// Deliver a host power input (battery, USB power, power key) to the board at the bus's
    /// current cycle. Returns false if the board has no such input. A deadline the board sets
    /// for it is read at the bus's next tick, so it must not be nearer than that.
    fn power_input(&mut self, input: crate::board::PowerInput) -> bool { let cycle = self.cycles(); self.board().power_input(cycle, input) }
    fn gpio_input(&self) -> u64;
    /// GPIO latch, enable and IO_MUX pulls. None for an unavailable pin or unsupported chip.
    /// Pulls describe the programmed bits; they do not change the input level.
    fn gpio_state(&self, _pin: u8) -> Option<GpioState> { None }
    /// Averaged PWM at a GPIO-matrix output: frequency in Hz and high-time fraction scaled to 0..65535.
    /// `None` means no supported running PWM snapshot: unrouted, disabled, paused or unsupported.
    /// It does not mean a low pin; a paused timer can hold a level. Running 0/100% duty is `Some`.
    fn pwm_output(&self, _pin: u8) -> Option<(f64, u32)> { None }
    /// Start/stop recording GPIO edges (outputs as they reach the board, inputs as they are set).
    fn observe_gpio(&mut self, on: bool);
    /// (cycle, pin, level) edges recorded since the last call.
    fn take_gpio_events(&mut self) -> Vec<(u64, u8, bool)>;
    fn board(&mut self) -> &mut dyn BoardModel;
    fn board_ref(&self) -> &dyn BoardModel;
    /// Host PCM source for an I2S controller, or None when the controller is absent.
    fn i2s_input(&mut self, _port: usize) -> Option<&mut esp_periph::i2s::PcmInput> { None }
    /// The attached pin-routed PCM source bank, read-only, as of its last synchronization.
    /// Never attaches, flushes ticks or advances source time; None until `attach_pcm_sources`.
    fn pcm_sources(&self) -> Option<&esp_periph::i2s::PcmSources> { None }
    /// Attach the pin-routed source bank on first use and synchronize its clock to the bus.
    /// Call before each push or slot edit. None when the chip has no I2S receiver.
    fn attach_pcm_sources(&mut self) -> Option<&mut esp_periph::i2s::PcmSources> { None }
    /// Captured audio (left channel) and its sample rate: all of it after `keep_audio`, otherwise
    /// the most recent samples (`esp_periph::i2s::PCM_TAIL` or more).
    fn audio(&self) -> (&[i16], u32);
    /// Samples the stream `audio` shows has produced in all, the dropped ones included.
    /// The default is what `audio` holds, right for a chip that keeps all of it; a chip whose
    /// capture drops its oldest samples counts the dropped ones too.
    fn audio_frames(&self) -> u64 { self.audio().0.len() as u64 }
    /// Keep every captured sample from now on (`--wav`).
    fn keep_audio(&mut self) {}
    fn camera_frames(&self) -> u64 { 0 }
    /// Peripheral source numbers routed to CPU interrupt `line` of `core` (for the end-of-run report).
    fn irq_sources_of(&self, core: usize, line: u32) -> Vec<usize>;
    /// Apply the debug areas to the devices and to the bus's own logging.
    fn set_debug(&mut self, f: &crate::debug::DebugFlags);
    /// Resize the flash array (the JEDEC capacity follows).
    fn set_flash_size(&mut self, bytes: usize);
    /// Resize the PSRAM, on chips that have one.
    fn set_psram_size(&mut self, _bytes: usize) -> Result<(), String> { Err("this chip has no PSRAM".into()) }
    /// Strapping pins as the ROM reads them.
    fn set_strap(&mut self, v: u32);
    /// The reset cause the ROM will report (to reproduce a real board's boot).
    fn set_reset_cause(&mut self, cause: u32);
    /// Chip-specific end-of-run statistics (audio, WiFi, crypto, DMA engines).
    fn report(&self) -> String { String::new() }
    /// Put an SD card holding `image` in the board's SD socket, in place of the one there; says
    /// where it went.
    fn attach_sd_card(&mut self, _image: Box<dyn esp_periph::sdmmc::SdStore>, _config: esp_periph::sdmmc::SdCardConfig) -> Result<String, String> { Err("this chip has no SD card host".into()) }
    /// Plug a USB host into the chip's USB-OTG device port, in place of one there; host software
    /// (`crate::usb_host`) drives it through `usb_link`. Unpowered until it asks for VBUS.
    fn attach_usb_host(&mut self, _timing: esp_periph::usb_otg::UsbTiming) -> Result<(), String> { Err("this chip has no USB-OTG device port".into()) }
    /// The cable `attach_usb_host` plugged in.
    fn usb_link(&mut self) -> Option<&mut esp_periph::usb_otg::UsbLink> { None }
}

/// Attach and synchronize the shared host source bank without adding device-tick work.
pub fn attach_pcm_sources(bank: &mut Option<Box<esp_periph::i2s::PcmSources>>, cycles: u64, cpu_hz: u64) -> &mut esp_periph::i2s::PcmSources {
    let sources = bank.get_or_insert_with(Default::default);
    sources.advance_to(cycles, cpu_hz);
    sources
}
