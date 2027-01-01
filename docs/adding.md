# Adding things

Four recipes. A peripheral or an observer is one implementation plus one line in a table and
leaves the scheduler alone. A board or a chip also has to be named by hand in the front ends;
each recipe lists the places.

## A peripheral

1. Write the model in `esp-periph/src/<name>.rs` (shared IP) or in the chip crate's `periph.rs`
   (chip-only). It owns its registers and implements `esp_periph::Device`:

   ```rust
   impl Device for Ledc {
       fn read(&mut self, off: u32) -> u32 { ... }
       fn write(&mut self, off: u32, v: u32) -> WriteEffect { ...; WriteEffect::NONE }
       fn irq_sources(&self) -> u64 { self.irq() as u64 }              // bit i = i-th source asserted
       fn clock(&self) -> Option<ClockDomain> { Some(ClockDomain::Apb) }   // if it keeps time
       fn tick(&mut self, ticks: u64) { ... }
       fn has_deadline(&self) -> bool { true }                          // if it can say when it fires next
       fn next_deadline(&self) -> Option<u64> { ... }                  // in its clock's ticks
       fn debug(&mut self, on: bool) { self.log = on; }                 // `--debug ledc`
   }
   ```
   Unhandled offsets go to a `RegRam` (read back what was written) — that is what an unmodelled
   register does today, so start from `--log-periph` and model only what the firmware polls.

2. Add a field to the chip's `Peripherals` and one line to its `device_set!` table:

   ```rust
   0x19 "LEDC" (ledc) => [SRC_LEDC];
   ```
   block number, name (also the `--debug` area), field, and the chip's source numbers in the
   order `irq_sources` numbers them. `@ lo..=hi` limits an entry to part of a block, `delta` shifts
   the offset the device sees, `alias` mounts a further block of the same device.

3. If it moves data through memory (a DMA engine, a frame source), the pump goes in the chip's
   bus next to the I2S/camera ones (`esp32s3/src/bus/dma.rs` on the S3, `bus.rs` on the other
   chips); the device exposes what the pump needs.

4. If a reboot must keep some of its state (a strap, a JEDEC id, captured audio), copy it across
   in the chip's `SocBus::reboot`.

Check: `cargo test --release --workspace -- --include-ignored` unchanged, `--log-periph` no longer
lists the registers you modelled.

## A board (a device with things wired to the chip)

A board is one `impl esp_soc::BoardModel`: the SoC emits pin-level events and asks the board for
what the UI needs. The chip model never knows what board it is on. Two real ones to copy from:
`Atech14` (bit-banged SPI display on GPIOs, WS2812 ring on RMT, buttons and an encoder) and
`WaveshareLcd4b` (I2C IO expander and touch controller, RGB panel on LCD_CAM, codec on I2S), both
under `esp32s3/src/board/`. The device models a board is built from — DCS display
controllers, WS2812 chains, a bit-banged SPI slave — are in `esp-soc/src/devices/`.

### Walkthrough: an ESP32-S31 board

Use `esp32-s31-korvo-1` as the identifier from the board factory to the firmware manifest.
The sensor, address and memory sizes below are illustrative. Obtain the actual parts, bus,
address straps, GPIO wiring, flash and PSRAM sizes and package configuration from the board
revision's schematic or BSP.

1. **Give the board its own identity.** In `esp32s31/src/board.rs`, start with just the
   required method. The other `BoardModel` methods have defaults.

   ```rust
   struct Korvo1;
   impl BoardModel for Korvo1 {
       fn name(&self) -> &'static str { "esp32-s31-korvo-1" }
   }
   ```

   Add `"esp32-s31-korvo-1" => Some(Box::new(Korvo1)),` before the fallback arm of
   `make_board`. Keep the Mosaico arm and its alias.

