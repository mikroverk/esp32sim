# Arduino busy-poll and delay()

The two loops the realtime browser milestone
([#302](https://github.com/mikroverk/esp32sim/issues/302)) measures. Both print one
UART0 line per guest second; only how they wait differs:

- **busy-poll**: `loop()` spins on `millis()` with no other side effect and prints
  `busy-poll: tick N at T ms`. The loop's core never sleeps.
  `-DWORKLOAD_COUNT_POLLS` adds a poll count to each line for diagnosis; the counter is a side
  effect, so the benchmark images leave it out.
- **delay()**: `loop()` calls `delay(1000)` (`vTaskDelay`) and prints
  `delay: tick N at T ms`. Both cores spend the second in the idle task's `waiti`.

Each is built for the classic ESP32 (`esp32dev`) and the ESP32-S3
(`esp32-s3-devkitc-1`), four images in all. The sketch is contributed under this
repository's MIT licence. The images are not committed: build them locally.

## Build

PlatformIO Core 6.1.18; pioarduino 55.03.34, pinned in `platformio.ini`: Arduino-ESP32 3.3.4 on
ESP-IDF v5.5.1-710-g8410210c9a, the version the app descriptor records:

```sh
pio run -d examples/arduino-busy-poll
```

The four environments are `esp32-busy-poll`, `esp32-delay`, `s3-busy-poll` and
`s3-delay`; each leaves `bootloader.bin`, `partitions.bin` and `firmware.bin` in
`.pio/build/<env>/`. `SHA256SUMS` lists the images measured in
[the December 4 receipt](../../docs/evidence/realtime-302-2026-12-04/README.md).
The recipe maps the PlatformIO package and project directories to `/platformio` and `/project`
(`-ffile-prefix-map`), and `reproducible.py` fixes `SOURCE_DATE_EPOCH` for the app descriptor's
compile date and time. Two clean builds from different directories produced identical images,
and so did a build of a fresh clone; all on macOS arm64 with PlatformIO's darwin-arm64
toolchains. Other hosts' toolchain builds were not compared.

## Run natively

```sh
R=~/.espressif/tools/esp-rom-elfs/20241011   # or ~/.platformio/packages/tool-esp-rom-elfs
B=examples/arduino-busy-poll/.pio/build
target/release/esp32sim --chip esp32 --rom $R/esp32_rev300_rom.elf --board esp32dev --boot rom \
  --no-dump --console uart0 --max-seconds 5 \
  --bootloader $B/esp32-busy-poll/bootloader.bin --ptable $B/esp32-busy-poll/partitions.bin \
  --app $B/esp32-busy-poll/firmware.bin
```

Use `--chip s3 --rom $R/esp32s3_rev0_rom.elf --board none --psram-mb 0` and the `s3-*`
environments for the S3: the `esp32-s3-devkitc-1` has 8 MB of flash (the CLI's S3 default)
and no PSRAM, and the browser workloads use the same. Without `--psram-mb 0` the CLI adds
2 MB; these images retire the same instructions either way (December 4 receipt).

## Time it in Chrome

`tools/browser-benchmark/run-realtime.py` runs these and the public IDF hello images
in fresh headless Chrome processes; see
[the browser benchmark README](../../tools/browser-benchmark/README.md#realtime-workloads).
