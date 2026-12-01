# A board in another process: `--board socket:`

`--board socket:PATH` (a Unix socket) or `--board tcp:HOST:PORT` replaces the board with a
`BoardModel` that forwards its calls to another process: a modem model, a GNSS source, a
recording, a test harness in any language. The emulator connects to the socket, so the peer
listens first. Classic ESP32 only for now (`--chip esp32`); UART only for now, GPIO is next. Design:
[issue #325](https://github.com/mikroverk/esp32sim/issues/325).

```sh
cargo run --release -p esp32sim --example socket_at_peer -- /tmp/board.sock &   # an AT modem on UART1, answers on GPIO26
target/release/esp32sim --chip esp32 --board socket:/tmp/board.sock --boot rom ... --max-seconds 10
```

`--uart1-tcp` ([cli.md](cli.md)) is the other way to put a serial device in another process: raw
UART1 bytes over TCP in wall time (it implies `--realtime`). Use it for an interactive tool or a
real device behind a bridge. Use `--board socket:` when the far end must keep emulated time and
stay reproducible, needs the route (pins, baud) or the guest's resets, or answers at a given
moment rather than as soon as it can.

The peer in [`cli/tests/support/at_peer.rs`](../cli/tests/support/at_peer.rs) is the reference:
CI runs it against a small guest in [`cli/tests/socket_board.rs`](../cli/tests/socket_board.rs),
and the example above serves it on a socket.

## Time

The emulator keeps the clock and runs its normal loop. Every time is an integer number of
nanoseconds of emulated time since power-on, derived from the bus's cycle counter, which never
restarts, not even across a chip reset. The peer never needs to know a chip's clock.

The peer makes two promises, in `hello` and again in each `done`:

- **`quiet_until`**: it will produce nothing, neither output of its own nor a deferred answer,
  before this time. `null`: never.
- **`latency`**: it answers something it is sent no sooner than this long after it. `null`: it
  never answers (a recorder).

The emulator runs freely until `min(quiet_until, first event since the last sync + latency)`,
then sends `sync` and waits for the peer's `done`. A GNSS source that speaks once a second costs
one exchange per emulated second; a modem with a 1 ms latency costs at most one per millisecond of
traffic, not one per byte. The board sees time at device ticks, so a sync, and a received
byte, can come up to one scheduling quantum (64 instructions) after the time it was due. There
is never more than one sync at one emulated cycle. The emulator reads what the peer sends only
during a sync, up to `done` (lines sent between syncs are read at the next one, as if sent then);
with a deterministic peer the whole run is reproducible.

**At a sync, send everything you will say in reply to what you have received so far, with a
later `t` where needed, or set `quiet_until` to the time you will next speak.** A sync settles the
events sent before it: the emulator does not come back for them. An answer due at `t_end + latency`
is usually later than the sync that brought the command, so it goes out at that sync with its own
`t`; the emulator holds it until then. A peer that waits for the next sync to answer instead may
never get one, because none comes until the guest transmits again or `quiet_until` is reached.

A `uart_rx` stamped before the sync that brings it starts on the line at that sync. One stamped
earlier than the peer's own promises allowed (before `quiet_until`, or less than `latency` after
what it answers) is delivered the same way, counted in the board's report line and warned about
once on stderr: the run stays deterministic, but the peer has a bug. The promises are the ones the
peer made, not when the sync came: a sync usually comes a device tick after its due time, and a
`uart_rx` stamped at the peer's `quiet_until` is on time.

`quiet_until` at or before the sync's `t` means "I may speak at any moment" after it. The board
takes that, and any `quiet_until` earlier than `t` + 10 µs (`MIN_QUIET_NS`), as `t` + 10 µs, and
says so once on stderr: such a peer costs one exchange per 10 µs of emulated time, 100,000 per
emulated second, while it lasts. Nothing is lost: what it would say sooner it sends at this sync
with a later `t`. Name a real time instead where there is one.

If the peer closes the connection, sends something malformed, does not finish its answer
(`hello` or `done`) within 30 s of wall time from when the message went out, or takes nothing the
emulator writes for 30 s, the run stops with exit status 1, the board's line of the report and an
error naming the peer. So does a line longer than 16 MiB, or received bytes beyond 64 MiB held
before they are on the line (97 minutes at 115200 baud), where each queued `uart_rx` message
counts 128 bytes more (`RX_MESSAGE_COST`, an estimate of its bookkeeping), so many small
messages are bounded by their memory too: what the queue holds stays within about twice what it
counts, and a queue that drains gives its memory back. It never waits silently or carries on
without the board. A board cannot stop the run cleanly, so the rest of the end-of-run report is
skipped, and output files (`--vcd`, `--pcap`, `--wav`, profiles) may be incomplete.

