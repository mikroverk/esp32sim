# Web UI and protocol

`web/index.html` is the site's landing page (what GitHub Pages shows at the root: the demos,
the coding-agent story, the chip facts); every demo opens `web/run.html`, the emulator page.
`run.html` lays itself out as a workbench (`workbench.js`, `workbench.css`: the device on a stage,
the console under it, a rail with hints, telemetry, the machine's configuration and the same
run as a CLI command); `?plain` gives the bare page. Both pages follow the system's light or dark theme; the ☾/☀
button in the header picks one and remembers it in the browser (`localStorage`). The console is
dark in both. `index.html?wasm&fw=…` links from before the split redirect to `run.html`.

`--web PORT` serves `web/run.html` (no build step, no dependencies) and a WebSocket on the
same port. The page shows the board (Atech: 14-port drawing with knob, ring, buttons,
speaker VU, the TFT in its physical orientation plus a readable copy; Waveshare: camera
panel with picture upload / webcam and speaker meter; XIAO ESP32-C6: the user LED and the
BOOT button; bare: console only), the USB-CDC and
UART0 consoles, an action box for the SDK's JSON protocol, and audio through WebAudio
(click 🔇 once — browsers require a user gesture).

The native server accepts browser WebSocket connections only from pages at
`http://127.0.0.1:PORT` or `http://localhost:PORT`, using the server's port. It checks
the browser's `Origin` header, which identifies the page's scheme, host and port.
Behind a local proxy that passes `Host` through, it also accepts a page whose `Origin`
is that loopback host, over http or https: a TLS proxy such as Caddy at
`https://localhost:8443` works, and the page then connects with `wss:`. A public
tunnel's host is refused. To use one anyway, the proxy has to drop `Origin` or rewrite
it to `http://127.0.0.1:PORT`. Then whoever reaches the URL can drive the emulator.
Local native clients may omit `Origin`; the server treats those tools as trusted.
See the [Origin check](../esp-soc/src/web.rs) for the implementation.

The header shows emulated time, instructions, frames, and `real time` / `⚠ N% of real time` /
resync count. The percentage is emulated seconds per wall second over the last second: a
resynchronisation resets the lag but not this, so a run that cannot keep up stays visible. The audio buffer is adaptive: it starts at 60 ms and grows on underrun (up to
400 ms) so a busy firmware phase (a full display redraw) does not produce gaps.

## Emulator → browser

Text frames (JSON):

