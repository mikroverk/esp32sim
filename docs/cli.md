# Command line

```
esp32sim [--chip esp32|s3|c3|c5|c6|p4|s31] --boot rom --bootloader B.bin --ptable P.bin --app A.bin [--elf X.elf ...] [options]
esp32sim --flash-image flash.bin --boot rom ...
```

One binary for every chip; `esp32sim-c3` is `esp32sim --chip c3`, `esp32sim-c5` is
`esp32sim --chip c5`, `esp32sim-c6` is `esp32sim --chip c6`, `esp32sim-p4` is `esp32sim --chip p4`, and `esp32sim-s31` is
`esp32sim --chip s31`. The RISC-V chips' defaults differ
where the chip does (`--boot rom`, `--console uart0`, `--flash-mb 4`) and they refuse the flags
their chip has nothing behind: the C3 board, camera, PSRAM and register presets; the C5 WiFi, camera,
PSRAM and register presets ([esp32c5.md](esp32c5.md)); the C6, which has
a board and WiFi, only camera, PSRAM and register presets. The P4 boots from its ROM on UART0 by
default too, with 16 MB of flash ([esp32p4.md](esp32p4.md)).

## Images and boot
| Flag | Meaning |
| --- | --- |
| `--boot rom\|app` | `rom`: start at the mask ROM reset vector (real boot chain). `app`: load the app image segments and jump to its entry |
| `--bootloader F`, `--ptable F`, `--app F` | written to flash at 0x0 / 0x8000 / 0x10000 |
| `--flash-image F` | whole flash dump written at 0 |
| `--flash-file F` | the whole flash as a file that survives the run: loaded when it holds an image, written back at exit — and on a handled `SIGINT`/`SIGTERM` — atomically (a temporary file in the same directory, then a rename). Exactly `--flash-mb` bytes: a larger file is refused, a shorter one is padded with `0xff` (the erased state) and never with zeros. A file that already holds an image wins over `--flash-image`, which then only seeds a file that does not exist yet; `--bootloader`, `--ptable`, `--app` and `--flash-at` are written on top of either, and the source that won is printed |
| `--flash-out F` | dump the flash as the run left it to F without changing what was loaded; one-shot — nothing is read back on the next start |
| `--chip esp32\|s3\|c3\|c5\|c6\|p4\|s31` | which chip (default s3; `esp32` is the classic ESP32) |
| `--rom F` | mask ROM ELF (default: the chip's in `ESP32SIM_ROM_DIR`, then `~/.espressif/tools/esp-rom-elfs/*/`) |
| `--mac xx:xx:xx:xx:xx:xx` | the station MAC the efuses report |
| `--cam-stream PATH\|-`, `--cam-size WIDTHxHEIGHT` | live RGB24 camera source and its dimensions; requires `waveshare-cam` |
| `--serial TEXT` | bytes into the USB-Serial/JTAG console before the run |
| `--elf F` (repeatable) | symbols for logs/profiles (app ELF, bootloader ELF) |
| `--flash-mb N`, `--psram-mb N` | flash size (JEDEC follows it) and PSRAM size. S3 defaults: 8 / 2, 8 / 0 for Cardputer ADV, or 16 / 8 for StopWatch; octal MR2 density follows 4, 8, 16, 32 and 64 MiB. Classic ESP32 defaults: 4 / 0; `--psram-mb 4` enables quad PSRAM, `0` disables it (`wroom32` has no PSRAM and rejects non-zero sizes); other classic sizes are rejected. S31: 2 MiB by default (16 MiB with `--board mosaico`, which also has 16 MiB in-package PSRAM); 1, 2, 4, 8 or 16 |
| `--flash-octal` | octal SPI flash (ESP32-S3-WROOM-2): Macronix octal commands, JEDEC C2 80 xx, efuse FLASH_TYPE octal; S3 only. An `--efuse-regs` dump is loaded after it: a dump that includes RD_REPEAT_DATA3 (efuse +0x3c) replaces that word, FLASH_TYPE (bit 9) with it |
| `--sd IMAGE`, `--sd-rw IMAGE` | (P4, S3) an SD card holding the image; on the P4 in the reference board's socket (CLK 43, CMD 44, D0-D3 39-42), on the S3 on whichever pins the firmware routes an SDMMC slot's clock to through the GPIO matrix (the first slot that has one). The card is a high capacity card of the image's size, rounded down to 512 KiB. `--sd` is copy-on-write: what the firmware writes stays in memory and the file is never modified. `--sd-rw` writes through to the file. `tools/make-sd-image.py card.img [FOLDER]` in the repository makes an image: a FAT32 card (64 MiB; `--size-mib N`) with what FOLDER holds, or an empty one. See [esp32p4.md](esp32p4.md), "SD card" |
| `--sd-prg-us N`, `--sd-serial HEX` | (P4, S3) the card's programming time after a write or an erase, in microseconds of emulated time (default 0: instant), and its CID serial number (default: derived from the image size) |
| `--sd-timing` | (P4 only: the S3 refuses it, its SDMMC clock tree is not decoded) commands and data take their time on the SD bus at the slot's card clock and width: CMD_DONE, DATA_OVER and the auto-stop come when the bits are through (default: at once); with `--coproc` the SDIO link's too. See [esp32p4.md](esp32p4.md), "The host" |
| `--usb-host F` | (P4, S3, S31) a USB host on the USB-OTG port (high speed on the P4 and S31, full speed on the S3), running the commands in F (below) from power-up; the run then goes on to `--max-seconds`. On the S3 the host sees the device only once the firmware gives the internal PHY to USB-OTG (TinyUSB does). See [esp32p4.md](esp32p4.md), "USB", and [peripherals.md](peripherals.md) |
| `--coproc c6:KEY=VALUE,...` | (P4) an ESP32-C6 co-processor on SDIO slot 1, run in lock-step with the P4 (below); `--wifi` and `--net` then go to the C6's radio |
| `--board atech14\|waveshare-cam\|waveshare-lcd4b\|waveshare-amoled18-v2\|waveshare-amoled175\|stopwatch\|cardputer-adv\|none` | board model (default atech14); on the C5: `waveshare-c5-mini` (aliases `c5-mini`, `esp32-c5-mini-kit`) or `none`; on the C6: `waveshare-c6-lcd147`, `xiao-esp32c6`, `custom` with `--device`, or `none`; on the P4: `waveshare-p4-lcd35` (rev ≥ 3) or `none`; on the S31: `mosaico` (alias `esp-mosaico`) or `none`; on the classic ESP32: `ttgo-tdisplay` (alias `tdisplay`), `cyd` (alias `esp32-2432s028`), `ulanzi-tc001` (alias `tc001`), `ai-thinker-cam` (alias `esp32cam`), `wroom32` (alias `esp32-wroom-32`), `waveshare-ros-driver` (aliases `ros-driver`, `ugv-rover`; `waveshare-ros-driver,sim=HOST:PORT` links it to a physics simulation and implies `--realtime`, [esp32.md](esp32.md#linking-a-physics-simulation)), `esp32dev-loopback` or `none`/`esp32dev`; on the S3: `custom` with `--device`; and on the classic ESP32, the S3 and the C6: `socket:PATH` or `tcp:HOST:PORT`, a board in another process ([socket-board.md](socket-board.md)) |
| `--board custom`, `--device SPEC` (repeatable) | (S3; the C6 takes `ds18b20` only) a bare board with nothing but the parts you wire on it, each on its real bus. SPEC is `BUS:ADDR:MODEL` for I2C (bus 0 or 1, address 0x08 to 0x77 in decimal or `0x` hex), `PIN:LEDS:ws2812`, `SCLK:MOSI:CS:DC:st7735`, `st7789` (also `st7789-240x240`, `st7789-170x320`, `st7789-135x240`), `ili9341`, `ili9486`, `ili9488`, `gc9b72`, `gc9d01`, `gc9a01`, `ssd1351` or `ssd1351-128x96`, `SCLK:MOSI:CS:RS:ili9225`, `SCLK:MOSI:CS:RS:nt7534`, `SCLK:MOSI:CS:st7920`, `SCLK:MOSI:CS:DC:RST:BUSY:ssd1677`, `HOST:WIDTH:HEIGHT:XOFF:co5300`, `WR:RS:CS:D0:D1:D2:D3:D4:D5:D6:D7:ili9341` (or `ili9486`, `ili9488`) on an 8-bit 8080 bus, `PIN:ds18b20` or `PIN:CELSIUS:ds18b20`. Models: `tmp102`, `max30205`, `adxl345`, `max30100`, `ms5611`, `ms5837`, `amg8833`, `ina226`, `bmp180`, `bmp280`, `bmp388`, `bmp390`, `bmi160`, `bma400`, `bmi270`, `bmm150`, `qmc5883l`, `qmc5883p`, `lis2mdl`, `lsm303dlhc-accel`, `lsm303dlhc-mag`, `ft5x06`, `aht10`, `aht20`, `aht21`, `lsm6ds3`, `mpu6500`, `mpu6886`, `mpu9250`, `lis3dh`, `lis2dw12`, `sh1106`, `cardkb2`, `tcs34725`, `htu21d`, `sht21`, `si7021`, `max30102`, `vl6180x`, `pn532`, `serlcd`, `pcf8523`, `pcf8574`, `pcf8574a`, `mcp23008`, `mcp23017`, `drv2605l`, `rda5807m`, `si5351`. RDA5807M reserves both 0x10 and 0x11. MPU-9250 includes a bypass-gated AK8963 at I2C 0x0c (INT_PIN_CFG bit 1); the auxiliary master is not modelled. One device per (bus, address) and one panel per kind, both refused otherwise, except that two GC9D01/GC9A01 may share the bus, each on its own CS. The ST7735, ST7789, ILI9341, ILI9486, ILI9488, ILI9225, GC9B72, GC9D01, GC9A01, SSD1351, NT7534, ST7920 and SSD1677 take software SPI or a GP-SPI host routed onto the same SCLK, MOSI and CS pins (the ST7920's CS is a GPIO held high). See [boards.md](boards.md), "`custom`" |
| `--strap HEX`, `--reset-cause HEX`, `--efuse-regs F`, `--regs-init F` | reproduce a real chip's boot state (used by the differential tests) |
| `--efuse-user-data TEXT` | (S3) 1 to 32 bytes of text in eFuse BLOCK3 (BLOCK_USR_DATA), padded with zeros, as `espefuse burn_block_data BLOCK3` leaves it: a serial number, for example. Applied after `--efuse-regs` |
| `--efuse-hmac-key N:HEX` (repeatable) | (S3) a 32-byte key (64 hexadecimal digits, in the order of the key file) in eFuse BLOCK_KEY`N` (0 to 5) with purpose HMAC_UP, as `espefuse burn_key` leaves it: read-protected, so firmware reads zeros and only `esp_hmac_calculate` can use it. Use test keys: a command line is visible to other processes. Applied after `--efuse-regs` |
| `--no-reboot` | stop at the first chip reset instead of rebooting from ROM |
| `--flash-at OFFSET=FILE` (repeatable) | write a file into flash at a hex offset — a data partition's contents (the panel's `demo` partition takes `energydata.json`) |
| `--stub SYMBOL[=value]` (repeatable) | return `value` (default 0) immediately when execution reaches the function's entry; numeric function addresses require a `0x` prefix; accepts decimal, `0x` hex, `true` (1) or `false` (0); rejects invalid values |
| `--ble full` | experimental C3 register-level BLE controller; advertising, scanning and one virtual central; excludes `--ble` |
| `--ble-scan` | enable a virtual active scanner in C3 full mode; sends SCAN_REQ and observes guest-configured SCAN_RSP |
| `--ble-observe` | passive full-mode PDU log: half-microsecond timestamp, channel, type, AdvA, decoded AD and raw PDU |
| `--ble` | opt-in virtual BLE controller on S3/C3/C6; requires the matching application `--elf` |
| `--ble-nearby SPEC` (repeatable) | a Bluetooth LE device around the station, heard but not connectable: the guest's scans report it (ADV_SCAN_IND, plus SCAN_RSP for an active scan) next to the virtual peer — `name=Thermo,rssi=-60` (`name` 1 to 26 bytes, a Complete Local Name after the Flags; `adv` / `rsp` the advertising data / scan response as hex, at most 31 bytes each, `adv` instead of `name`; `addr` aa:bb:cc:dd:ee:ff, default a random static address derived from the data, a random one not with the reserved top bits 10; `type` random (default) or public; `rssi` -127 to 20 dBm or 127 for not available, default -60; a `name` cannot hold `,`, use `adv` for one that does); reported as scannable and not connectable (ADV_SCAN_IND); up to 32, each on an address of its own, needs `--ble` |
| `--wifi SPEC` (repeatable) | attach a virtual access point the WiFi blob hears, plus a virtual network (DHCP/ARP/ICMP/DNS/SNTP; station 10.0.2.15, gateway 10.0.2.2) — for example `ssid=demo,chan=6,psk=demo-password,bssid=02:00:00:00:00:01`. `password` and `pass` alias `psk`; unknown keys and invalid values are rejected. Open and WPA2-PSK networks both join end to end, on S3, C3, C6 and the classic ESP32 (docs/wifi-plan.md, docs/esp32c3.md, docs/wifi-c6-plan.md). `--hostfwd` publishes a guest TCP or UDP port on the host. Given several times, each spec is one more joinable access point (up to 8): every one beacons and answers probes, so a scan lists them all, and the station joins one at a time (associating with another leaves the first), e.g. `--wifi ssid=guest --wifi ssid=home,psk=home-pass`. Without `bssid` the first keeps 02:53:49:4d:00:01 and later ones derive a locally administered BSSID from their SSID; two access points may share neither SSID nor BSSID. All of them sit in front of the same virtual network, and the network's clock is the first spec's `epoch` (or `--net`'s); `epoch=` in a later spec is an error. A station with another passphrase is turned away as hostapd turns it away: message 2 of the handshake does not verify, so the access point sends message 1 again every second. An ESP-IDF station gives up when the fourth message 1 arrives, about 3 s after association: it deauthenticates itself and reports reason 15, `WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT` (a later attempt may report 205, `CONNECTION_FAIL`). A station that keeps waiting is deauthenticated by the access point with reason 15 (4-way handshake timeout) about 4 s after association (`--debug wifi-frames` shows "MISMATCH: dropped" for each message 2) |
| `--wifi-sta SPEC` | a virtual station that joins the guest's own access point (the guest in `WIFI_MODE_AP`, or `WIFI_MODE_APSTA` beside `--wifi`): `ssid=NAME[,psk=PASSPHRASE][,mac=xx:xx:xx:xx:xx:xx]` (`password` and `pass` alias `psk`, 8 to 63 characters; `mac` default 02:53:54:41:00:01). It follows the guest's beacons for that SSID, authenticates (open system), associates, takes the supplicant's side of the WPA2 four-way handshake when given a passphrase, then takes a lease from the guest's DHCP server and answers ARP for it. Joined, it sends a null data frame whenever it has sent the access point nothing for 8 s (or half the BSS Max Idle Period the access point gives, if that is shorter; a protected data frame if it requires protected keep-alives), so the guest does not disassociate it as inactive, and it renews its lease at T1 (unicast to the server), rebinds at T2 (broadcast) and starts again with DISCOVER at the lease's end. With the Ethernet relay on (`set_ethernet_relay`), a host program is that host instead, sending and taking the station's MAC; switched on while the station holds a lease, the station gives it up and does not renew it. The end-of-run line `[emu] wifi-sta:` gives its state, joins, lease and frame counts, and the keep-alives and lease renewals (rebinds among them) when there are any; the keep-alives are among the frames to the access point, so `87 frames to the access point, …, 81 keep-alives` is 87 frames, 81 of them keep-alives; `--debug wifi-frames` logs each step. It leaves a network it cannot join alone and says why in that line: WEP and WPA, WPA3-SAE only, and protected management frames required. It takes the access point's group cipher (CCMP or TKIP) and needs CCMP pairwise. It listens again after a refusal, a deauthentication or disassociation (to it or to every station), 3 s without a beacon, or a beacon whose timestamp is lower than the last one's, and stops after three refusals in a row with the same authentication or association status, until the guest reboots. A wrong passphrase is not a refusal: message 3 of the handshake never comes, the station gives up after 1 s and tries again a second later, so every 2 s or so for the whole run, with "wrong passphrase?" in the end-of-run line. `--wifi-sta` can be given once; alone, it is refused with `--net`, which configures `--wifi`'s network; and it is refused with a `mac` that is the BSSID of a `--wifi` access point. With the Ethernet relay on, frames the host program relayed that the station could not carry, because it left the access point after taking them, are counted in the end-of-run line. On the classic ESP32, S3, C3, C6 and S31 (each with `examples/wifi-softap`: joined, WPA2, a lease from the guest; not the P4, which has no WiFi of its own), open and WPA2-PSK networks. Beside `--wifi` (AP+STA) both are on the air: the guest's station joins `--wifi`'s access points and the network behind them (`--net` configures it) while the virtual station joins the guest's access point, and `--hostfwd` goes through the virtual station (docs/wifi-plan.md; `examples/wifi-apsta`). `--pcap` captures the Ethernet frames the station and the guest's access point exchange (docs/wifi-plan.md) |
| `--wifi-nearby SPEC` (repeatable) | a network around the station, heard but not joinable: a scan lists it with its channel, signal and security, joining it fails as out of reach — `ssid=Home,chan=1,rssi=-60,secure=1` (`chan` 1 through 14, default 1; `rssi` in dBm, default -60; `secure` 0 or 1, default 1; `bssid` optional, derived from the SSID otherwise); up to 32, each on a BSSID of its own, needs `--wifi`; one with an access point's SSID or BSSID is left out with a log line |
| `--net nat\|none[,epoch=S][,station=A.B.C.D]` | what the virtual network does with traffic it is not itself answering: `nat` (default; `user` is an alias) forwards TCP and UDP to the host's own network through ordinary sockets, `none` refuses it. `epoch=S` sets the network's clock at power-on (seconds since 1970, at most 4294967295): its SNTP answers are that plus emulated time, so a run that asks for the time is reproducible; without it the host's clock at the first answer fixes it. `epoch=` in the `--wifi` spec does the same. `station=A.B.C.D` leases the station that address in place of 10.0.2.15, with the gateway and DNS server on its /24 (.2 and .3, or .1 and .4 where the station is one of those), and an empty `--hostfwd` GUEST goes to it: `--net nat,station=192.168.1.50 --hostfwd tcp:192.168.1.50:8080-:8080` gives the guest the host's own LAN address, so the address and port it announces are the ones a device on that LAN connects to (docs/networking-howto.md). A unicast IPv4 address whose last byte is 1 to 254. Another mode or key is refused, with or without `--wifi` (`--net station=…` without `nat,` too) |
| `--hostfwd tcp:HOST:HOSTPORT-GUEST:GUESTPORT`, `--hostfwd udp:HOST:HOSTPORT-GUEST:GUESTPORT` | (repeatable) listen on the host and deliver accepted TCP connections as SYNs to the station, or the datagrams arriving at a UDP port: each sender's come from a gateway port of its own (10.0.2.2, or beside `--net`'s `station=`, 50000 up), and what the guest sends back there goes to that sender from HOSTPORT. Empty HOST binds 127.0.0.1; empty GUEST is the station, 10.0.2.15 or `--net`'s `station=`, and a GUEST off the station's /24 gets a note on its `[emu] hostfwd` line. Examples: `tcp:127.0.0.1:8080-:80`, `udp::5353-:3333`. Up to 8 listeners, TCP and UDP together. New UDP senders never push the guest's own UDP flows out of the NAT's table, and datagrams over 1472 bytes are dropped either way (docs/networking-howto.md). Requires `--wifi` and `--net nat`, or `--wifi-sta` (beside `--wifi` too, whatever `--net` says): then the forwards go to the guest's own access point from the virtual station's leased address (192.168.4.2 from ESP-IDF's SoftAP), once it has one, and an empty GUEST, or 0.0.0.0, is the DHCP server that leased it (192.168.4.1); a GUEST given is used as it is, so `--wifi`'s 10.0.2.15 reaches nothing there; the guest's own connections and datagrams to the station are not relayed. Beside `--wifi` the virtual station's NAT has its own end-of-run line, `[emu] nat (wifi-sta):`, before `[emu] net:` and the `[emu] nat:` of `--wifi`'s network |
| `--pcap FILE` | write every Ethernet frame the WiFi station sends and receives (what the virtual network, the NAT or the host relay sees, both directions) to a classic pcap: linktype 1 (Ethernet), microsecond timestamps in emulated time, flushed per frame so the file can be read during the run (`tcpdump -r`, Wireshark, dpkt-js). One capture of the station's traffic, however many `--wifi` access points; every chip with `--wifi`, and the co-processor's C6 on a P4 run. With `--wifi-sta` it holds what the guest's access point and the virtual station exchange, and beside `--wifi` the guest station's traffic too: both networks (10.0.2.0/24 and the guest's own) in one file, each frame from the guest or to it. The 4 bytes of the 802.11 FCS slot that end a frame the guest sends are left out, so both directions hold the Ethernet frame as it went on the wire. Requires `--wifi` or `--wifi-sta` |
| `--buslog FILE` | write the bus activity as text an LLM or a person can read without a waveform viewer: GPIO edges grouped per cycle with long idle gaps folded, the GP-SPI master transactions a panel driver sends, and one decoded run of bytes per CS pulse on a bit-banged panel (so a display's init sequence can be checked as text). Recording only happens with this flag, and is bounded: 200000 edges, 512 CS pulses, 4096 bytes, and the board's `[buslog]` report lines are printed only with it too. I2C stays on `--debug i2c` |
| `--trace-fn PREFIX` (repeatable) | log every call to functions whose name starts with PREFIX, with args and caller; append `$` for an exact name |
| `--regstat FILE` | write per-register access statistics (count, pc, symbol) at exit — for reverse-engineering |

### Persistent flash

Everything a guest stores in flash — NVS (WiFi credentials, its own settings), `otadata`, calibration, a
filesystem — lives in the same array the run boots from, so a one-shot `--flash-image` loses all of it at
exit: the next run starts from the same image again. `--flash-file F` makes the array a file:

- It is loaded at start when it already holds an image, so the run begins where the previous one ended.
  The image gets the check `--flash-image` gets: a bootloader or app built for another P4 silicon
  revision is refused (exit status 2).
- It is written back at exit, after the report, and also when `SIGINT`/`SIGTERM` interrupts the run (on
  Unix hosts; elsewhere, and for `SIGHUP`, a signal ends the run without a save): the
  loop is split into chunks of 16 M instructions — about 0.2 s of emulated work at native speed — so a
  signal is noticed within that grain, and a second signal of the same kind kills the process as it would
  without a handler (`SIGINT` followed by `SIGTERM` is still handled, and saves). The report then says
  `interrupted by a signal`, and the exit status is 130. A run without `--flash-file` is killed by a
  signal exactly as before. A signal the run was started with ignored (`nohup`, a background job of a
  script) stays ignored, with or without the file. A `--web` run uses the same loop: closing the page does not end it, and
  Ctrl-C ends it with a save. `--coproc` saves the P4's flash the same way. Under
  `--cooja` the file is written when the run ends, but no handler is installed, so a signal kills a Cooja
  run without a save. A `--board socket:` or `tcp:` run whose peer fails ends at once with exit status 1
  and no save; the file keeps the previous image. During a `--usb-host` script the signal is noticed only
  when the script ends.
- It is written atomically — a `.<name>.<pid>.tmp` file in the same directory, flushed and renamed over
  the target — so a killed run leaves the previous image, never half of one. A run killed during the
  write (a second signal, say) also leaves its `.tmp` file behind; it is never read back, and can be
  deleted. A symlink is followed: the file it points to gets the image. A file that exists keeps its
  permissions (`chmod 600` stays 600: NVS holds WiFi passwords). The directory is checked before the run
  starts, so a path that cannot be written fails at once (exit status 2) rather than after the run. A
  write that still fails at exit is reported, the other file (`--flash-out`) is still written, and the
  exit status is 1.
- Nothing locks the file: two runs on one file each write their own image at exit, and the last one wins.
- What the guest wrote is saved, not what the emulator patched: `--ble` writes its controller trampoline
  over the app's code in flash, and the saved image has the guest's own bytes there.
- The file is exactly the configured flash size (`--flash-mb`). A longer file is refused (exit status 2);
  a shorter one is padded with `0xff`, what an unwritten cell reads as.
- With `--flash-image` as well, the file wins as soon as it holds an image, because it is the state of the
  previous run; `--flash-image` then only seeds a file that does not exist yet. The `[emu] flash:` line
  says which source was used (`… (--flash-file)`, with `; --flash-image ignored` when both were given).
  `--bootloader`, `--ptable`, `--app` and `--flash-at` are written on top of either, so a run can refresh
  the firmware and keep the guest's settings.

`--flash-out F` dumps the array as the run left it and changes nothing about the run: a harness that wants
the final image of a one-shot run uses it, a harness that wants "configure once, then test" uses
`--flash-file`.

## Running
| Flag | Meaning |
| --- | --- |
| `--version`, `-V` | print `esp32sim <version>` and exit |
| `--help`, `-h` | print the usage line and exit |
| `--imu-motion N` | scripted IMU motion: 0 at rest, 1 the shared 30 s tilt, flip and shake script on guest time. Boards with an IMU model: `waveshare-amoled18-v2` and `waveshare-amoled175` (QMI8658, S3), `mosaico` (BMI270, S31; the two BMM150 magnetometers turn with it), and `custom` with `--device ...:adxl345`, `bma400`, `bmi160`, `bmi270`, `bmm150`, `qmc5883l`, `qmc5883p`, `lis2mdl`, `lsm303dlhc-accel`, `lsm303dlhc-mag`, `lsm6ds3`, `mpu6500`, `mpu6886`, `mpu9250`, `aht10`, `aht20`, `lis3dh`, `lis2dw12` or `aht21` — on a bare board the same script is sampled at `cycle / CPU_HZ`, so it moves on guest time like a preset board's |
| `--rtc-epoch S` | start the board's real-time clock set to S (Unix seconds, UTC, 2000 through 2099), as a board whose clock was set earlier and kept its battery: the oscillator-stop flag is clear and the first increment comes a second in. Emulated time runs it from there, so a run reads the same times every time. Without it the clock starts as a board without a battery does. Boards with a clock model: `waveshare-amoled175` (PCF85063A, S3); others refuse it |
| `--max-seconds S` | stop after this much emulated time, including all reboots; also applies to `--cooja` |
| `--max-insns N` | cap scheduler work across all reboots (details below); unavailable with `--cooja`, which uses `--max-seconds` |
| `--i2s-tone PORT:HZ:AMPLITUDE` | continuous RX sine on I2S controller 0 or 1; amplitude 0..1, for example `0:1000:0.5`; repeat for multiple controllers |
| `--mic-wav [PORT:]FILE` | a host WAV file as the microphone on I2S controller PORT (default 0): 16-bit integer PCM, mono or stereo (mono goes to both slots), any rate from 1 to 192 kHz, resampled to the firmware's RX rate by zero-order hold (no filter); other formats are refused. Played once from the first frame the receiver takes, then silence; repeat for several controllers |
| `--script F` | host actions at emulated times (below) |
| `--script-uart-crlf` | append `\r\n` instead of the default `\n` to the payload of every `uart0` and `uart1` command in `--script F`; `serial` commands are unchanged. This CLI option does not apply to scripts loaded through the web page or WebAssembly module, which continue to use `\n` |
| `--exit-on TEXT` | end the run as soon as UART0 or the USB-Serial/JTAG console prints TEXT (also when it arrives in two pieces), with exit status 0. A run given `--exit-on` that ends any other way exits with status 1 (124 at `--timeout`). TEXT is taken as written, without the escapes `--inject` reads. The text is matched from the start of the run, and on UART0 also while `--uart-tcp` carries it |
| `--timeout DURATION` | end the run after this much wall-clock time — `500ms`, `5s`, `6.5s`, `2m`, `1h`, a bare number is seconds — with exit status 124 (as coreutils `timeout`). The run stops as at `--max-seconds`, report included; `--max-seconds` counts emulated time instead |
| `--inject DATA`, `--inject-on TEXT` (both repeatable) | DATA into UART0's receive FIFO, with `\n`, `\r`, `\t`, `\\` and `\xNN` (00 to 7f) for control characters. The first `--inject-on` pairs with the first `--inject`, and so on, and holds it back until UART0 has printed TEXT; an `--inject` left without a trigger goes in at the start. They are action-script steps (`waituart0` without a timeout, then `uart0`), so the triggered pairs form one chain: each trigger is looked for after the previous payload went in, as the prompts of a dialogue come in turn. `--inject-on` is not available with `--script`, whose actions its waits would hold back: put `waituart0` and `uart0` lines in the script instead; a plain `--inject` goes in at the start alongside the script. TEXT is taken as written |
| `--uart-tcp HOST:PORT` | UART0's bytes both ways over a TCP socket, raw, to one client at a time: esptool and espefuse connect with `--port socket://HOST:PORT` (below). Port 0 picks a free port; the address is printed as `[emu] UART0 on tcp ...`. A second client waits until the first closes; without a client UART0's output is dropped. UART0 no longer goes to stdout, the USB-Serial/JTAG console still does. Implies `--realtime`, whose pacing step polls the socket |
| `--uart1-tcp HOST:PORT` | the same for UART1: a host script plays a serial device (a GPS, a modem) wired to the firmware's UART1, while UART0 stays on stdout (checked with IDF's `peripherals/uart/uart_echo` on the C3) |
| `--uart1-link listen:HOST:PORT\|connect:HOST:PORT` | UART1 wired to the UART1 of another `esp32sim` process, for a product with two chips: one side listens, the other connects, each waiting up to 60 s for the other. Port 0 picks a free port; the address is printed as `[emu] UART1 link listening on ...`. The socket has no authentication: use a loopback address. Both run in lock-step, swapping bytes every 1 ms of emulated time, so a chip that emulates slowly cannot fall behind its neighbour's timeouts and a run is reproducible. A byte crosses at the next exchange and then arrives at the receiver's line rate, the first one included; one that finds the 128-byte receive FIFO full is lost with RXFIFO_OVF, as on a wire. At most 1 MiB waits to arrive: firmware that goes on sending faster than its baud ends the peer's run with an error. Baud mismatches and other wires (GPIO) are not modelled. When one run ends, the other goes on alone. If the link breaks (the peer stops answering for 60 s, or is not an emulator) the run ends with exit code 1, its reports and files written; `--timeout` and signals also work while waiting for the peer. Not on the S31, whose UART1 takes no input, nor with `--uart1-tcp`, `--usb-host`, `--cooja` or `--coproc` |
| `--console usb\|uart0\|both\|all\|none`, `--console-prefix` | which consoles to print |
| `--realtime` | pace to wall time without the UI |
| `--web PORT [--web-dir DIR]` | browser UI (implies real time). With `--wifi` the page gets a Network panel: the station's Ethernet frames live (time, ↑ sent / ↓ received, a dissection summary from [dpkt-js](https://www.npmjs.com/package/dpkt-js) 0.1.0, vendored under web/vendor/dpkt-js and loaded when the panel is first opened or a row clicked; until then, length and hex), a filter, pause, clear, the dissection tree of a clicked frame and a pcap download of the frames the page received. They arrive as binary WebSocket messages `[5][dir: 0 sent, 1 received][emulated µs, u64 LE][frame]`, only while a page is connected; at most 512 frames or 1 MiB wait between pushes, the rest are dropped |
| `--cam-image F`, `--cam-fps N` | camera source for boards with a camera |
| `--cooja` (C6) | run as a Cooja-NG external mote: the lock-step NDJSON protocol on stdin/stdout, the guest console as `log` events, the 802.15.4 frames as `tx`/`rx`. Honors `--no-reboot` and `--max-seconds` (see [esp32c6.md](esp32c6.md), "Cooja-NG lock-step") |
| `--cooja-slice-us N` | how long a busy guest runs before asking csim to step it again (default 100; `hello.args.slice_us` overrides). A transmission reaches csim's medium at the end of the slice it started in, so this bounds how late it is |
| `--cooja-rx-timing start\|end` | what an `rx` at `t` is: the frame's start (default — csim hands a frame-consuming mote the frame when it starts: `t` is the first preamble byte, the SFD five byte times later, RX_DONE after the whole PPDU, the ACK 192 µs after that) or its end, complete at `t` |
| `--cooja-verbose` | narrate the exchange on stderr |

The legacy name `--max-insns` counts scheduler work, not total retired instructions. The
default scheduler charges one unit per core 0 instruction or idle cycle advanced; another
core does not add to that count. It checks the cap between scheduling rounds, so it may finish
the current round past the requested number. With an approximate cost model, it counts
scheduled events. Use `--max-seconds` for a predictable duration. The final execution report
separately lists the actual instruction count for each core.

### esptool over a socket

`--uart-tcp` puts UART0 on a TCP port, and with the strapping pins set for download mode the mask
ROM's UART download protocol is on it: stock esptool and espefuse drive the emulator as they drive a
board on a serial port, through pyserial's `socket://` (the QEMU-Espressif workflow). The socket is
raw: `rfc2217://` would send its telnet negotiation to the ROM as data.
The `--strap` value is the chip's own GPIO_STRAP: download boot is bits [3:2] = 0 on the S3, C3, C6
and P4 and bits [4:3] = 0 on the classic ESP32 (`components/soc/<chip>/include/soc/boot_mode.h`, IDF
v5.5.4), so `0x2` on the S3, C3, C6 and P4 and `0x3` on the classic ESP32.

```sh
esp32sim-c3 --boot rom --flash-mb 4 --strap 0x2 --uart-tcp 127.0.0.1:5555
# in another shell
python -m esptool --port socket://127.0.0.1:5555 --chip esp32c3 --before no-reset --after no-reset flash-id
python -m esptool --port socket://127.0.0.1:5555 --chip esp32c3 --before no-reset --after no-reset write-flash 0x10000 app.bin
python -m esptool --port socket://127.0.0.1:5555 --chip esp32c3 --before no-reset --after no-reset read-flash 0x10000 0x1000 back.bin
```

A socket has no DTR and RTS, so esptool cannot reset the chip into the bootloader: pass
`--before no-reset --after no-reset` (`no_reset` in esptool 4.x). With esptool v5 the stub it uploads
keeps running between commands, and the next command finds it ("Stub flasher is already running"). The
emulator holds emulated time to wall time while the socket is open (as `--realtime`), so the
UART runs at its baud rate in real time. Flash written this way lasts as long as the run,
unless `--flash-file F` keeps the flash in a file.

Checked with stock esptool v5.6.0 on all five chips (`chip-id`, `flash-id`, `write-flash` of 8 KiB
of random data with its hash verified, `verify-flash`, `read-flash` compared byte for byte), and
espefuse v5.6.0 `summary` on the C3; `idf.py flash` with `ESPPORT=socket://...` runs the same esptool
but was not tried. esptool v4.12 (the one ESP-IDF 5.5 installs) works with `--no-stub` (checked on
the C3). Its default stub faults when it unlocks the flash, on the C3 in `write_flash` and in the
return to the ROM that ends each command, on the S3 in that return: it hands the ROM a flash-chip
pointer whose status mask lies at an address the emulator does not map (0x3fce0008 on the C3,
0x3ffae284 on the S3), and the emulator raises a load fault there.

Where esp32sim differs from Espressif's esp-emu, whose flag names these follow:

- `--strap` is the chip's raw GPIO_STRAP value; esp-emu's `--strap-mode 0x02` means "UART download" on
  every chip and remaps it.
- `--exit-on` matches UART0 and USB-Serial/JTAG output, whichever console the firmware uses;
  `--inject-on` matches UART0 only and `--inject` writes UART0 only, the console UART.
- The `--inject-on` triggers are a chain, each looked for after the previous payload went in.
- `--timeout` exits with status 124; a run given `--exit-on` that never matched exits with 1.
- There is no `--control-tcp` (resets and flash operations over a second socket), and flash and eFuse
  changes are not saved back to a file at exit.

## Outputs
| Flag | Meaning |
| --- | --- |
| `--wav F` | audio captured from I2S (whichever controller played) |
| `--tft-png F`, `--gram-png F` | display frame (visible, scaled) / raw GRAM. A board with several panels writes the others next to F as `NAME-2.png`, `NAME-3.png`, and names them all at the end of the run |
| `--display-rotate 0\|90\|180\|270` | for a panel mounted turned: `--tft-png` saves the view turned that many degrees clockwise, a script's `touch` is a point of that view, and the `--web` page starts with it, as with its `?rotate=` (which still wins). `--gram-png` and the frames and touches on the web socket stay the panel's own. It is about the panel `--tft-png` saves, the first of several on `--board custom`. The page draws the Atech kit's TFT in a layout of its own, which does not turn. A board without a display refuses the option |
| `--no-dump` | skip the register dump at exit |
| `--adc PIN` | (repeatable) last completed ADC conversion on that GPIO: 12-bit raw count and generation |
| `--adc-raw PIN=COUNT` | (repeatable) a post-attenuation 12-bit count (0..4095) on that pad, before the first instruction |
| `--flash-out F` | the whole flash as the run left it (see [Persistent flash](#persistent-flash)) |

### PWM observation

`--pwm PIN` reports the GPIO-matrix PWM frequency in Hz and duty percentage when the run stops.
Repeat it to observe several pins. PIN is an unsigned 8-bit decimal number.
LEDC is supported on S3, C3, C6, P4 and the classic ESP32; MCPWM on S3, C6, P4 and the classic ESP32. During an LEDC hardware fade
it reports the duty in effect when the run stops.
A running timer with 0% or 100% duty still has a snapshot. "No supported running PWM" means
unrouted, disabled, paused or unsupported configuration; it does not imply a low GPIO level.
A paused hardware timer can hold its last level. This reports register-derived steady state,
not sampled edges. MCPWM dead time, carrier and extra generator actions are unsupported.

### ADC observation

`--adc PIN` reports the last completed conversion on that pad when the run stops: the 12-bit
raw count and the generation (zero until the firmware samples, then one step per completed
conversion). Repeat it to observe several pads. PIN is an unsigned 8-bit decimal number.
`--adc-raw PIN=COUNT` puts a post-attenuation count on the pad before the first instruction;
unsupported pins and counts above 4095 are refused. Voltage scripts (`adc`, `adcwave`) still
set the transfer-curve input; a script on the same pin replaces the raw count at its timestamp.
Pads, units and the voltage curve are in [peripherals.md](peripherals.md#host-adc-inputs).
"no ADC pad" means that GPIO is not an ADC input on this chip.

## Debugging
| Flag | Meaning |
| --- | --- |
| `--trace`, `--trace-from N` | per-instruction trace (from instruction N) |
| `--break PC` (repeatable) | stop at PC |
| `--watch ADDR` | stop when a word changes |
| `--peek ADDR,N`, `--disasm ADDR,N` | dump memory / disassemble at exit |
| `--profile` | top PCs by instruction count (single-steps, and keeps idle cores stepping: an idle core shows as a hot `waiti`) |
| `--profile-blocks` | time per function from the block path — full speed, no timing change; needs `--elf` for names |
| `--coverage`, `--coverage-file F` | block starts reached, per function; with a file, one `addr symbol` line each |
| `--irq-latency` | cycles from an interrupt line appearing at a core to the core taking it, per line; retains block execution |
| `--vcd F` | GPIO edges and interrupt lines as a VCD waveform (1 ps units); retains block execution |
| `--debug AREAS` | what the model prints: device names or prefixes (`spi`, `usb`, `i2c`, `wifi`, `gdma`, `sha`, `rsa`, `lcd_cam`, `sdmmc`, `usb_otg` for the USB-OTG core and the host's link; `usb` also takes USB-Serial/JTAG), `net`, `wifi-frames`, `aes`, `rom`, `mmio`, `rt`; also `ESP_EMU_DEBUG=a,b` |
| `--log-periph` | log the first access to every unknown peripheral register |
| `--no-jit` | run blocks through the interpreter instead of native code (AArch64 and x86-64 hosts on macOS and Linux compile blocks to machine code by default, and on Windows x86-64 the classic ESP32 and the S3 do); the two must produce identical results, so this is the oracle when something looks wrong |
| `--stop-after-exceptions N` | stop after N exceptions |
| `--regtrace F`, `--regtrace-from-pc PC`, `--regtrace-max N` | register trace file for `hw/compare.py` |

Environment: `ESP_EMU_DEBUG=wifi,spi,net` is `--debug` for every run (the older
`ESP_EMU_DEBUG_SPI`, `ESP_EMU_DEBUG_NET`, `ESP_EMU_LOG_ALL`, `ESP_EMU_RT_LOG`... still work as aliases).
`RV32_JIT=0` keeps the RISC-V chips' decoded blocks (C3, C5, C6, P4 and S31) but runs them through the interpreter
(`--no-jit` runs no blocks either), and `RV32_JIT_HOT=N` compiles a block after N whole runs instead of 32.
Both are read once per process. The RV32 JIT has AArch64, x86-64 (both on macOS and Linux) and WebAssembly backends;
on other hosts the blocks run without it. The Xtensa JIT (classic ESP32, S3) has the same three, and the x86-64 one on Windows too. On x86-64, `XTENSA_JIT_HOT=N`
compiles an Xtensa block at its Nth entry (default 32; 0 compiles it as it is decoded); a resumed
continuation after a budget cut counts as an entry. A value that is not a number from 0 to 65535 is
ignored and the default used. On AArch64 every block is compiled as it is decoded and the variable
has no effect.
`XTENSA_DIS_FILES=a.dis:b.dis` feeds the decoder equivalence test.

## Action scripts

One action per line, `<seconds> <cmd> [args]`; buttons/encoder are active low.

```
1.5  press btn1 150        # press for 150 ms (btn1, btn2, knob/sw, or a GPIO number)
2.0  release 16
2.5  gpio 17 0
3.0  knob cw 3             # 3 detents clockwise (ccw for the other way)
4.0  serial {"action":"set_note","value":"5"}
4.2  uart0 root              # a line into UART0's receive FIFO (also `uart1`): LF-terminated by default, CRLF with --script-uart-crlf
4.5  touch 450 30 1        # touch panel press at (450,30); `touch x y 0` releases; a fourth field is the contact (`touch x y 1 1` on a board whose controller reports two, such as `waveshare-amoled175`; other boards ignore it)
5.0  power key 1           # hold the power key (`power key 0` releases it); also `power usb <0|1>`,
5.2  power battery 3700 40 #   `power battery <mV> <percent>` and `power battery none`
5.5  stop
```

`touch` takes panel coordinates, pixels of the unscaled `--tft-png` frame. With `--display-rotate` they
are pixels of the turned view: with 90 on a 368×448 panel, `touch 0 0 1` presses the panel at (0, 447).
A point beyond the turned view's edge counts as on it.

`power` is for boards whose power management chip reports the battery, USB power and its key
(`waveshare-amoled175`, [boards.md](boards.md#power-on-the-amoled-175)). On any other board the
line is accepted and a message says that the board takes no such input when it is due.

`hw/wsdrive.py [port] [seconds]` drives the same inputs over the UI's WebSocket and reports
real-time keep-up (push gaps, lag, audio delivered); `hw/wsaudio.py [port] [seconds]` listens to the
UI's audio stream and reports sample counts/peak (how to check sound without listening).

### Cardputer ADV keypad

Use `keypad <key> <down|up>` with the `cardputer-adv` board. Key names are the
physical labels and ignore case. This script holds Fn while tapping A.

```text
0.4  keypad Fn down
0.6  keypad A down
0.8  keypad A up
1.0  keypad Fn up
```

### ADC inputs

Scripts accept `adc <gpio> <volts>` for a constant voltage and
`adcwave <gpio> <file> <rate_hz>` for voltage samples separated by whitespace or
commas. The waveform starts at the action's emulated time. A later input replaces
the previous source. S3 GPIO1–10 select ADC1 and GPIO11–20 select ADC2; C3 GPIO0–4
select ADC1 and GPIO5 selects ADC2; C6 GPIO0–6 select ADC1.

```
0 adc 1 0.5
0 waituart0 10 ADC READY
0 uart0 A
1 adc 1 1.0
1 uart0 C
2 adcwave 1 /tmp/adc-volts.txt 1000
```

`waituart0 <timeout_s> <text>` holds later actions until UART0 prints the text or
the timeout expires. Raw counts and completed-conversion observations are exposed
through the [host ADC API](peripherals.md#host-adc-inputs). `--adc PIN` prints the last completed
sample at exit; `--adc-raw PIN=COUNT` injects a 12-bit count before the run.

## USB host (P4, S3, S31)

`--usb-host FILE` plugs a host into the chip's USB-OTG port (the P4's high-speed one, the S3's
full-speed one) and runs FILE's commands in
order, one a line (`#` starts a comment), each taking the emulated time it takes on the bus while
the firmware runs, within the run's `--max-insns` and `--max-seconds` and its reboot policy
(`--no-reboot`, an app-mode Restart). The first command that fails ends the file, unless its line
starts with `?`: then the failure is logged and the file goes on. A failure that leaves no device
on the port drops the interface and the volume, as Linux's disconnect does. The run then goes on
to its time limit.
What each command did goes to stderr as `[usb-host] t=<seconds> ...`, and the end-of-run report
adds a `[usb]` line with the core's and the host's counts. A time is at most a day (86400000 ms),
a block count at most 65536 and a file at most 1 GiB; a larger value is a usage error.

| Command | What the host does |
| --- | --- |
| `attach [timeout_ms]` | VBUS on, wait for the device to connect (10 s), debounce 100 ms, port reset, GET_DESCRIPTOR, SET_ADDRESS, the configuration and strings, SET_CONFIGURATION |
| `detach`, `reset` | VBUS off; reset and enumerate again |
| `port-reset` | Linux's `usb_reset_device`: reset, GET_DESCRIPTOR(64), reset, SET_ADDRESS to the same address, the descriptors read and compared, SET_CONFIGURATION again |
| `suspend`, `resume`, `idle MS` | stop SOFs; drive resume for 20 ms; let time pass |
| `rate MBPS` | cap the host's bulk payload per microframe (a slower host) |
| `msc` | open the bulk-only mass-storage interface: GET MAX LUN, INQUIRY |
| `recovery linux`, `recovery bot` | how a transport error or a timed-out command is recovered: Linux v6.12 usb-storage's port reset, its class reset only if that fails (the default), or BOT 1.0's reset recovery |
| `timeout MS` | how long a command may take before the host aborts it (30000, sd's SD_TIMEOUT) |
| `inject vbus-off MS` | VBUS goes MS from now, whatever the host is doing then; a transfer in flight ends disconnected |
| `ready INTERVAL_MS TIMEOUT_MS` | TEST UNIT READY until it passes, REQUEST SENSE after each failure |
| `poll INTERVAL_MS MS` | TEST UNIT READY every interval for a while, as a host polls a removable drive; a NOT READY seen here or by `ready` drops the mounted volume |
| `capacity`, `mode-sense`, `prevent`, `allow`, `sync`, `eject` | READ CAPACITY(10), MODE SENSE(6), PREVENT ALLOW MEDIUM REMOVAL, SYNCHRONIZE CACHE(10) (a refusal is logged, not an error), START STOP UNIT with LoEj |
| `read LBA COUNT`, `write LBA COUNT BYTE`, `verify LBA COUNT BYTE` | READ(10) (its hash), WRITE(10) of one byte value (hex), READ(10) and compare |
| `mount`, `ls` | mount the FAT32 volume on the LUN (an MBR's partition or from LBA 0); list its root directory |
| `fat-write NAME BYTES CHUNK_KIB [GAP_MS] [FAT_EVERY]` | write an 8.3 file of test bytes into the root directory in a vfat-like order: the directory entry, the data in chunks, the FAT sectors (both copies) after every FAT_EVERY chunks (1), then the entry's size and cluster and FSInfo. Chunk i is due GAP_MS·i after the start, as a fixed-rate source produces them; the log gives the rate overall and over the second half, the worst lateness against that schedule and whether the host kept up (never a whole chunk behind) |
| `fat-read NAME` | read a file back; one this file wrote is compared with what it wrote |
| `uart0 TEXT` | a line into the firmware's UART0 (its console) |
| `cdc MS [TEXT]` | open the CDC-ACM interface (SET_LINE_CODING, DTR+RTS), send TEXT plus CR LF on its bulk OUT endpoint when given, and copy what the device sends to stdout for MS milliseconds |

`examples/usb_msc-p4/host.txt` writes a file, ejects the drive, polls it while the
example's application owns the card (MEDIUM NOT PRESENT) and takes it again.
`examples/usb_msc-p4/faults.txt` meets faults: a command that times out mid-transfer,
a port reset after an eject, and VBUS lost while a file is being written.

## Co-processor (P4)

`--coproc c6:KEY=VALUE,...` puts an ESP32-C6 on the P4's SDIO slot 1, wired as ESP-Hosted wires it
on the reference board (CLK 18, CMD 19, D0-D3 14-17, the C6's EN on GPIO 54), and runs the two
chips in lock-step on one clock ([esp32p4.md](esp32p4.md), "The co-processor"). The C6 boots
from its mask ROM at power-up; `--wifi` attaches the virtual access point to its radio and `--net`
the network behind it. Native only: the browser build has no co-processor.

```sh
esp32sim-p4 --flash-mb 2 --bootloader p4-bootloader.bin --ptable p4-ptable.bin --app wifi_station.bin \
    --coproc c6:bootloader=c6-bootloader.bin,ptable=c6-ptable.bin,app=network_adapter.bin,otadata=ota_data_initial.bin,stub=bb_init=0,elf=network_adapter.elf \
    --wifi ssid=esp32sim,psk=esp32sim-pass --max-seconds 6
```

| Key | Meaning |
| --- | --- |
| `bootloader=F`, `ptable=F`, `app=F` | the C6's images, at 0x0, 0x8000 and 0x10000 (`app` is required) |
| `otadata=F[@OFFSET]` | the OTA data partition's image, at 0xD000 unless an offset follows (hex) |
| `elf=F` (repeatable), `stub=SYMBOL[=value]` (repeatable) | the C6's symbols and function stubs, as `--elf` and `--stub` for a C6 run (a C6 radio run needs `stub=bb_init=0`) |
| `rom=F` | the C6's mask ROM ELF (default: `esp32c6_rev0_rom.elf` found as for `--rom`) |
| `flash-mb=N`, `mac=xx:..` | the C6's flash size (4) and efuse MAC (40:4c:ca:00:11:22) |
| `en=N`, `en=!N` | the P4 GPIO the C6's EN follows (54): driven low holds the C6 in reset, driven high or not driven (the pull-up) lets it run; `!` inverts the line |
| `slice-us=N` | the lock-step slice (10): how late, at most, the slave's SDIO interrupt reaches the P4 |
| `console=F` | write the C6's console to F instead of stdout |
| `fault=KIND@WHEN` (repeatable) | inject a fault on the SDIO link at a point the run fixes: `read-crc@N[:K]`, `read-timeout@N` (the Nth FIFO read fails after the slave gave its data, or at the block holding byte K), `reg-read-crc@N` (the Nth register-window read), `write-crc@N`, `write-nostatus@N` (the Nth FIFO write), `cmd-timeout@N`, `resp-crc@N` (the Nth command), `wedge@T` (the C6's CPU stops, its SDIO hardware answers on), `dead-bus@T`, `drop-irq@T` (one DAT1 edge unlatched), `spurious-irq@T+D`, `token-stall@T+D` (TOKEN1 shows no free buffer); T and D as `3.5s`, `200ms`, `1500us`. See [esp32p4.md](esp32p4.md), "Faults" |

Both consoles go to stdout a line at a time, in the order the slices produced them: the P4's as
they are (`[p4] ` in front with `--console-prefix`), the C6's UART0 with `[c6] ` in front. The
end-of-run report adds the C6's lines (`[c6] stop:`, its SDIO counts, its WiFi and network counts)
and `[cosim]` (slices, EN changes, P4 resets; when there are any, commands that found the C6
ahead of them, EN pulses too short to reset it, and each fault with the time it fired). `--debug sdio` prints the C6 slave's commands and DMA,
`--debug sdmmc` the P4 host's commands. `--max-seconds` is rounded up to a whole slice;
`--max-insns` does not apply.

## Virtual BLE

`--ble --elf firmware.elf` substitutes the controller lifecycle and legacy VHCI
functions on S3 and C3. On C6 it substitutes the transport the application links:
the native NimBLE transport for a NimBLE host, or the public VHCI functions
(`esp_vhci_host_send_packet`, `esp_vhci_host_register_callback`) for a Bluedroid
host; an ELF with both gets the native one. The guest host and sketch remain unchanged.
An emulator-created FreeRTOS task delivers controller packets through guest
callbacks. S3 uses the windowed Xtensa ABI; C3 and C6 use RV32IMC. Unstripped controller,
VHCI, task and BSS symbols are required on S3/C3. C6 requires native transport,
NPL and mbuf allocator symbols for NimBLE, or the VHCI functions, `calloc`,
`xTaskCreatePinnedToCore` and `vTaskDelay` for Bluedroid; when neither set is
complete, the error names what each lacks. Its Arduino board image needs `--flash-mb 8`;
an ESP-IDF example runs on the default size, IDF only warning that the detected flash is larger
than its image header; `--flash-mb 2` matches IDF's default 2 MB header.
C6 is **ESP-IDF 5.5.x only**. Enable reads `esp_app_desc.idf_ver` from the application
ELF and refuses missing, malformed or other versions before installing hooks.
Its native transport uses that version's `os_mbuf` layout and NPL initialization.
Its VHCI delivers each packet, H4 type byte first, from a buffer the callback must
copy, as IDF 5.5's `hci_driver_vhci_controller_tx` does, and never calls
`notify_host_send_available`: `esp_vhci_host_check_send_available` stays the
guest's own, which answers true.
S3/C3 accept builds exposing the required VHCI/lifecycle symbols, controller BSS
and function sizes; there is no IDF version gate. Enable takes the mode of the
config given to init, as IDF does: BLE (1) on S3/C3, whose init takes nothing
else, and 1, 2 or 3 on the classic ESP32 ([esp32.md](esp32.md)). Arduino 3.3.8
with IDF 5.5.4 is validated, and on C6 ESP-IDF 5.5.4's and 5.5.5's unchanged Bluedroid `gatt_server`,
`gatt_client` and `gatt_security_server` examples (EX275 in [experiments.md](experiments.md)).
IDF 4.4 Bluedroid is unsupported and fails with a missing-symbol error.
Other IDF releases have not been validated.

VHCI transmit packets may also reside in mapped PSRAM: on the S3, as used by
StopWatch's ESP-IDF 6.1 build with external NimBLE allocation, and on the
classic ESP32 with `--psram-mb 4`, as Bluedroid built with
`CONFIG_BT_ALLOCATION_FROM_SPIRAM_FIRST` sends them. Every page must map to
installed PSRAM, and on the classic ESP32 the cache must be able to read it;
flash, invalid mappings and out-of-range packets are rejected. The controller
task trampoline and its receive buffer still require internal controller BSS.

`[ble]` output reports advertising data and discovered GATT handles. Script commands
use seconds like the other script actions. For example:

```text
0.5 ble connect
0.6 ble discover
1.0 ble read 0x0010
1.1 ble write 0x0010 68656c6c6f
```

Use handles reported by discovery. `ble subscribe CCC_HANDLE` writes notification
enable to a discovered client configuration descriptor. `ble write-cmd HANDLE HEX` sends an ATT
Write Command, which has no response, so the next command does not wait for one (`[ble] write command
handle=…`). Commands are validated when
CLI arguments are parsed, before loading the ROM, and require `--ble`. `connect` waits for guest advertising;
ATT commands wait for the connection and run in order, with one request outstanding.
At exit, the CLI reports the number of queued or in-flight commands still pending.
Writes are limited to 20 bytes. A scanning guest sees a virtual
peripheral named `esp32sim` advertising the Battery Service.

This models one unencrypted LE link, legacy advertisements and ATT MTU 23.
It does not model RF, pairing, physical connection timing or the controller's
registers. Unsupported HCI commands return Unknown Command. The controller reports LL
Privacy and keeps a 10-entry resolving list with an ESP32-S3 controller's statuses, so a host
stack can set up controller privacy; it resolves no addresses and makes no resolvable private
address. The callback task
and its storage stay allocated until reboot. C6 initializes the guest NPL support
and a heap-backed mbuf pool; it uses no controller BSS reservation. Cost-model execution
does not support function substitutions; reported cycle time is not radio timing.

With `--ble`, the trampoline over `esp_bt_controller_init` is in the flash only while the hooks are
live: a reset puts the guest's code back, and saved images (`--flash-file`, `--flash-out`) hold the
guest's code. What a library host's flash writes do there is in `SocBus::write_flash` and
[decisions.md](decisions.md) ("BLE controller substitution").

#### Raw ATT for an external client

`ble att PDU` sends one ATT PDU (1 to 517 bytes, hex) unchanged to a guest
peripheral. The first one starts a raw ATT session on the link: from then on
everything the guest sends on the ATT channel goes to the external client as it
was sent, including errors such as Insufficient Authentication and requests of
the guest's own (an MTU exchange, which the client answers). The client runs the
GATT procedures. The session owns the link's ATT until the link ends: scripted
`discover`, `read`, `write` and `subscribe` are refused while it runs or while
an `att` waits in the queue, and an `att` queued behind scripted commands waits
for them. The peer keeps one request of the client's outstanding (Core 5.4 Vol 3
Part F 3.3.2): commands queue behind it and the next request waits for the
guest's response. Commands also wait while the guest has 32 ACL packets it has
not read: the next PDU goes out as the guest reads, so Write Commands or
notifications sent faster than the guest reads do not pile up. At most 128
commands wait; the next is refused with `BLE command queue is full`. Answers to
the guest go out at once, whatever the client has outstanding or the guest has
not read, as do the controller's HCI events, and unchanged once checked against
what the guest has outstanding: a response or Error Response to the guest's
request, or `att 1e` (Handle Value Confirmation, the opcode alone) to its
indication. Raw mode does not confirm
indications for the client, so the guest sends its next indication only after
the client confirms. PDUs above the 251-byte ACL data length reach the guest as
HCI fragments. The peer's security manager still answers Pairing Not Supported.
The raw seam adds no keys, no encryption and no authentication bypass: what a
guest requires of its client it still requires, over ATT.

A link ends by `ble disconnect` (Remote User Terminated Connection), by the
guest, by the guest's HCI reset, or by a guest reboot or controller deinit. Each
end is a `[ble] disconnected` line, and it ends the raw session: the requests
outstanding in both directions and the session's queued PDUs go, while a queued
`connect` and scripted commands wait for the next link. A new link starts in the
ordinary scripted mode with MTU 23.

The guest's side arrives in order as `ble::peer::AttEvent`: a PDU, the end of
the link, or a count of events lost. A host claims them before its first `att`
(`Session::claim_att`, `Soc::ble_att_claim`) and takes them with
`Session::take_att` or `Session::deliver_att` (`Soc::ble_att_deliver`), which
leaves an event the host cannot take yet first in line. Claimed events wait for
the host in a queue of 128 places, loss counts included; the events of a link
that has ended stay in order, its end last, across a guest reboot too. While the
host falls behind, the controller withholds the guest's ACL buffer credits
(Number Of Completed Packets), so its host stack congests as on a busy link and
its next notification fails for lack of buffers rather than being lost here. A
guest that sends only on its credits loses nothing unless its host leaves link
after link unread; one that ignores them loses PDUs once the queue is full,
counted in a `Dropped` event, and the end of a link is always reported. A
scripted link's credits are never withheld. The rustdoc of `AttRx` in
`esp-soc/src/ble/peer.rs` gives the exact counts. Without a host, as in a CLI
script, the events are `[ble] att-rx HEX` lines in order with the other lines
(`att-rx disconnected` for the end) and never congest the guest.

With `--web`, a page sends `{"t":"ble","command":"att 0a0300"}` (any `ble`
script command) and gets `{"t":"ble-command","ok":true,"error":""}`. Its first
valid `att` makes it the host before the command runs, so the guest's answer
cannot reach the `[ble]` lines first; an `att` refused as malformed makes it
nothing. It receives the guest's ATT as
`{"t":"ble-att","pdu":"0b68656c6c6f"}`,
`{"t":"ble-att","event":"disconnected"}` or
`{"t":"ble-att","event":"dropped","count":N}`. An event leaves the peer only
when every connected page has room for it in its queue (256 frames, shared with
the display and audio frames, which are dropped as before when it is full): a
slow page congests the guest as a busy link does, and while no page is
connected the events wait for the next one. The web server listens on the
loopback interface only.

`--ble full` selects the experimental C3 link-controller register model and excludes
`--ble` HCI substitution. It runs the original guest controller without ELF hooks.
It implements initialization, clock capture, timer IRQs and legacy advertising on
channels 37–39. Completion IRQs let the guest schedule its next event. `--ble-observe`
logs to stderr emitted ADV_IND, ADV_NONCONN_IND or ADV_SCAN_IND packets as `[ble-air]` lines;
`hus` is modeled time in half-microseconds. `[ble-config]` reports configured
SCAN_RSP data separately; a passive observer cannot elicit that response. The queue
holds the latest 1024 observations and reports dropped entries when polled.
`--ble-scan` enables active SCAN_REQ/SCAN_RSP exchanges through guest RX descriptors.
Use script commands `ble connect`, `ble read-uuid SERVICE CHARACTERISTIC`,
`ble central-stop`, and `ble disconnect`. The last sends LL_TERMINATE_IND;
`central-stop` silences the central so the guest supervision timer can expire.
A `read-uuid` sent between `central-stop` and that timeout is queued on the
silent link and lost; send it after the next `connect`. The other `ble` commands (`discover`, `read`,
`write`, `write-cmd`, `subscribe`, `att`) are HCI `--ble`'s: with `--ble full` a script that has one
is refused when the arguments are parsed (`command requires HCI --ble`).
For example, pass this file with `--ble full --script connection.txt`:

```text
0.5 ble connect
0.7 ble read-uuid 4fafc201-1fb5-459e-8fcc-c5c9c331914b beb5483e-36e1-4688-b7f5-ea07361b26a8
3.1 ble central-stop
```

The model supports one unencrypted 1M CSA#1 link, a fixed 30 ms interval and
2 s supervision timeout, default ATT MTU 23 and no L2CAP fragmentation. It replies
to LL_VERSION_IND even without an ATT request. Pairing, CSA#2, PHY updates and
optional LL procedures are unsupported. Register meanings and packet timing
remain inferred/model choices. [EX213 evidence](evidence/ble-c3-connection/README.md)
separates the historical probe-b field checks from unvalidated RF timing.

## Live camera input

For classic ESP32 use `--chip esp32 --board ai-thinker-cam --cam-image image.bmp`
(BMP or PPM). This is a still source for OV2640 raw RGB565/YUV422 capture,
with fixed approximate 10 FPS. A baseline JPEG file (`--cam-image photo.jpg`) is
delivered verbatim to `PIXFORMAT_JPEG` firmware when its size equals the configured
frame size; a malformed or non-baseline one is a usage error, and one of another
size yields no frame (one `[camera] JPEG output` notice). Adjustable classic
frame cadence is unsupported. The public-driver fixture and
complete command are in [esp32.md](esp32.md#the-camera---board-ai-thinker-cam).
The live stream, crop and adjustable FPS description below applies to the S3
`waveshare-cam`, not the classic model.

On `--board waveshare-cam`, `--cam-stream PATH --cam-size WIDTHxHEIGHT` reads
consecutive RGB24 frames with no headers or row padding. Use `-` for stdin or a FIFO
path for a producer in another process. Streaming enables real-time pacing, keeps only
the latest complete input, and retains the last image at EOF. A truncated frame reports
an error and leaves the previous image intact. This is a live source only: regular
files are read as fast as possible, so the frames observed by firmware are not
deterministic. Use `--cam-image` for deterministic still input. FIFO opening runs
on the reader thread and never blocks emulator startup or shutdown. Input dimensions
share the browser limit: an equivalent RGBA message must fit 8 MiB. This limit also applies to `--cam-image`. `--console` still selects firmware console output.

For a macOS webcam, choose a video device with
`ffmpeg -f avfoundation -list_devices true -i ''`, then replace `0` below with its index:

```sh
ffmpeg -f avfoundation -framerate 10 -video_size 640x480 -i '0:none' \
  -an -pix_fmt rgb24 -f rawvideo - |
  target/release/esp32sim --board waveshare-cam --boot rom \
    --rom "$ROM" --bootloader "$BOOTLOADER" --ptable "$PTABLE" --app "$APP" \
    --cam-stream - --cam-size 640x480 --no-dump
```

The firmware programs the OV5640 through SCCB. The model crops its sensor-array
window, scales to its output dimensions with nearest-neighbour sampling, and emits
RGB565 MSB first, YUYV422, or grayscale Y8. `--cam-image` still loads BMP or PPM;
a live frame replaces that image through the same board hook. Without a host image,
the configured sensor supplies black frames so firmware can initialize. `--cam-fps` controls
emulated capture cadence independently of host updates. JPEG encoding and RAW Bayer
are unsupported and produce no frame. Optical black pixels, ISP offsets, binning,
mirror/flip, exposure and sensor clock calibration are not modeled.

Camera crop/scale does not model ISP offsets (0x3810–0x3813), mirror/flip
(0x3820/0x3821), or binning. Typical driver settings can differ from the sensor
by about 2.5% horizontally and 1.6% vertically; mirror/flip is not applied.

On classic ESP32, `touchpad <gpio> <0|1>` drives a capacitive pad separately
from the panel's `touch <x> <y> <0|1>` action. For example, `0 touchpad 4 1`
applies a touch at time zero. `adc` and `adcwave` also support classic ADC pads.

## I2S microphone input

Standard I2S RX supports 16/24/32-bit mono or stereo, and TDM RX up to 16 slots (the S3, C3 and C6
allow 128 bits in a frame, `I2S_LL_SLOT_FRAME_BIT_MAX` in IDF v5.5.4's `i2s_ll.h`: 8 slots of 16 bits), on
S3 controllers 0/1, C3/C6 controller 0 and S31 controllers 0/1 (through the AHB-GDMA).
S3, C3 and S31 also run the full-duplex slave RX on the TX clock, as ESP-IDF sets it
up when TX and RX share a port. S3 controller 0 also accepts PDM-to-PCM RX at 16 bits.
`--i2s-tone 0:1000:0.5` supplies a continuous 1 kHz sine at half full scale;
`--mic-wav 0:speech.wav` plays a recording once; omit both for silence. The
source survives software resets.

In TDM the stereo pair repeats over the slots: left on slots 0, 2, 4..., right on 1, 3, 5....
An ES7210 sends MIC1, MIC3, MIC2, MIC4 in slots 0 to 3, so on a board that wires the
speaker reference to MIC3 the left channel is the voice and the right one the echo
reference. Give such a board a stereo file with a silent right channel: a mono file
puts the voice on the reference too, and the echo canceller removes it.

Rust hosts use `SocBus::i2s_input(port)` to access `PcmInput`. `push(&[[left, right]])`
queues signed 16-bit stereo frames at the firmware's programmed sample rate.
For mono input, duplicate each sample into both lanes. `push` returns the number
accepted, up to a queue limit of 65,536 frames; retry the remaining frames later.
`clear()` removes queued data and disables the tone. Empty queues read as zero.
Queued input pauses while RX or its DMA channel is stopped, including during reboot.
Each 16-bit input sample is the top 16 bits of the guest's sample, low bits zero.
32-bit RX writes 4 bytes per sample. 24-bit RX writes 3 bytes per sample, the size
ESP-IDF allocates, unless the firmware sets RX_24_FILL_EN (RX_CONF bit 16), which
pads each sample to 4 bytes. An unprogrammed RX_EOF_NUM uses the hardware reset value 0x40.

Input attaches to a controller at the PCM/DMA boundary. It does not simulate GPIO
wiring, serial bit timing, or PDM filter response. Raw PDM, external slave clocks,
companding, and reversed bit/byte order are unsupported.
C3/C6 and S3 controller 1 have no hardware PDM-to-PCM converter, so their raw PDM
mode does not consume this PCM source. Existing I2S TX capture is unchanged.

### Independent source clocks

Rust hosts attach the shared source bank with `SocBus::attach_pcm_sources()` and
append `PcmSource` values to its `inputs` slot vector. Each source names `PcmPins::I2s`
with BCLK/WS/data pins, or `PcmPins::Pdm` with clock/data pins, and a rate from
8 to 96 kHz. Pushes retain the newest two seconds. Call `attach_pcm_sources()`
before each push or slot edit; it synchronizes the bank's clock (on S3 it also
flushes deferred ticks). `SocBus::pcm_sources()` is read-only: it returns the
attached bank as of its last synchronization, or None, and changes nothing.
Queues advance during RX/DMA stalls and survive resets. Matrix routes select the
lowest matching slot; a matched source that underruns produces silence. A receiver
whose route matches no slot keeps its per-controller input, so `--i2s-tone` and
`i2s_input` pushes keep working with a bank attached. `tone()` is rejected on a
routed source; push generated frames instead.

Routing matches the RX BCK/WS output signals only. In ESP-IDF full-duplex standard
mode the later-initialised channel becomes the slave and the BCK/WS pins usually carry
the TX output signals (IDF v5.5.5 `esp_driver_i2s/i2s_std.c`, lines 214–237 and
292–297). Such a duplex codec setup matches no routed source and reads its
per-controller input instead. This
models matrix selection and PCM samples, not IO_MUX, pad enable, serial edges or
PDM filtering.

For ADC audio, attach `AnalogSource::Stream(stream.clone())` through `analog_set`.
Create `AnalogStream::new(rate, bias_volts, cycles)` and push finite `f32` volts
with `push(samples, cycles, CPU_HZ)`. For exact 12-bit counts, create
`AnalogStream::new_raw(rate, bias_count, cycles)`, attach it as
`AnalogSource::RawStream`, and call `push_raw(samples, cycles, CPU_HZ)`.
Stream rates are 1 Hz to 96 kHz, so slow sensor streams work too.
Invalid samples leave queue and time intact. Push between emulator runs at the
bus's current cycle count. Conversion uses `AnalogInputs.cpu_hz`. Buffers retain
two seconds, drop oldest samples on overflow, and hold the last value on
underrun. Both forms preserve main's completed-conversion observation counters.