The queue keeps one byte of memory per received byte, plus each message's bookkeeping, and
finding the next byte due costs the same however many messages are queued, so a replay can go
out up front, one message per recorded line, with its timing kept. Send a long recording as
`uart_rx` messages of about 1 MiB of data, because each message is held twice more while it is
parsed (64 MiB in 1 MiB messages peaked at 70 MB above an idle run on macOS, in 4 MiB messages
at 208 MB).

`--realtime` and `--web` pace the run to wall time as usual; the peer still sees only emulated
time, and a slow answer stalls the run (and the page) while it is awaited.

## Messages

One JSON object per line, in both directions. Byte payloads are lowercase or uppercase hex
without separators. A message type the peer does not know can be ignored: later versions add
message types only on request in `hello`.

### Emulator to peer

| Message | When |
| --- | --- |
| `{"type":"hello","version":1,"chip":"esp32"}` | first, once |
| `{"type":"uart_tx","t":T,"t_end":T2,"port":1,"tx":[27],"rx":26,"baud":115273,"data":"41540d"}` | the guest wrote these bytes to a UART's TX FIFO, the first at `t`, the last at `t_end`. Bytes on one route written less than half a character time apart at its baud share a message (a FIFO fill, at most 256 bytes); a later byte starts a new one, so separate writes, such as two commands, keep their own times. Without a configured baud only bytes written at the same time share one |
| `{"type":"reset","t":T,"cause":12}` | the guest came out of a chip reset with the reset-reason code the ROM reports (a wake from deep sleep is one too); the board, and the peer, are not reset |
| `{"type":"sync","t":T}` | emulated time is at `t`; answer with your output, then `done` |
| `{"type":"stop","t":T}` | the run is over; then the connection closes |

On the classic ESP32 the codes are `RESET_REASON` in `components/esp_rom/esp32/include/esp32/rom/rtc.h`
(ESP-IDF v5.5.5; `components/esp_rom/include/esp32/rom/rtc.h` in v4.4.8, the same values):
12 is `SW_CPU_RESET` (`esp_restart`), 5 `DEEPSLEEP_RESET`, 1 `POWERON_RESET`.

`uart_tx` carries the route at the FIFO write: `port`, every GPIO the TX signal is routed to
(`tx`), the GPIO the port receives from (`rx`, `null` if none) and the configured baud (`null`
if the UART has no clock source or divider). Times are FIFO-write times, not when the byte would
leave the wire, so a recording made against the emulator is not comparable byte for byte with
wire times captured from a device.

### Peer to emulator

| Message | When |
| --- | --- |
| `{"type":"hello","version":1,"name":"at-modem","quiet_until":0,"latency":1000000,"uarts":[1]}` | the answer to `hello`. `quiet_until` and `latency` are required (`null` where they do not apply); `uarts` (optional) lists the ports whose transmissions it wants, by default all of them, the console included |
| `{"type":"uart_rx","t":T,"pin":26,"baud":115200,"data":"0d0a4f4b0d0a","bits":10}` | bytes on the line into chip GPIO `pin`, the first character starting at `t`; only after a `sync` |
| `{"type":"log","line":"..."}` | a line for the emulator's stderr; only after a `sync` |
| `{"type":"done","quiet_until":T,"latency":L}` | the end of the answer to a `sync`. `quiet_until` is required (`null`: nothing of its own any more); `latency` is optional (unchanged if absent) |

The emulator releases `uart_rx` bytes one character time apart at `baud`: byte i is complete
`(i + 1) × bits` bit times after the line is free, which is `t` or the end of what that pin
already carries, and never before the sync that delivered it. `bits` is the whole character
(start, data, parity, stop bits; 10 for 8N1, the default). Without the pacing, a 1500-byte PPP
frame would overflow the 128-byte RX FIFO at once. The bytes then go through the chip's routing
like any other board's: a UART receives them if its RX signal is routed from `pin` and its baud
is within 3 % of `baud`, a baud mismatch raises its framing-error interrupt ([uart.md](uart.md)).

## Not yet

- GPIO (`gpio_out`, `gpio_in`, `release`): the next pull request.
- The other chips on the CLI. The S3 and C6 buses already call the same UART hooks, and every
  chip calls `guest_reset`.
- SPI and I2C. An I2C read needs its answer at once, so forwarding it costs a round trip per byte.
- Real devices on the far end with `--realtime`: stamping wall time as emulated time needs its own
  design.
