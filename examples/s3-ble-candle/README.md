# S3 BLE candle

A NimBLE peripheral for the ESP32-S3 with the GATT layout of the PLAYBULB Candle demo of
[WebBluetoothCG/demos](https://github.com/WebBluetoothCG/demos/tree/7b7397df596888b51043586a187a5b2e08f14ecd/playbulb-candle),
so that demo, unchanged, drives it through [Web Bluetooth on esp32sim](../../docs/web-bluetooth.md).
It advertises `esp32sim candle` with service `0xFF02`:

| UUID | Properties | Value |
| --- | --- | --- |
| `0xFFFF` | read, write | the name, up to 20 bytes (`candle: name="…"` on UART0) |
| `0xFFFC` | read, write, write without response | colour: white, red, green, blue. Drives the LED on GPIO 2 (on unless all four are 0) and notifies `0x2A37` |
| `0xFFFB` | read, write | effect: the colour, then mode, 0, speed, 0 (8 bytes); notifies `0x2A37` |
| `0x2A37` | read, notify | the state: the colour (the effect's while one is set), then mode (`0xff` none), 0, speed, 0 |

and the Battery Service (`0x2A19`, read and notify, 87 %). UART0 prints `candle: advertising`,
`connect`, `disconnected reason=…`, `subscribe handle=… notify=…` and, for every colour or effect,
`candle: color color=wwrrggbb mode=mm led=on|off`. After a disconnect it advertises again.

## Rebuild

ESP-IDF **v5.5.5** (commit `b774170ff46c393eeb5e495ea37936038d3f4f4f` with its pinned submodules) and
its Xtensa GCC **esp-14.2.0_20260121**, as for [the C3 BLE examples](../c3-ble-advertiser/README.md).
`IDF_PATH` must not be under a symbolic link (macOS `/tmp` is one): the IDF 5.5.5 toolchain file
compares a resolved and an unresolved path and CMake's compiler check then fails.

```sh
. "$IDF_PATH/export.sh"
rm -rf build sdkconfig
idf.py -B build -DIDF_TARGET=esp32s3 build
P=../../web/wasm/fw/public
cp build/bootloader/bootloader.bin "$P/s3-ble-candle-bootloader.bin"
cp build/partition_table/partition-table.bin "$P/s3-ble-candle-ptable.bin"
cp build/ble_candle.bin "$P/s3-ble-candle.bin"
xtensa-esp32s3-elf-objcopy --only-keep-debug build/ble_candle.elf build/sym.elf
xtensa-esp32s3-elf-objcopy --strip-debug build/sym.elf "$P/s3-ble-candle.symbols.elf"
```

The last two lines keep only the ELF's symbol table, which is what `esp32sim_ble_virtual` (and the
CLI's `--ble --elf`) read. The configuration is [sdkconfig.defaults](sdkconfig.defaults) (NimBLE,
peripheral and broadcaster roles only, 4 MB flash, size optimization), which `idf.py` expands into the
ignored `sdkconfig`. `CONFIG_APP_REPRODUCIBLE_BUILD=y` and the fixed application version make the
images independent of the checkout: builds from different source and build directories, and one from
only the committed files of this directory, gave identical bytes (sources and images hashed in
[the EX273 receipt](../../docs/evidence/web-bluetooth/inputs.json)).
Licences of the linked code: [s3-ble-candle-NOTICE.txt](../../web/wasm/fw/public/s3-ble-candle-NOTICE.txt).

## Run

```sh
printf '1.0 ble connect\n1.2 ble discover\n1.8 ble write 0x12 00ff8000\n' > candle.txt
esp32sim --chip s3 --boot rom --board none --flash-mb 4 --psram-mb 0 \
  --bootloader web/wasm/fw/public/s3-ble-candle-bootloader.bin --ptable web/wasm/fw/public/s3-ble-candle-ptable.bin \
  --app web/wasm/fw/public/s3-ble-candle.bin --elf web/wasm/fw/public/s3-ble-candle.symbols.elf \
  --ble --script candle.txt --console uart0 --max-seconds 3
```

In the browser: `web/webble/` ([docs/web-bluetooth.md](../../docs/web-bluetooth.md)).
