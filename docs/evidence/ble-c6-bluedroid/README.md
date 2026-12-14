# EX275: Bluedroid hosts on the C6 through VHCI

Base: `dbd421ae`. The final source is the commit containing this receipt. Inputs and hashes are in
[inputs.json](inputs.json). [checks.json](checks.json) holds the output of [run.py](run.py) for each
IDF version (every run, its checks, the S3/C6 HCI comparison, the base's refusal and the NimBLE
comparison) and, recorded by hand, the workspace test counts and the fork CI runs.

## The gap

The C6 adapter (EX200) hooked only the native NimBLE transport, so an unchanged Bluedroid
application was refused before any hook was installed:

```text
--ble: BLE requires ELF symbol ble_transport_to_ll_cmd_impl
```

Reproduced on the base for the C6 builds of `gatt_server`, `gatt_client` and
`gatt_security_server`, v5.5.4 and v5.5.5 (exit status 2). Their ELFs have `esp_vhci_host_send_packet`,
`esp_vhci_host_register_callback`, `esp_vhci_host_check_send_available`, `calloc`,
`xTaskCreatePinnedToCore` and `vTaskDelay`, and no `ble_transport_to_ll_*`.

## Where to intercept

ESP-IDF v5.5.4 (`components/bt/porting/transport`), with the C6 controller's `bt.c`:

- `esp_bt_controller_init` calls `hci_transport_init`, and only that gives the VHCI driver its
  `forward_cb` (`hci_driver_vhci_init`). The emulator replaces `esp_bt_controller_init`, so below
  the public functions the path is never set up: `esp_vhci_host_send_packet` →
  `hci_driver_vhci_host_tx` would call a null `forward_cb`. Hooking `r_ble_hci_trans_hs_*_tx`
  would also need the command buffer and mbuf allocation `hci_driver_vhci_host_tx` does first.
- The public, global entry points `esp_vhci_host_send_packet` and
  `esp_vhci_host_register_callback` are what Bluedroid calls (`esp_bluedroid_hci.c`, with
  `BT_CONTROLLER_INCLUDED`), the same ones the S3/C3 adapter hooks. They are hooked.
  `send_packet` takes the H4 packet, type byte first; the caller keeps the buffer. It drops the
  packet unless the controller is enabled, as IDF's does. `register_callback` answers `ESP_FAIL`
  unless enabled, as IDF's does, and keeps the table's `notify_host_recv`.
- Controller to host: `hci_driver_vhci_controller_tx` mallocs type byte + packet, calls
  `notify_host_recv(buf, len + 1)` and frees the buffer on return; Bluedroid's
  `host_recv_pkt_cb` copies events and ACL; an ISO packet's buffer it frees itself
  (`hci_hal_h4.c:631-639`). The emulator's guest task does the same from one buffer in a 512-byte
  `calloc` heap, events and ACL only (the virtual controller sends nothing else), one packet per
  turn and then `vTaskDelay(1)`, as on the S3/C3.
- `esp_vhci_host_check_send_available` returns `true` on the C6 and the C6 driver never calls
  `notify_host_send_available`; both stay the guest's own.

No mbuf or NPL layout is involved: the VHCI path initializes no NPL and no mbuf pool.
The IDF 5.5.x gate stays: v5.3.6 has the same VHCI functions and framing, but no other release was
run.

`Ble::enable` takes the native transport when all of its symbols are present (a NimBLE ELF, and
one with both), else VHCI when all of its are, else fails naming what each lacks.

## Runs

```sh
python3 docs/evidence/ble-c6-bluedroid/run.py --emulator target/release/esp32sim --base BASE_EMULATOR \
  --c6 V554/c6 --s3 V554/s3 --roms ROM_DIR --output target/ble-c6-bluedroid-v554 \
  --nimble BLEPRPH_LEGACY/build --nimble BLEPRPH_DEFAULT/build
python3 docs/evidence/ble-c6-bluedroid/run.py --emulator target/release/esp32sim --base BASE_EMULATOR \
  --c6 V555/c6 --s3 V555/s3 --roms ROM_DIR --output target/ble-c6-bluedroid-v555
```

