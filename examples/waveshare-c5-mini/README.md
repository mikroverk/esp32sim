# Waveshare ESP32-C5-MINI-KIT

`--board waveshare-c5-mini` on the C5: the WS2812B (LED1) on GPIO27 and the BOOT button (Key1) on
GPIO28, as the board's schematic draws them (`schematic/ESP32-C5-MINI-KIT.pdf` in
github.com/waveshareteam/ESP32-C5-MINI-KIT; see ../../docs/boards.md and ../../docs/esp32c5.md).

The firmware that tests it is Waveshare's own `examples/ESP-IDF/02_RGB` (the ESP-IDF blink example
with `CONFIG_BLINK_GPIO=27` and the `led_strip` RMT backend), at commit
9eb18f4282e2e464b34b911ed6ba63cf28f22c9f, built with ESP-IDF v5.5.4 (`espressif/led_strip` 3.1.1):

    git clone https://github.com/waveshareteam/ESP32-C5-MINI-KIT && cd ESP32-C5-MINI-KIT
    git checkout 9eb18f4282e2e464b34b911ed6ba63cf28f22c9f && cd examples/ESP-IDF/02_RGB
    idf.py set-target esp32c5 build
    C5_RGB_DIR=$PWD ESP32SIM_ROM_DIR=<roms> /path/to/esp32sim/examples/waveshare-c5-mini/run.sh --max-seconds 5

It logs `Turning the LED ON!` / `OFF!` once a second and LED1 follows: (16, 16, 16) while on, off
between. The end-of-run line reports the LED and how many frames reached it. `press boot 150` in a
`--script` presses Key1.