2. **Attach one part and read it.** Suppose the example has a BME280 on I²C0 at 7-bit
   address `0x76`. Its datasheet gives chip ID `0x60` at register `0xd0`. Add this method
   inside the impl above. Both S31 front ends call `attach_board_devices()` after installing
   the board.

   ```rust
   fn i2c_devices(&mut self) -> Vec<(u8, u8, Box<dyn esp_periph::i2c::I2cDevice>)> {
       use esp_periph::i2c::Reg8Device;
       vec![(0, 0x76, Box::new(Reg8Device::new("bme280", &[(0xd0, 0x60)])))]
   }
   ```

   Put this test in the existing test module in the same file. It exercises the factory and
   the part it supplies, including the repeated START between selecting and reading the register.

   ```rust
   #[test]
   fn korvo_sensor_id() {
       let mut board = make_board("esp32-s31-korvo-1").expect("registered Korvo board");
       assert_eq!(board.name(), "esp32-s31-korvo-1");
       let mut parts = board.i2c_devices();
       let (_, addr, sensor) = parts.iter_mut().find(|(bus, addr, _)| (*bus, *addr) == (0, 0x76))
           .expect("sensor on I2C0 at 0x76");
       assert!(sensor.start_address(*addr, 0x76, false));
       assert!(sensor.write(0xd0));
       assert!(sensor.start_address(*addr, 0x76, true));
       assert_eq!(sensor.read(), 0x60);
       sensor.stop();
   }
   ```

   This register file supports the ID probe. For measurement or FIFO behavior, implement
   `I2cDevice` and test the transactions the driver uses against the part's datasheet.
   The CLI's `--board custom --device` workflow targets the S3.

3. **Accept the name in the CLI.** In `cli/src/lib.rs`, add the identifier to the S31
   help and to the accepted names in the `("--board", …)` check in `setup_s31`. That check
   can reject a board even after the factory found it. In the same function select the flash
   size and `esp32s31::soc::BoardInputs` for this board before calling `set_board_inputs`.
   For a bring-up example with a devkit-compatible 4 MiB NOR and no PSRAM, default the
   flash to 4 MiB and use `BoardInputs::devkit_sized(flash)` with the existing error handling.
   For different hardware, supply its NOR identity, PSRAM and eFuse inputs.

4. **Select the hardware in Wasm.** In `wasm/src/lib.rs::esp32sim_new` the S31 factory
   lookup selects the chip, but the S31 branch currently uses `s31_board.is_some()` to
   select `mosaico_gd25q128()`. Match the returned model's `name()` instead. Select that
   profile for `"mosaico"` (also returned for its alias), and use the same inputs as the CLI
   for `"esp32-s31-korvo-1"`. Preserve the bare module's `devkit_sized(flash_bytes)` path.
   Changing the browser's size fields alone cannot select the emulated PSRAM or eFuse.

5. **Carry the identifier through the browser.**

   - In `web/emu.js`, add an option with value `esp32-s31-korvo-1` to `fw_board`, set its
     `MEMORY` entry to the flash/PSRAM pair (here `[4, 0]` in MiB), and include the name in
     the S31 arm of `romFor` so a manual ROM boot fetches `esp32s31_rev0_rom.elf`.
   - In `web/workbench.js`, key the board description in `BOARD` by the same name and
     map it to `'s31'` in `CHIP`. In `web/run.html` handle the board message for its title
     and any controls that match its wiring.
   - Add `web/wasm/fw/esp32-s31-korvo-1.json` following `s31-mosaico.json`. Set
     `board` to `"esp32-s31-korvo-1"`, `flash_mb` to 4, `psram_mb` to 0 and `files.rom`
     to `"esp32s31_rev0_rom.elf"`. Point the bootloader, partition table and app at
     matching S31 firmware. Use that firmware's expected output. To list the demo, add
     its manifest basename as `fw` in `web/wasm/fw/demos.json`.

6. **Check both paths.** Run `cargo test -p esp32s31 --lib`, including `korvo_sensor_id`.
   Boot the same firmware with `esp32sim --chip s31 --board esp32-s31-korvo-1 --boot rom`
   and the `--rom`, `--bootloader`, `--ptable` and `--app` paths. Rebuild with
   `tools/wasm-build.sh`, put the ROM and images at the manifest paths, and serve
   `web/` with `python3 -m http.server -d web 8790`. In `run.html?wasm`, select the
   board explicitly and check the memory fields. Boot with the ROM picker empty and check
   the S31 ROM request in the network panel. Then load
   `run.html?wasm&fw=esp32-s31-korvo-1` and check the firmware console. Repeat with
   `fw=s31-mosaico`: expect Mosaico's 16/16 MiB profile and its demo's `demo: ui up`.

