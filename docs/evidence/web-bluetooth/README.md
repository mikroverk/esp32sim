# EX273: an unchanged Web Bluetooth demo against the emulated S3 (#304)

Base: #279's commit `c33f0650` (the raw ATT seam and the peer's `disconnect`), on upstream/main
`bb830068`. The final source is the commit containing this receipt. Inputs,
hashes and commands are in [inputs.json](inputs.json). The runs and tests below are those of the
first version, `840d668c`; [the review follow-up](#review-follow-up) records what a review of it
found, what was fixed after it, and its runs.

#304's `navigator.bluetooth` item: an unchanged Web Bluetooth page talks to the emulated ESP32 as if
it were a real peripheral, on #343's virtual peer (`esp32sim_ble_virtual`, `_command`, `_take`) in the
page's worker. [docs/web-bluetooth.md](../../web-bluetooth.md) describes the pieces; in short:

- `web/webble/bluetooth.mjs`: the adapter. Each GATT operation is one peer command (`connect`,
  `discover`, `read`, `write`, `write-cmd`, `disconnect`), resolved by the `[ble]` line that answers it,
  one at a time.
- `web/webble/emulator.mjs`, `web/webble/index.html`: boot a manifest with the virtual controller in
  `web/wasm/worker.js` (new messages `ble-virtual`, `ble`, `{ ble }` lines) and load the demo into a
  same-origin frame whose `navigator.bluetooth` is the adapter. The demo's files are not changed; the
  copy of its `index.html` given to the frame gets a `<base>` and one `install(window)` line.
- `esp-soc/src/ble/peer.rs`: the virtual peer's `write-cmd HANDLE HEX` sends an ATT Write Command;
  the CLI script's `ble` commands take it. `gatt.disconnect()` uses #279's `disconnect`, which ends
  the link at once with `LinkAction::Disconnect(0x13)` (Disconnection Complete to the guest; the
  request in flight ends with the link). A guest reboot, controller deinit or HCI reset on a connected
  link gives the page the same `disconnected` line (#279).
- `examples/s3-ble-candle`: ESP-IDF v5.5.5 NimBLE firmware with the demo's GATT layout; the colour
  drives GPIO 2. Committed as `web/wasm/fw/public/s3-ble-candle*` with `s3-ble-candle.json`.
- Demo: WebBluetoothCG/demos `playbulb-candle` at `7b7397df` (Apache-2.0), fetched and hash-checked by
  `tools/fetch-webble-demo.sh`, not committed.

## Runs

**Browser** ([runs/browser-chrome.json](runs/browser-chrome.json), headless Chrome 158 over CDP,
production module): `tools/webble-browser-test.mjs` passed 10 of 10 steps on each of eight
runs, 5.8–7.2 s; the file is the last, on #279's `c33f0650`. With real clicks and typing in the unchanged demo: CONNECT (requestDevice by the `0xFF02`
filter with `battery_service` optional, connect, discovery, reads of the name and of 87 %,
`startNotifications`); a colour-wheel click wrote `00ffe893` to `0xFFFC`, the guest printed
`led=on` and its `0x2A37` notification made the demo show *Candle ON*; a click outside the wheel
wrote black, `led=off`, *Candle OFF*; typing in the name field wrote `kitchen`. On the demo's own
objects: `writeValueWithoutResponse` went out as an ATT Write Command and `readValue` read it back;
one notification while subscribed, none after `stopNotifications`; the CCCD write `SecurityError`, a
service outside `optionalServices` `SecurityError`, a 21-byte write `NotSupportedError`;
`gatt.disconnect()` fired `gattserverdisconnected`, a later read `NetworkError`, the guest printed
`disconnected reason=0x213` (NimBLE's HCI base 0x200 + 0x13) and advertised again; a second
connection read back `kitchen`.

**Native CLI** ([runs/cli-s3.txt](runs/cli-s3.txt), [cli-script.txt](cli-script.txt)): the same
firmware with `--ble` and a script: advertising at 0.41 s, discovery of the same 27 attributes,
reads, a write and its notification, a write command (`write command handle=0x0012`, the guest's
`led=off`), unsubscribe, `disconnect` (guest reason 0x213, advertising again 42 ms later), a second
connection and read. Rerun on #279's `c268c7b0` and `c33f0650` (its `disconnect`): the same 78 lines, byte for
byte.

## Tests

- `esp-soc/src/ble/peer.rs`, `write_commands_need_no_response`: `write-cmd` parses, refuses bad or
  over-long data, and goes out without waiting (the next read is sent at once). #279's tests cover
  `disconnect`.
- `tools/webble-adapter.test.mjs` (7 tests, Node, a scripted peer): `BluetoothUUID`, the
  `requestDevice` option checks and filters (manufacturer data with a mask, exclusion filters, waiting
  for a guest that has not advertised), allowed services, ATT error mapping, notifications,
  a guest-initiated disconnect, `disconnect()` while connecting, the 1–20 byte write bound and stale
  objects after a reconnect. (14 tests after the review follow-up.)
- `tools/webble-worker.test.mjs` (from the review follow-up; 8 tests after the regression follow-up):
  `worker.js`'s BLE messages, and two tests of the whole page stack (see
  [the regression follow-up](#regression-follow-up-the-combined-race)).
- `tools/webble-browser-test.mjs`: the run above; in CI after the wasm module is built.

## Limits

ATT MTU 23 (reads up to 22 bytes, writes 1 to 20), one unencrypted link, no pairing, no chooser
(the guest is picked as soon as it matches), no included services or advertisement watching, events
do not bubble. [docs/web-bluetooth.md](../../web-bluetooth.md) lists them. The S3 only: the C3 and
classic share the virtual controller and peer but were not run here; the C6 is refused by the
controller for a missing symbol in Arduino builds (EX264). No CPU comparison: nothing on the bus,
`device_set!`, interrupt routing or per-tick path changed; the worker drains BLE lines only after
`ble-virtual`.

## Review follow-up

A review of the adapter delta (at `3bcd0a86`, before the restack on #455's `c33f0650`) reported six
findings. Each was checked on `840d668c`, the head it was reported against after the restack; the
fixes are additive commits after it. The reported observation is quoted, then what was checked and
the disposition.

1. **The candle's build configuration.** "The reproducible fixture omitted sdkconfig.defaults because
   of an ignore pattern." Confirmed: `.gitignore`'s `examples/s3-ble-candle/sdkconfig*` also matched
   `sdkconfig.defaults`, so the configuration of the committed images (NimBLE, peripheral and
   broadcaster roles only, 4 MB flash, size optimization, `CONFIG_APP_REPRODUCIBLE_BUILD`) was not in
   the repository and the README recipe could not rebuild them. **Fixed** (`3fe5a358`): the file is
   committed, the rule names only `sdkconfig` and `sdkconfig.old`, and a build from only the
   committed files with the README recipe (`rm -rf build sdkconfig`, `idf.py`) gave the five
   published files byte for byte. [inputs.json](inputs.json) adds the sizes and SHA-256 of the four
   source files.
2. **Overlapping `gatt.connect()`.** "Codex reproduced two concurrent gatt.connect() calls leaving a
   promise pending despite all seven existing adapter tests passing." Confirmed: the second call
   queued a second `connect`, which the peer holds while a link is up, so that promise never settled
   and every operation queued behind it waited too. **Fixed** (`1d6b6eef`): overlapping calls share
   one attempt (the spec's `activeAlgorithms`), the peer gets one `connect`, `gatt.disconnect()`
   aborts them all and a refused one fails them all. Covered by adapter tests (three overlapping
   calls, then discovery, a read, a disconnect and two overlapping reconnects) and in Chrome: the
   reconnect step is two overlapping calls and the guest logs one connection.
3. **The worker.** Confirmed on `840d668c`: `net-create` deleted the emulator but left the controller
   flag set, so a later `ble` called the module with emulator 0, and `ble-virtual` had no emulator
   check; a command after `stop` or the end of the run was accepted though no line would ever
   answer it; `emulator.mjs` left every waiting command unsettled on `stop()`, a stopped guest, a
   failed boot or a worker error; the line a write command produces when it is given (`write
   command handle=…`) waited for the next run slice. **Fixed** (`82f67ef3`): a command needs a
   live, started emulator with the controller on; `init`, `create` and `net-create` clear the BLE
   state; the lines a command produced go out right after it, before `{ bleDone }`; the transport
   closes when the guest stops, failing what waits and telling the adapter, which treats it as the
   link's end. Covered by `tools/webble-worker.test.mjs` (`worker.js` against a fake module whose
   peer queues as esp-soc's does: 5 of its 6 tests fail on `840d668c`'s worker) and an adapter test.
4. **Races in the adapter.** Confirmed: the transport-refusal handler failed whatever was in flight
   when it ran, so a refusal that arrived after its operation was settled failed the next one; an
   `ATT error` or failure line settled any operation in flight, including a `connect()` waiting
   after `gatt.disconnect()` ended a link with a read in flight; a `stopNotifications()` during a
   `startNotifications()`'s CCCD write returned at once and left notifications on; `forget()`
   cleared the device before the disconnect microtask used it (a `TypeError`, and no
   `gattserverdisconnected`), and the forgotten object's `gatt.connect()`, `disconnect()` and
   `getPrimaryService()` still drove the one link, a newer device's included. Also found: an
   `unsolicited ATT` line failed the operation in flight, and `invalid non-progressing ATT discovery
   handles`, which ends a discovery, did not fail it. **Fixed** (`1d6b6eef`): a refusal settles
   only its own operation; only a request's own answer settles it; notification calls on a
   characteristic run in turn, so the last call decides; `forget()` detaches the device (its
   `connect()` rejects with `NetworkError`, its `disconnect()` does nothing, `requestDevice` hands
   out a new object). Against `840d668c`'s adapter, 8 of the 14 adapter tests fail.
5. **Demo loading, data filters, CLI mode validation, Pages caching.**
   - Missing demo: confirmed, a 404 response's body was injected and the adapter installed into it.
     Redirected demo: confirmed, `<base>` was the URL asked for, so after a directory redirect the
     demo's files resolved one level up; and a response a redirect brought from another origin would
     have been injected into a same-origin frame. **Fixed** (`a21d5961`): an error response or an
     off-site final URL shows the reason in the frame; `<base>` is the URL the page came from. The
     browser test's server now moves a directory without its slash as GitHub Pages does; the run
     loads a missing demo (HTTP 404 in the frame, no adapter) and then the demo through that
     redirect.
   - Empty data filters: confirmed, empty `manufacturerData` and `serviceData` lists and an empty
     `dataPrefix` were accepted; so were a company twice, a missing `companyIdentifier` and a
     `namePrefix` over 248 bytes. **Fixed** (`1d6b6eef`) as the spec canonicalizes filters; adapter
     test.
   - CLI mode validation: confirmed by reading `cli/src/lib.rs`: with `--ble full` the parse-time
     check refused `discover`, `read` and `write` (and so `subscribe`), but this PR's `write-cmd` and
     #455's `att` passed it and failed only at their time, as a `[ble] full BLE supports …` line on
     stderr while the run went on (`esp32c3/src/ble_lc.rs`). **Fixed** (`c6609ca8`): the check is the
     list full BLE runs (`connect`, `disconnect`, `central-stop`, `read-uuid`); `cli/tests/ble.rs`
     covers the six others.
   - Pages caching, assessed before any change: `pages.yml` stamps `run.html`'s scripts and
     `emu.js`'s worker and module URLs with `?v=<commit>` because Pages serves with a 10-minute
     cache. `web/webble`'s module imports, worker URL and `esp32sim.wasm` fetch were not stamped, so
     for up to 10 minutes after a deploy a browser could pair a cached `worker.js` with a new
     module (or the reverse), whose exports must match. **Fixed** (`a21d5961`) by the same step for
     `web/webble`, with the same count check; the browser test passed on a page stamped by those
     `sed` lines. Not changed: the HTML pages themselves are cached as before, as `run.html` is.
6. **Link lifecycle.** Verified: #455's peer gives a guest disconnect, a reboot, a controller deinit
   and a connected HCI reset the same timed `disconnected` line (its tests at `c33f0650`), and the
   adapter treats every `disconnected` it did not ask for alike (adapter test "a link the guest
   ends…"). `gatt.disconnect()` with a read in flight: #455's `disconnect` drops the request, the
   adapter fails the read at once and now ignores its late lines while the next `connect()` waits.
   Confirmed and reproduced: a command racing the guest's end of the link (sent before the page saw
   `disconnected`) was queued by the peer for the next link, ahead of that link's `connect`, which
   then never ran. With the CLI on the candle firmware ([cli-race-script.txt](cli-race-script.txt):
   `connect` at 1.0 s, `discover`, `disconnect` at 1.8 s, `read 0x12` at 2.3 s, `connect` at 2.6 s,
   `read 0x12` at 3.2 s; [runs/cli-race.txt](runs/cli-race.txt)): no second connection, and
   `3 command(s) still pending at end of run`. **Fixed in the worker** (`82f67ef3`), which this
   PR owns: it follows the link from the lines it drains, and while no link is up passes only
   `connect` and `disconnect` to the peer; the racing command is refused (the adapter has already
   failed it with the link). #455's shared peer code is unchanged; see the limits below.

### Runs after the review

On the follow-up's code (`c4101989`, on #455's `c33f0650`; the browser runs with the test's corrected
base-URL check, committed with this receipt), rustc 1.100.1, Node v26.12.1:

- **Browser** ([runs/browser-chrome-review.json](runs/browser-chrome-review.json), headless Chrome
  158.0.8127.108, the module built from that code, `f740d466…` in [inputs.json](inputs.json)):
  11 of 11 steps in 6.2 s. New: a missing demo (HTTP 404 in the frame, no adapter installed), the
  demo loaded through the server's directory redirect (its base URL is the redirected one), and a
  reconnect made by two overlapping `connect()` calls: UART0 shows one `candle: connect status=0`
  per connection (two in the run), and an overlapping start and stop of notifications ends with
  `notify=0`. Five more runs passed 11 of 11 in 5.8–6.1 s, one of them on a page stamped by the
  Pages workflow's `sed` lines (`?v=` on both modules, the worker and the wasm module).
- **CLI**: [runs/cli-s3.txt](runs/cli-s3.txt) rerun: the same 78 lines, byte for byte.
  [runs/cli-race.txt](runs/cli-race.txt) is the race of finding 6 (the peer is unchanged, so it
  still shows the held-up `connect`; the browser path now never gives the peer that command).
- **Tests**: `node --test tools/webble-adapter.test.mjs tools/webble-worker.test.mjs`: 20 of 20
  (against `840d668c`'s adapter 8 of the 14 adapter tests fail; against its worker 5 of the 6
  worker tests). `cli/tests/ble.rs`'s full-BLE test covers the six refused commands. Both Clippy
  steps with `-D warnings`, the release workspace tests with ROMs (`--include-ignored --skip
  external_`: 2271 passed, the 52 goldens unchanged), the native-VQ tests, `wasm-test` (the JIT
  handoff check and CI's 16 demos), `timing-api`, `ble-api`, `ble-connection`, the worker pacing,
  channel, touch and stopwatch tests, the benchmark policy tests, `tools/wasm-jit-test.sh`, the
  profiling-feature build and the evidence privacy check pass.
- The module hash `ca8fb13c…` recorded with the first version came from `3bcd0a86` on `c268c7b0`
  and was carried over by the restack unchanged; `c268c7b0..c33f0650` changes the BLE code in
  `esp-soc` that the module links, so it was not the module of the first version's `c33f0650` runs
  ([inputs.json](inputs.json) now says so).

### Limits added or left by the review

- The peer's queue is #455's and `main`'s and is unchanged: a CLI script that gives a scripted
  command while no link is up still holds up a later `connect` (the reproduction above). The browser
  path cannot reach it now; a change to the peer could drop or refuse such commands for every user.
- The worker learns the link from the lines it drains. If more than 1024 lines piled up in one
  slice (`dropped=N`), a `connected` or `disconnected` could be lost with them.
- No GATT blocklist beyond the client configuration descriptor; `connect()` waits for as long as
  the guest does not advertise.

## Regression follow-up: the combined race

Requested after `755145a2`: "two overlapping connect calls dispatch one peer connect; start
notifications and a pending read, stop or reset the worker, and deliver a late command rejection.
Require the read to settle, stale completion to leave newer operations alone, notification state to
clear, and reconnect to succeed."

Checked before adding anything: on `755145a2` each piece had a test of its own, but none ran them
together, and none ran the adapter over `emulator.mjs` and `worker.js`:
- `tools/webble-adapter.test.mjs`, against a scripted transport: overlapping connects, a late
  refusal, overlapping notification calls and a guest that stops;
- `tools/webble-worker.test.mjs`, without the adapter: the worker's no-link refusal.

The combined scenario passed on `755145a2`'s code, so this follow-up adds tests and documents only.

Two tests in `tools/webble-worker.test.mjs` run the page's whole stack:
- `bluetooth.mjs`;
- over `emulator.mjs`'s transport, with a stand-in `Worker` and `fetch`;
- over `worker.js` and its fake module, whose guest has the adapter tests' GATT layout behind the
  queueing peer.

Messages cross one per task, in the order posted. Both tests open the same way: two overlapping
`connect()` calls (the peer gets one `connect`), discovery, and `startNotifications()` (one event).

- **The guest reboots.**
  - The reboot ends the link in one run slice, and the page, not yet told, sends a read.
  - The page gets the guest's `disconnected` first. The read fails with `NetworkError`, and the
    `gattserverdisconnected` handler reconnects with two overlapping calls.
  - The worker had already drained that line, so it refuses the read (`no link`). The refusal
    reaches the page after the reconnect went out, and the reconnect stays pending.
  - The guest advertises again and the peer runs one `connect`, two in the run. The refused read
    never reached the peer. Both calls resolve.
  - Afterwards, a notification on the old handle raises no event. The old characteristic's
    `stopNotifications()` and `readValue()` fail with `InvalidStateError` and send nothing. A new
    characteristic writes the CCCD again, gets events and reads.
- **The guest stops** (the run ends).
  - The read the page sends before it hears of the stop fails once, with the stop's reason, when
    the transport closes. The worker's later refusal of it answers nothing.
  - `gattserverdisconnected` fires once.
  - `startNotifications()`, `connect()` and `requestDevice()` are refused at once.
  - A stopped guest has nothing to reconnect to (the page is reloaded to start another), so the
    requirement here is that everything settles.

What the tests catch: each row is a copy of the tree with one change.

| Change | Guest reboots | Guest stops |
| --- | --- | --- |
| `840d668c`'s `bluetooth.mjs`, `emulator.mjs` and `worker.js` | fails: a promise not settled within 1 s | fails: not settled |
| `840d668c`'s `bluetooth.mjs` only | fails: not settled | fails: not settled |
| `840d668c`'s `emulator.mjs` only | passes | fails: the read gets the worker's refusal, not the stop |
| `840d668c`'s `worker.js` only | fails: not settled (the read, queued ahead of the reconnect, holds it up) | fails: the worker takes the read for the stopped guest |
| `pump()` no longer checks that a refusal is its own operation's | fails: the reconnect never settles | passes |
| the subscription kept when the guest ends the link | fails: an event after the reboot | passes |
| overlapping `connect()` calls not shared | fails: not settled | fails: not settled |
| the worker's no-link refusal removed | fails: not settled | passes |

The whole-stack tests use a fake module. The real module and Chrome are covered by the browser test,
which neither reboots nor stops the guest.

### Checks after the regression follow-up

Run on `c117dbf3` (the tests and documents above), rustc 1.100.1, Node v26.12.1, `CARGO_BUILD_JOBS=3`,
`--test-threads=3`.

- **Tests:**
  - Adapter and worker tests: 22 of 22. That is the adapter's 14, plus the worker file's 6 and its
    2 whole-stack tests; each passed five times in a row.
  - Both Clippy steps with `-D warnings`: clean.
  - Release workspace tests with ROMs (`--include-ignored --skip external_`): 2271 passed, 0 failed.
    The 52 goldens pass unchanged.
  - The native-VQ tests pass.
- **Wasm:**
  - The module is unchanged, `f740d466…` as in [inputs.json](inputs.json).
  - `wasm-test` passes: the JIT handoff check and CI's 16 demos. So do `timing-api`, `ble-api` and
    `ble-connection`.
  - Also passing: the worker pacing, channel, touch and stopwatch tests, the benchmark policy tests,
    `tools/wasm-jit-test.sh` and the profiling-feature build.
- **Runs and documents:**
  - Browser test: 11 of 11 in 6.1 s, and 11 of 11 in 5.9 s on a page stamped by the Pages
    workflow's `sed` lines.
  - CLI evidence: the same 78 lines, byte for byte.
  - The relative links in the changed documents and the evidence privacy check pass.
- **Fixture rebuild:**
  - `examples/s3-ble-candle/sdkconfig.defaults` is tracked and not ignored.
  - The rebuild started from only the directory's committed files (`git checkout-index`) and used
    the README recipe: ESP-IDF v5.5.5 `b774170f`, `xtensa-esp-elf` esp-14.2.0_20260121.
  - It gave the five files in [inputs.json](inputs.json) again, byte for byte.
  - The four source files and the four committed images match their recorded sizes and SHA-256.
