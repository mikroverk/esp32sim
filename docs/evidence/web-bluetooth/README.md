# EX273: an unchanged Web Bluetooth demo against the emulated S3 (#304)

Base: #279's commit `c33f0650` (the raw ATT seam and the peer's `disconnect`), on upstream/main
`bb830068`. The final source is the commit containing this receipt. Inputs,
hashes and commands are in [inputs.json](inputs.json).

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
  objects after a reconnect.
- `tools/webble-browser-test.mjs`: the run above; in CI after the wasm module is built.

## Limits

ATT MTU 23 (reads up to 22 bytes, writes 1 to 20), one unencrypted link, no pairing, no chooser
(the guest is picked as soon as it matches), no included services or advertisement watching, events
do not bubble. [docs/web-bluetooth.md](../../web-bluetooth.md) lists them. The S3 only: the C3 and
classic share the virtual controller and peer but were not run here; the C6 is refused by the
controller for a missing symbol in Arduino builds (EX264). No CPU comparison: nothing on the bus,
`device_set!`, interrupt routing or per-tick path changed; the worker drains BLE lines only after
`ble-virtual`.