| `t` | Fields | When |
| --- | --- | --- |
| `board` | `name`, `chip` (`esp32s3`, `esp32c3`, `esp32c6`, `esp32`, `esp32p4`, `esp32s31`); on a run with `--display-rotate`, `display_rotate` (0, 90, 180 or 270), the rotation the panel view starts with unless `?rotate=` is given | on connect; the page switches layout and titles a bare module by the chip |
| `serial` | `src` (`usb`/`uart0`), `data` | console output (ANSI colours stripped by the page) |
| `ring` | `leds` `[[r,g,b]…]` | ring changed |
| `netmon` | `linktype` (1, Ethernet) | a run with a WiFi station (`--wifi` with `--web`; `esp32sim_netmon` in the browser): the page adds its Network panel |
| `stat` | `time`, `insns`, `frames`, `behind`, `resyncs`, `speed` (emulated seconds per wall second over the last second, `null` before the first second and when not paced), `cam`, `gpio_in`; once a GPIO trace was started, `gpio_trace` `[gen,on,cap,len,total,dropped,late]` (its state, as in `gpio_trace` below); on a board whose panel is a CO5300, `display` `[on,sleeping,brightness]` (0/1, 0/1, the `0x51` value): the page captions it in the panel's header and dims the picture by the brightness | every 20 ms emulated |
| `gpio_trace` | `gen` (the trace's generation), `on` (0/1), `cap`, `len` (edges held), `total` (edges recorded since its start), `dropped` (oldest edges the ring gave up), `late` (reports at or before the cutoff, not recorded: see [GPIO trace](#gpio-trace)), `first` (sequence number of the first edge sent), `edges` `[[ns,pin,level]…]` (at most 512, newest) | after the page starts a trace: at a push with new edges, and in answer to every `gpio_trace` command from then on. See [GPIO trace](#gpio-trace) |
| `gpio_trace_vcd` | `gen`, `total`, `dropped`, `late`, `vcd` (the whole trace as VCD text) | answer to `gpio_trace` `cmd` `vcd` |
| `gpio_trace_error` | `error` | a `gpio_trace` `start` the emulator refuses (a `cap` or `pins` it cannot take), or `vcd` with no trace |

Binary frames (first byte = type):

| Type | Payload |
| --- | --- |
| 1 | TFT frame: `w u16le, h u16le`, RGB565 pixels (160×80) — quiet-push boards defer at most one push interval; other boards send when changed. The change counter moves with the pixels written and with the commands that change the picture without drawing: display on/off and sleep on the CO5300 and the DCS panels; inversion and MADCTL on the DCS panels; inversion, all-on, start line, segment remap and COM direction on the SH1106 and NT7534 |
| — | `{"t":"emu","msg":…}` — a line from the emulator itself (wasm build: stubs, chip resets, load errors), shown in the console |
| 2 | audio: `[rate u32 le]` then int16le mono samples; the rate is what the firmware programmed the I2S clock to (44.1 kHz Atech, 24 kHz autopling, 22.05 kHz the panel's SID player) and can change between chunks |
| 4 | camera preview: `w u16le, h u16le`, RGB888 (320×240) |
| 5 | a WiFi station's Ethernet frame: `dir u8` (0 sent by the station, 1 received), emulated µs `u64le`, the frame — the Network panel (`web/netmon.js`, dissected with the vendored dpkt-js) lists, filters and saves them as a pcap |

On quiet-push boards, continuous redraws are published on every other push opportunity rather
than waiting indefinitely for silence. This keeps drawing visible but can expose a partially
updated frame. It is a publication policy, not a model of physical panel scanout.

A late-joining tab gets a snapshot (console backlog, last frame, ring, preview) on connect.

## Browser → emulator

Text frames:

| `t` | Fields |
| --- | --- |
| `btn` | `pin`, `v` (1 = pressed) |
| `knobpress` | `v` |
| `reset` | none: the board's reset button. The page's Restart sends it to a native run; in the browser build Restart reloads the page, which is the same thing there. Honoured when the run can come back up: through the ROM, or for `--boot app` by entering the app again; ignored with `--no-reboot` |
| `knob` | `d` (+1 cw / −1 ccw per detent); the emulator queues the quadrature edges 2 ms apart |
| `serial` | `line`, optional `src` (`usb` default, `uart0`, `uart1`) — the line plus a newline into that console's RX |
| `key` | `src`, `data` — bytes exactly as typed, no newline added: the page's console is a terminal (click it, type; Enter is CR, Backspace DEL, arrows and Ctrl-letters their escape/control codes, paste sends the text). The **Terminal** tab (`web/terminal.js`) is a real VT100 on UART0 — xterm.js (MIT; `tools/fetch-web-vendor.sh` puts it in `web/vendor/xterm`, pinned by hash — not committed), 100×30 — so cursor movement, colours and full-screen programs render; it encodes its own keys into the same `key` message |
| `gpio` | `pin`, `level` |
| `keypad` | `key` (case-insensitive physical Cardputer ADV key label, such as `A` or `Fn`), `down` (1 = pressed, 0 = released) |
| `touch` | `x`, `y`, `down` (1 = touching), optional `id` (contact number, `0` when absent; a present non-`u8` value drops the message; single-contact boards ignore contacts other than `0`); panel coordinates — a rotated panel view (the panel header's selector, `?rotate=`, the run's `--display-rotate`, or a manifest's `display_rotate`) maps its point back first |
| `power` | `input`: the words of a script's `power`, as `"key 1"`, `"usb 0"`, `"battery 3700 40"` or `"battery none"` ([cli.md](cli.md#action-scripts)); ignored if malformed or if the board takes no such input |
| `gpio_trace` | `cmd`: `start` (optional `cap`, a whole number of edges to hold, 4096 by default, clamped to 1–262144; optional `pins`, GPIO numbers separated by commas or spaces as `"0,11"`, every pin if empty or `all`) starts a fresh trace with a new generation; `stop` ends it and keeps what it holds; `vcd` asks for it as VCD |

Binary frame type 3: camera picture, `w u16le, h u16le`, RGBA8888 — used by the picture
upload and the webcam (4 fps). Frames up to 8 MB are accepted.

Binary frame type 7: live microphone audio, `controller u8` (the I2S controller, as in `--mic-wav`), `channels u8`
(1, to both slots, or 2), `rate u32le` (8000–96000 Hz), then int16le samples; at most 64 KiB a message, 20 ms is a good
size. It replaces `--mic-wav` or `--i2s-tone` on that controller, is resampled by zero-order hold (no filter), starts once 60 ms
wait, and keeps the newest 240 ms, so a run slower than real time drops audio instead of lagging behind.
While the emulator is busy only the newest 32 messages wait, which hold 240 ms if each is 8 ms or longer. What is heard
depends on when it arrives: use `--mic-wav` for a repeatable run. `run.html` does not send it.

## GPIO trace

The page's **GPIO trace** panel (`web/gpiotrace.js`) shows the last edges of the pins you name and
saves them as a VCD. It is off until you press start: only then does the emulator attach an observer
for GPIO edges (`Wants::GPIO`, as `--vcd` does), and stop detaches it again, so a page with the
trace off runs exactly as one without the panel. While it is on, the run is observed, which in the
browser build turns off the unobserved fast paths (round batching and the external block budget).

- **What is recorded** is what the bus reports to observers, on every chip: an enabled output whose
  level changes (as it reaches the board), a board's input edge, an input the page or a `--script`
  drives (`btn`, the knob and its press, `press`, `gpio`) and an input released. A pin reported
  again at the level it had is no edge.
- **Order.** Reports do not reach the trace in time order: a board's input edge carries its own
  time and is reported when the bus next advances the board, after output changes stamped later.
  So a report waits until it is 10 ms of emulated time old, then the waiting reports are recorded in
  time order (one cycle: in the order they came). A repeat is judged against the pin's level just
  before it in time. The page's live view therefore trails the run by 10 ms; the VCD includes what
  still waits.
- **The cutoff** is the time up to which the trace has recorded: 10 ms before the last push (after
  a stop, the last report). Every held edge is at or before it, so a report older than the held
  window (its oldest edge) is at or before it too. A report at or before the cutoff is late: it is
  counted as `late` and changes nothing else: not the held edges or their sequence numbers, not
  the pin's level the next report is judged against (so each pin's edges still alternate), not
  the VCD's start values.
- **The ring** of fixed size (`cap` edges) holds the newest edges. When it is full the oldest edge
  goes and `dropped` counts it: the page shows the count (red when not zero) and the VCD's
  `$comment` states it, with `late`.
- **What the page gets.** Every recorded edge has a sequence number, from 0 at the start, in time
  order. A push sends the edges recorded since the last push (at most 512, the newest) numbered from
  `first`, so the page draws each edge once and counts those it did not get (`not drawn`). Every
  `stat` carries the trace's state, so a page that lost a message, joined late or reconnected has
  it again within 20 ms; a new generation (a start from any tab, or another machine) tells the page
  to drop what it drew; and no `gpio_trace` field means the emulator has no trace. Once there is a
  trace, every `gpio_trace` command is answered with its state, a repeated stop too.
- **Saving.** `vcd` first hands the trace what the bus has reported, so an input sent in the same
  batch of messages is in it.
- **Pins and size.** `pins` must be GPIO numbers the chip has (0–56 at most; on chips whose pins
  the emulator describes, `gpio_state`, a number it lacks, such as the S3's 22–25, is refused).
  `cap` must be a whole number; larger than 262144 is 262144, on the 64-bit and the browser build
  alike. A refused start answers `gpio_trace_error` and changes nothing; like every message from
  the emulator, the error goes to every connected page.
- **Time** is emulated time since power-on from the bus's cycle counter, as `--board socket:`
  counts it ([Time](socket-board.md#time)): whole nanoseconds to the page (rounded down),
  picoseconds in the VCD (as `--vcd`), so edges one cycle apart stay apart. A chip reset does not
  restart it. Pins are GPIO numbers, `gpioN` in the VCD.
- **A chip reset** sets the outputs low without a report. The trace then forgets every pin's
  level, so the first report of each pin after the reset is an edge, even when it repeats the
  level before. The VCD writes `x` at the reset for every pin whose level it had written: the
  trace does not know the level from the reset to the pin's next edge (an output went low; an
  input the page or a board drives may have kept its level). The page's live view does not
  mark it.
- **In the VCD** each pin starts at the level the newest dropped edge left it at, or `x` when
  nothing was dropped for it or a chip reset came after; an edge at power-on goes under the one
  `#0`.

Live pin state and duty are not part of this; it records edges only.

## Sending is never blocking

Each client has a writer thread with a bounded queue; when a tab is frozen or slow, frames
are dropped for that client and the emulator keeps running at real time.

## Use a webcam with the browser build

Open `run.html?wasm`, select `waveshare-cam`, and load the ROM and camera firmware
files in the firmware panel. Boot the firmware, then click **use webcam** in the
camera panel. The sensor supplies black frames until the first host image arrives,
so firmware can initialize before permission is granted. The browser asks for camera permission only after that click. Serve
from localhost or HTTPS, as required by `getUserMedia`. Permission failure appears
beside the button. **stop webcam** releases the camera and keeps its last image;
leaving the page also releases it.

The existing upload and webcam controls work with both native WebSocket and WASM
runs. The worker sends type-3 camera RGBA through `esp32sim_in_bin`; the native server
uses binary type 3. Both replace the same board image. Host updates arrive at 4 fps;
the sensor repeats the latest image at its emulated capture cadence. The SCCB format,
output size and sensor-array window apply to still images and live frames alike.
See [live camera input](cli.md#live-camera-input) for supported formats and limits.

Camera errors use `{"t":"camera-error","message":"..."}` and appear beside
the source controls. Webcam tracks stop on emulator stop, boot failure, disconnect
and page exit. Insecure origins report that HTTPS or localhost is required.
