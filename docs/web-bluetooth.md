# Web Bluetooth against the emulated ESP32

A Web Bluetooth page can talk to firmware running in the WebAssembly emulator as if the guest were a
real BLE peripheral: `web/webble/` gives the page a `navigator.bluetooth` whose GATT client is the
emulator's virtual central ([wasm.md](wasm.md), "Virtual BLE controller and its peer"). The guest is the
peripheral, the page the central, which is the only role Web Bluetooth gives a page (#304).

```sh
tools/wasm-build.sh
tools/fetch-demo-assets.sh --no-linux      # or tools/fetch-rom-elfs.sh web/wasm/fw: the S3 mask ROM
tools/fetch-webble-demo.sh                 # the unchanged demo, pinned by commit and SHA-256
python3 -m http.server -d web 8790         # then open http://127.0.0.1:8790/webble/
```

The page boots `wasm/fw/s3-ble-candle.json` (`?fw=` picks another manifest). It loads the demo into a
frame beside the guest's UART0 and the virtual peer's lines. `?demo=` takes the name of a demo the site
ships (`web/webble/demo.mjs`): `playbulb-candle`, the default and the only one. Any other value, a path
or URL included, is refused before anything is fetched. The page is fetched with `redirect: "error"`,
so a redirect is refused too, and so is an answer from any URL but the page's own. The frame is
same-origin with the launcher and can reach all of it, and on Pages the origin is shared by every
project site of the account. If the demo does not load (refused, a redirect, HTTP 404), the frame shows
the reason instead. Click **CONNECT** in the demo, then the colour wheel: the guest's LED on GPIO 2
follows the colour (`candle: color color=00rrggbb mode=ff led=on` on UART0) and the guest's
notification turns the demo's label to *Candle ON*, or *Candle OFF* for black.

## The demo and the guest

- **Demo:** the PLAYBULB Candle demo of [WebBluetoothCG/demos](https://github.com/WebBluetoothCG/demos/tree/7b7397df596888b51043586a187a5b2e08f14ecd/playbulb-candle),
  commit `7b7397df596888b51043586a187a5b2e08f14ecd`, Apache-2.0 (its `LICENSE` is fetched next to it);
  the demo repository carries the Material Design Lite v1.0.4 files it uses (`code.getmdl.io/`,
  google/material-design-lite, Apache-2.0, licence headers intact). Nothing of it is committed here.
  `tools/fetch-webble-demo.sh` fetches its files into `web/webble/demos/playbulb-candle/` (git-ignored)
  and checks each against a SHA-256; its service worker, `sw.js`, is left out. None of its files is
  changed: the launcher fetches its `index.html` and puts three tags at the top of its `<head>` in the
  copy it gives the frame (`srcdoc`). They are a Content Security Policy (`default-src 'self'
  'unsafe-inline'; img-src 'self' data:`), a `<base>` for the demo's own files, and
  `parent.esp32simWebBle.install(window)`, which runs before the demo's scripts. That call defines
  the frame's `navigator.bluetooth`, replacing Chrome's own, which cannot reach the emulator. It also
  replaces `navigator.serviceWorker.register` with a call that records the URL and never settles. The
  demo registers `sw.js`, whose `activate` handler deletes every other cache of the origin (on Pages
  `mikroverk.github.io`, which all of the account's project sites share) and whose `fetch` handler
  caches every response in its scope.
- **Guest:** [examples/s3-ble-candle](../examples/s3-ble-candle/README.md), our firmware (MIT) for the
  S3 on ESP-IDF v5.5.5 and its NimBLE host (no Arduino-ESP32) with the demo's GATT layout: service
  `0xFF02` (`0xFFFF` name, `0xFFFC` colour, `0xFFFB` effect, `0x2A37` state notifications) and the
  Battery Service (87 %). The colour drives GPIO 2. Its images are committed in
  `web/wasm/fw/public/s3-ble-candle*`, the licences of what they link in `s3-ble-candle-NOTICE.txt`; the
  manifest's `"ble"` names `s3-ble-candle.symbols.elf`, the application ELF's symbol table only
  (235 KB instead of 6 MB), which is all the virtual controller reads from it.

## What the page loads

Everything comes from the site it is served from: the page asks no other host for anything and
registers no service worker. The browser test fails otherwise.

- The launcher: `webble/index.html`, `bluetooth.mjs`, `emulator.mjs` and `demo.mjs`.
- The emulator: `wasm/worker.js` with the modules it imports (`jit.mjs`, `pacing.mjs`,
  `experiments.mjs`), `wasm/esp32sim.wasm`, and `wasm/fw/s3-ble-candle.json` with the files it names.
  Those are the bootloader, partition table, application and symbols ELF under `wasm/fw/public/`, and
  the mask ROM `wasm/fw/esp32s3_rev0_rom.elf`, which the Pages workflow fetches with
  `tools/fetch-demo-assets.sh`.
- The demo: its `index.html`, `styles.css`, `app.js`, `playbulbCandle.js`, `color-wheel.png`,
  `github.png` and the two Material Design Lite files. It also links `manifest.json` and
  `../favicon.png`, which Chrome does not fetch for a frame. Its "Code is on GitHub" link is followed
  only when clicked.
- Refused by the frame's policy: the demo's stylesheet
  `https://fonts.googleapis.com/icon?family=Material+Icons`. Nothing on the page changes: the demo
  shows none of its icons. In Material Design Lite's CSS, only the mega-footer rules, which the demo
  does not use, name the font. Vendoring the font would add a binary to the site for icons it never
  shows, so the policy blocks it instead. The policy also blocks any other host the page might ask
  for.

## How it works

`web/webble/bluetooth.mjs` is the adapter. It takes a transport, `{ command(text), onLine(fn),
onClose(fn) }`, and turns each GATT operation into one command of the virtual peer, resolved by the
`[ble]` line that answers it:

| Web Bluetooth | Peer command | Answer |
| --- | --- | --- |
| `requestDevice` | — | the guest's last `advertising` line matches the filters |
| `gatt.connect()` | `connect` (waits for advertising) | `connected` |
| first `getPrimaryService(s)` of a connection | `discover` | `service`, `characteristic`, `attribute` lines, `discovery complete` |
| `readValue()` | `read H` | `read handle=H value=…` |
| `writeValue()`, `writeValueWithResponse()` | `write H HEX` | `write complete handle=H` |
| `writeValueWithoutResponse()` | `write-cmd H HEX` (ATT Write Command) | `write command handle=H` |
| `startNotifications()` / `stopNotifications()` | `write CCCD 0100` (`0200` for indicate-only) / `write CCCD 0000` | `write complete`; then `notification` lines |
| `gatt.disconnect()` | `disconnect` (the peer ends the link: Disconnection Complete, reason 0x13) | `disconnected` |
| an ATT error | — | `ATT error … error=E` rejects the operation |

Commands go one at a time, so a line answers the operation in flight, and only a line of its own
kind does: an answer or refusal that comes after its operation was settled (a link end,
`gatt.disconnect()`) settles nothing newer. A `disconnected` the page did not ask for (the guest ended
the link, rebooted, or reset or deinitialized its controller: the same line, #279) fails what is
pending and fires `gattserverdisconnected`. Overlapping `gatt.connect()` calls share one `connect`
(the spec's `activeAlgorithms`); `gatt.disconnect()` aborts them all. Overlapping
`startNotifications()` and `stopNotifications()` calls on a characteristic run in turn, so the last
call decides. `forget()` ends the link and detaches the device: its `gatt.connect()` rejects, its
`disconnect()` does nothing, and `requestDevice` hands out a new object.

The peer holds a command's PDU while the guest has 32 ACL packets it has not read (#455's
`ACL_TO_GUEST_MAX`) and sends it as the guest reads. A page sees this only as a delay. An operation
settles when its line comes, and that includes `writeValueWithoutResponse()`: the peer prints its
`write command` line when the Write Command goes out, not when it is queued. If the guest stops
reading HCI, the operation stays pending, and the page's next operation waits behind it. The adapter
sends one command at a time, so a page cannot fill the peer's queue of 128 commands.

`web/webble/emulator.mjs` boots a manifest in `web/wasm/worker.js`, which gained three messages:
`ble-virtual` (the ELF, before `start`), `ble` (one peer command, answered by `{ bleDone, ok }`) and
the controller's lines as `{ ble }` after each run slice and right after a command. The worker
refuses a command without a running emulator with the controller on, and while no link is up
anything but `connect` and `disconnect`, so a command the page sent before it saw a `disconnected`
line cannot wait in the peer for the next link and hold up that link's `connect` ([wasm.md](wasm.md)).
The transport closes when the guest stops (the worker's `stopped`, a failed boot, a worker error, or
`stop()`): every command waiting fails, and the adapter treats it as the link's end: what is pending
fails with `NetworkError`, `gattserverdisconnected` fires if it was connected, `getAvailability()`
turns false and `requestDevice` rejects with `NotFoundError`.

The virtual peer gained `write-cmd HANDLE HEX` for this (`esp-soc/src/ble/peer.rs`); the CLI's `ble`
script commands take it too ([cli.md](cli.md)). `disconnect` is #279's: the peer ends the link with
`LinkAction::Disconnect(0x13)`.

## Covered

- `navigator.bluetooth`: `requestDevice` with `filters` (`services`, `name`, `namePrefix`,
  `manufacturerData` and `serviceData` with `dataPrefix`/`mask`, from the advertising data),
  `exclusionFilters`, `optionalServices`, `acceptAllDevices`, and the option and filter checks that
  throw `TypeError` (the spec's "canonicalizing": an empty `services`, `manufacturerData` or
  `serviceData` list, an empty `namePrefix` or `dataPrefix`, a name or prefix over 248 UTF-8 bytes, a
  company twice, a `mask` not as long as its prefix); `getAvailability()` (true until the guest
  stops), `getDevices()`; `BluetoothUUID` (names, aliases, `canonicalUUID`) where the browser has none.
- `BluetoothDevice`: `id`, `name`, `gatt`, `forget()`, `gattserverdisconnected` (listener and
  `ongattserverdisconnected`).
- `BluetoothRemoteGATTServer`: `connect()`, `disconnect()`, `connected`, `getPrimaryService(s)` limited
  to the services the filters and `optionalServices` allow (`SecurityError` otherwise).
- Services, characteristics and descriptors: `getCharacteristic(s)`, `getDescriptor(s)`, `uuid`,
  `properties`, `value`; the same object for the same attribute within a connection; objects of an
  earlier connection are refused.
- `readValue()` (fires `characteristicvaluechanged`, as Chrome does), `writeValue()`,
  `writeValueWithResponse()`, `writeValueWithoutResponse()`, descriptor `readValue()`/`writeValue()`
  (a client configuration descriptor refuses page writes, as Chrome's blocklist does).
- `startNotifications()`, `stopNotifications()`, `characteristicvaluechanged` (listener and handler),
  indications (the peer confirms them).

## Not covered

- What the virtual controller does not model: one unencrypted LE link, ATT MTU 23, so a read returns
  at most 22 bytes (no Read Blob) and a write takes 1 to 20 bytes (longer ones are refused with
  `NotSupportedError`; no long or reliable writes); no pairing or bonding.
- No chooser: the emulated peripheral is chosen as soon as it advertises what the filters ask for; no
  user gesture is required. A device that never matches rejects after 30 s as a dismissed chooser
  does (`NotFoundError`).
- `getIncludedService(s)` (not discovered), `watchAdvertisements()` / `advertisementreceived`, LE
  scanning (`requestLEScan`), `referringDevice`, `availabilitychanged` (never fires).
- Events go to their target only; they do not bubble from a characteristic to its service, device
  and `navigator.bluetooth`.
- Only the advertising data is matched by `manufacturerData`/`serviceData`; the scan response's
  name and services are matched (the peer prints them), its other fields are not.
- One device: the guest. The devices around the station (`esp32sim_ble_nearby`) are for a guest that
  scans and are not offered to the page.
- Blocklisted services and manufacturer data filters (`SecurityError` in Chrome) are not checked:
  the adapter has no copy of the GATT blocklist beyond the client configuration descriptor.
- A `connect()` waits for as long as the guest does not advertise; there is no connection timeout.

## Test

```sh
ESP32SIM_ROM_DIR=roms node tools/webble-browser-test.mjs [OUTPUT_DIR]
```

Headless Chrome (`$CHROME`, `google-chrome`/`chromium` on the path, or Playwright's Chromium) over the
DevTools protocol, no npm packages. It serves `web/` on 127.0.0.1 and refuses every other host. It
first checks the refusals, none of which may fetch anything for the demo:
- seven `?demo=` values: another name, the demo's path, `..` plain, percent-encoded and double-encoded,
  another origin, and a scheme-relative URL;
- then, from its server, a demo page that redirects (to the site's root page, which is never asked
  for) and one that answers 404.

Next comes a negative control for its error check: one load of the demo has an extra inline script
that throws, and that exception must be reported with its `about:srcdoc` location. Then the
demo's own flow with real mouse clicks and typing: CONNECT (`requestDevice`, `connect`, discovery,
reads of the name and battery level, `startNotifications`), the colour wheel (a write, the LED on, the
notification shown as *Candle ON*), a click outside the wheel (black: LED off, *Candle OFF*), the name
field (a write). Then, on the objects the demo holds: `writeValueWithoutResponse` (an ATT Write
Command), `readValue`, `stopNotifications` (no event after it), descriptors, the blocked CCCD write,
a service outside `optionalServices`, a 21-byte write, `getDevices`; `gatt.disconnect()`
(`gattserverdisconnected`, the guest sees reason 0x13 and advertises again, a stale read fails) and a
second connection, made by two overlapping `connect()` calls (one guest connection), that reads back
the name written before and ends an overlapping start and stop of notifications with them off. Every
request the page, the frame and the worker make is recorded, and so is every path the server is asked
for. The test fails if a request goes to another host, if the server is asked for `sw.js`, or if a
service worker is registered. It also checks that the policy refused
the Google Fonts stylesheet and that the demo's call to register `sw.js` was recorded. Last, the demo's
run must log no exception and none of its own `Argh!` errors; nothing is filtered out. With
`OUTPUT_DIR` it writes a screenshot and the steps, lines and UART0 lines as JSON.
[EX273](evidence/web-bluetooth/README.md) has a run.

```sh
node --test tools/webble-adapter.test.mjs tools/webble-worker.test.mjs
```

The adapter against a scripted peer (filters, errors, link ends, overlapping connects, late results,
notifications, `forget()`, a guest that stops); `demo.mjs` (25 refused `?demo=` values, the fetch that
refuses a redirect or another URL, the three tags, the service worker stub); and the worker's `ble` messages against a fake module
whose peer queues commands as esp-soc's does (refusals without a running emulator or a link, lines
before the answer, a new emulator). Two of the worker file's tests run the page's whole stack, the
adapter over `emulator.mjs`'s transport over the worker. Each starts with notifications on and a
read racing the link's end; one guest then reboots and the other stops. With the reboot, the read
must fail with the link, the worker's late refusal of it must leave the reconnect alone, and the old
subscription must be gone. Two overlapping reconnects then get one guest connection.
