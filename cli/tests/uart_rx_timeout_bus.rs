//! RXFIFO_TOUT through each chip's bus, without firmware: the bus must tick a UART while its receive timeout counts
//! and stop an idle core at the expiry. A message below rxfifo_full_thrhd (a console line) is only taken by RXFIFO_TOUT,
//! so a bus that ticks its UARTs only for queued host bytes never raises it. UART1 at 9600 baud (XTAL / 2 /
//! (2083 + 5/16), the setup of `uart_endpoint.rs`), rxfifo_full_thrhd 120, rx_tout_thrhd 10 bit times (its reset value
//! on these maps) with rx_tout_en, INT_ENA RXFIFO_TOUT. The classic chip's case is in `esp32/tests/host_devices.rs`.
use emu_core::Bus;
use esp_soc::{uart::UartInput, BoardModel, SocBus};
use std::{cell::RefCell, rc::Rc};

/// A device on GPIO4 that sends what is put in it once, at the next `uart_rx`.
struct Wire(Rc<RefCell<Vec<u8>>>);
impl BoardModel for Wire {
    fn name(&self) -> &'static str { "uart-tout-test" }
    fn uses_gpio_edges(&self) -> bool { false }
    fn uses_uart_pins(&self) -> bool { true }
    fn uart_rx(&mut self, _: u64) -> Vec<UartInput> {
        let data = std::mem::take(&mut *self.0.borrow_mut());
        if data.is_empty() { Vec::new() } else { vec![UartInput::new(4, 9600, data)] }
    }
}

