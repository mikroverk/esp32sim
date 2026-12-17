# A host write under the C6's BLE trampoline, end to end

Base: `09d66784` (mikroverk/esp32sim main). The final source is the commit containing this receipt.
Not a performance or timing experiment, so it has no `docs/experiments.md` row; the C6 Bluedroid
adapter it runs on is [EX275](../experiments.md#ex275).

## Input

ESP-IDF **v5.5.4** (`735507283d5b2f9fb363a1901172dbd9e847945d`, the tag; a shallow clone with
submodules) `examples/bluetooth/bluedroid/ble/gatt_server`, unchanged, with its own
`sdkconfig.defaults` (`CONFIG_BT_BLE_42_FEATURES_SUPPORTED=y`, 2 MB flash). Toolchain
riscv32-esp-elf esp-14.2.0_20260121, cmake 3.30.2, ninja 1.12.1, `IDF_CCACHE_ENABLE=0`, outside the
pinned container, as for EX275:

```sh
idf.py set-target esp32c6 && ninja -C build -j 2
```

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `build/gatt_server_demos.elf` | 9634232 | `305c66401e59942afd59ea09c4da0095aa19622f398cb5380dd08ccce48b8025` |
| `build/gatt_server_demos.bin` | 906608 | `90dfb30de9be03d217e14bd3d172e9e388cb72f468fb64c19e0bdd6befc34fd0` |
| `build/bootloader/bootloader.bin` | 22464 | `04a2218c400e6b8454673021c3ef7718ebe40c289dc127f9af40dbab3b8c84f9` |
| `build/partition_table/partition-table.bin` | 3072 | `7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820` |
| `esp32c6_rev0_rom.elf` (`tools/fetch-rom-elfs.sh`, esp-rom-elfs 20260528) | 489768 | `788e1d38724aeb8fd974fa10c4a7b089c02627d35342ce84b9e0b12b239f3551` |

The ELF and image differ from EX275's v5.5.4 build: the build directory and compile time are in
the image.

## Run

`esp32c6/tests/ble_flash_patch.rs`, `external_c6_gatt_server_boots_an_image_written_over_its_ble_trampoline`:

```sh
ESP32SIM_ROM_DIR=ROMS ESP32SIM_C6_GATT_SERVER=GATT_SERVER/build \
  cargo test --release -p esp32c6 --test ble_flash_patch -- --include-ignored --nocapture
```

It boots the example from the mask ROM with `--ble`'s hooks (`--chip c6 --flash-mb 2`, as the CLI
sets it up) until the virtual peer sees it advertise. The host then writes a new app image over the
running one at 0x10000: the same image with the 120 bytes under the trampoline replaced by
`0xa5 ^ i`, and its checksum byte and appended SHA-256 recomputed, so the bootloader accepts it.
Those bytes are the guest's `esp_bt_controller_init` body, which the hooks replace, so the new image
runs no differently. The test then connects and reads 0x002a, disconnects, resets the chip
(`LP_SW_HPSYS`, 0x3), waits for advertising, and connects and reads again.

| | This branch | Base `09d66784` |
| --- | --- | --- |
| Advertising, trampoline in | t=0.281250 s, flash 0x3d8c4, 120 bytes | the same |
| After the write | the trampoline stays in the flash; `flash_patch()` and `flash_image()` have the new bytes; read `deedbeef` at t=0.312500 s | the write replaced the trampoline: `Instruction access fault` in the guest, chip reset at t=0.290191 s |
| After the reset | the new image's bytes under the trampoline; the bootloader verifies the image; advertises, patched again over the new bytes; read `deedbeef` at t=0.718750 s | the old bytes put back under the new image's SHA-256: `Checksum failed`, `No bootable app partitions in the partition table`, reset again at t=0.328661 s; never advertises |
| Outcome | test passes | test fails at "the hooks are live: the trampoline stays" |

The base column's later rows come from the same test with the assertions after the write replaced by
prints, [base-observation.diff](base-observation.diff): `git apply` it on this branch, copy the
patched `esp32c6/tests/ble_flash_patch.rs` into a checkout of `09d66784` (which has no such file),
and run the command above there.

Single runs. Unchanged by the change, compared on the same machine with release builds of both
trees: `--ble` with this example and EX275's reboot script (0.6 s reset, 1.2 s connect, 1.3 s read;
1.8 s) prints the same stdout and stderr on both (the stop line's wall-clock figures aside), and the
S3, C3, C6 and classic hello demos run 5 s with the same instruction, exception and interrupt counts
and the same console output.

## Limits

- The C6 only, Bluedroid only, IDF v5.5.4 only. The VHCI chips share the change and have unit tests,
  not an end-to-end run; NimBLE on the C6 shares the trampoline and is not run here.
- The written image is synthetic: a real update differs elsewhere too. Only the bytes under the
  trampoline matter to the change; the rest of a write goes into the flash as before.
- The guest's own flash writes (SPI1 erase and program) under the trampoline are not covered: a reset
  still puts the copy back over them.
- The guest reading its own flash under the trampoline (through the cache or SPI1, as a check of the
  running partition's SHA-256 would) still reads the trampoline, as before this change.