**Displays, cameras, audio.** A display fed pixel by pixel implements `display()`,
   `display_version()` and says `display_quiet_push() == true` (`Atech14`); one that receives whole
   frames from LCD_CAM implements `lcd_frame` and `display()` (`WaveshareLcd4b`). The page only
   gets a new picture when `display_version()` moves, so it counts what changes the picture: the
   pixels written plus the shared panel's `state_changes` (`DcsPanel`, `Co5300`, `MonoPanel`), which
   counts display on/off, sleep and the other commands that change it without drawing. A camera returns
   YUYV frames from `camera_frame` and a preview from `camera_preview`. Audio needs nothing from
   the board: I2S output is captured by the SoC (`--wav`, the page's player).

**If the SoC does not yet produce the event you need** (say, the board hangs a device on SPI3,
   or wants LEDC PWM duty for a backlight), that is a peripheral, previous recipe; the board then
   gets the event through a new `BoardModel` method with a default, as `spi_tx` and `lcd_frame` did.

Run the board firmware with `--log-periph` and watch which registers the
firmware polls that nothing answers yet. Add a row to `docs/boards.md`, the name to the
`--board` row of `docs/cli.md`, and a run script under `examples/<board>/`.

## A CPU and a chip

1. A core crate implementing `emu_core::Core` over `emu_core::Bus` (see `riscv-rv32/src/core.rs`
   for the minimal one: `step`, `set_irq`, `idle_advance`, the trace/dump surface). A fast path
   overrides `run` and stops at `bus.block_break()` so the machine can re-derive interrupt lines
   at the same instruction the slow path would.
2. A chip crate with: the memory map (`impl Bus for SocBus`), the `Peripherals` set (`device_set!`
   plus `impl DeviceSet`: block names, `pre_access` for the registers that depend on another
   device), the interrupt controller, and `soc.rs`: `impl Soc` (cores, `irqs` per core, secondary
   core control) and `impl SocBus` (console streams, reset, app boot, board, audio, interrupt
   routing, flash size, strap, reset cause, report).
3. `pub type Machine = esp_soc::Machine<C6>;` and a `machine()` constructor. The front ends name
   each chip by hand:
   - the workspace `members` in `Cargo.toml`;
   - the chip's `ChipPins` and `UartPins` in `esp-soc/src/pins.rs` and `esp-soc/src/uart.rs`;
   - `cli/`: the dependency, a `setup_c6` in `src/lib.rs` with its list of flags the chip
     refuses, the `--chip` arm in `run_cli`, the help text, and an `esp32sim-c6` alias in
     `src/bin/` if the chip gets one;
   - `wasm/`: the dependency, a branch in `esp32sim_new` (`src/lib.rs`), and a `MachineKind`
     variant with its `Deref`/`DerefMut` arms (`src/machine.rs`);
   - `web/emu.js` (`MEMORY`, `romFor`, the board `<select>`) and `web/workbench.js` (`CHIP`,
     `BOARD`);
   - `tools/fetch-rom-elfs.sh`: the ROM ELF and its SHA-256.

This is exactly the path the ESP32-C6 took (`esp32c6/`, [esp32c6.md](esp32c6.md)): the C3 crate
copied, the map and the interrupt controller rewritten, then `--log-periph` and the board's
console until hello_world matched. If the ROM's RAM-initialiser table has a different shape, the
`Soc` trait's `ROM_DATA_TABLE_END` / `ROM_DATA_TABLE_STRIDE` say so (12-byte entries on the C6).

Everything else — scheduler, device time, console, scripts, stubs, observers, the web UI,
reboot, image loading — is `esp_soc::Machine` and needs no change, unless the ROM initialises RAM
outside its data table: the C3's BT initializer is copied by chip name in `Machine::load_rom`.

## An observer

`impl esp_soc::Observer<S>` in `esp-soc/src/observers/`: say what you want (`Wants::BLOCK` runs at
full speed; `INSN` single-steps; `NO_IDLE_SKIP` changes timing — only ask for it if you count
instructions), implement the hooks, and produce a `report`. Register it with
`Machine::add_observer` from a CLI flag in `cli/src/lib.rs` and, if the page should have it, a
name in `MachineApi::observer` in `wasm/src/lib.rs`. `block_profile.rs` is the template.
