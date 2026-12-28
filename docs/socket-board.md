# A board in another process: `--board socket:`

`--board socket:PATH` (a Unix socket) or `--board tcp:HOST:PORT` replaces the board with a
`BoardModel` that forwards its calls to another process: a modem model, a GNSS source, a
recording, a test harness in any language. The emulator connects to the socket, so the peer
listens first. It carries the UARTs and GPIO of the classic ESP32, the S3 and the C6 (`--chip
esp32`, `s3`, `c6`). Design: [issue #325](https://github.com/mikroverk/esp32sim/issues/325).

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
CI runs it against small guests for each chip in
[`cli/tests/socket_board.rs`](../cli/tests/socket_board.rs), and the example above serves it on a
socket. Its AT modem answers on GPIO26 at 115200 baud by default; `socket_at_peer PATH 1 RX_PIN
BAUD` puts it on another pin, such as GPIO18 on the S3 or GPIO4 on the C6, where the tests' UART1
receives at 115190 baud (115200 is within the 3 % match below). Their GPIO side is not in the
example.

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

A `uart_rx` stamped before the sync that brings it starts on the line at that sync, and a
`gpio_in` or `release` takes effect at that sync. One stamped earlier than the peer's own promises
allowed (before `quiet_until`, or less than `latency` after what it answers) is delivered the same
way, counted in the board's report line and warned about once on stderr: the run stays
deterministic, but the peer has a bug. The promises are the ones the peer made, not when the sync
came: a sync usually comes a device tick after its due time, and a message stamped at the peer's
`quiet_until` is on time.

`quiet_until` at or before the sync's `t` means "I may speak at any moment" after it. The board
takes that, and any `quiet_until` earlier than `t` + 10 µs (`MIN_QUIET_NS`), as `t` + 10 µs, and
says so once on stderr: such a peer costs one exchange per 10 µs of emulated time, 100,000 per
emulated second, while it lasts. Nothing is lost: what it would say sooner it sends at this sync
with a later `t`. Name a real time instead where there is one.

If the peer closes the connection, sends something malformed, does not finish its answer
(`hello` or `done`) within 30 s of wall time from when the message went out, or takes nothing the
emulator writes for 30 s, the run stops with exit status 1, the board's line of the report and an
error naming the peer. So does a line longer than 16 MiB, or received bytes beyond 64 MiB held
before they are on the line (97 minutes at 115200 baud), where each queued message (`uart_rx`,
`gpio_in`, `release`) counts 128 bytes more (`RX_MESSAGE_COST`, an estimate of its bookkeeping),
so many small messages are bounded by their memory too: what the queue holds stays within about
twice what it counts, and a queue that drains gives its memory back. It never waits silently or
carries on without the board. A board cannot stop the run cleanly, so the rest of the end-of-run
report is skipped, and output files (`--vcd`, `--pcap`, `--wav`, profiles) may be incomplete.

The emulator connects and exchanges `hello` while it sets the chip up, before it loads the ROM and
the images. It refuses before connecting the flags that need a board model in the emulator
(`--cam-image`, `--imu-motion`, `--measured-te`) and those the chip does not take. A run that
fails after the `hello` (no mask ROM, an image it cannot read) closes the connection without
`stop`, as one that is killed does, so a peer has to treat the end of the stream as the end of the
run either way.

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
| `{"type":"hello","version":1,"chip":"esp32"}` | first, once; `chip` is `esp32`, `esp32s3` or `esp32c6` |
| `{"type":"uart_tx","t":T,"t_end":T2,"port":1,"tx":[27],"rx":26,"baud":115273,"data":"41540d"}` | the guest wrote these bytes to a UART's TX FIFO, the first at `t`, the last at `t_end`. Bytes on one route written less than half a character time apart at its baud share a message (a FIFO fill, at most 256 bytes); a later byte starts a new one, so separate writes, such as two commands, keep their own times. Without a configured baud only bytes written at the same time share one |
| `{"type":"gpio_out","t":T,"changes":[[25,1]],"enable":33554432,"out":33554432}` | the guest changed an output on a GPIO the peer asked for in `hello` (`gpio`); only to such a peer. See [GPIO](#gpio) |
| `{"type":"reset","t":T,"cause":12}` | the guest came out of a chip reset with the reset-reason code the ROM reports (a wake from deep sleep is one too); the board, and the peer, are not reset |
| `{"type":"sync","t":T}` | emulated time is at `t`; answer with your output, then `done` |
| `{"type":"stop","t":T}` | the run is over; then the connection closes |

The codes are `RESET_REASON` in `components/esp_rom/<chip>/include/<chip>/rom/rtc.h` (ESP-IDF
v5.5.5; `components/esp_rom/include/<chip>/rom/rtc.h` in v4.4.8, the same values; the C6 came with
v5.1), the same on the three chips: 12 is `SW_CPU_RESET` (`RTC_SW_CPU_RESET` on the S3 and C6;
`esp_restart`), 5 `DEEPSLEEP_RESET`, 1 `POWERON_RESET`.

`uart_tx` carries the route at the FIFO write: `port`, every GPIO the TX signal is routed to
(`tx`), the GPIO the port receives from (`rx`, `null` if none) and the configured baud (`null`
if the UART has no clock source or divider). Times are FIFO-write times, not when the byte would
leave the wire, so a recording made against the emulator is not comparable byte for byte with
wire times captured from a device.

### Peer to emulator

| Message | When |
| --- | --- |
| `{"type":"hello","version":1,"name":"at-modem","quiet_until":0,"latency":1000000,"uarts":[1],"gpio":[25]}` | the answer to `hello`. `quiet_until` and `latency` are required (`null` where they do not apply); `uarts` (optional) lists the ports whose transmissions it wants, by default all of them, the console included; `gpio` (optional) lists the GPIOs whose output changes it wants as `gpio_out`, by default none |
| `{"type":"uart_rx","t":T,"pin":26,"baud":115200,"data":"0d0a4f4b0d0a","bits":10}` | bytes on the line into chip GPIO `pin`, the first character starting at `t`; only after a `sync` |
| `{"type":"gpio_in","t":T,"pin":21,"level":1}` | the peer drives chip GPIO `pin` to `level` (`0`/`1`, or `false`/`true`) from `t`; only after a `sync` |
| `{"type":"release","t":T,"pin":21}` | the peer stops driving `pin` from `t`; only after a `sync` |
| `{"type":"log","line":"..."}` | a line for the emulator's stderr; only after a `sync` |
| `{"type":"done","quiet_until":T,"latency":L}` | the end of the answer to a `sync`. `quiet_until` is required (`null`: nothing of its own any more); `latency` is optional (unchanged if absent) |

The emulator releases `uart_rx` bytes one character time apart at `baud`: byte i is complete
`(i + 1) × bits` bit times after the line is free, which is `t` or the end of what that pin
already carries, and never before the sync that delivered it. `bits` is the whole character
(start, data, parity, stop bits; 10 for 8N1, the default). Without the pacing, a 1500-byte PPP
frame would overflow the 128-byte RX FIFO at once. The bytes then go through the chip's routing
like any other board's: a UART receives them if its RX signal is routed from `pin` and its baud
is within 3 % of `baud`, a baud mismatch raises its framing-error interrupt ([uart.md](uart.md)).

### GPIO

`gpio_out` carries what the bus tells any board, for the GPIOs the peer named in `hello`, at the
time of the register write:

- `changes`: `[pin, level]` for each of those pins whose level changed, as the chip drives the pad
  (a pin it does not drive counts as `0`), in the order they happened. A pin a peripheral drives
  through the GPIO matrix counts too.
- `enable` and `out`: bit n is GPIO n, for the pins named in `hello` only. `enable` is GPIO_ENABLE
  (GPIO_ENABLE1 from GPIO32 up), `out` the GPIO_OUT bits of the enabled pins. `changes` is what
  the pad does; `enable` and `out` decide it only for a pin in GPIO mode, or one whose matrix
  output takes its enable from GPIO_ENABLE (`OEN_SEL`). For such a pin, a clear `enable` bit means
  the chip does not drive it, so the line goes to its pull, or to what the peer drives. Every
  change of `enable` is sent, also one that changes no level (an open-drain line released while
  low): such a pin is listed in `changes` with `0` (the classic ESP32 lists it), or `changes` is
  empty (the S3 and C6 send it empty). Either way `enable` tells a release from a drive low.

Register names: IDF v5.5.5 `components/soc/<chip>/register/soc/gpio_reg.h` (`GPIO_ENABLE_REG`,
`GPIO_OUT_REG`; the classic ESP32's and the S3's as in v4.4). Every `gpio_out` is an event, which
the peer has one `latency` to answer, like a `uart_tx`. A chip reset leaves every GPIO undriven,
which no register write reports: before `reset`, the board sends a `gpio_out` with the pins the
peer last saw high going to `0`, and `enable` and `out` cleared.

`gpio_in` drives the pad from `t`, as a button or another chip on the board would. The chip reads
the level, and an edge raises the GPIO interrupt the guest configured. The drive holds until a
`release`, across guest resets too (the peer is not reset), and after a `release` the pad takes its
pull, or what the chip drives on it. It goes there directly: a pulled-down line the peer drove low
and releases never rises, so it raises no edge interrupt. Drives and releases take effect in time
order at the device tick at or after `t`, never before the sync that brought them, and a later one
on the same pin replaces an earlier one. A pin released and driven again within one device tick is
driven at the chip's next delivery after the release (its next GPIO access or device tick, at most
a cycle later), so the two keep their order; the drives and releases after it wait with it. A GPIO
the chip does not have, in `uart_rx`, `gpio_in`, `release` or `hello`'s `gpio`, is a protocol
error: 40 and up on the classic ESP32, 49 on the S3, 31 on the C6 (`SOC_GPIO_PIN_COUNT` in
`soc_caps.h`, IDF v5.5.5). The S3's unbonded GPIO22–25 are below its count and not refused.

On the classic ESP32 a released pad's pull comes from IO_MUX (`FUN_PU`, `FUN_PD`) only. Pads with
RTC functions (GPIO 0, 2, 4, 12–15, 25–27, 32, 33) take their pulls from RTC_IO on silicon, which
the emulator does not model yet, and GPIO 34–39 have no pulls at all. ESP-IDF's
`gpio_pulldown_en` (and Arduino's `INPUT_PULLDOWN`) sets an RTC pad's pull in RTC_IO, so such a
pad reads high after a `release`, as does any pad without a pull. Put a line the peer releases on
a pad without RTC functions (GPIO 5, 16–19, 21–23; 16 and 17 are PSRAM on WROVER modules), or
keep driving it. Source: IDF v5.5.5 (as v4.4) `components/soc/esp32/include/soc/soc_caps.h`
("those PADs which have RTC functions must set pullup/down/capability via RTC register").

On the S3 and C6 the IO_MUX pulls work on every pad, the RTC ones included
(`SOC_GPIO_SUPPORT_RTC_INDEPENDENT` in `soc_caps.h`, IDF v5.5.5, and v4.4 for the S3), and the
emulator models them, so a released pad takes the pull `gpio_pulldown_en` or `INPUT_PULLDOWN` set,
or reads high without one.

## Not yet

- On the classic ESP32, `--vcd` and `--buslog` record the peer's drives but not its releases:
  the classic bus releases a pin without reporting it, unlike the S3 and C6 buses. A fix touches
  the bus, so it is left to its own pull request.
- RTC_IO pulls on the classic ESP32 (see [GPIO](#gpio)).
- The other chips: the C3's CLI takes no `--board`, the P4 bus does not call the UART hooks, and
  the S31 bus calls neither `uart_tx` nor `gpio_output_at`.
- `--board socket:` with `--cooja` on the C6: two external processes driving one run.
- SPI and I2C. An I2C read needs its answer at once, so forwarding it costs a round trip per byte.
- Ending the run cleanly when the peer fails. The board still exits the process (see
  [Time](#time)); `Machine::stop_request` would let it end the run at the round it fails in, with
  the report and complete output files, but the CLI does not handle that stop yet.
- Real devices on the far end with `--realtime`: stamping wall time as emulated time needs its own
  design.
