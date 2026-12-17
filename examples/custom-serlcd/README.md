# SerLCD on a custom ESP32-S3 board

Build with `pio run`, then attach it with `--board custom --device 0:0x72:serlcd`.
The sketch uses SparkFun SerLCD 1.0.9 and writes “Hello, World!” with a red backlight.
A Rust host can access the character and RGB state with `ConfigurableBoard::serlcd`;
the CLI includes the rows and backlight in its final report:

```text
[emu] serlcd 0:0x72: "Hello, World!   " / "                " rgb=ff0000
```
