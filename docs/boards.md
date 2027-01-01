# Boards

A board is anything implementing `esp_soc::BoardModel` (re-exported as `esp32s3::board::BoardModel`;
the C6's boards live in `esp32c6::board`, the C5's in `esp32c5::board`):

```rust
pub trait BoardModel {
    fn name(&self) -> &'static str;
    fn gpio_changes(&mut self, changes: &[(u8, bool)]) {}      // output edges, in order
    fn gpio_output_at(&mut self, cycle: VirtualCycle, changes: &[(u8, bool)], enabled: u64, output: u64) {}
    fn uses_spi_pins(&self) -> bool                          // opt in to route decoding
    fn spi_transfer_pins(&mut self, host: u8, pins: SpiPins, tx: &[u8], rx_len: usize) -> Vec<u8>
    fn rmt_frame(&mut self, pin: u8, bits: &[bool]) {}       // a decoded RMT transmission
    fn spi_transfer(&mut self, host: u8, tx: &[u8], rx_len: usize) -> Vec<u8>
    fn uses_uart_pins(&self) -> bool                         // opt in to UART routes and polling
    fn uart_tx(&mut self, cycle: VirtualCycle, route: UartRoute, byte: u8) {}
    fn uart_rx(&mut self, cycle: VirtualCycle) -> Vec<UartInput>
    fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn I2cDevice>)> // (bus, address, device)
    fn display(&self) -> Option<(u32, u32, Vec<u16>, u64)>    // for the UI/PNG: w, h, RGB565, change counter
    fn leds(&self) -> Option<(&[[u8; 3]], u64)>               // LED ring/strip colours, change counter
    fn touch(&mut self, x: u16, y: u16, down: bool) {}
    fn touch_at(&mut self, _cycle: VirtualCycle, x: u16, y: u16, down: bool) {
        self.touch(x, y, down);                                // default for untimed boards
    }
    fn uses_gpio_edges(&self) -> bool                         // false for boards without timed GPIO input
    fn next_deadline(&self) -> Option<VirtualCycle>           // next autonomous board transition
    fn advance_to(&mut self, cycle: VirtualCycle)                    // advance through due transitions
    fn take_edges(&mut self) -> Vec<BoardEdge>                // timestamped GPIO input edges
    fn input_levels(&self) -> Vec<(u8, bool)>                  // current board-driven input levels
    fn named_pin(&self, name: &str) -> Option<u8>           // `btn1`, `sw`... for scripts and the UI
    fn encoder(&self) -> Option<(u8, u8)>                    // rotary encoder CLK/DT, for `knob`
    fn report(&self) -> String                               // end-of-run statistics
    fn set_camera_picture(&mut self, p: Picture) {}
    fn camera_frame(&mut self) -> Option<(u32, u32, Arc<Vec<u8>>)>   // YUYV at sensor size
    fn camera_preview(&self, w: u32, h: u32) -> Option<Vec<u8>>       // RGB for the UI
    fn guest_reset(&mut self, cycle: VirtualCycle, cause: u32) {}    // the guest left a chip reset
    fn power_input(&mut self, cycle: VirtualCycle, input: PowerInput) -> bool // battery, USB power, power key; false without them
}
```

`gpio_output_at` includes output-enable changes and emulated bus cycles. Its default calls
`gpio_changes` for level changes. `uses_spi_pins` enables `spi_transfer_pins`, whose `SpiPins`
contains physical SCLK/MOSI/CS masks and a MISO pin. `I2cDevice::pins` optionally binds
a device to (SDA, SCL); fixed devices keep their controller-only behavior.
`esp_soc::pins::ChipPins` decodes GPIO matrix and IO_MUX routes.

After assigning or replacing `bus.board`, call `bus.attach_board_devices()` to
attach devices and refresh cached board capabilities. The board persists across a chip reset;
every chip's reboot path calls `guest_reset` with the reset cause before attaching it again, and
not at power-on. `uses_gpio_edges` defaults
to true; `NoBoard` returns false so C3 skips its deadline and edge callbacks.

The SoC model produces the events; the board interprets them. `make_board(name)` maps the
`--board` argument to an implementation.

## `cardputer-adv` — M5Stack Cardputer ADV (K132-Adv)

This preset uses the ESP32-S3 with 8 MiB of flash and no PSRAM. It models the
ST7789V2 LCD on GPIO 33–37, including RGB666 panel-memory readback over
the half-duplex SPI link. The TCA8418 keypad uses I²C address 0x34 and an
active-low interrupt on GPIO 11. Host keys enter the matrix as debounced
transitions. G0 is available as a runtime button. The ES8311 responds at
address 0x18 and returns one byte per addressed read. The S3 I²S engine
provides PCM output through the web UI and `--wav`.
A BMI270 is attached at I²C address 0x69. Its raw axes follow the mounting shown
in M5Stack's [orientation diagram](https://docs.m5stack.com/en/core/Cardputer-Adv):
X right, Y towards the top, and Z out of the case. It rests face up by default.
Use `--imu-motion 1` for the deterministic tilt, flip, and shake script. The
modeled audio path ends at digital PCM. SPI microSD, microphone input,
infrared output and battery behavior are outside the board model. The page
shows the LCD regardless of the GPIO 38 backlight level. The onboard RGB
LED (GPIO 21 data, GPIO 38 power enable) and peripherals on the Grove and
EXT headers are outside the board model.

Use `--board cardputer-adv --boot rom --rom ROM --flash-image MERGED_BIN --web 8766`.
The page shows the 240×135 LCD and 56 keys. Enable audio in the browser to
hear the emulated I²S output. For test scripts, `keypad A down` presses A
and `keypad A up` releases it. The commands take case-insensitive physical key
labels, including `Fn`, `Aa` (Shift), `Enter`, `Space`, and punctuation as printed
on the keys. Use `press g0` for the separate G0 button.
The page demo `orrery` is a synthesizer played from these keys.
See the [hardware-check sketch](../examples/cardputer-adv-check/) for a pinned
build and scripts that compare the same firmware on the emulator and a device.
Host input supplies debounced switch transitions. The TCA8418 model queues the
transitions in its 10-event FIFO and drives the active-low interrupt. It models
register auto-increment and the optional interrupt pulse. The physical ADV
returned `0xc4` from register 0 and zero from the pull-up-disable registers.

## `atech14` (default) — Atech 14-port board, Pocket Synth

