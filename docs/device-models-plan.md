# Proposal: device models as crates of their own

**Status: steps 1 and 2 are built; the rest is a proposal for review.** It belongs to
[roadmap](roadmap.md) item 13, one model per IP block. Comments are welcome, above all from those who
write device models and boards. Numbers were counted on main at `60e94fc3`.

## Why

- **Others could use the models.** [sbc-emu](https://github.com/joakimeriksson/sbc-emu) copies some of
  them today, and the copies have come to differ. Other simulators, such as Renode, could use them too.
- **The models are nearly independent already.** `esp-soc/src/devices` has 54 of them, helpers included.
  Of these, 40 need only the `I2cDevice` trait, 11 need nothing outside the folder, and three use small
  data types from `board.rs`.
- **Models would be easier to test**, without building a chip.

## What moves

| Code | Proposal |
|---|---|
| Sensors, displays, LEDs, touch and other parts outside the chip | A crate in this workspace; perhaps a repository later |
| Boards (`BoardModel` and the presets) | Later, as a crate here |
| Peripherals inside the chip: I2C controller, DMA, WiFi MAC and so on | Stay where they are |

```
device-api      traits only                          depends on nothing
device-models   sensors, displays, LEDs, touch       depends on device-api
esp-soc, chips  controllers, DMA, radio, boards      depend on both
cli, wasm
```

The shared crates sit below `esp-soc`. If they depended on it and later moved to another repository,
esp32sim would be built with two versions of `esp-soc`, whose types do not match.

## Keep the detailed model

**The interface carries the most detail any simulator needs. Simpler simulators ignore what they cannot
use; a model is never simplified to fit them.**

- Detail belongs in a model when firmware can notice it: ACK and NACK, clock stretching, a busy pin,
  conversion time, FIFO levels, what a reset clears.
- New detail is a trait method with a default, as `stretch_ns` was, so older models still compile.
- One model per part. Where two exist, the more detailed one stays.
- Detail that is not used costs nothing: same instruction counts and CPU time.
- A model says what it leaves out, and cites the datasheet for what it has.

## Steps

Each is at least one pull request, can be reverted alone, and leaves main releasable.

1. **`device-api`** with the `I2cDevice` trait, unchanged. `esp_periph::i2c::I2cDevice` stays as a
   re-export. *Built.*
2. **`device-models`** with the I2C files (41 by the time of the move) and their helpers `imu_motion`,
   `measured` and `bcd_calendar`, moved without edits. `esp_soc::devices` keeps every path as a re-export.
   A test in the crate uses a model with only the two new crates. *Built.*
3. **Try the interface** in sbc-emu and in Renode before calling it settled. This shows what saved state
   and time need.
4. **The other models**: SPI, QSPI and 8080 displays, LEDs, serial parts.
5. **A registry**: one entry per board and per part, with its name, wiring, help and constructor. The CLI
   and the browser module read it, in place of lists kept by hand; a test compares the page's lists.
6. **Sensor values**: one trait per quantity, so any sensor can be set the same way, and recorded data
   from a file. Renode's [RESD](https://renode.readthedocs.io/en/latest/basic/resd.html) format is the
   first candidate.
7. **Boards** as a crate in this workspace.

## Not breaking anything

- **Old paths keep working**, so boards, open pull requests and boards in other crates still compile.
- **A move is only a move**: one commit moves files without edits, the next changes imports. Bugs found on
  the way get their own pull request.
- **Every golden stays identical**, and all of CI passes.
- **No slowdown**: identical instruction counts, and median CPU time compared with main.
- **Timing**: a move waits for open pull requests that add files to the same folder.

## A repository of its own?

Not at first. Of the 38 merges since 0.4.0 that changed a device model, 31 also changed Rust code
elsewhere; with two repositories each would have needed two pull requests. It becomes worth doing when

- another project really uses the crates,
- the interface has gone one release without a breaking change, and
- at most one device change in five also needs a change in esp32sim.

A step in between is a read-only mirror, filled from this repository: others depend on something small,
and a change is still one pull request.

## Open questions

1. Are these the right borders between the crates?
2. Should a device learn the time through a call, or get it with each transfer?
3. Does saving and restoring state belong in the shared interface?
4. [decisions.md](decisions.md) has a device finish a command when it is issued. Should a model with a busy
   pin, such as an e-paper display, take its real time instead?
5. Is a mirror enough, or do contributors want a separate repository?
6. Which models or boards would you like to use somewhere else?

## Not part of this proposal

A C interface for other simulators, board descriptions as data files, and changes to how the chips'
own peripherals are modelled.
