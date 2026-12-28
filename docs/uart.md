# UART devices on a board

Opt in with `BoardModel::uses_uart_pins()`. After installing or replacing a board,
call `bus.attach_board_devices()` to refresh the cached capability. The bare-module
path performs no UART board calls or route decoding.
`BoardModel::uart_tx(cycle, route, byte)` observes a firmware FIFO write. The route
contains the port, every non-inverted TX GPIO, the selected RX GPIO, and the
configured baud. Check `route.transmits_on(device_rx_pin)` and
`route.matches_baud(device_baud)` before passing the byte to a device model.
The baud check allows three percent error. An absent baud means the UART has no
configured source or divider.

Return `UartInput::new(device_tx_pin, baud, data)` from `BoardModel::uart_rx(cycle)`
to inject completed characters at the next device tick. Every UART receiving on
that GPIO can see them. Unrouted input is discarded. A baud mismatch discards the
input and raises the UART's framing-error interrupt. Matching input uses the
existing 128-byte FIFO, overflow flag and receive interrupts.

Routes follow the GPIO matrix and native IO_MUX UART functions on S3, C3 and C6.
TX is observed when the byte is written, so a later pin or clock change cannot
relabel it. GPIO matrix input selection is independent of the IO_MUX output
function. The input buffer must be enabled. Board-owned device state survives
chip resets; firmware must reconfigure the UART and pins after reset.

This is a completed-byte interface for ordinary, non-inverted 8N1 serial. It does
not simulate wire timing, parity, flow control, inverted signals or clock gating.
Both callbacks receive emulated CPU bus cycles. A model can queue replies and
return them from `uart_rx` when their deadline has passed. If the board implements
`BoardModel::next_deadline`, that must include the next queued reply: while every
core sleeps, the machine skips to the deadline and does not call `uart_rx` before.
On the C3 and C6 a board with UART pins that returns `None` is still polled every
64 cycles. Delivery occurs at the next device tick, not at individual serial bit
boundaries. The existing host console queues and `SocBus::uart_input` retain their
behavior.

`--board socket:` puts the far end of these callbacks in another process, with
the receive side paced at the line rate ([socket-board.md](socket-board.md)).

[The echo example](../cli/examples/uart_echo.rs) connects a board endpoint to
GPIO5/4 at 9600 baud. Its executable checks the supplied Arduino sketch on any
of the three chips. See the [validation receipt](evidence/uart-endpoint-2026-10-02/README.md)
for commands and the passing three-chip Arduino checks.

## The receive timeout (RXFIFO_TOUT)

Drivers take short messages, below rxfifo_full_thrhd, from the receive-timeout interrupt. It is
modelled as on silicon (classic ESP32, ESP32-S3, ESP32-C3 and ESP32-C6 boards measured, [evidence](evidence/uart-rx-timeout/README.md)):

- It is raised when rx_tout_en is set and rx_tout_thrhd has passed since the last byte entered the
  FIFO, with bytes still in it. A FIFO read empty before then raises nothing.
- Each new byte restarts the count. A read that leaves bytes does not, and neither does INT_CLR.
- Once expired it is a level: INT_CLR does not take it down while bytes wait.
- rx_tout_thrhd = 0 with rx_tout_en set raises it at once and keeps it raised, FIFO empty or not.
- The unit is one bit time of the configured baud on the S3, C3, C6, C5 and P4. On the classic chip
  it is eight bit times from APB, and from REF_TICK a tenth of CLKDIV's integer part in REF_TICK
  cycles, as measured (about a tenth of a bit time; Arduino-ESP32 3.x clocks UARTs at or below
  250000 baud from REF_TICK). The classic threshold also takes MEM_CONF's RX_TOUT_THRHD_H3 as
  bits 9:7.
- A write that enables the timeout while bytes wait starts a fresh count. The count
  runs in eighths of a bit time as they pass, so a baud change mid-wait counts the rest at the new rate.

The UART reports the expiry as its input deadline, so an idle core is not skipped past it and the
interrupt lands at its cycle. The ESP-IDF driver's `uart_set_rx_timeout(n)` writes n symbols of 10
bits (8N1), so a stream with gaps shorter than that takes one RXFIFO_FULL per 120 bytes and one
RXFIFO_TOUT after its last byte, as on the boards. The S31 keeps the earlier behaviour: raised while
the FIFO holds bytes.