| Device | Pins | Model |
| --- | --- | --- |
| ST7735 160×80 TFT | bit-banged SPI: SCLK 2, MOSI 1, DC 40, CS 41 | `DcsPanel::st7735()` (esp-soc `devices`) behind a `SpiBitBang`: decodes commands (CASET/RASET/RAMWR/MADCTL/INVON…), keeps GRAM; `tft_frame_160x80` renders the visible frame |
| WS2812 12-LED ring | GPIO 8 via RMT | `Ws2812Chain` decodes the RMT symbol stream; the Knob V1.1 interleaves its chain (indices 0–5 at the six original positions, 6–11 in between, counted counter-clockwise from 12 o'clock — `rotary_encoder.h`), which `KNOB_RING_PHYSICAL` undoes, so `leds()` is in physical order |
| Light Grid V1.1 3×3, ×2 | port 7 GPIO 6, port 11 GPIO 43, via RMT | one `Ws2812Chain` per grid, with its own physical map; the RMT channel is matched to a pin through the GPIO matrix, since the Arduino driver takes a fresh channel per refresh. Each chain is column-serpentine — down the left column, up the middle, down the right — and `GRID_PHYSICAL_PORT7` / `GRID_PHYSICAL_PORT11` place each chain LED on its glass cell, so `led_grids()` is in glass order with the motherboard upright. The two maps differ: a slot's side decides how a module mounts, and the right-column slot holds it 90° clockwise to the top one. Measured one LED at a time on the board with the `grid-selftest` firmware |
| Rotary encoder | CLK 5, DT 4, SW 9 | quadrature sequences generated by scripts/UI |
| Buttons 1/2 | GPIO 17 / 16, active low | |
| MAX98357A amp | I2S0: BCLK 12, LRCLK 13, DIN 10 | audio captured from I2S0/GDMA |

Firmware and its board build: [atech-firmware](https://github.com/joakimeriksson/atech-firmware). The images this repo runs,
and the scripted scenario, are in `web/wasm/fw/public/`.
`tools/update-atech-demo.sh` rebuilds those images from a checkout of the firmware repo,
re-pins the commit in the manifests and regenerates the goldens they move.

## `waveshare-cam` — Waveshare ESP32-S3-CAM-OV5640

| Device | Bus | Model |
| --- | --- | --- |
| CH32V003 IO expander | I2C0 @ 0x24 (SCL 7, SDA 8) | direction/output/input/PWM registers |
| OV5640 | SCCB on I2C0 @ 0x3C; DVP on LCD_CAM (D0–D7 45/47/48/46/42/40/39/21, PCLK 41, VSYNC 17, HREF 18, XCLK 38) | 16-bit register map, chip ID, output size/format read back from the registers the driver writes |
| ES8311 codec / ES7210 ADC | I2C0 @ 0x18 / 0x40; I2S1 (MCLK 10, BCLK 11, LRCLK 12, DOUT 14) | 8-bit register devices; speaker audio captured from I2S1 |
| Camera source | — | `--cam-image file.bmp|ppm` or the browser (picture upload / webcam); frames delivered at `--cam-fps` (10) |

Needs `--flash-mb 16 --psram-mb 8`. Example: `examples/waveshare-cam/run-autopling.sh`.

## `waveshare-lcd4b` — Waveshare ESP32-S3-Touch-LCD-4B

| Device | Bus | Model |
| --- | --- | --- |
| TCA9554 IO expander @0x20 | I2C0 (SDA 47, SCL 48) | 4 registers; decodes the 9-bit SPI the firmware bit-bangs on EXIO0–2 into the ST7701S init stream |
| ST7701S 480×480 panel | LCD_CAM RGB (16-bit: D0–D15, DE 17, VSYNC 3, HSYNC 46, PCLK 9) | frames assembled from the GDMA out-channel at the programmed pixel clock (bounce buffers or direct framebuffer), `LCD_VSYNC` per frame |
| GT911 touch @0x14 | I2C0 | product ID/config/status/points; UI pointer events become touch points (latched until the driver reads them) |
| ES8311 / ES7210 | I2C0 @0x18 / 0x40; I2S0 (MCLK 5, BCLK 16) | codec registers; audio captured from I2S0 |
| Backlight LEDC on GPIO 4 | LEDC | unmodelled, harmless |

Needs `--flash-mb 16 --psram-mb 8`; `examples/waveshare-lcd4b/run-energy-panel.sh` runs the esp32-screen panel.

## `waveshare-amoled18-v2`, Waveshare ESP32-S3-Touch-AMOLED-1.8 V2

| Device | Bus | Model |
| --- | --- | --- |
| CO5300 368x448 panel | SPI2 QSPI: SIO0 4, SIO1 5, SIO2 6, SIO3 7, SCLK 11, CS 12 | command/address windows and RGB565 frame memory; CPU and GDMA data phases use the same board transaction path |
| Panel tear signal | GPIO 13 input | approximate compatibility signal with its intended transition timestamps; no timing claim is adopted |
| CST820 touch at 0x15 | I2C0: SCL 14, SDA 15; active-low interrupt on GPIO 21 | identity and point reports; browser pointer input is latched until firmware reads it |
| TCA9554 at 0x20 | I2C0 | disconnected register-RAM initialization stub; output, power, and reset effects are outside this model |
| AXP2101 at 0x34, PCF85063A at 0x51 | I2C0 | initialization-compatible register stubs, not behavioral models |
| QMI8658 at 0x6B | I2C0 | motion mode 0 (default): the initialization-compatible register stub; mode 1 (`--imu-motion 1`, or the page's motion selector): accelerometer and gyro samples of the shared 30 s tilt, flip and shake script, on guest time |

This model applies only to V2, which carries CO5300 and CST820. The V1 SH8601 and FT3168
combination is not selected by this board name. It needs `--flash-mb 16 --psram-mb 8`.
Board input edges retain their intended timestamps. The current fast scheduler applies them to
the SoC at its next existing bus tick.

### Reusing the CO5300 panel

`esp_soc::devices::co5300::Co5300::new(width, height, column_offset)` takes the
RAM window from the board. Waveshare passes 368, 448 and 16. The StopWatch
firmware's `main/panel.hpp` and `main/panel.cpp` on
[`device`](https://github.com/aliceisjustplaying/stopwatch/tree/device/main)
use 468, 466 and 6: CASET 6..473, RASET 0..465. The framebuffer stride is 468,
not the round glass's 466-pixel diameter. RAMWR starts at the window origin;
RAMWRC and split pixel transfers continue the same row-major RGB565 stream.

A command header is `02|32 00 command 00`: the instruction, then a 24-bit address
with the command in its middle byte. Parameters and pixels follow in the header's
transfer (Arduino_GFX) or in later transfers without one (esp_lcd, and the
2048-byte transfers Arduino_GFX continues a pixel run with). The model is not told
where a chip-select starts, so that shape is all that separates a header from what
follows it. A pixel transfer that begins with exactly those four bytes is still read
as a header: `0x0200` then `0x0100`, two dark greens, is a software reset.

The model retains STE (`0x44`, two-byte big-endian row), TE on (`0x35`) and TE off
(`0x34`). A board can opt into `with_scan(Co5300Scan { lines, period, pulse_width,
pin })` and delegate its `advance_to`, `next_deadline`, `take_edges` and
`input_levels` hooks to the panel (`tear_input` supplies the pin and level).
The board must advance the panel to the current virtual cycle before delivering
SPI commands. No new board trait or scheduler path is needed.

**This scan is synthetic, not measured StopWatch timing.** Its phase is anchored
at virtual cycle zero, including while TE is disabled. Row `r` is crossed at
`frame_start + floor(r * period / lines)`. Programming STE selects the next
strictly future crossing, without restarting the scan or generating an immediate
edge at the command. A row outside `0..lines` has no crossing. Each rising edge
is followed by a falling edge `pulse_width` cycles later. Changing STE during a
high pulse preserves that falling deadline; crossings while already high do not
extend the pulse. TE off immediately drives a high signal low and cancels future
edges. Reset clears RAM and command state, disables TE and retains the board's
geometry, scan parameters and absolute phase.

The model keeps sleep (`0x10`/`0x11`), display on/off (`0x28`/`0x29`) and the
brightness value (`0x51`, 0 to 255), from commands on the user page (`0xFE` with a
high nibble of 0). After a reset (`0x01`, the reset pin, a board's power gate) the
panel is asleep, the display is off and brightness is 0, as CO5300 Datasheet V0.01
(Chipone, 24 Jul 2023) gives them: SLPIN §7.5.11, DISPOFF §7.5.19, WRDISBV §7.5.38 and
the page register `0xFE` §7.5.61. While the display is off or the panel asleep,
`display()` is black, and so are `--tft-png` and the page: DISPOFF inserts a blank
page and Sleep In stops panel scanning. Frame memory keeps the last picture written
and takes writes in any state; `--gram-png` (on `waveshare-amoled175`) shows it.
Brightness is reported, not drawn: `display()` and `--tft-png` are not dimmed. The
page captions the state and dims what it shows by the `0x51` value. It gets the black
picture after `0x28`, `0x10` or a reset with nothing drawn, and frame memory again
after `0x29` and `0x11`: its change counter counts the turns between them as well as
the drawing, as for the other shared panels. `0x53` is not modeled, so a firmware that
never writes `0x51` shows black on the page, at the reset value 0. `mosaico`,
`waveshare-amoled175` and a `custom` board's `co5300` print the state;
`waveshare-amoled18-v2` and `stopwatch` keep it and do not print it. Not modeled:
brightness control enable and dimming (`0x53`), high brightness mode (`0x63`, `0x66`),
sunlight enhancement (`0x58`), inversion, all pixels off/on, idle and partial modes,
deep standby (`0x4F`: the panel reads as asleep and keeps taking commands, where the
chip needs a reset pulse), every read, the 120 ms settling times, analog rails,
porches and progressive scanout. Window, memory-write and tear commands are decoded on
any page. The header limit above holds here too: a pixel transfer that begins
`02 00 28 00` turns the display off.

The directed tests choose 500 lines, a 15,000-cycle period and a 120-cycle pulse.
Treating a test cycle as one microsecond, alternating STE 0 and 320 gives gaps of
9,600 and 5,400 microseconds. The firmware's 16-sample `measure_scan` calculation
recovers 30,000 ns per line and 500 scan lines. A board using a 240 MHz virtual
clock would multiply those microsecond values by 240; these are functional model
parameters, not a hardware calibration or evidence of tear-free rendering.

Waveshare does not opt into this scan. Its existing GPIO13 oscillator remains
unchanged, including its optional measured 16,773 us period / 578 us high variant;
STE and TE commands do not change that legacy waveform.

## `waveshare-amoled175` — Waveshare ESP32-S3-Touch-AMOLED-1.75

Selected with `--board waveshare-amoled175` (alias `amoled175`). It needs `--flash-mb 16 --psram-mb 8`.
The wiring is Waveshare's `examples/arduino/libraries/Mylibrary/pin_config.h`
([waveshareteam/ESP32-S3-Touch-AMOLED-1.75](https://github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75)
at `54816190`).

| Device | Bus | Model |
| --- | --- | --- |
| CO5300 466×466 round panel | SPI2 QSPI: SIO0-SIO3 4/5/6/7, SCLK 38, CS 12; reset GPIO 39, active low | `Co5300::new(466, 466, 6)`: CASET 6..471, RASET 0..465, RGB565 frame memory; reset low clears it. The pins are not decoded: every SPI2 transfer goes to the panel |
| CST9217 touch at 0x5A | I2C0: SCL 14, SDA 15; interrupt GPIO 11, active low; reset GPIO 40, active low | `Cst92xx` (`0x9217`): identity words and the report at `0xD000` (SensorLib's `TouchDrvCST92xx` and `esp_lcd_touch_cst9220`); two contacts, each with its number. On the first report after the last contact lifts, one release record is sent with event 0 (`count = 1`), then `count = 0` |
| QMI8658 at 0x6B | I2C0 | Soft reset and the CTRL9 command handshake (every command is done at once and does nothing else). Mode 0 (default) provides initialization registers. Mode 1 (`--imu-motion 1` or `imu_motion: 1` in a web manifest) adds accelerometer and gyro samples from the shared 30 s handling script |
| PCF85063A at 0x51 | I2C0 | `Pcf85063`: seconds to years in BCD with the oscillator-stop flag, 12- or 24-hour, counted in emulated time; Control_1 with STOP and the software reset, Control_2, Offset and RAM_byte. It powers on at 2000-01-01 00:00:00 with the flag set, the firmware sets it, and it keeps its time through a chip reset. The alarm and timer registers keep what is written |
| TCA9554 at 0x20 | I2C0; its INT pin goes to no GPIO | register RAM with two inputs driven by the board: EXIO4 (`SYS_OUT`) is high while the PWR key is held, EXIO5 (`AXP_IRQ`) is low while the AXP2101 has an enabled interrupt pending. The other pins read high as inputs, and no output does anything |
| AXP2101 at 0x34 | I2C0; PWRON on the PWR key, IRQ on EXIO5 | `Axp2101`: chip ID, status, battery, VBUS and system voltage, die temperature, battery percentage, interrupt enable and write-one-to-clear status, soft power off as a report; every other register is storage. See [Power](#power-on-the-amoled-175) |
| ES8311 at 0x18, ES7210 at 0x40 | I2C0 | initialization-compatible register stubs with their chip IDs, not behavioral models |
| BOOT button | GPIO 0, active low | released-high input; script name `boot`; a button on the page |
| PWR key | AXP2101 PWRON, and EXIO4 through T1 | host input: `power key <0\|1>` in a script; a button on the page |
| microSD socket | SDMMC with one data line: CLK 2, CMD 1, D0 3 | `--sd` or `--sd-rw`: a card behind the S3's SD/MMC host ([peripherals.md](peripherals.md)). The pins are not checked: the card answers on the slot whose clock the firmware routes to a pin |

The display, `--tft-png` (466×466) and `--gram-png` (932×932, the same memory at 2×) show the
panel's own RAM orientation, as Arduino_GFX draws it at rotation 0. For a device that mounts the
panel turned, `--display-rotate 90` turns `--tft-png`, the points a script touches and the page's
view a quarter clockwise ([cli.md](cli.md#outputs)). The page's `?rotate=90` turns the page alone.

The touch sensor is half a turn from the panel. Waveshare's LVGL sketches undo that with
`setMaxCoordinates(466, 466)` and `setMirrorXY(true, true)` (`06_LVGL_Widgets.ino`), and its ESP-IDF
BSP with `mirror_x = 1, mirror_y = 1`. A touch at panel (x, y), from a script's `touch x y 1` or a
click on the page (either one mapped back to the panel first where the view is turned), is reported
as raw (465 − x, 465 − y). (SensorLib's mirror computes 466 − raw, so those sketches see the touch
one pixel right and down of where it was made.)

Limits:
- Two contacts: a script's `touch x y 1 1` is the second (the fourth field is the contact, 0 when
  absent), and on the page a second finger, or Alt held on a mouse press, which adds the contact
  opposite the pointer through the panel centre. While any contact is down, a report holds only
  the contacts that are down, the lower number first, each with its own number: when contact 0
  lifts, contact 1 is alone in the first record and is still contact 1. When the last contact
  lifts, one release record with event 0 (`count = 1`) is sent, then `count = 0`. That partial-lift
  and release layout was not compared with a board: Hynitron's reference driver (`cst92xx_report`
  in `hyn_cst92xx.c`) turns every record into down (event 6) or up, which suggests real hardware
  may keep a lifted contact's record with an up event (causing SensorLib's `getPoint` to return 0
  points for that report instead of reporting the surviving contact alone). Gestures and the
  cover-screen bit are not modelled.
- TP_INT is low while a contact is down. It falls once per press, and again (high for one CPU
  cycle) whenever the report changes: a second contact, a move, one of two lifting. The real
  controller pulses the line for each report it makes, so a held, still contact that it would
  keep reporting gives an edge-driven firmware one report here.
- The lift of the last contact is a report of its own: TP_INT goes high for a cycle and low again
  for 1 ms. A contact that lifts before the firmware read its press is kept, so its press and then
  its lift are both still to be read: 1 ms after the lift's report TP_INT falls again (high for a
  cycle), and every 1 ms after that until the lift has been read, also when no firmware ever reads
  the controller.
- Mode commands other than `0xD11E` (probe) and `0xD105` / `0xD109` (sleep / wake) are accepted
  and ignored. The check code's lower half, the project ID (`0x6854`), the firmware version and
  its checksum are synthetic; the boot loader at 0x1A is absent.
- The PCF85063A counts emulated time, never the host's clock, so a run reads the same time every
  time. Every run starts as a board without a battery does: 2000-01-01 00:00:00 with the
  oscillator-stop flag set, until the firmware sets the clock. `--rtc-epoch S` starts it as a board that kept its battery
  does: set to S (Unix seconds, UTC, 2000 through 2099) with the flag clear, the first increment
  a second in. The alarm, the
  countdown timer, the minute and half minute interrupts, INT, CLKOUT, the offset correction and
  the external clock test mode are not modelled: their registers keep what is written, and AF
  and TF stay 0. A written time that is not BCD or not a date is refused, and a written weekday
  of 7 is 0, where the data sheet leaves the result open; the PCF8523 does the same. After 2099 the calendar starts over at 2000. Waveshare's
  `03_LVGL_PCF85063_simpleTime` (SensorLib's `SensorPCF85063`) sets the clock and reads it once a
  second ([the example](../examples/waveshare-amoled175/README.md#clock)).
- Sleep, display on/off and the brightness value are on the report's second line
  (`[amoled175] display_on=true sleeping=false brightness=128`), as
  [the shared panel](#reusing-the-co5300-panel) keeps them. `display()` and `--tft-png` are black
  while the display is off or the panel asleep, and are not dimmed (the page is); `--gram-png`
  shows frame memory whatever the state. The tear signal and the display rail are not modelled.
  Audio is behind the stubs above; the limits of the power model are in
  [Power](#power-on-the-amoled-175).
- The microSD card is `--sd`'s, as on every S3 board: commands and data take no bus time, and
  a card reached over SPI (CS on GPIO 41) is not modelled. Waveshare's `07_LVGL_SD_Test`
  (`SD_MMC` with one data line on these pins) mounts a card image and lists its root directory
  ([the example](../examples/waveshare-amoled175/README.md#microsd)).
- The `-G` variant's LC76G GNSS module (I2C 0x50/0x54, reset on EXIO7) is not modelled.
- Nothing here was compared with a board. The directed tests are `esp32s3 --test waveshare_amoled175`.

`examples/waveshare-amoled175/` runs five unmodified Waveshare sketches on it.

### Power on the AMOLED 1.75

The AXP2101 is the shared `Axp2101` model (`esp-soc/src/devices/axp2101.rs`), written from X-Powers'
"AXP2101 Datasheet V1.0" and from what XPowersLib 0.2.6 reads and writes (`XPowersAXP2101.tpp`, as
bundled in Waveshare's repository). The wiring is Waveshare's
`ESP32-S3-Touch-AMOLED-1.75-schematic.pdf` and the `HARDWARE_REFERENCE.md` of its repository: the
PWR key pulls the chip's PWRON pin low and, inverted by T1, drives `SYS_OUT` on EXIO4, high while
the key is held; the chip's IRQ pin is EXIO5; neither is on a GPIO, and the expander's own INT pin
is not connected to the SoC, so firmware polls one of the two chips over I2C. Waveshare's AXP2101
examples poll the interrupt status registers. Its `05_LVGL_AXP2101_ADC_Data` runs unmodified and
writes what it reads from the chip on the panel
([the example](../examples/waveshare-amoled175/README.md#power)).

The battery, USB power and the PWR key are host inputs:

| Script | Page | Effect |
| --- | --- | --- |
| `power battery <mV> <percent>` | the battery fields | a battery at that voltage (0 to 8191 mV) and charge (0 to 100 %) |
| `power battery none` | the battery checkbox | no battery |
| `power usb <0\|1>` | the USB power checkbox | USB power out or in |
| `power key <0\|1>` | the PWR button | the PWR key released or held |

The board starts with a battery of 3900 mV at 60 %, no USB power, the key released. A press of 150 ms
is `1.0 power key 1` and `1.15 power key 0`. The page's fields show what that tab last sent, not
what the chip holds.

What the chip answers:
- REG 03 reads `0x4A` (XPowersLib's chip ID; the datasheet does not list the register).
- REG 00 has VBUS good (bit 5) and battery present (bit 3). REG 01 has the battery current direction
  (bits 6:5), system on (bit 4, always set) and the charger state (bits 2:0).
- REG 68 bit 0 enables battery detection (set at reset). With it clear the chip "considers that
  battery is always present" (datasheet 6.7.3.5): REG 00 bit 3 reads 1 with or without a battery.
- REG 34/35, 38/39 and 3A/3B are the battery, VBUS and system voltage in millivolts, REG 3C/3D the
  die temperature, each 0 until its channel is enabled in REG 30 (reset `0x03`: battery and TS).
  REG A4 is the battery percentage.
- REG 40 to 42 enable interrupts (reset `0xFF`, `0xFC`, `0x5F`), REG 48 to 4A hold their status. An
  event sets its status bit only while it is enabled, and only writing 1 to a status bit clears it.
  The events are the key's short press, long press, falling and rising edge (REG 49 bits 3 to 0),
  VBUS in and out (bits 7, 6), battery in and out (bits 5, 4), and charge start and done (REG 4A
  bits 3, 4); each of the last three pairs clears its opposite.
- REG 10 bit 0 (soft power off) is reported on the report's third line as
  `[amoled175] power_off_requested=true`. It does not halt the CPU or switch anything off.
- Every other register keeps what is written and starts at its default in the datasheet's
  section 6.13.2 (the table in `Axp2101State::new`): REG 16 reads `0x04`, an input limit of
  1500 mA, and REG 64 `0x03`, a charge voltage of 4.2 V, as XPowersLib's `getVbusCurrentLimit()`
  and `getChargeTargetVoltage()` read them. REG 34 and REG 36 keep their bits 7:6 above the
  readings (REG 36 resets to `0x80`). The chip keeps its state across a chip reset.

Synthetic values and rules, none of them measured:
- The default battery: 3900 mV, 60 %.
- VBUS reads 5000 mV while USB power is in. The system voltage reads 5000 mV with USB power and the
  battery voltage without it.
- The die temperature reads 7214, which XPowersLib converts to 25.0 °C.
- An ADC channel that is not enabled reads 0, its register's reset value. Whether the chip keeps
  its last conversion there is not in the datasheet. XPowersLib turns a die temperature of 0 into
  385.7 °C.
- With battery detection off, a battery put in or taken out raises no interrupt, and switching
  detection raises none either. The voltage, the percentage and the charger stay those of the
  host's battery: with none they read 0 and not charging.
- With USB power, a battery and the charger enabled (REG 18 bit 1) the battery charges at constant
  current below 100 % and is done at 100 %; without USB power it discharges. The voltage and the
  percentage are the host's: nothing charges or drains them over time.
- A key held for IRQLEVEL (REG 27 bits 5:4: 1, 1.5, 2 or 2.5 s, 1.5 s at reset) is a long press at
  that moment, and one released earlier is a short press at its release. The datasheet names the
  events and the setting, not how the chip tells them apart.
- A field whose default the datasheet gives as EFUSE resets to 0: the rail enables and voltages
  (REG 80 and 90 onwards), the charge current (REG 62), JEITA enable (REG 58), the power-off
  voltage (REG 24) and bits of REG 22, 25, 27, 50 and 69. On the chip they are set by its EFUSE
  and are not in the datasheet. REG 12's table there repeats REG 13's; its default (`0x03`) is
  taken as printed.

Limits:
- No rail switches anything: a firmware that turns off the display rail still has a display.
  Power off by holding the key (OFFLEVEL), the restart of REG 10 bit 1, the watchdog, sleep and
  wake-up are not modelled, and no interrupt status is set at power-up.
- The fuel gauge (the percentage is the host's whatever REG 18 and REG 30 hold), its warning
  levels, pre-charge and constant voltage, the BATFET and input limit bits, the TS pin (its
  reading is 0) and the power-on and power-off reasons (REG 20/21 read 0) are not modelled.
  The interrupts not named above never fire. Apart from the bits named above, the limits,
  thresholds and timers in REG 12 to 1A and REG 50 to 6A are values a firmware reads back:
  nothing follows them.
- EXIO3 (`RTC_INT`), EXIO6 (`QMI_INT1`) and EXIO7 read high; outputs on the expander do nothing.

## `stopwatch` — M5Stack StopWatch (ESP32-S3)

Selected with `--board stopwatch` (alias `m5stack-stopwatch`). The native CLI
defaults to 16 MB flash and 8 MB PSRAM for this board; `--flash-mb` and
`--psram-mb` override them. `BoardModel` has no memory-size defaults.
The browser Configure selector includes `stopwatch`; memory sizes remain
explicit browser configuration values.

| Device | Bus | Model |
| --- | --- | --- |
| CO5300 | SPI2 QSPI | 468×466 RGB565 RAM, column offset 6; CASET 6..473, RASET 0..465; split RAMWR/RAMWRC transfers |
| TE | GPIO38 | STE-aware synthetic scan: 500 lines, 15,000 µs period, 120 µs high pulse; 3,600,000 / 28,800 cycles at 240 MHz |
| M5PM1 at `0x6e` | I2C0, SDA47/SCL48 | ID `0x2050`, retained power configuration, battery input and latched shutdown request |
| M5IOE1 at `0x4f` | I2C0 | OLED rail, OLED reset and touch reset through shared state; synthetic UID `0x0000` |
| CST820 at `0x15` | I2C0 | Identity and latched touch coordinates, clamped to 467/465; reset clears pending touch |
| Buttons A / B | GPIO2 / GPIO1, active low | Released-high initial inputs; script names `a` / `b` or `btn_a` / `btn_b`; browser buttons |

Power/reset wiring follows M5Stack's public hardware documentation and
power-management guide, linked in [the M5 device sources](m5-i2c.md#stopwatch-address-and-wiring-sources):
M5IOE1 IO8 enables the OLED rail, IO5 releases OLED reset and IO4 releases touch
reset. The board accepts SPI2 panel writes only while the rail and OLED reset
are high and the PMIC shutdown latch is clear. Every M5 write updates the wiring,
including reset pulses between board callbacks. Reset assertion, rail loss or
PMIC shutdown clears panel RAM and command state, drives TE low and cancels
future TE edges. Restoring power does not reenable TE without a panel command.
The display change counter remains monotonic across resets.

PMIC `SYS_CMD=0xa1` blanks the panel and is reported as
`power_off_requested=true`; it does not halt the CPU. Battery input defaults to
3900 mV, not charging. These values and the expander UID are synthetic.
Touch input is ignored while touch reset is asserted or after shutdown.

The directed `esp32s3 --test stopwatch` tests cover factory selection, bus-0
attachments, firmware register initialization, reset/rail/shutdown gating,
framebuffer stride, CST820 reports and GPIO38 interrupt routing. The scan
parameters are not hardware measurements. Physical scanout, touch IRQs,
its BMI270 (a model exists, used by `mosaico`) and the RX8130 are not attached. These tests do not establish firmware boot,
relay connectivity or tear-free rendering. Native `--web` keeps native
networking; browser-only WASM has no NAT for external relay connections.

The original PR's native boot report used private StopWatch firmware revision
`9e0d4dc`. Its `relay_connected` log and rendered status face were a manual
observation, not a checked-in test or a public firmware fixture. That run cannot
be reproduced from this repository alone; no public build or private relay
configuration is included. CI covers the directed board and UI tests above,
not that firmware's boot or relay connection.

## `mosaico` — Espressif ESP-Mosaico v1.2 (ESP32-S31)

Wiring from esp-mosaico-bsp (`esp_mosaico.h`, revision `841f6245`); details in `esp32s31/src/board.rs` and [esp32s31.md](esp32s31.md).

| Device | Bus | Model |
| --- | --- | --- |
| CO5300 480×480 AMOLED | GP-SPI2 in QSPI mode (CLK 42, CS 50, D0-D3 36/51/35/9), RST 44, supply GPIO 60 low, TE 43 | `Co5300`; TE: 60 Hz with a 1 ms pulse |
| CST9220 touch | I2C0 (SDA 56, SCL 3) at 0x5A, INT 6 | `Cst92xx` (`0x9220`): touch reports, INT low while touched and for 1 ms after the lift (the release report). A tap that lifts before its press was read is kept: the pulse repeats until the release has been read |
| BMI270 IMU | I2C0 at 0x69 | `--imu-motion` drives it |
| two BMM150 | I2C0 at 0x11, 0x12 | the Bosch register map, trims and compensation; an Earth-like field (20, 0, -40) µT at rest, turned with the board by `--imu-motion 1` (the sensor's axes taken as the screen's) |
| BQ27220 fuel gauge | I2C0 at 0x55 | synthetic battery |
| ES8311 codec | I2C0 at 0x19, I2S0 full duplex, amplifier GPIO 45 | a register file; I2S0 output is the run's audio (`--wav`) |
| W25N01GV SPI NAND | GP-SPI3 | `spi_nand.rs`, command level |
| AI button / Boot key | GPIO 7 / 61, active low (`BSP_BUTTON_AI_GPIO`, `BSP_BUTTON_BOOT_GPIO`) | `press ai` (also `power`, `btn1`), `press boot` (`btn2`); two buttons on the web page |
| Vibration motor | GPIO 8, on high (`BSP_MOTOR_GPIO`), LEDC PWM by default or a plain output | on or off (PWM with a duty above zero is on; the strength is not modelled); a pull-down is assumed, so an undriven pin is off. The board report counts starts and time on; the web page's indicator lights while it runs |
| PWR_SW | GPIO 57, open drain, low asks for power off (`BSP_POWER_SWITCH_GPIO`) | reported (`PWR_SW asserted`), not acted on |

There is no power key on a GPIO: the BSP, esp-brookesia's `esp_mosaico_v1_2` board files and
esp-mosaico-claw read only the AI button and the Boot key. GPIO 24/25 are the NAND's HOLD and
WP and GPIO 35 is LCD D2. The factory firmware's board manager calls GPIO 7 `button_power`.

LEDC is not a peripheral model: its registers are plain storage, and a pad the GPIO matrix
routes to an LEDC channel (signals 126-133, 230-237) reads that channel's output enable, duty
and idle level from them.

Tests: `mosaico_board_s31` boots `examples/mosaico-board` (keys, the motor through LEDC and
GPIO, both BMM150 through espressif/bmm150 1.1.0, with and without `--imu-motion 1`);
`wifi_station_s31_mosaico` boots `examples/c6-wifi-station` built for the S31, which joins the
virtual access point (WPA2) and takes its DHCP lease; `wifi_softap_s31_mosaico` boots
`examples/wifi-softap` built for the S31, which `--wifi-sta`'s virtual station joins (WPA2, a
lease from the guest). The images are built with ESP-IDF v6.1 by `tools/fetch-s31-firmware.sh`
and committed in `esp32s31/firmware`.

Firmware with a display: `examples/mosaico-demo`, Espressif's esp-mosaico-bsp (`841f6245`, its
ESP-IDF requirement patched from 6.2 to 6.1, no code change) with LVGL 9.5: a compass needle from
the BMM150, a rolling ball from the BMI270, touch, the AI button (colour and a motor pulse) and the
Boot key (a sensor page). The BSP runs on the model with its own settings, including its 3.3 V
soft start, an LEDC fade waited for with its end interrupt. Built and pinned by `tools/fetch-s31-firmware.sh` into
`web/wasm/fw/public/s31-mosaico-demo*` (licences in `s31-mosaico-demo-NOTICE.txt`), pinned by
the golden `mosaico_demo_s31`, and the browser demo `s31-mosaico` (`?wasm&fw=s31-mosaico`, board
`mosaico` in the page's form, the round panel, the two buttons and the motor indicator). Not run
on a physical board.

## `waveshare-c6-lcd147` — Waveshare ESP32-C6-LCD-1.47 (ESP32-C6)

| Device | Bus | Model |
| --- | --- | --- |
| ST7789 172×320 panel | SPI2 (MOSI 6, SCLK 7, CS 14, D/C 15, RST 21) through GDMA | `DcsPanel::st7789()`: 240×320 GRAM, window/RAMWR/MADCTL/COLMOD/inversion/sleep/on; the glass shows RAM columns 34..206 in the mirrored scan direction, BGR swapped back |
| WS2812 | GPIO 8 via RMT | a one-LED `Ws2812Chain` |
| BOOT button | GPIO 9, active low | `press boot 150` |
| Backlight | LEDC on GPIO 22 | unmodelled, harmless |
| TF card | SPI2 (MISO 5, CS 4) | not modelled |
| 802.15.4 radio | the C6's MAC (`esp32c6::periph::Ieee802154`) | energy detect answered with synthetic per-channel levels |

The energy-scan firmware and the run recipe: `examples/waveshare-c6-lcd147/`, [esp32c6.md](esp32c6.md).

## `waveshare-p4-lcd35` — Waveshare ESP32-P4-WIFI6-Touch-LCD-3.5 (ESP32-P4 rev ≥ 3)

The wiring is Waveshare's BSP `waveshare/esp32_p4_wifi6_touch_lcd_3_5` 2.0.2
(`include/bsp/esp32_p4_wifi6_touch_lcd_3_5.h`); the BSP and LVGL 9 run on the model unmodified.

| Device | Bus | Model |
| --- | --- | --- |
| ST7796 320×480 panel | GPSPI2 (MOSI 20, CLK 21, CS 23, D/C 26, RST 27) through the AXI-GDMA | `DcsPanel::new(320, 480)`; the glass shows the RAM with its columns reversed (the BSP sets MADCTL.MX) and R/B exchanged unless MADCTL.BGR is set; pixels high byte first; INVON, which the BSP sets for the IPS glass, not applied |
| FT5x06-family touch | I2C1 (SCL 8, SDA 7) at 0x38, INT on GPIO 50, RST 29 | `Ft5x06`: TD_STATUS and five point records; INT pulses low every 12 ms while touched (the driver's ID_G_PERIODACTIVE) and once on release; a touch shorter than two report periods (24 ms) is held that long, so the driver, woken by INT, reads it |
| ES8311 codec | I2C1 at 0x18 (registers), I2S1 through the AHB-GDMA (DOUT 9, LRCK 10, DIN 11, SCLK 12, MCLK 13) | a register file; the audio is I2S1's first slot (`--wav`, the page's audio); its volume register is not applied |
| Speaker amplifier | enable on GPIO 53 | the level, reported |
| Backlight | LEDC on GPIO 28 | `Ledc` (P4 layout); the panel is drawn whatever the duty |
| ESP32-C6 | SDIO slot 1 (ESP-Hosted) | `--coproc` ([esp32p4.md](esp32p4.md), "The co-processor"); without it ESP-Hosted's probe fails |
| TF card | SDMMC slot 0 | `--sd` |

Firmware for it: the Scintilla synth (`p4-scintilla-lcd35*`, fetched by `tools/fetch-p4-firmware.sh`;
source joakimeriksson/esp32 at commit `3a477c7`, directory `scintilla-p4-lcd35`, GPL-3.0, licences in
`web/wasm/fw/public/p4-scintilla-NOTICE.txt`), pinned by the golden `scintilla_p4_lcd35`, and the
page demo `p4-lcd35-synth`. It wants PSRAM: `--psram-mb 32`, as the board has (the CLI's default
is none; the page's manifest sets 32).
## `xiao-esp32c6` — Seeed Studio XIAO ESP32-C6 (ESP32-C6)

| Device | Bus | Model |
| --- | --- | --- |
| User LED | GPIO 15, low active (the anode goes to 3V3 through a resistor, the cathode to the pin) | lit while the pin is driven low; the state follows the drive masks, not the edges, so a released pin is dark. Shown in the UI as a one-LED strip |
| BOOT button | GPIO 9, active low, pulled up on the board | `press boot 150`; the page's BOOT button drives it low |
| RF switch | GPIO 3 (power, low active) and GPIO 14 (port: low = the onboard ceramic antenna, high = the external U.FL) | tracked and reported; nothing is behind it |

The board is an ESP32-C6FH4: 4 MB of flash and no PSRAM, which is the C6's default
(`--flash-mb 4`; the C6 has no PSRAM at all, so `--psram-mb` is refused). The pin map is the
Seeed one: D0–D10 and A0–A2 on GPIO 0, 1, 2, 21, 22, 23, 16, 17, 19, 20, 18, the back pads
MTMS/MTDI/MTCK/MTDO on GPIO 4, 5, 6, 7, and `EN` as the chip's reset rather than a GPIO. Only
the LED, the button and the RF switch are wired to anything, so only they are modelled.

The blink firmware and the run recipe: `examples/xiao-esp32c6/`, [esp32c6.md](esp32c6.md). The
firmware is also a browser demo (`?wasm&fw=c6-xiao`).

## `waveshare-c5-mini` — Waveshare ESP32-C5-MINI-KIT (ESP32-C5)

Pins from the board's schematic (`schematic/ESP32-C5-MINI-KIT.pdf` in
github.com/waveshareteam/ESP32-C5-MINI-KIT at 9eb18f42, one page; net and part names as drawn there):

| Device | Bus | Model |
| --- | --- | --- |
| LED1, a WS2812B-1010 (RGB block) | DI on net GPIO27 (U1 pin 35, IO27; R10 10K to 3V3) | `Ws2812Chain` of one, fed by the RMT frame the GPIO matrix routes to GPIO27 (RMT_SIG_OUT0 64 + channel). Shown in the UI as a one-LED strip |
| Key1 BOOT (BOOT block) | net GPIO28 (U1 pin 4, IO28) to GND, C12 100nF; the C5's SPI-boot strap (GPIO_STRAPPING bit 4) | released reads high; `press boot 150` (also `key1`) drives it low |
| Key2 RESET | CHIP_PU | not modelled |
| USB-C | USB_N/USB_P on the chip's USB-Serial/JTAG | the console (`--console usb`) |

The module is an ESP32-C5-MINI-1 with an ESP32-C5HF4 (4 MB of in-package flash, no PSRAM), the C5's
defaults. BAT_ADC (GPIO6, R13 200K / R14 100K from VBAT), the charger and the header pins (U4) are not
modelled. Waveshare's `examples/ESP-IDF/02_RGB` blinks LED1 through the led_strip RMT driver:
`examples/waveshare-c5-mini/` has the build recipe and `run.sh`, [esp32c5.md](esp32c5.md) the chip.

## `ttgo-tdisplay` — LilyGO TTGO T-Display (classic ESP32)

| Device | Bus | Model |
| --- | --- | --- |
| ST7789V 135×240 panel | VSPI/SPI3 through the GPIO matrix (SCLK 18, MOSI 19, no MISO), CS 5, D/C 16, RST 23 | `DcsPanel::st7789()`: 240×320 GRAM; bytes of transactions routed to GPIO 18/19 while CS is low; the glass shows RAM columns 52..186 and rows 40..279 as a portrait frame, red/blue exchanged unless MADCTL BGR |
| Backlight | GPIO 4, active high | level tracked, in the report |
| Buttons | GPIO 35 (right, input only) and GPIO 0 (left, BOOT), active low | `press right 150`, `press boot 150` |
| Battery divider | GPIO 34 (ADC1 channel 6), enable on GPIO 14 | the classic ADC's script inputs; the enable level is in the report |
| I2C header | SDA 21 / SCL 22 | nothing attached |

Selected with `--chip esp32 --board ttgo-tdisplay` (alias `tdisplay`); [esp32.md](esp32.md#the-board---board-ttgo-tdisplay).

## `cyd` — ESP32-2432S028 "Cheap Yellow Display" (classic ESP32)

| Device | Bus | Model |
| --- | --- | --- |
| ILI9341 240×320 panel | SPI (SCLK 14, MOSI 13, MISO 12), CS 15, D/C 2, no RST | `DcsPanel::new(240, 320)`: bytes of transactions while CS 15 is low, from either SPI host; shown as the firmware addresses it: 320×240 landscape (the RAM transposed) with MADCTL.MV set (TFT_eSPI rotations 1 and 3), 240×320 portrait (the RAM as it is) with MV clear (rotations 0 and 2); red/blue exchanged unless MADCTL BGR; readback returns 0xff |
| XPT2046 touch | its own SPI (CLK 25, MOSI 32, MISO 39), CS 33, T_IRQ GPIO 36 | answers the pressure and X/Y reads of the PaulStoffregen library while CS 33 is low; `touch x y 1` / the page's pointer (landscape pixels) press it and pull GPIO 36 low; raw values are an approximate linear map (200..3900) of the spot on the glass, the same in either rotation, not a calibrated curve |
| Backlight | GPIO 21, active high | level tracked, in the report; LEDC duty via `--pwm 21`; the picture is not dimmed |
| LDR, SD card, RGB LED, speaker | GPIO 34, SPI, GPIO 4/16/17, GPIO 26 | not modelled |

Selected with `--chip esp32 --board cyd` (alias `esp32-2432s028`); [esp32.md](esp32.md#the-board---board-cyd).
Only the original single-USB ESP32-2432S028 (ILI9341) is modelled: some boards sold as "CYD", such as
the two-USB (micro-USB and USB-C) variant, have an ST7789 or need inverted colours, and show wrong colours here.

## `ulanzi-tc001` — Ulanzi TC001 pixel clock (classic ESP32)

| Device | Bus | Model |
| --- | --- | --- |
| 256 WS2812, 32×8 | GPIO 32 via RMT | one `Ws2812Chain` with `MATRIX_PHYSICAL`: the chain runs in rows from the top left, every second row right to left (AWTRIX layout 0), so `leds()` and the 32×8 `display()` are in reading order |
| Buttons | GPIO 26 (left), 27 (select), 14 (right), active low | `press left 150`, `press select 150`, `press right 150` |
| Light sensor, battery divider | GPIO 35, GPIO 34 (ADC1) | not modelled |
| Buzzer | GPIO 15 | not modelled |
| I2C | SDA 21 / SCL 22 | temperature/humidity sensor and RTC not modelled |
| AWTRIX `RESET_PIN` | GPIO 13 (held low for 5 s, AWTRIX erases its settings) | not modelled, reads high |

Selected with `--chip esp32 --board ulanzi-tc001` (alias `tc001`). Pins from the AWTRIX 3 firmware
(Blueforcer/awtrix3 at `a69571703a88`, `src/DisplayManager.cpp`, `src/PeripheryManager.cpp`; the
pin block moves between versions). A 256-LED frame is 6144 RMT symbols sent
through the refilled 64-word block; the classic RMT hands transmissions up to 4096 pixels to the
board. Stock AWTRIX 3 runs on it: [examples/ulanzi-tc001](../examples/ulanzi-tc001/README.md).
The web page offers it too: pick `ulanzi-tc001` in the firmware panel; the matrix is drawn 16× and the
three buttons are under it.

## `ai-thinker-cam` — AI-Thinker ESP32-CAM (classic ESP32)

Select `--chip esp32 --board ai-thinker-cam` (alias `esp32cam`). The OV2640 is
on SCCB at 0x30 (SDA 26, SCL 27; either I2C controller), with PWDN 32, XCLK 0,
no reset wire, D0–D7 5/18/19/21/36/39/34/35, PCLK 22, HREF 23 and VSYNC 25. The
guest must configure the physical routes and a live PWM clock.
`--cam-image image.bmp|ppm` supplies a still image; absent input is black. Raw
RGB565/YUV422 captures use I2S0 RX DMA with a fixed approximate 10 FPS cadence.
`--cam-image photo.jpg` supplies baseline JPEG for `PIXFORMAT_JPEG`, delivered
byte for byte when its size equals the configured frame size; frame buffers may
be in DRAM or, with `--psram-mb 4`, PSRAM.
JPEG encoding, adjustable FPS and silicon/PCLK timing are unsupported.
See [the fixture and scope](esp32.md#the-camera---board-ai-thinker-cam).

## `waveshare-ros-driver` — Waveshare ROS Driver for Robots, UGV Rover (classic ESP32)

| Device | Bus | Model |
| --- | --- | --- |
| Two TB6612FNG H-bridges, four gear motors | PWMA 25, AIN1 21, AIN2 17 (left); PWMB 26, BIN1 22, BIN2 23 (right); LEDC PWM | duty and direction from the PWM clock and the IN pins; each side's front and rear motors share the control lines (schematic), so one wheel per side; a first-order speed model, 1.3 m/s at full duty (product page), stalled below 23/255 duty (the firmware's THRESHOLD_PWM), 50 ms time constant (an assumption) |
| Front motors' Hall encoders | A: 35, 34; B: 27, 16 | quadrature edges on guest time, 660 counts per turn in halfQuad (ugv_config.h), 80 mm wheels; counted by the firmware's PCNT |
| ICM-20948 IMU, AK09916 magnetometer | I2C0 (SDA 32, SCL 33) at 0x68 | `Icm20948` (esp-soc `devices`): banks, DMP memory and FIFO packets, the auxiliary I2C master; reports the pose a host sets through `RosDriver::imu` (level and at rest by default); no sensor fusion |
| SSD1306 128×32 OLED | I2C0 at 0x3C | `Ssd1306`: commands and GDDRAM; `display()` shows the glass |
| INA219 battery monitor | I2C0 at 0x42, 0.01 Ω shunt | `Ina219`: bus 11.8 V, 0.25 A, settable through `RosDriver::battery` |
| Two ST3215 bus servos (pan-tilt: pan ID 2, tilt ID 1) | servo line S_TXD 19 / S_RXD 18 (UART1 at 1 Mbaud, ugv_config.h) | `St3215Bus` (esp-soc `devices`): Feetech's STS protocol (PING, READ, WRITE, REG_WRITE/ACTION, SYNC_READ, SYNC_WRITE), the memory table SCServo's `SMS_STS` uses, answers paced at the line rate after the return delay; the shaft runs to the goal at the goal speed and acceleration (0..4095 = 360°, 3072 step/s top speed); no load or stall. The firmware drives it with `moduleType` 2 (`{"T":900,"main":2,"module":2}`) and reports `pan`/`tilt` in T:1001 |

Selected with `--chip esp32 --board waveshare-ros-driver` (aliases `ros-driver`, `ugv-rover`);
`,sim=HOST:PORT` links the wheels, IMU and battery to a physics simulation, and tells it the gimbal's pan and tilt
(a provisional protocol, lines stamped with emulated time; implies `--realtime`);
the same board drives the RaspRover and UGV Beast (other wheel constants, not modelled here). Not to be
confused with Waveshare's General Driver for Robots (WAVE ROVER, UGV01), a different board;
[esp32.md](esp32.md#the-board---board-waveshare-ros-driver).

## `wroom32` — Espressif ESP32-WROOM-32 (classic ESP32)

Select `--chip esp32 --board wroom32` (alias `esp32-wroom-32`). Models the bare
Espressif ESP32-WROOM-32 castellated module (ESP32-D0WDQ6, 4 MB SPI flash default,
no PSRAM): nothing is attached to the external GPIOs (`uses_gpio_edges() == false`,
console only). `esp32dev` (ESP32-DevKitC) carries the same module; `wroom32` names
the module preset in the UI and refuses any non-zero `--psram-mb` on the CLI (WASM
logs a notice and starts with 0 MiB).

## `custom` — bare S3 (or C6) with the parts you wire on it

Not a board of its own: `--board custom --device SPEC` (repeatable) starts from the SoC with no
preset peripherals and attaches exactly the devices named. Every spec is `BUS:ADDR:MODEL` for I2C
(bus 0 or 1, address 0x08 to 0x77, decimal or `0x` hex), `PIN:LEDS:ws2812`,
`SCLK:MOSI:CS:DC:st7735`, `st7789`, `ili9341`, `ili9486`, `ili9488`, `gc9d01`, `gc9a01`, `ssd1351` or `ssd1351-128x96`, `SCLK:MOSI:CS:RS:nt7534`, or
`HOST:WIDTH:HEIGHT:XOFF:co5300` for a QSPI panel, `SCLK:CS:SO:max6675` for a read-only part on three
GPIOs, or `PIN:ds18b20` or `PIN:CELSIUS:ds18b20` for a thermometer on a 1-Wire pin. The C6 takes
`ds18b20` only; the other models have not been tried on its buses.

Models, and where they answer:

| Model | Bus | Notes |
| --- | --- | --- |
| `tmp102` | I2C 0x48–0x4B | temperature, thresholds and configuration |
| `max30205` | I2C 0x40–0x5F | temperature, thresholds and configuration |
| `adxl345` | I2C 0x53 or 0x1d | accelerometer; follows `--imu-motion` |
| `ina226` | I2C 0x40 to 0x4f | current and power monitor |
| `amg8833` | I2C 0x68 or 0x69 | 8 × 8 thermal array |
| `max30100` | I2C 0x57 | pulse oximeter and heart-rate sensor |
| `bmp180` | I2C 0x77 | pressure and temperature |
| `ms5611`, `ms5837` | I2C 0x77/0x76 (MS5611), 0x76 (MS5837) | pressure and temperature |
| `bmp280` | I2C 0x76 or 0x77 | pressure and temperature, integer compensation path |
| `bmp388`, `bmp390` | I2C 0x76 or 0x77 | pressure and temperature, floating-point compensation |
| `bmi160` | I2C 0x68 or 0x69 | IMU; follows `--imu-motion` |
| `bma400` | I2C 0x14 or 0x15 | 12-bit accelerometer; follows `--imu-motion` |
| `bmi270` | I2C 0x68 or 0x69 | IMU; follows `--imu-motion` |
| `bmm150` | I2C 0x10 to 0x13 | magnetometer; follows `--imu-motion` |
| `qmc5883l`, `qmc5883p` | I2C 0x0d, 0x2c | magnetometers; follow `--imu-motion` |
| `lis2mdl` | I2C 0x1e | magnetometer; follows `--imu-motion` |
| `lsm303dlhc-accel`, `lsm303dlhc-mag` | I2C 0x19, 0x1E | two dies of the LSM303DLHC; specify each separately; follow `--imu-motion` |
| `aht10` | I2C 0x38 or 0x39 | temperature and humidity; E1 initialises, six-byte frame without a CRC; 0x39 is a breakout's ADR pin pulled high (the manual gives only 0x38) |
| `aht20` | I2C 0x38 | temperature and humidity, CRC-checked frame |
| `aht21` | I2C 0x38 | the AHT20's protocol and frame |
| `cardkb2` | I2C 0x5F | keyboard FIFO; host input wiring is not yet exposed by the CLI |
| `tcs34725` | I2C 0x29 | RGBC counts, integration time and gain |
| `serlcd` | I2C 0x72 by default; guest can change address | OpenLCD 16×2 text and RGB backlight; rows and RGB in the CLI report and accessible through `ConfigurableBoard::serlcd` |
| `pn532` | I2C 0x24 | NFC reader with a default MIFARE Classic tag, UID DE AD BE EF; the simulator accepts any configured address, although hardware uses 0x24 (UM0701-02 Rev. 02 §6.2.4) |
| `rda5807m` | I2C 0x10 and 0x11 | FM tuner; deterministic stations at 88.0, 94.7 and 101.1 MHz |
| `si5351` | I2C 0x60 on the parts sold on breakouts; any configured address | clock generator, the 10-pin Si5351A on a 25 MHz crystal: PLL, Multisynth and R dividers, output enable and the PLL lock bits. The report prints the frequency on CLK0 to CLK2. No clock edges reach a GPIO; phase offsets, spread spectrum, CLK3 to CLK7 and the fanout enables (register 187) are stored and have no effect, so the report shows a frequency even where a real part has none because the firmware left its crystal or Multisynth fanout off; the registers start at 0 (AN619), not from a programmed NVM |
| `drv2605l` | I2C 0x5A by default; any configured address in the simulator (hardware uses fixed 0x5A, TI SLOS854D §8.5.3.1) | haptic driver register interface and timed GO |
| `pcf8523` | I2C 0x68 | RTC; starts at 2000-01-01 with oscillator-stop flag set, advances in emulated time; firmware can set the clock |
| `vl6180x` | I2C 0x29 by default; any configured address, and the guest can move it through I2C_SLAVE__DEVICE_ADDRESS (0x212) | single-shot proximity and ambient light |
| `max30102` | I2C 0x57 | red/IR optical FIFO, sample rate and LED amplitude; SparkFun's default three-LED setup assumes a MAX30105, so select two LEDs for MAX30102 |
| `pcf8574`, `pcf8574a` | I2C 0x20–0x27, 0x38–0x3f respectively | quasi-bidirectional GPIO, defaults high |
| `mcp23008`, `mcp23017` | I2C 0x20–0x27 | 8/16 GPIO, BANK and SEQOP register modes; interrupt outputs not modelled |
| `htu21d`, `sht21`, `si7021` | I2C 0x40 | temperature and humidity, CRC-checked frame |
| `lsm6ds3` | I2C 0x6A or 0x6B | IMU with a die temperature; follows `--imu-motion` |
| `mpu6500`, `mpu6886`, `mpu9250` | I2C 0x68 or 0x69 | Accelerometer, gyro and die temperature; follows `--imu-motion`. MPU-6886 resets asleep with PWR_MGMT_1 = 0x41 and CONFIG = 0x80 (DS-000193 rev 1.1 §7). MPU-9250 also attaches an AK8963 at 0x0c, reachable with INT_PIN_CFG.BYPASS_EN; its auxiliary master and FIFO are not modelled. Bypass-based compass access works with SparkFun, hideakitai and asukiaaa; bolderflight and InvenSense DMP use the unmodelled auxiliary master. FIFO-based calibration in the SparkFun and hideakitai MPU-9250 libraries fails: the count stays zero, causing integer division by zero or NaN biases. |
| `lis3dh`, `lis2dw12` | I2C 0x18 or 0x19 | Three-axis accelerometers; follow `--imu-motion` |
| `ft5x06` | I2C 0x38 to 0x3E | touch panel points |
| `sh1106` | I2C 0x3C or 0x3D | 128×64 monochrome OLED; the glass shows GDDRAM columns 2..129 |
| `st7920` | `SCLK:MOSI:CS:st7920`, three output pins | 128×64 graphic LCD in serial mode (below); GDRAM only, no text |
| `ssd1677` | `SCLK:MOSI:CS:DC:RST:BUSY:ssd1677`, five output pins and the BUSY input | 800×480 black/white e-paper, the 4.26" GDEQ0426T82 glass (below) |
| `ws2812` | any output pin | addressable strip on an RMT channel |
| `st7735` / `ili9341` | three output pins + D/C | 160×80 / 240×320 panel; the `ili9341` glass shows the RAM's columns reversed, as the 2.4"/2.8" modules are wired, so Adafruit_ILI9341's and TFT_eSPI's rotation 0 (MADCTL 0x48, MX \| BGR) is upright |
| `st7789`, `st7789-240x240`, `st7789-170x320`, `st7789-135x240` | three output pins + D/C | the glass of that size in front of the 240×320 RAM: it starts at column 35 on the 170×320, at column 52 and row 40 on the 135×240, and at 0, 0 on the others, with MADCTL 0 (Adafruit_ST7789 1.11.0's `init()` and `setRotation(2)`). The glass shows the RAM as written: INVON/INVOFF and the backlight and reset pins are not modelled |
| `ili9486` / `ili9488` | three output pins + D/C | 320×480 panel; SPI uses three-byte RGB666 even if COLMOD 0x55 is requested (ILI9486_SPEC_V001 §7.7.2; ILI9488_IDT_V100_20121128 §4.7.2.2); SPI-to-16-bit front ends are not modelled |
| `gc9d01` / `gc9a01` | three output pins + D/C | round 160×160 / 240×240 panel (GC9D01N DataSheet V1.1; GC9A01 Datasheet V1.0); 16-bit colour only, not COLMOD 66h; on the GC9A01 B6h picks the direction of the columns, with MADCTL; the frame is the whole square RAM, reset and backlight pins are not modelled |
| `gc9b72` | three output pins + D/C | 360×360 round panel on the same DCS commands (GC9B71 DataSheet V1.1 §5.2; no GC9B72 datasheet is public); the page shows the square RAM, corners included |
| `ili9225` | three output pins + RS | 176×220 panel (the 2.2" module TFT_22_ILI9225 drives): RS low bytes pick the register, RS high bytes are 16-bit words, R22h's are RGB565 pixels placed by the entry mode and window (ILI9225B_DS_V05 §7.3.3, §8.2); the page shows the GRAM as addressed, R01h's SS/GS and R03h's BGR are not applied, and nothing is read back |
| `ssd1351` / `ssd1351-128x96` | three output pins + D/C | 128×128 / 128×96 colour OLED (SSD1351 Rev 1.5). The page shows the glass, not the RAM: re-map, start line, offset, MUX ratio, display mode and sleep are applied, so Adafruit_SSD1351's rotation 0 is upright. Contrast and the grey scale table are taken without effect, and horizontal scroll is not modelled |
| `nt7534` | three output pins + RS | 128×64 monochrome LCD; the glass shows GDDRAM columns 1..128 |
| `ili9341` / `ili9486` / `ili9488` on 8080 | eleven output pins: `WR:RS:CS:D0:…:D7` | the same panels on an 8-bit 8080 bus; COLMOD picks two or three bytes per pixel, and the glass shows the RAM's columns reversed, so TFT_eSPI's rotation 0 is upright |
| `co5300` | GP-SPI host | QSPI panel with its geometry; the report prints sleep, display on/off and brightness |
| `max6675` | SCLK and CS outputs, SO input | K-thermocouple converter, 25 °C until set through `ConfigurableBoard::max6675(cs)` (`set_temperature`, `set_open` for D2); software SPI only (below) |
| `ds18b20` | one GPIO, 1-Wire | thermometer at a fixed -55 to 125 °C, 25 °C by default; one on each pin, externally powered (below) |

Two rules the CLI enforces, because the board has one slot for each: no two devices may share a
(bus, address), and no second panel of a kind (a second `st7735`, `st7789`, `ili9341`, `ili9486`, `ili9488`, `ili9225`, `gc9b72`, `ssd1351`, `nt7534`, `sh1106`,
`co5300`, `st7920` or `ssd1677`) — a duplicate used to replace the first silently. The exception is a pair of eyes: two
`gc9d01`/`gc9a01` may share SCLK, MOSI and D/C, each on its own CS.

**Off or asleep is black.** A panel in the TFT slot (the DCS ones and `ili9225`) shows black until
the firmware takes it out of sleep and turns the display on (SLPOUT and DISPON; on the `ili9225`,
R10h STB = DSTB = 0 and R07h with D = 11 and GON = 1), and again after DISPOFF, SLPIN or R10h
standby. The RAM is kept, so the picture comes back when both are undone. The `ssd1677` e-paper is
the exception: its glass keeps the last picture in deep sleep, after reset and without power.

**Software or hardware SPI, on the same wires.** `st7735`, `st7789`, `ili9341`, `ili9486`, `ili9488`, `ili9225`, `gc9b72`, `gc9d01`, `gc9a01`, `ssd1351`, `nt7534` and `ssd1677` take their
SCLK/MOSI/CS wires toggled by software, or a GP-SPI host routed onto them through the GPIO matrix or
IO_MUX (Adafruit's two-pin hardware-SPI constructors, for one): a transaction
reaches the panel when the host's clock and data land on its SCLK and MOSI and its CS is asserted,
whether the controller drives CS or the sketch does with a GPIO. D/C (RS) is always a GPIO; the bus
delivers its edges before each transaction. Nothing is read back on MISO.
`examples/custom-ili9341-spi` draws on an `ili9341` over SPI2, `examples/custom-ili9225-spi` on an `ili9225`, `examples/custom-gc9b72-spi` on a `gc9b72` and `examples/custom-ssd1351-spi` on an `ssd1351` either way. A strip still needs an RMT channel and
a `co5300` a GP-SPI host in quad mode.

**8080 parallel shields.** `WR:RS:CS:D0:D1:D2:D3:D4:D5:D6:D7:ili9341` (or `ili9486`, `ili9488`)
wires the panel on an 8-bit 8080 bus of eleven distinct GPIOs, each data line on its own pin since
a shield's rarely are contiguous. The panel latches D0–D7 on each WR rising edge while CS is low,
with RS as D/C, from the GPIO output and enable words after each register write; a pin counts as
high only while it is an enabled output. That is what TFT_eSPI's `TFT_PARALLEL_8_BIT` does on the
S3, writing the GPIO set and clear registers. Reads (RD) are not modelled. `esp_lcd`'s i80 driver
goes through LCD_CAM's i80 mode, which is not modelled, so it does not reach this panel. As on the
SPI `ili9341`, the glass shows the RAM's columns reversed, so TFT_eSPI's rotation 0 (MADCTL 0x48,
MX | BGR) is upright on all three. `--buslog` records the bus's GPIO edges but not the decoded bytes.

**Read-only parts on GPIOs.** A `max6675` answers a sketch that toggles SCLK and CS with
`digitalWrite` and reads SO with `digitalRead` (Adafruit's MAX6675-library does): CS falling puts D15
on SO, each SCLK falling edge after a rising one the next bit, MSB first, and CS rising lets SO float
again (19-2235 Rev 1, Figures 1b and 2). The bits arrive through the board's GPIO input edges, so a
read right after a write sees them with no time passing. Clocks while CS is high, and other pins, do
nothing; several may share SCLK and SO with a CS each. A GP-SPI host reading it is not decoded yet.

**1-Wire.** A `ds18b20` follows the line on its pin and answers resets, writes and reads at the
datasheet's times (19-7487 Rev 6): presence, Search, Match, Skip and Read ROM, Convert T, and the
scratchpad with its CRC, resolution and EEPROM. The line has its pull-up; the master pulls it low from
the GPIO latch (Arduino's OneWire) or, on the C6, from an RMT transmitter, and may listen with an RMT
receiver on the same pin. Convert T takes the datasheet's longest time, 750 ms at 12 bits (one real
sensor took 607 ms). Read slots tell when it is done; as on that sensor, they say so only from 50 us
after the command on, and read 1 before. The temperature of a run is the one in the SPEC. Several slaves
on one line, parasite power and alarms are not modelled, and the S3's RMT does not reach the line.

`--imu-motion 1` works on a bare board: the board stores the guest clock, and the sensor model
samples the shared script at `cycle / CPU_HZ`, so a run is deterministic and a driver polling at any
rate sees the same motion. `--buslog FILE` records the GPIO edges, the GP-SPI transactions and the
decoded bytes of each CS pulse; without it nothing is recorded and no `[buslog]` line is printed.

**ST7920 in serial mode.** `SCLK:MOSI:CS:st7920` wires the module's E (SCLK), R/W (SID) and RS (CS)
pins, PSB low. It has no D/C line and its CS is active high, so a GP-SPI host's own select never
reaches it: the board follows the CS GPIO itself, and takes the bits when it is high, toggled by
software (U8g2's `_SW_SPI` constructors) or clocked by a GP-SPI host routed onto SCLK and MOSI (its
`_HW_SPI` ones). Each transfer opens with 0xF8 (instruction) or 0xFA (data), then every byte as two,
high nibble first (Sitronix ST7920 V4.0, "Serial interface", p. 26). Modelled: the basic and extended
instruction sets (Function Set's RE, Extended Function Set's G, taken only while RE is already set,
Display Control, Entry Mode, standby) and Set Graphic RAM Address, vertical then horizontal, with
16-bit GDRAM writes (pp. 16-24). The glass shows GDRAM rows 0..31, words 0..7 on its upper half and
8..15 on its lower half (Table 7, p. 15), while the display and graphics are both on. DDRAM, CGRAM and
the character ROMs are not modelled, so text-mode writes show nothing; scroll and line reverse are
ignored. `examples/custom-st7920-spi` draws with U8g2 either way.

**SSD1677 e-paper.** `SCLK:MOSI:CS:DC:RST:BUSY:ssd1677` wires the 4.26" GDEQ0426T82 glass (Waveshare's
4.26inch e-Paper HAT). RAM writes do not show until a refresh (0x22, 0x20) finishes and BUSY falls: 4 s
for a full refresh at the sensed temperature, 1.567 s for the fast one, 0.5 s for a partial one. Modelled
from the SSD1677 datasheet Rev 1.0: both 960×680 RAM planes, X and Y windows, counters and data entry
modes, 0x21 on the black/white plane, SWRESET, and deep sleep, which holds BUSY high until RST pulses
low. Rev 1.0 says RAM cannot be retained in deep sleep; the model keeps it anyway, and accepts
GxEPD2's 0x01 as sleep alongside the datasheet's 0x03. A sketch relying on RAM after waking may work
only in the model. The page shows the glass, so GxEPD2's rotation 0 is upright. Not modelled: 4 grey levels and loaded
waveforms, red pigment, dithering, pattern fill, reads and the flashing of a refresh.
`examples/custom-ssd1677-spi` draws with GxEPD2.

## `none` — bare module

No devices; console only. For stock ESP-IDF projects (`examples/hello_world`).

## Adding a board

The worked example is in [adding.md](adding.md#a-board-a-device-with-things-wired-to-the-chip):
`impl BoardModel` (GPIO edges, RMT frames, SPI transactions, LCD frames in; display, LEDs, camera preview,
named pins, encoder, report out), I2C devices as `I2cDevice`, one arm in `make_board`, a run script
under `examples/<board>/` and a row in this file. The page switches its layout on the `board`
message (`web/run.html`).
