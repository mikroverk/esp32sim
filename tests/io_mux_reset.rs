// IO_MUX as a reset leaves it, before anything writes it: U0RXD's pad takes input (FUN_IE) with
// its pull-up, so UART0 receives on that pin, and a chip reset restores it after the guest has
// cleared it. With a zeroed IO_MUX the route had no RX pin and a board's bytes on it were dropped
// as unrouted. Included by each chip crate with `machine!()`, `U0RXD` (its pin) and `U0RXD_MUX`
// (the pad's IO_MUX register).
use emu_core::Bus;

#[test]
fn u0rxd_takes_input_after_a_reset() {
    let mut m = machine!();
    for boot in 0..2 {
        if boot != 0 { m.reboot(); }
        let b = &mut m.bus;
        assert_eq!(b.read32(U0RXD_MUX).unwrap(), 0xb00, "FUN_DRV 2, FUN_IE, FUN_WPU (boot {boot})");
        assert_eq!(b.periph.uart_route(0).rx_pin, Some(U0RXD), "boot {boot}");
        // The guest clears the pad; only the reset can bring FUN_IE back.
        b.write32(U0RXD_MUX, 0).unwrap();
        assert_eq!(b.periph.uart_route(0).rx_pin, None, "boot {boot}");
    }
}
