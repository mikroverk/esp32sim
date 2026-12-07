# EX273: an unchanged Web Bluetooth demo against the emulated S3 (#304)

Base: #455's head `e65f6f82` (the raw ATT bridge, with the virtual peer's `disconnect` and its
link-end lines), on upstream/main `bb830068`. Code: `49e13bab`, the commit before this receipt.
[inputs.json](inputs.json) lists the inputs, hashes and commands.

#304's `navigator.bluetooth` item: an unchanged Web Bluetooth page talks to the emulated ESP32 as if
it were a real peripheral, through #343's virtual peer (`esp32sim_ble_virtual`, `_command`, `_take`)
in the page's worker. [docs/web-bluetooth.md](../../web-bluetooth.md) describes the pieces.

## What it adds

- `web/webble/bluetooth.mjs`, the adapter. Each GATT operation is one peer command (`connect`,
  `discover`, `read`, `write`, `write-cmd`, `disconnect`), resolved by the `[ble]` line that answers
  it, one at a time. Only an operation's own answer settles it. Overlapping `gatt.connect()` calls
  share one `connect`. Notification calls on a characteristic run in turn. `forget()` detaches the
  device. A link end, whether the guest's or the transport closing, fails what is pending.
- `web/webble/emulator.mjs`, `index.html` and `demo.mjs`. These boot a manifest with the virtual
  controller in `web/wasm/worker.js` and frame the demo, which `?demo=` names from an allowlist. The
  demo page is fetched with `redirect: "error"`. Its HTML gets three tags at the top of its `<head>`:
  a Content Security Policy that keeps its requests on the site, a `<base>`, and `install(window)`.
  That call installs the adapter and replaces `navigator.serviceWorker.register` with a call that
  never settles.
- `web/wasm/worker.js`, three new messages: `ble-virtual`, `ble` and `{ ble }` lines. A command
  needs a running emulator with the controller on. While no link is up, only `connect` and
  `disconnect` reach the peer. The transport closes when the guest stops.
- `esp-soc/src/ble/peer.rs`: `write-cmd HANDLE HEX` sends an ATT Write Command. The CLI script's `ble`
  commands take it.
- `cli/src/lib.rs` (`c6609ca8`): under `--ble full`, the parse-time check accepts only what full BLE
  runs (`connect`, `disconnect`, `central-stop`, `read-uuid`). This is a CLI fix of its own, not part
  of Web Bluetooth.
- `examples/s3-ble-candle`: ESP-IDF v5.5.5 NimBLE firmware (MIT) with the demo's GATT layout. The
  colour drives GPIO 2. Its images are committed as `web/wasm/fw/public/s3-ble-candle*`, with
  `s3-ble-candle.json` and a NOTICE.
- The demo: WebBluetoothCG/demos `playbulb-candle` at `7b7397df` (Apache-2.0). It is fetched by
  `tools/fetch-webble-demo.sh`, with each file hash-checked and `sw.js` left out, and is not committed.

## Runs

At `49e13bab`, rustc 1.100.1, Node v26.12.1, headless Chrome 158.0.8127.108 (Playwright's Chromium
build), on macOS 26.7.3 arm64. The wasm module is `552079cd…` ([inputs.json](inputs.json)).

**Browser** ([runs/browser-chrome.json](runs/browser-chrome.json), from
`tools/webble-browser-test.mjs OUT`; the file is the first run). It passed 15 of 15 steps on each of
five runs, in 6.9 s each. One more run used a page stamped by the Pages workflow's `sed` lines
(`?v=` on the three modules, the worker and the wasm module) and also passed. The run shows:

- **Refusals.** Seven `?demo=` values that name no shipped demo are refused, and nothing is fetched
  for them: another name, the demo's path, `..` plain, percent-encoded and double-encoded, another
  origin, and a scheme-relative URL. A demo page that redirects is refused, and the redirect target
  is never asked for. One that answers 404 shows the reason in the frame.
- **Negative control.** One load of the demo has an extra inline script that throws. Its exception
  is reported with its `about:srcdoc` location.
- **The demo's own flow**, with real clicks and typing:
  - CONNECT: requestDevice by the `0xFF02` filter with `battery_service` optional, then connect,
    discovery, reads of the name and of 87 %, and `startNotifications`.
  - A colour-wheel click writes `00ffe893` to `0xFFFC`. The guest prints `led=on`, and its `0x2A37`
    notification makes the demo show *Candle ON*.
  - A click outside the wheel writes black: `led=off`, *Candle OFF*.
  - Typing in the name field writes `kitchen`.
