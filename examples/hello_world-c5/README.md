# IDF hello_world for the ESP32-C5

The ESP-IDF 5.5 `get-started/hello_world` example, built with `idf.py set-target esp32c5 build` and
the defaults (rev ≥ v1.0, 80 MHz DIO flash, 2 MB in the image header, console on UART0 with
USB-Serial/JTAG as the secondary). The end-to-end test for the C5 model: mask ROM → 2nd-stage
bootloader → FreeRTOS → `app_main` → `esp_restart()` → round again. The images the goldens run are
this build, committed as `web/wasm/fw/public/c5-hello-*.bin`.

    ../../target/release/esp32sim-c5 --boot rom --flash-mb 4 \
      --bootloader build/bootloader/bootloader.bin --ptable build/partition_table/partition-table.bin \
      --app build/hello_world.bin --elf build/hello_world.elf --max-seconds 27

Expect three complete boots in 27 emulated seconds: `Hello world!`, the ten-second countdown, and
`rst:0xc (SW_CPU)` with the ROM's `Saved PC` after each `esp_restart()`. See ../../docs/esp32c5.md.
