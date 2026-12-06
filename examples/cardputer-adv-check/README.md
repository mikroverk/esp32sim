# Cardputer ADV hardware check

This Arduino sketch reports the detected board, flash and PSRAM sizes, TCA8418
keypad registers, ES8311 codec ID, and BMI270 readings. The same sketch runs on a
physical K132-Adv and under `esp32sim --board cardputer-adv`. Four different
colors identify the display orientation. The speaker is quiet until requested.

## Build

Use [Arduino-ESP32 3.3.7](https://github.com/espressif/arduino-esp32/tree/3.3.7)
with [M5Cardputer 1.1.1](https://github.com/m5stack/M5Cardputer/tree/1.1.1),
[M5Unified 0.3.1](https://github.com/m5stack/M5Unified/tree/0.3.1) and
[M5GFX 0.3.1](https://github.com/m5stack/M5GFX/tree/0.3.1). Use the same
library versions on both targets. From the repository root:

```sh
arduino-cli core install esp32:esp32@3.3.7
arduino-cli lib install 'M5GFX@0.3.1' 'M5Unified@0.3.1' 'M5Cardputer@1.1.1'
arduino-cli compile \
  --fqbn esp32:esp32:esp32s3:FlashSize=8M,PSRAM=disabled,USBMode=hwcdc,CDCOnBoot=default \
  --output-dir /tmp/cardputer-adv-check examples/cardputer-adv-check
```

## Run in the emulator

Set `ROM` to the Espressif `esp32s3_rev0_rom.elf`. The script waits for the
boot report, presses and releases Fn+A and G0, samples the IMU, and requests
a 1 kHz tone. The output goes to files.

```sh
esp32sim --board cardputer-adv --boot rom --rom "$ROM" \
  --flash-image /tmp/cardputer-adv-check/cardputer-adv-check.ino.merged.bin \
  --script examples/cardputer-adv-check/smoke.txt --console uart0 --no-dump \
  --tft-png /tmp/cardputer-adv-check/display.png \
  --wav /tmp/cardputer-adv-check/tone.wav \
  >/tmp/cardputer-adv-check/serial.log 2>&1
python3 examples/cardputer-adv-check/capture.py \
  --emulator-log /tmp/cardputer-adv-check/serial.log \
  --wav /tmp/cardputer-adv-check/tone.wav --require-readback \
  --out /tmp/cardputer-adv-check/results.json
```

To sweep all 56 key positions, generate a longer input script, use it in
place of `smoke.txt`, and add `--all-keys` to the capture command.

```sh
python3 - <<'PY' >/tmp/cardputer-adv-check/all-keys.txt
from pathlib import Path

smoke = Path("examples/cardputer-adv-check/smoke.txt").read_text().splitlines()
print("\n".join(smoke[:-1]))
keys = [
    ["`", *"1234567890", "-", "=", "Del"],
    ["Tab", *"QWERTYUIOP", "[", "]", "\\"],
    ["Fn", "Aa", *"ASDFGHJKL", ";", "'", "Enter"],
    ["Ctrl", "Opt", "Alt", *"ZXCVBNM", ",", ".", "/", "Space"],
]
for i, key in enumerate(key for row in keys for key in row):
    tick = 30 + 2 * i
    print(f"{tick / 10:.1f} keypad {key} down")
    print(f"{(tick + 1) / 10:.1f} keypad {key} up")
print("14.5 stop")
PY
```

## Run on a physical Cardputer ADV

Back up the installed firmware before flashing the sketch. Compile-time
flash and partition settings must match the board if flashing only the app.
Use `capture.py` with Python 3 and `pyserial` after flashing.

```sh
python3 examples/cardputer-adv-check/capture.py --out cardputer-result.json
```

The capture starts with the device flat and the screen facing up. Hold **Fn**, tap **A**, release
**Fn**, then tap **G0**. When prompted, rest it on the bottom long edge (+Y up)
and the left short edge (+X up), using the keyboard as the reference for bottom
and left. The report records the three labeled IMU readings.
Check the corner colors and listen for the brief tone. The script records
what the firmware saw and asks for the two visual and audio observations.
It detects a single connected ESP32-S3 USB Serial/JTAG device automatically.
Pass `--port` to select a specific USB serial port.

Use `--probe` to collect the static checks without key presses, motion, or
sound. The `d` command also requests an RGB565 panel-memory read of 24 pixels.
The check passed on a physical K132-Adv and in the emulator. Add
`--require-readback` to make readback mismatches fail the capture.

The fixture listens on hardware USB and UART0 at 115200. `?` repeats the
snapshot, `i` samples the IMU, `d` reads the color strip, and `t` plays the
tone. `ADV key row=2 col=2 down=1` represents a physical A press. The
coordinate report includes releases and modifier keys.