`BASE_EMULATOR` is `esp32sim` built at `dbd421ae`. The first command takes the unchanged ESP-IDF
**v5.5.4** examples (the tag, `735507283d5b`), the second the v5.5.5 ones; each run's ELF and image hashes
are in `checks.json`. All six runs pass on both, and the base refuses all three C6 builds of both. 2 MB
images, `--flash-mb 2`. Times below are v5.5.4 / v5.5.5:

| Run | Result |
| --- | --- |
| C6 `gatt_server` | advertises `ESP_GATTS_DEMO` (0x00EE, 0x00FF) at 0.276966 / 0.219844 s, connects, discovery finds service 0x00FF (0x0028-0x002b), reads `deedbeef`, CCCD write 0x002b → notification of 15 bytes on 0x002a, write `hello` reaches the app, disconnect (reason 0x13) and advertises again |
| C6 `gatt_server`, ROM reboot at 0.6 s | advertises before and after `rst:0x3`, connects and reads after |
| C6 `gatt_client` + `--ble-nearby name=ESP_GATTS_DEMO` | scans, reports `esp32sim` and `ESP_GATTS_DEMO`, finds the name, connects: LE Create Connection is answered 0x12, `Open failed, status 133` |
| C6 `gatt_security_server` | local privacy, advertises `ESP_BLE_SECURITY` with own address type 2 at 0.306640 / 0.293534 s, connects, `Pairing failed, reason 0x52` (Pairing Not Supported), discovers and reads |
| S3 `gatt_client`, `gatt_security_server` | the same outcomes |

S3/C6 HCI comparison (`--debug ble`, every packet in order): `gatt_security_server` 105 packets each on
v5.5.4 and 103 on v5.5.5, identical. `gatt_client` 56 / 42 each; one differs, LE Create Connection's
minimum/maximum CE length (S3 5/5, C6 0/0): Bluedroid's `BLE_CE_LEN_MIN` is 5 only on the C3 and S3
with multiple connections (v5.5.4 `common/include/common/bt_target.h:565-569`).

NimBLE `bleprph` (IDF v5.5.4, legacy and default extended advertising builds, connect, discover and
read): the base and the change print identical stdout and stderr, byte for byte once the wall-clock
figures in the stop line are replaced; `checks.json` has both outputs' SHA-256. An earlier hand
capture, recorded at `167af8fd` as 159 lines / `c47a88fda34c9d64` for the legacy build, ran the
six-line `gatt_server` script (connect, discover, read, subscribe, write, disconnect) with stderr
merged into stdout, not the three-line one it named; rerun so, base and change still give those 159
lines and that hash, and the default build's 128 lines / `6eefde3dac3e21ae` recorded with it.

## #492 review follow-up

A guest that reached the init hook at a step VHCI does not run (step 0 after enable or a reboot,
through a stray jump into the patched `esp_bt_controller_init`) panicked the emulator: that step
calls a native function the VHCI adapter never looked up. Such a step now fails init with 0x101.
New tests cover it, a tick's delay between two queued packets, and a readable callback table whose
`notify_host_recv` is not callable code; each fails when its behaviour is removed. Both `run.py`
runs were repeated on the fixed emulator: the same results, only the emulator hash differs.

## Limits and negative results

- `gatt_client` cannot connect to, discover 0x00FF on, subscribe to or write a peer named
  `ESP_GATTS_DEMO`: the virtual peer is `esp32sim` with the Battery Service, and a `--ble-nearby`
  device is not connectable. Same on the S3.
- `gatt_security_server` does not pair: the peer's security manager answers Pairing Not
  Supported (`docs/cli.md`), so Just Works, Secure Connections, bonding and the bond surviving a
  reboot are not exercised. It advertises with own address type 2 (controller-generated RPA from
  the resolving list); the controller makes no resolvable private address (EX248), so the
  advertising address is not an RPA. Same on the S3. Both need peer and controller work, not
  hooks.
- Bluedroid's ADV report flow-control vendor command 0xFD0A gets a Command Complete it does not
  wait for (`filter_incoming_event ... no matching command`), on both chips.
- The NimBLE default (extended advertising) `bleprph` resets after LE Set Extended Advertising
  Parameters (0x2036) is answered Unknown Command, with or without this change.
- Single runs on a loaded machine; times are emulated, no speed claim. No `--ble` off path,
  per-tick or bus change: CPU time not compared.