- **On the demo's objects:**
  - `writeValueWithoutResponse` goes out as an ATT Write Command, and `readValue` reads it back.
  - One notification arrives while subscribed, and none after `stopNotifications`.
  - Refused: the CCCD write (`SecurityError`), a service outside `optionalServices`
    (`SecurityError`) and a 21-byte write (`NotSupportedError`).
  - `gatt.disconnect()` fires `gattserverdisconnected`, and a later read fails with `NetworkError`.
    The guest prints `disconnected reason=0x213` (NimBLE's HCI base 0x200 + 0x13) and advertises
    again.
  - A second connection, made by two overlapping `connect()` calls, is one guest connection. It
    reads back `kitchen`. An overlapping start and stop of notifications ends with `notify=0`.
- **What was loaded** (the file's `loaded`). Every request was to 127.0.0.1, and the server was never
  asked for `sw.js`. No service worker was registered. The policy refused
  `https://fonts.googleapis.com/icon?family=Material+Icons`, and the demo's call to register `sw.js`
  was recorded. The demo's run logged no exception and none of its `Argh!` errors.

**Native CLI** ([runs/cli-s3.txt](runs/cli-s3.txt), [cli-script.txt](cli-script.txt)). The same
firmware runs with `--ble` and a script. The guest advertises at 0.41 s. The script discovers the
same 27 attributes, reads, writes and gets the notification, and sends a write command
(`write command handle=0x0012`, the guest's `led=off`). Then it unsubscribes and disconnects (guest
reason 0x213; the guest advertises again 42 ms later), connects again and reads. These 78 lines are
the same, byte for byte, at this code (on #455's `e65f6f82`) and at `840d668c` (on #455's
`c33f0650`): #455's bound on the ACL packets a guest has not read changes nothing here.

**A command racing the link's end, in the peer** ([runs/cli-race.txt](runs/cli-race.txt),
[cli-race-script.txt](cli-race-script.txt)). The script gives `connect` at 1.0 s, `discover`,
`disconnect` at 1.8 s, `read 0x12` at 2.3 s while no link is up, `connect` at 2.6 s and `read 0x12`
at 3.2 s. The peer queues the read for the next link, ahead of that link's `connect`. The second
connection never comes, and the run ends with `3 command(s) still pending`. The file is the same,
byte for byte, at this code. This is why the worker passes only `connect` and `disconnect` to the peer
while no link is up: through the page, such a read is refused (the adapter has already failed it with
the link).

## Tests

- `esp-soc/src/ble/peer.rs`, `write_commands_need_no_response`: `write-cmd` parses, refuses bad or
  over-long data, and goes out without waiting (the next read is sent at once).
- `cli/tests/ble.rs`: the full-BLE test refuses the six script commands full BLE does not run.
- `tools/webble-adapter.test.mjs`, 18 tests in Node:
  - the adapter against a scripted peer: `BluetoothUUID`, the `requestDevice` option checks and
    filters, allowed services, ATT errors, link ends, overlapping connects, late results,
    notification calls, `forget()`, writes of 1 to 20 bytes, stale objects, a guest that stops;
  - `demo.mjs`: 25 refused `?demo=` values as `URLSearchParams` decodes them, the fetch (a redirect,
    an answer from another URL, 404, 500), the three tags, and the service-worker stub.
- `tools/webble-worker.test.mjs`, 8 tests: `worker.js` against a fake module whose peer queues
  commands as esp-soc's does. Two of them run the whole page stack (`bluetooth.mjs` over
  `emulator.mjs`'s transport over `worker.js`) while a guest reboots or stops with notifications on
  and a read in flight.
- `tools/webble-browser-test.mjs`: the browser run above. CI runs it after the wasm module is built.

## What the tests catch

Each row is a copy of the tree with one change. `840d668c` is the branch's first commit.

| Change | Fails |
| --- | --- |
| No policy tag in the frame | browser: "no request leaves the local origin" (the Google Fonts stylesheet, twice); adapter tests: the tags test |
| `navigator.serviceWorker.register` not replaced | browser: "sw.js is never asked for" (the registration fetches it, 404); adapter tests: the stub test |
| The same, with `sw.js` on the site (as an older fetch script left it) | browser: "sw.js is never asked for"; adapter tests: the stub test |
| The browser test's former error filter (drops lines naming `about:srcdoc`) | browser: the negative control is not reported (0 errors instead of 1) |
| `?demo=` takes any same-origin path, as before the allowlist | browser: the first refused value, `no-such-demo`; adapter tests: the allowlist test |
| The demo page fetched following redirects | browser: the redirect is followed, and the answer from `/index.html` is refused only as another URL; adapter tests: the fetch test |
| The same, and an answer from another URL accepted | browser: the site's root page is framed in place of the demo (the test times out waiting for the refusal); adapter tests: the fetch test |
| `840d668c`'s `bluetooth.mjs`, `emulator.mjs` and `worker.js` | worker tests: both whole-stack tests (a promise not settled within 1 s) |
| `840d668c`'s `bluetooth.mjs` only | worker tests: both whole-stack tests (not settled) |
| `840d668c`'s `emulator.mjs` only | worker tests: the guest stop (the read gets the worker's refusal, not the stop) |
| `840d668c`'s `worker.js` only | worker tests: the reboot (the read, queued ahead of the reconnect, holds it up) and the stop |
| `pump()` no longer checks that a refusal is its own operation's | worker tests: the reboot (the reconnect never settles) |
| The subscription kept when the guest ends the link | worker tests: the reboot (an event after it) |
| Overlapping `connect()` calls not shared | worker tests: both whole-stack tests (not settled) |
| The worker's no-link refusal removed | worker tests: the reboot (not settled) |

