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

The page boots `wasm/fw/s3-ble-candle.json` (`?fw=` picks another manifest) and loads the demo
(`?demo=`, a directory or page on the same site) into a frame beside the guest's UART0 and the
virtual peer's lines. Click **CONNECT** in the demo, then the colour wheel: the guest's LED on GPIO 2
follows the colour (`candle: color color=00rrggbb mode=ff led=on` on UART0) and the guest's
notification turns the demo's label to *Candle ON*, or *Candle OFF* for black.

## The demo and the guest

- **Demo:** the PLAYBULB Candle demo of [WebBluetoothCG/demos](https://github.com/WebBluetoothCG/demos/tree/7b7397df596888b51043586a187a5b2e08f14ecd/playbulb-candle),
  commit `7b7397df596888b51043586a187a5b2e08f14ecd`, Apache-2.0 (its `LICENSE` is fetched next to it);
  the demo repository carries the Material Design Lite v1.0.4 files it uses (`code.getmdl.io/`,
  google/material-design-lite, Apache-2.0, licence headers intact). Nothing of it is committed here.
  `tools/fetch-webble-demo.sh` fetches its files into `web/webble/demos/playbulb-candle/` (git-ignored)
  and checks each against a SHA-256. None of its files is changed: the launcher fetches its
  `index.html` and puts two tags at the top of its `<head>` in the copy it gives the frame (`srcdoc`):
  a `<base>` for the demo's own files and `parent.esp32simWebBle.install(window)`, which defines
  the frame's `navigator.bluetooth` before the demo's scripts run. It replaces Chrome's own, which
  cannot reach the emulator.
- **Guest:** [examples/s3-ble-candle](../examples/s3-ble-candle/README.md), our firmware (MIT) for the
  S3 on ESP-IDF v5.5.5 and its NimBLE host (no Arduino-ESP32) with the demo's GATT layout: service
  `0xFF02` (`0xFFFF` name, `0xFFFC` colour, `0xFFFB` effect, `0x2A37` state notifications) and the
  Battery Service (87 %). The colour drives GPIO 2. Its images are committed in
  `web/wasm/fw/public/s3-ble-candle*`, the licences of what they link in `s3-ble-candle-NOTICE.txt`; the
  manifest's `"ble"` names `s3-ble-candle.symbols.elf`, the application ELF's symbol table only
  (235 KB instead of 6 MB), which is all the virtual controller reads from it.

## How it works

`web/webble/bluetooth.mjs` is the adapter. It takes a transport, `{ command(text), onLine(fn) }`, and
turns each GATT operation into one command of the virtual peer, resolved by the `[ble]` line that
answers it:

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

Commands go one at a time, so a line always answers the operation in flight. A `disconnected` the
page did not ask for (the guest ended the link, rebooted, or reset or deinitialized its controller:
the same line, #279) fails what is pending and fires `gattserverdisconnected`. `web/webble/emulator.mjs` boots a manifest in `web/wasm/worker.js`, which
gained three messages: `ble-virtual` (the ELF, before `start`), `ble` (one peer command, answered by
`{ bleDone, ok }`) and the controller's lines as `{ ble }` after each run slice.

The virtual peer gained `write-cmd HANDLE HEX` for this (`esp-soc/src/ble/peer.rs`); the CLI's `ble`
script commands take it too ([cli.md](cli.md)). `disconnect` is #279's: the peer ends the link with
`LinkAction::Disconnect(0x13)`.

## Covered

- `navigator.bluetooth`: `requestDevice` with `filters` (`services`, `name`, `namePrefix`,
  `manufacturerData` and `serviceData` with `dataPrefix`/`mask`, from the advertising data),
  `exclusionFilters`, `optionalServices`, `acceptAllDevices`, and the option checks that throw
  `TypeError`; `getAvailability()` (true), `getDevices()`; `BluetoothUUID` (names, aliases,
  `canonicalUUID`) where the browser has none.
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

## Test

```sh
ESP32SIM_ROM_DIR=roms node tools/webble-browser-test.mjs [OUTPUT_DIR]
```

Headless Chrome (`$CHROME`, `google-chrome`/`chromium` on the path, or Playwright's Chromium) over the
DevTools protocol, no npm packages. It serves `web/` on 127.0.0.1 and refuses every other host. The
demo's own flow with real mouse clicks and typing: CONNECT (`requestDevice`, `connect`, discovery,
reads of the name and battery level, `startNotifications`), the colour wheel (a write, the LED on, the
notification shown as *Candle ON*), a click outside the wheel (black: LED off, *Candle OFF*), the name
field (a write). Then, on the objects the demo holds: `writeValueWithoutResponse` (an ATT Write
Command), `readValue`, `stopNotifications` (no event after it), descriptors, the blocked CCCD write,
a service outside `optionalServices`, a 21-byte write, `getDevices`; `gatt.disconnect()`
(`gattserverdisconnected`, the guest sees reason 0x13 and advertises again, a stale read fails) and a
second connection that reads back the name written before. With `OUTPUT_DIR` it writes a screenshot
and the steps, lines and UART0 lines as JSON. [EX273](evidence/web-bluetooth/README.md) has a run.
