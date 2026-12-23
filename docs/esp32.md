# Classic ESP32

The `esp32` crate models the dual-core LX6 classic ESP32 and loads the ECO3 mask ROM. It boots the real
rev-3 mask ROM through the second-stage bootloader into an unchanged application.
It reports silicon revision v3.0, the ECO3 that ROM belongs to: eFuse CHIP_VER_REV1 and REV2,
and bit 31 of SYSCON_DATE, so an image built with `CONFIG_ESP32_REV_MIN_3` boots.
The shared Xtensa core enables DFP context registers only for this target.
Double-precision arithmetic is not modeled.

## Clock model

Bus time uses a 240 MHz reference. SOC_CLK_SEL and CPUPERIOD_SEL select
40 MHz XTAL or 80/160/240 MHz PLL CPU clocks; the half-reference-tick
remainder survives clock switches. APB uses 40 MHz on XTAL and 80 MHz on PLL,
with a sixth-tick accumulator that preserves phase across source changes.
RC_FAST retains APB:CPU 1:1 (IDF v5.5.4
`components/esp_hw_support/port/esp32/rtc_clk.c:391-404`), but its frequency
and unsupported APLL selections are approximated as 40 MHz rather than
modeling oscillator calibration. Classic UART receive is event-driven and
has no periodic tick callback.

A UART interrupt that a write to UART_INT_ENA newly enables reaches the core a
few instructions later (`bus::ENA_HOLD`); INT_ST shows it at once, and a write
that only masks takes effect at once. In UART download mode the mask ROM's
`uart_buff_switch` enables a UART's interrupt one instruction before it stores
which UART `uart_rx_intr_handler` serves. Taken in between, the interrupt ran
the handler for the other UART, which discards what it reads, and about half
of esptool's connection attempts got no SYNC answer. The delay must stay short
as well: some 30 instructions after the write the ROM's `RcvMsg` polls the
receive ring, and what the handler copies in after that is dropped when the
ROM switches to the other UART. So the hold is counted in re-derivations of
the interrupt lines, not in device ticks as the S3, C3, C6 and P4 count
`EnaLatency`: ticks come only at the end of a scheduling round, up to a
quantum (64 cycles) later. While the hold lasts, the interpreter re-derives
the lines after every instruction and the native JIT at the next load, store
or block end; a round boundary inside the hold uses up re-derivations without
an instruction.

On silicon (two ESP32-D0WDQ6 v1.0 boards) the interrupt arrives 8 or 9
instructions after the INT_ENA store at 40 and 80 MHz, where APB runs at the
CPU clock, and 12 to 15 at 160 and 240 MHz
([evidence](evidence/classic-uart-int-ena-latency/README.md)). On the same
probe the model gives 8 or 9 in most runs at every clock. Where a round
boundary falls inside the hold it gives fewer: down to 6 with `Machine::run`,
down to 2 with `Machine::run_until_cycle`, which bounds rounds by
`next_deadline`. The ROM's download loop runs at 40 MHz and needs one. The
count is shared by the UARTs and by the cores: a busy core 1 re-derives the
lines too, so a store that ends core 0's quantum can find its hold used up by
core 1 and get no delay, as before; the download ROM holds core 1 in reset.

```sh
cargo build --release -p esp32sim
./target/release/esp32sim --chip esp32 --board esp32dev --boot rom \
  --rom web/wasm/fw/esp32_rev300_rom.elf \
  --bootloader web/wasm/fw/public/classic-hello-bootloader.bin \
  --ptable web/wasm/fw/public/classic-hello-ptable.bin \
  --app web/wasm/fw/public/classic-hello_world.bin --max-seconds 3 --no-dump
```

