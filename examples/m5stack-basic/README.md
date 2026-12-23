# M5Stack Basic check

An M5Unified sketch for the `m5stack-basic` board: a coloured square in each corner of the ILI9342C,
the IP5306's registers, four pixels read back from the panel, and a count for each button.

Build it with M5Unified 0.3.1, M5GFX 0.3.1 and Arduino-ESP32 3.3.8 (IDF 5.5.4), then:

```sh
B=/tmp/m5stack-basic
arduino-cli compile -b esp32:esp32:m5stack_core --output-dir $B examples/m5stack-basic/m5stack-basic
target/release/esp32sim --chip esp32 --board m5stack-basic --boot rom --rom web/wasm/fw/esp32_rev300_rom.elf \
  --bootloader $B/m5stack-basic.ino.bootloader.bin --ptable $B/m5stack-basic.ino.partitions.bin \
  --app $B/m5stack-basic.ino.bin --script examples/m5stack-basic/buttons.txt \
  --tft-png basic.png --max-seconds 5 --no-dump
```

`expected.txt` is the sketch's output. The lines up to `ready` were printed by an M5Stack Basic
(ESP32-D0WDQ6-V3, 16 MB) on USB power with its battery charging; the button lines come from
`buttons.txt` and were not compared with the board. `external_m5stack_basic` in `cli/tests/goldens.rs`
runs the same check with `M5STACK_BASIC_DIR` set to the build directory.