macro_rules! check_chip {
    ($name:ident, $machine:expr, $cpu_hz:expr, $uart:expr, $gpio:expr, $mux:expr, $clock:expr, $clock_value:expr, $signal:expr, $input_select:expr, $tout_reg:expr, $tout_on:expr, $tout_off:expr, $wire:expr) => {
        #[test]
        fn $name() {
            let chip = stringify!($name);
            let mut machine = $machine;
            let wire = Rc::new(RefCell::new(Vec::new()));
            machine.bus.board = Box::new(Wire(wire.clone()));
            machine.bus.attach_board_devices();
            let bus = &mut machine.bus;
            // Run the bus as an idle core does: to its next deadline, at most `step` cycles at a time, until UART1's
            // interrupt is up or `limit` cycles have passed. Gives the cycles run and whether the tick that raised it
            // marked the interrupt lines for re-derivation.
            macro_rules! idle_until_irq { ($step:expr, $limit:expr) => {{
                let (mut ran, mut dirty) = (0u64, false);
                while ran < $limit {
                    let d = SocBus::next_deadline(&*bus).unwrap_or($step).clamp(1, $step).min($limit - ran);
                    *bus.irq_dirty() = false;
                    bus.tick(d as u32);
                    ran += d;
                    if bus.periph.uart[1].irq() { dirty = *bus.irq_dirty(); break; }
                }
                (ran, dirty)
            }}}
            bus.write32($clock, $clock_value).unwrap();
            bus.write32($uart + 0x14, 2083 | (5 << 20)).unwrap();
            if $wire {
                bus.write32($mux + 4 + 4 * 4, 1 << 9).unwrap();                        // GPIO4: input enabled
                bus.write32($gpio + 0x154 + $signal * 4, $input_select | 4).unwrap();  // U1RXD from GPIO4
            }
            bus.write32($uart + 0x0c, 1 << 8).unwrap();                            // INT_ENA: RXFIFO_TOUT
            bus.write32($uart + 0x24, 120).unwrap();                               // CONF1: rxfifo_full_thrhd
            let baud = bus.periph.uart_route(1).baud.unwrap() as u64;
            let ten_bits = 10 * $cpu_hz / baud;
            let near = |ran: u64| (ten_bits - 2..=ten_bits + 2).contains(&ran);

            // 1. Host bytes below rxfifo_full_thrhd: TOUT ten bit times after them, not before. Long steps end at the
            // UART's deadline; short ones (64 cycles) check the count itself.
            bus.write32($uart + $tout_reg, $tout_on).unwrap();
            for step in [1u64 << 20, 64] {
                bus.uart_input(1, b"ab");
                let (ran, dirty) = idle_until_irq!(step, 100 * ten_bits);
                assert!((ten_bits - 2..=ten_bits + 64).contains(&ran) && (step == 64 || near(ran)), "{chip}, steps of {step}: TOUT after {ran} cycles, ten bit times are {ten_bits}");
                assert!(dirty, "{chip}: the tick that raised it re-derives the interrupt lines");
                let _ = (bus.read32($uart).unwrap(), bus.read32($uart).unwrap());
                bus.write32($uart + 0x10, u32::MAX).unwrap();
                assert!(!bus.periph.uart[1].irq());
            }

            // 2. Enabled while bytes wait: a fresh count from the write.
            bus.write32($uart + $tout_reg, $tout_off).unwrap();
            bus.uart_input(1, b"cd");
            let (ran, _) = idle_until_irq!(4096, 50 * ten_bits);
            assert_eq!(ran, 50 * ten_bits, "{chip}: no timeout while rx_tout_en is clear");
            bus.write32($uart + $tout_reg, $tout_on).unwrap();
            let (ran, _) = idle_until_irq!(1 << 20, 100 * ten_bits);
            assert!(near(ran), "{chip}: TOUT {ran} cycles after the enable, ten bit times are {ten_bits}");
            let _ = (bus.read32($uart).unwrap(), bus.read32($uart).unwrap());
            bus.write32($uart + 0x10, u32::MAX).unwrap();

            // 3. A byte from a device on the board's wire (chips with a board UART path).
            if !$wire { return; }
            *wire.borrow_mut() = b"e".to_vec();
            bus.tick(1);
            // STATUS rxfifo_cnt; the read also delivers the S3's deferred tick, so the byte arrives by now on every chip
            assert_eq!(bus.read32($uart + 0x1c).unwrap() & 0xff, 1, "{chip}: the wire byte arrived");
            let (ran, _) = idle_until_irq!(1 << 20, 100 * ten_bits);
            assert!(near(ran), "{chip}: TOUT {ran} cycles after the wire byte, ten bit times are {ten_bits}");
        }
    };
}
// The UART1, GPIO, IO_MUX and UART1 clock bases, U1RXD's matrix signal and the input-select bit are those of
// `uart_endpoint.rs`; the clock value selects a 20 MHz source (XTAL / 2), so CLKDIV 2083 + 5/16 is 9600 baud. rx_tout_en
// (IDF v5.5.5 uart_reg.h): CONF1 (0x24) bit 23 on the S3 and 21 on the C3, written with rxfifo_full_thrhd 120;
// TOUT_CONF_SYNC (0x64) bit 0 on the C6 and C5, with rx_tout_thrhd 10 in bits 11:2. The C5 has no board UART path, so
// its case stops before the wire byte; PCR_UART1_SCLK_CONF (0x6009_6010): SCLK_SEL 2 (PLL_F80M, the C5's numbering,
// pcr_reg.h:65-70), divider 3 + 1, SCLK_EN (bit 22), so 20 MHz again.
check_chip!(s3, esp32s3::machine([0; 6]), esp32s3::periph::CPU_HZ, 0x6001_0000, 0x6000_4000, 0x6000_9000, 0x6001_0078, 3 << 20 | 1 << 12, 15, 0x80, 0x24, 120 | 1 << 23, 120, true);
check_chip!(c3, esp32c3::machine([0; 6], 4 * 1024 * 1024), esp32c3::periph::CPU_HZ, 0x6001_0000, 0x6000_4000, 0x6000_9000, 0x6001_0078, 3 << 20 | 1 << 12, 9, 0x40, 0x24, 120 | 1 << 21, 120, true);
check_chip!(c6, esp32c6::machine([0; 6], 4 * 1024 * 1024), esp32c6::periph::CPU_HZ, 0x6000_1000, 0x6009_1000, 0x6009_0000, 0x6009_6010, 3 << 20 | 1 << 12, 9, 0x80, 0x64, 10 << 2 | 1, 10 << 2, true);
check_chip!(c5, esp32c5::machine([0; 6], 4 * 1024 * 1024), esp32c5::periph::CPU_HZ, 0x6000_1000, 0, 0, 0x6009_6010, 2 << 20 | 3 << 12 | 1 << 22, 0, 0, 0x64, 10 << 2 | 1, 10 << 2, false);