`hello_world_classic` compares the ROM banner, bootloader and application output
and interrupt totals/per-source counts against committed goldens. The ROM comes from Espressif's
ROM ELF package: ESP-IDF's copy is found by itself, otherwise set `ESP32SIM_ROM_DIR` to its absolute directory.
The three firmware binaries were built from the existing CC0 hello_world source
with ESP-IDF 5.5.4, the pioarduino 55.03.38-1 platform and the esp32dev board.
See the [reproducible build recipe](../examples/hello_world-classic/README.md).

The core includes DRAM, IRAM, RTC RAM, flash MMUs, DPORT interrupt routing and
secondary-core control, eFuse, SPI flash, three UARTs, GPIO/IO_MUX, RTC control,
timer groups including LACT, and the legacy FRC1/FRC2 timers (`0x3ff4_7000`,
ESP-IDF v3.3–v6.1 `soc/frc_timer_reg.h`, interrupt sources 56/57) used by
ESP-IDF v3.x `esp_timer` builds such as factory ESP-AT. Unmapped PIF data reads in
`0x5000_2000..0x6000_0000` (inside the 512 MiB `0x4000_0000..0x6000_0000` DTLB region that
`cpu_configure_region_protection` leaves open for `RTC_SLOW`: IDF v3.3 `soc/cpu.h:74-83`,
v5.5.4 `cpu_region_protect.c:10-22`) return `0` rather than raising `LoadProhibited`
(conservative open-bus model; `--log-periph` and `--debug mmio` log the first read per boot
and the end-of-run count). `none` and `esp32dev`
select the bare module; `wroom32` (alias `esp32-wroom-32`) selects the bare
Espressif ESP32-WROOM-32 module (ESP32-D0WDQ6, 4 MB flash; the CLI rejects non-zero
`--psram-mb`, and WASM logs a notice and starts with 0 MiB).
The default board option also selects the bare module for this chip.
`ttgo-tdisplay` (alias `tdisplay`) is the LilyGO TTGO T-Display, see below.
`ulanzi-tc001` (alias `tc001`) is the Ulanzi TC001 pixel clock, a 32×8 WS2812 matrix on RMT
([boards.md](boards.md#ulanzi-tc001--ulanzi-tc001-pixel-clock-classic-esp32)).
`m5stack-basic` (alias `m5stack-core`) is the M5Stack Basic
([boards.md](boards.md#m5stack-basic--m5stack-basic-classic-esp32)).
`cyd` (alias `esp32-2432s028`) and `ai-thinker-cam` (alias `esp32cam`) are described below.
`waveshare-ros-driver` (aliases `ros-driver`, `ugv-rover`) is the Waveshare UGV Rover's ROS Driver
for Robots, see below; `waveshare-ros-driver,sim=HOST:PORT` links it to a physics simulation.
WASM accepts the `esp32` and `wroom32` board identifiers. Boot applications through ROM.

T0/T1 and LACT use 64-bit counters and the shared timer stepping logic.
LACT sleep-time RTC stepping and timer-group watchdog execution are not modeled. Peripheral extensions are separate changes in the stack.

Classic peripheral extensions include I2C0/1, sixteen LEDC channels, the eight PCNT units, MCPWM0/1,
SPI2/3 with controller-local DMA, and eight RMT channels. SPI and RMT feed
the existing board/display/WS2812 interfaces. `esp32dev-loopback` supplies a loopback board fixture; `ttgo-tdisplay`
hangs an ST7789 on SPI3 (below). LEDC hardware fades run on both speed groups; RMT receive
is not implemented; transaction-level SPI has no bit-level timing.

Classic Wi-Fi uses the shared `StationLink` access point, network and Ethernet
relay. An inline DPORT clock gate guards service. A DPORT MAC reset keeps the
host link and its counts. MAC/PHY register behavior is inferred;
calibration completion is modeled without RF arithmetic or hardware timing.

Classic ADC1/ADC2 accept the existing `adc` and `adcwave` script inputs and
host raw-count API. DAC25/26 expose nominal DC millivolts in the report.
`0 touchpad 4 1` touches GPIO4's capacitive pad; `0 touchpad 4 0` releases it.
Only the ten touch GPIOs (0, 2, 4, 12-15, 27, 32, 33) are accepted. This is
separate from panel coordinates supplied by `touch`. ADC calibration
and touch counts are nominal models; see EX227 for limits.

Classic `--ble` uses the shared VHCI/HCI controller with an ELF containing
controller symbols and function sizes. It installs a guest FreeRTOS task
using the same windowed-Xtensa trampoline as S3. This is a virtual controller,
with the shared one-link, MTU-23 and no-pairing limits; see EX228.
`esp_bt_controller_enable` takes the mode of the config given to init, as IDF
does (`components/bt/controller/esp32/bt.c`, v5.3.6): 1, 2 or 3 here, read at
offset 20 of `esp_bt_controller_config_t` (IDF v4.3 to v6.0); init refuses a
config that cannot be read or names another mode. The controller answers LE
only, whatever the mode; a firmware that enables mode 2 (BR/EDR only) gets one
`[ble] the virtual controller is LE-only` line on stderr.
`esp_vhci_host_send_packet` takes a packet in internal DRAM or, with
`--psram-mb 4`, in PSRAM at `0x3F80_0000..0x3FC0_0000`, where Bluedroid built
with `CONFIG_BT_ALLOCATION_FROM_SPIRAM_FIRST` allocates its HCI buffers
(IDF v5.3.6 `components/bt/common/osi/include/osi/allocator.h`). Each page the
packet touches must be mapped to the installed PSRAM and readable through the
cache, as a load from it would be; otherwise the packet is refused with
`[ble] rejected invalid VHCI packet pointer, length or controller state`. The
controller BSS, which holds the receive buffer, stays in DRAM (IDF v5.3.6
`components/bt/controller/linker_rw_bt_controller.lf`; IDF v5.5.4 moves it to
`components/bt/linker_rw_bt_controller.lf`).

Classic I2S0/1 RX accepts per-controller PCM (`i2s_input`) and pin-routed
sources (`attach_pcm_sources`) through the shared host API from #201/#202; a
route that matches no source slot reads the per-controller input. Standard
16/24/32-bit RX uses native DMA into internal DRAM; 24-bit samples occupy 32-bit
words, as IDF allocates them on classic. The descriptor owner check follows
LC_CONF CHECK_OWNER (off at reset, as IDF leaves it). APLL, slave clocks and
bit-level I2S timing are not modeled. An inline DPORT clock/channel gate guards
receive work. See EX229 for checks and limits.

## Deep sleep and the RTC watchdog

STATE0.SLEEP_EN with DIG_PWC.DG_WRAP_PD_EN puts the chip into deep sleep: both
cores park, the digital engines stop, and RTC memory is kept or cleared by PWC.
EXT0 and the RTC timer wake it with DEEPSLEEP_RESET (5); RTC_CNTL keeps its
registers across that reset, DG_WRAP_PD_EN included. See [EX233](experiments.md#ex233).

The RTC watchdog keeps counting in deep sleep unless WDTCONFIG0.WDT_PAUSE_IN_SLP
(bit 7) is set; IDF's `wdt_hal_init` sets it, so a firmware has to clear it to
watch a sleep. Its stage actions there, as measured on two ESP32-D0WDQ6 v1.0
boards ([EX276](experiments.md#ex276)):

| Stage action (WDT_STGn) | Awake | In deep sleep |
| --- | --- | --- |
| RESET_CPU (2) | reset, cause 13 | no reset; the next stage starts counting |
| RESET_SYSTEM (3) | reset, cause 9 | no reset; the next stage starts counting |
| RESET_RTC (4) | reset, cause 16 | reset, cause 16 |

RTCWDT_RTC_RESET (16) is the TRM's system reset: RTC_CNTL, its STORE registers
(the reset hint in STORE6 among them) and the RTC slow-clock counter return to
their power-on values, so SLEEP_EN and DG_WRAP_PD_EN read 0 afterwards. RTC slow
and fast memory are kept. Every other reset (3, 5, 9, 12 and 13 among them) keeps RTC_CNTL. The model's
power-on values themselves still differ from silicon in about twenty registers
(STATE0 reads `0x20300000` on silicon and 0 here); the receipt has the table.
SENS and RTC_IO are kept across every reset, cause 16 included; whether cause 16
resets them on silicon was not measured.

## The camera: `--board ai-thinker-cam`

The AI-Thinker ESP32-CAM (alias `esp32cam`) models OV2640 SCCB configuration,
physical GPIO routing and I2S0 RX DMA. Supply a BMP/PPM still with `--cam-image`;
absent input produces black frames. Supported raw sensor output is RGB565 or
YUV422 (grayscale requests use the YUV wire format), at a fixed approximate 10 FPS.
Either I2C controller routed to GPIO26/27 reaches the one sensor.

`PIXFORMAT_JPEG` takes host-encoded input: `--cam-image photo.jpg` (or loader
kind 7 in the browser) with a baseline JPEG whose SOF0 size equals the sensor's
configured output size (640 × 480 for `FRAMESIZE_VGA`). Its bytes reach
`fb->buf` unchanged and `fb->len` is the file length; the model never encodes,
decodes or scales. A malformed, non-baseline or wrongly sized JPEG is refused
when supplied and the previous input stays. After `set_framesize` the host must
supply a JPEG of the new size; until then JPEG mode delivers no frame and prints
one `[camera] JPEG output … has no host JPEG of that size` notice. Frame buffers
may be in internal DRAM or, with `--psram-mb 4`, in PSRAM. Other output prints one
`[camera] unsupported sensor output` notice per board instance.
There is no adjustable FPS, JPEG encoding, ISP fidelity or per-PCLK timing claim.
Losing a route mid-frame raises IN_DSCR_ERR as a conservative model policy to
prevent splicing partial frames, not as a measured hardware fault mapping.

For the reproducible public-driver fixture (two non-zero RGB565 frame hashes):

```sh
python3 examples/classic-camera/expected-frame.py
# Supply a BMP/PPM of your choice, or the deterministic source used by the CLI test.
target/release/esp32sim --chip esp32 --board ai-thinker-cam --boot rom \
  --rom roms/esp32_rev300_rom.elf \
  --bootloader esp32/tests/fixtures/classic-camera/bootloader/bootloader.bin \
  --ptable esp32/tests/fixtures/classic-camera/partition_table/partition-table.bin \
  --app esp32/tests/fixtures/classic-camera/classic_camera.bin \
  --cam-image image.ppm --max-seconds 3 --no-dump
```

The [build recipe](../examples/classic-camera/README.md) pins IDF and the camera
driver. Its guest fixture uses 10 MHz XCLK / FIFO mode 1. FIFO mode 3 (normally
selected at 20 MHz by Arduino) has exact-vector unit coverage only, not a
20 MHz compiled-driver fixture. See [EX232](experiments.md#ex232) and its receipt.
The JPEG fixture (20 MHz XCLK, quality 12, VGA then QVGA, DRAM and PSRAM
framebuffers) is [EX256](experiments.md#ex256) with its
[recipe](../examples/classic-camera/jpeg.md).

## The board: `--board cyd`

The ESP32-2432S028 "Cheap Yellow Display" (ESP32-WROOM-32, 4 MB flash, no PSRAM) has a 2.8"
ILI9341 on SPI (SCLK 14, MOSI 13, MISO 12, CS 15, D/C 2, backlight GPIO 21) and an XPT2046
resistive touch controller on a second bus (CLK 25, MOSI 32, MISO 39, CS 33, T_IRQ 36).
`esp32/src/board/cyd.rs` tells the two apart by their chip-select GPIOs, so TFT_eSPI on HSPI or
VSPI and a separate `SPIClass` for the touch controller all work. The panel is a
`DcsPanel::new(240, 320)`; the frame shown (`--tft-png`, the page's panel) follows MADCTL.MV: landscape
320×240 (the RAM transposed) when it is set, as in TFT_eSPI rotations 1 and 3, portrait 240×320 when it
is clear (rotations 0 and 2), with red and blue exchanged unless MADCTL's BGR bit is set. Other
"CYD" boards with an ST7789 or inverted colours (e.g. the two-USB variant) are not modelled.

The XPT2046 model follows the control-byte protocol the Paul Stoffregen library uses: a byte with
bit 7 set starts a conversion, whose 12-bit result is clocked out on the next two bytes
(`transfer16() >> 3`). Z1/Z2 give a pressure above the library's threshold while pressed, X/Y are a
linear map of the spot on the glass (the landscape pixel; a portrait touch is transposed onto it) to 200..3900, and GPIO 36 is pulled low while pressed
(`BoardModel::touch_irq`) so `tirqTouched()` sees its falling edge. The raw values are not a
calibration curve. The backlight, LDR, SD card, RGB LED and speaker are not modelled.

Checked with the [`examples/cyd-touchtest`](../examples/cyd-touchtest/README.md) sketch
(witnessmenow/ESP32-Cheap-Yellow-Display, MIT; Arduino-ESP32 2.0.x, IDF 4.4, TFT_eSPI 2.5.43).

## The board: `--board ttgo-tdisplay`

The LilyGO TTGO T-Display (ESP32-D0WDQ6-V3, 4 MB flash, no PSRAM) wires an ST7789V 1.14"
135×240 panel to VSPI through the GPIO matrix (SCLK 18, MOSI 19, no MISO) with CS 5, D/C 16,
RST 23 and the backlight on GPIO 4; two buttons, GPIO 35 (right, input only, pulled up on the
board) and GPIO 0 (left, BOOT); the battery divider on GPIO 34 with its enable on GPIO 14.
`esp32/src/board/tdisplay.rs` is the board: a `DcsPanel::st7789()` fed the bytes of every SPI
transaction whose routes are SCLK 18 / MOSI 19 while GPIO 5 is low (MicroPython's `SPI(2)` and
TFT_eSPI both use VSPI, but the selection is by pins, so HSPI routed to the same GPIOs works
too), D/C and RST from the GPIO edges, the buttons as released inputs (`press boot 150`,
`press right 150` in a script).

The glass shows RAM columns 52..186 and rows 40..279 of the controller's 240×320, as a portrait
135×240 frame (`--tft-png`, the page's panel). That window is derived from how the drivers
address it: st7789py's 135×240 table puts rotation 0 (MADCTL 0x00) at column offset 52, row
offset 40, and rotation 2 (MADCTL 0xC0, MX|MY) at offsets 53/40, which is the same rectangle
mirrored around column 239 and row 319. Rotation 1 (MADCTL 0x60, the usual landscape) draws
its 240×135 with the top edge on the glass's right: the page rotates the frame 270° for this
board by default (`?rotate=`, the panel's selector). Red and blue are exchanged unless MADCTL's
BGR bit is set, as on the Waveshare C6 module; INVON is not applied (it compensates the IPS
polarity). The orientation of the glass relative to the module (which edge is "up") is taken
from the drivers' rotation 0, not measured on a board.

Checked end to end with official MicroPython v1.29.0 (IDF 5.5.2) and a pure-Python ST7789
application: the `machine.SPI(2)` driver's CPU and DMA transactions through SPI3, the window and
pixel writes landing where the driver addresses them, Wi-Fi join and HTTPS fetch through the
virtual access point. That application is [`examples/ttgo-tdisplay`](../examples/ttgo-tdisplay/README.md),
and the browser runs it as the `tdisplay-prices` demo (`run.html?wasm&fw=tdisplay-prices`): the
official MicroPython image fetched by `tools/fetch-micropython.sh`, the app's LittleFS image in
`web/wasm/fw/public/`, demo prices instead of a fetch because the browser has no sockets.

## The board: `--board waveshare-ros-driver`

Waveshare's ROS Driver for Robots (ESP32-WROOM-32) is the lower computer of the UGV Rover:
the host (a Raspberry Pi or a Jetson Orin) sends it JSON lines on UART0 at 115200
(`{"T":1,"L":0.3,"R":0.3}`, wheel speeds in m/s) and reads its feedback (`{"T":1001,...}`: wheel
speeds, the IMU, odometry, battery voltage). `esp32/src/board/ros_driver.rs` wires what
Waveshare's ugv_base_ros firmware drives (`ROS_Driver/ugv_config.h` at 2e7df97, UGV Rover
mainType 2), checked against Waveshare's schematic (`ROS_Driver_for_Robots.pdf`): two TB6612FNG
H-bridges on one set of control lines, Hall encoders on the front motors, an ICM-20948 at 0x68,
an SSD1306 128×32 at 0x3C and an INA219 at 0x42 across a 0.01 Ω shunt on I2C0 (SDA 32, SCL 33).

The motors are a model, not a measurement: a wheel's target speed is its signed duty above the
dead band, scaled to the product page's 1.3 m/s, and the wheel follows it with a 50 ms time
constant. The encoders turn the wheel's travel into quadrature edges at 660 counts per turn, so
the firmware's PID and odometry close their loop on the model. The `Drive` state
(`RosDriver::drive`) holds each side's duty, speed and travel; with `external` set, the board
takes the speeds written there instead, for a physics simulation outside the emulator. The IMU
reports the pose set through `RosDriver::imu` (orientation, angular rate, linear acceleration,
magnetic field) as the DMP's quaternion and raw packets. Not modelled: the SD card, the motors'
current in the INA219 reading.

The pan-tilt module is two Feetech ST3215 bus servos (pan ID 2, tilt ID 1) on the servo line,
S_TXD 19 and S_RXD 18, which the firmware runs as UART1 at 1 Mbaud through Feetech's SCServo
library. `St3215Bus` (`esp-soc/src/devices/st3215.rs`) hears what UART1 sends on GPIO19 and
answers on GPIO18, byte by byte at the line rate after the servo's return delay: Feetech's STS
packets (PING, READ, WRITE, REG_WRITE and ACTION, SYNC_READ, SYNC_WRITE, with the checksum and
error byte), the memory table `SMS_STS` uses (goal position, time, speed and acceleration;
present position, speed, load, voltage, temperature, current and moving; torque enable and the
middle calibration; ID, baud, PID and the other EEPROM settings). The shaft runs to the goal at
the goal speed (0 = the fastest, 3072 step/s from the ST3215's 45 rpm) with a trapezoidal ramp
at the acceleration (100 step/s² units, 0 = none); 4096 steps make a turn. There is no load, so
the servos always arrive; what the module documents as guessed (power-up torque, torque off
holding the position, defaults) is listed there. The firmware talks to the gimbal once
`moduleType` is 2 (`{"T":900,"main":2,"module":2}`), points it with T:133/T:134/T:141 and adds
`pan` and `tilt` (degrees) to its T:1001 feedback; the end-of-run report shows the same angles.

The firmware is GPL-3.0 and not part of this repository; build it unmodified with PlatformIO
(pioarduino platform 53.03.10: Arduino-ESP32 3.1.0, IDF 5.3; `-DICM_20948_USE_DMP` and
`-Wno-error=return-type`, as the Arduino IDE build does not make that warning an error), then:

```sh
./target/release/esp32sim --chip esp32 --board waveshare-ros-driver --boot rom \
    --rom esp32_rev300_rom.elf --bootloader bootloader.bin --ptable partitions.bin --app firmware.bin \
    --uart-tcp 127.0.0.1:5500     # the host connects here
```

### Linking a physics simulation

`--board waveshare-ros-driver,sim=HOST:PORT` connects the board to a simulation over TCP,
one JSON object per line. The board retries while nobody listens. While the link is up, the
simulation owns the wheels, the IMU and the battery, and the board turns its numbers into
encoder edges and I2C readings; the board tells it where the gimbal points.

The protocol is provisional. Every line the board sends carries `"t"`, the emulated time in ns
(as `--cooja` stamps its messages), and the board sends one every 10 ms of emulated time. What
the simulation sends is applied when it arrives, at whatever emulated time that is, so `sim=`
implies `--realtime`: the run goes at most at 1×, the rate a simulation integrating its own
clock assumes (there is no flag to turn that off). A host too slow for real time still runs
slower than 1×, and `"t"` tells the simulation by how much. A run with a simulation is
therefore neither reproducible nor in lock-step with it. The plan is to move this link onto the
socket session of [#388](https://github.com/mikroverk/esp32sim/pull/388) once that lands: the
board's and the simulation's lines become message types there, and its `sync` with
`quiet_until` set to the next 10 ms tick holds the guest in lock-step, which makes a run
reproducible. A peer that ignores keys it does not know keeps working.

| Direction | Message |
| --- | --- |
| Board to simulation, every 10 ms of emulated time | `{"t":ns,"duty":[l,r],"speed":[l,r],"travel":[l,r],"pt":[pan,tilt],"led":[io4,io5]}`: the emulated time in ns (a multiple of 10 ms), the signed H-bridge duty (-1..1) per side, the speed (m/s) and travel (m) the encoders report, and the gimbal's present pan and tilt in degrees from the servos' shafts, in the firmware's convention (T:133's X and Y, T:1001's `pan`/`tilt`: 0, 0 at the servos' middle 2047; pan = (pos − 2047) · 360 / 4095, tilt = (2047 − pos) · 360 / 4095; T:133 limits Y to −30..90), and the two LED lights' brightness 0..1 (`led`: IO4 by the depth camera, IO5 by the USB camera; T:132 sets their PWM) |
| Simulation to board, any subset | `"speed":[l,r]` wheel surface speeds in m/s, replacing the built-in motor model. `"q":[w,x,y,z]`, `"w":[x,y,z]`, `"a":[x,y,z]`, `"mag":[x,y,z]` set the ICM-20948's pose: body to world, body angular rate in rad/s, world acceleration without gravity in m/s², world field in µT. `"bat":[volts,amps]` sets what the INA219 measures |

A line that is not UTF-8 JSON is ignored; in one that is, a key whose value is not an array of
finite numbers of the right length is ignored, and so are keys the board does not know. A line
longer than 64 KiB (`rover_sim::LINE_MAX`; this protocol's lines are well under 1 KiB) is dropped
whole, with one warning, and the board reads on from the next newline, so a peer that never sends
one cannot grow the emulator's memory. When the
simulation disconnects, the board goes back to what it does without one: its own motor model,
starting from the speeds the wheels had, and an IMU at rest (angular rate and linear
acceleration zero). Nothing moves the rover back, so the IMU's orientation and magnetic field
and the INA219's voltage and current keep the values the simulation last sent. The link is native only:
the browser build has no sockets. `esp32/src/board/rover_sim.rs` has the details.

`cli/tests/ugv_rover.rs` (`external_ugv_base_drives_and_reports_odometry`, with
`UGV_BASE_FW_DIR` set to the build) boots it, waits for its feedback, sends a speed command and
checks the odometry, the IMU's DMP setup and the battery voltage it reports;
`external_ugv_base_points_the_gimbal` sends `{"T":900,"main":2,"module":2}` and
`{"T":133,"X":45,"Y":20,"SPD":0,"ACC":0}` and checks that T:1001 reports pan 44.9 and tilt 20.0
(the firmware rounds the angles to whole steps) once the servos have moved there.