The first seven rows were run on `49e13bab`. The rows from `840d668c` down were run on `c117dbf3`,
whose `bluetooth.mjs`, `emulator.mjs` and `worker.js` are this code's: nothing after it changes those
three files.

## Checks

The Rust and wasm checks ran at `7609b45b`. `49e13bab` changes only `tools/webble-browser-test.mjs`,
and the browser and JS tests were run again on it. `CARGO_BUILD_JOBS=3`, `--test-threads=3`, ROMs from
`web/wasm/fw`.

- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo clippy --release --target
  wasm32-unknown-unknown -p esp32sim-wasm --features jit-tests -- -D warnings`: clean. The only
  warning is main's `unused dependency` manifest lint, which `-D warnings` does not deny.
- `cargo test --release --workspace -- --include-ignored --skip external_`: 2277 passed, 0 failed.
  The 52 golden tests pass, and no golden file changed.
- The native-VQ tests: 38 and 7 passed.
- `tools/wasm-build.sh` and `tools/check-wasm-sections.mjs` pass.
- `tools/wasm-test.mjs`: the JIT handoff check and CI's 16 demos are `ok`. `timing-api`, `ble-api` and
  `ble-connection` pass.
- `node --test tools/webble-adapter.test.mjs tools/webble-worker.test.mjs`: 26 of 26. The browser
  test: 15 of 15 on five runs, plus a sixth on a page stamped by the Pages workflow's `sed` lines.
- Also passing: the worker pacing, channel, touch and stopwatch tests, the benchmark policy tests,
  `tools/wasm-jit-test.sh` (111126 differential cases) and the profiling-feature build.
- The CLI receipts, rerun: byte for byte the same.
- `node tools/check-evidence-privacy.mjs`: PASS. The relative links of the changed documents
  resolve.

## The firmware

[inputs.json](inputs.json) records the source files, the toolchain and the five output files with
their sizes and SHA-256. Two builds from different source and build directories gave identical
bytes. A third build, from only the committed files of `examples/s3-ble-candle` (`git
checkout-index`, `sdkconfig.defaults` included) with the README recipe (`rm -rf build sdkconfig`,
`idf.py`), gave the same bytes again. `sdkconfig.defaults` is tracked and not ignored.

## Limits

- What the virtual controller models: ATT MTU 23 (reads up to 22 bytes, writes 1 to 20), one
  unencrypted link, no pairing. And the adapter: no chooser (the guest is picked as soon as it
  matches), no included services or advertisement watching, events do not bubble, no GATT blocklist
  beyond the client configuration descriptor, and `connect()` waits for as long as the guest does
  not advertise. [docs/web-bluetooth.md](../../web-bluetooth.md) lists them.
- The S3 only. The C3 and the classic ESP32 share the virtual controller and peer but were not run
  here. The controller refuses the C6 because Arduino builds lack a symbol (EX264).
- The peer queues a scripted command given while no link is up for the next link, ahead of its
  `connect` (the CLI race above). This affects every peer user. The page cannot reach it, because
  the worker refuses such commands.
- The worker learns the link from the lines it drains. If more than 1024 lines piled up in one slice
  (`dropped=N`), a `connected` or `disconnected` could be lost with them.
- While the guest has 32 ACL packets it has not read, the peer holds a command (#455's
  `ACL_TO_GUEST_MAX`), and the page's operation waits. No run here reaches that bound.
- The whole-stack tests use a fake module. The browser test runs the real module in Chrome but
  neither reboots nor stops the guest.
- The deployed page: the demo shows no Material Icons glyph, so the refused font changes nothing on
  it. Its `manifest.json` and `../favicon.png` are linked but not fetched by Chrome for a frame.
- No CPU comparison: no change to the bus, `device_set!`, interrupt routing or a per-tick path. The
  worker drains BLE lines only after `ble-virtual`.
