# Peripheral coverage

Legend: **full** = everything the IDF/Arduino drivers use; **partial** = the paths exercised
so far; **stub** = accepts writes, returns plausible reads; **—** = not modelled (unknown
registers are logged with `--log-periph`).

ESP32-S3 peripheral MMIO reads and writes must be aligned 32-bit accesses. Byte and halfword accesses raise a prohibited-access fault before any device side effect; unaligned word accesses raise an alignment fault. This is the emulator policy for unsupported accesses, not a claim about every silicon PMS configuration.

| Block | Base | Status | Modelled |
| --- | --- | --- | --- |
| Interrupt matrix (per core) | 0x600C2000 | full | source→line mapping for both cores, level lookup |
| System / sensitive / APB_CTRL | 0x600C0000… | partial | core-1 release/reset, cache enables, clock regs as stubs |
| Cache MMU | 0x600C5000 | full | 512 entries, flash and PSRAM pages, invalid entries fault |
| SPI0/SPI1 (flash controller) | 0x60002000/3000 | full | user commands, JEDEC (size follows `--flash-mb`), read/program/erase, status/QE; `--flash-octal`: a Macronix octal flash, SPI / STR OPI / DTR OPI by its CR2, 16-bit commands |
| Octal PSRAM (on SPI1 CS1) | — | full | mode registers MR0–MR8 (MR2 density from `--psram-mb`), sync read/write, `--psram-mb` |
| efuse | 0x60007000 | partial | MAC, chip revision, defaults; `--efuse-regs` loads a dump, `--efuse-user-data` and `--efuse-hmac-key` fill BLOCK3 and the key blocks; read-protected key blocks read as zero. Programming by the firmware is not modelled |
| RTC_CNTL | 0x60008000 | partial | reset cause, slow-clock time, SW resets, RTC watchdog reset stages, feed and write protection; watchdog interrupt raw status is set but not routed to the CPU; deep sleep (SLEEP_EN with DIG_PWC.DG_WRAP_PD_EN) parks both cores until the RTC timer alarm wakes them with DEEPSLEEP_RESET and SLP_WAKEUP_CAUSE, RTC memories kept. Light sleep and the other wake sources are not modelled ([model](../esp-periph/src/rtc_cntl.rs)) |
| systimer | 0x60023000 | full | 2 units, 3 targets, one-shot/periodic |
| Timer groups 0/1 | 0x6001F000/20000 | partial | timers 0/1 with alarm, auto-reload and interrupts; timer-group watchdog registers are stubs and never fire ([model](../esp-periph/src/timg.rs)) |
| GPIO / IO_MUX | 0x60004000/9000 | full | out/enable/input, pin matrix in/out selects, edge/level interrupts, strap; IO_MUX pads start at their reset values (drive, input enable, pulls), as on the C3, C6 and classic chip ([evidence](evidence/io-mux-reset/README.md)) |
| UART0/1/2 | 0x60000000… | partial | TX straight to the console (FIFO count 0, TX-done/empty raised); a 128-byte RX FIFO fed from the page keyboard and scripts, rxfifo_cnt in STATUS, RXFIFO_FULL as a level against the CONF1 threshold, RXFIFO_TOUT after rx_tout_thrhd bit times of idle line with bytes waiting ([uart.md](uart.md)), overflow flagged, rxfifo_rst honoured |
| USB Serial/JTAG | 0x60038000 | full | TX/RX FIFOs, interrupts (IDF console and Arduino `Serial`) |
| I2C0/I2C1 | 0x60013000/27000 | full | IDF `i2c_master` command list, FIFOs, NACK/END/COMPLETE interrupts |
| GDMA | 0x6003F000 | partial | out-channels (I2S0/I2S1) and in-channels (CAM); memory-to-memory channel pairs (MEM_TRANS_EN) for the transaction-based `esp_async_memcpy` of IDF v5.4, which starts both channels for each copy: the copy lands in one round, IN descriptors written back (length, owner, SUC_EOF), IN_SUC_EOF_DES_ADDR set, a CPU-owned descriptor parks that side, faults and runaway walks raise DSCR_ERR. The IDF v5.1 ring driver kicks each copy with RESTART, which this model rewinds to the LINK address, so it copies once and stalls; descriptor walk, DONE/EOF/TOTAL_EOF |
| I2S0 / I2S1 | 0x6000F000/2D000 | partial | TX: frame rate derived from the clock tree (source, integer + fractional MCLK divider, BCK divider, slot width and count), 16-bit stereo capture to PCM; RX: standard mode and TDM up to 16 slots, 16/24/32-bit from host PCM, also as the full-duplex slave on the TX clock (`--i2s-tone`, `SocBus::i2s_input`) into GDMA, PDM-to-PCM on I2S0 ([cli.md](cli.md#i2s-microphone-input)) |
| RMT | 0x60016000 | partial | TX channels: symbol RAM, clock divider, end marker, done interrupt; RX — (the C6 receives, [esp32c6.md](esp32c6.md)) |
| LCD_CAM | 0x60041000 | partial | camera engine (start/reset, VSYNC, frame pump from GDMA RX) and the LCD RGB/DPI engine (timing/clock registers, frame pump into GDMA TX, LCD_VSYNC); i8080 LCD mode — |
| SHA | 0x6003B000 | full | SHA-1/224/256/384/512, block and GDMA modes (bootloader image verification, TLS certificate digests) |
| HMAC | 0x6003E000 | partial | upstream HMAC-SHA256 with an eFuse key of purpose HMAC_UP (`esp_hmac_calculate`), done at once ([model](../esp-periph/src/hmac.rs)); the downstream purposes (DS, JTAG) report a configuration error |
| AES | 0x6003A000 | partial | block and DMA modes, ECB/CBC/CTR/OFB, all key lengths (mbedTLS, WPA2 group-key unwrap); hardware GCM — |
| RSA/MPI | 0x6003C000 | full | large-number multiply, modular multiply and modular exponentiation up to 4096 bits, polled or interrupt-driven (every mbedTLS public-key operation) |
| WiFi MAC | 0x60033000 | partial | TX queues, RX descriptor ring, interrupt events, TSF, filters — enough for scan/auth/assoc/data with the unmodified blob (docs/wifi-plan.md) |
| RNG | 0x6003B000 | full | random words |
| regi2c / I2C_MST (PLL, RF analog) | 0x6000E000 | stub | reads back what was written; BBPLL and pkdet calibration-done bits set |
| GP-SPI2 / GP-SPI3 master | 0x60024000 / 0x60025000 | partial | CPU-driven command/address/data phases; board MISO responses (host 2 or 3 to the board model); bounded GDMA TX descriptor completion (SPI2 on GDMA trigger 0, SPI3 on trigger 1; the experimental wire timing is SPI2's only); with DMA_RX_ENA the board's MISO bytes go to the GDMA IN channel of the same trigger, ending with SUC_EOF on the descriptor holding the last byte, and W0..W15 are left untouched |
| PCNT | 0x60017000 | partial | 4 units × 2 channels, pos/neg/ctrl modes via the GPIO matrix, limits/thresholds/zero events, counter reset/pause (`esp-periph/src/pcnt.rs`, also on the C6, the P4 and the classic ESP32's eight units); the glitch filter (FILTER_EN/FILTER_THRES, which IDF's `pcnt_unit_set_glitch_filter` sets: every edge counts), the P4's step counter (CHANGE_CONF) and reset-pad inputs — |
| LEDC | 0x60019000 | partial | timers, fractional dividers, duty latching, hardware fades (DUTY_SCALE every DUTY_CYCLE periods, DUTY_NUM steps, DUTY_CHNG_END at the last; the C6 and P4 run up to 16 gamma ranges), interrupts and GPIO-matrix output on the S3, C3, C6, P4 and classic ESP32; HPOINT and the overflow counter — |
| MCPWM0/1 | 0x6001E000/2C000 | partial | up-counting timers, compare latching, simple generator actions, interrupts and GPIO-matrix output (the same model on the C6, both P4 groups and both classic groups); sync, capture, fault, carrier and dead time — |
| TWAI | — | — | |
| USB-OTG | 0x60080000 | partial | the full-speed DWC2 core in device mode with buffer DMA ([model](../esp-periph/src/usb_otg.rs), shared with the P4; esp32p4.md, "USB"), interrupt source 38, and `--usb-host`'s host on the cable. The internal PHY follows RTC_CNTL_USB_CONF (SW_HW_USB_PHY_SEL, SW_USB_PHY_SEL) or eFuse USB_PHY_SEL: the host sees the core only while the PHY is the core's, and USB-Serial/JTAG gets no SOFs then. DMA reaches internal SRAM only; slave (FIFO) mode and host mode are not modelled |
| SDMMC | 0x60028000 | partial | the DesignWare host with its IDMAC and `--sd`'s card ([model](../esp-periph/src/sdmmc.rs), shared with the P4; esp32p4.md, "SD card"), interrupt source 30. The S3 routes SD through the GPIO matrix, so the card answers on the first slot whose clock (SDHOST_CCLK_OUT_1/2) reaches a pin; CDETECT and WRTPRT read the matrix's card-detect and write-protect inputs. Commands and data take no bus time (no `--sd-timing`: the SDMMC clock tree is not decoded); DMA reaches internal SRAM only |
| WiFi baseband/PHY/RF, BT | — | — | radio registers are faked, not modelled; see wifi-plan.md |

CPU-side: full base ISA, FPU (single precision), MAC16, booleans, PIE (all esp-dl/esp-dsp
ops; FFT/GPIO/s32 corners decode but are not executed).

## Board I2C devices

[M5PM1 and M5IOE1](m5-i2c.md) implement the StopWatch firmware's register
accesses, battery inputs, observable shutdown request and OLED/touch power-reset
signals. They are reusable devices, not a registered StopWatch board.

## Host ADC inputs

`SocBus::analog_set(pin, AnalogSource)` supplies volts, as a constant or an emulated-time
waveform. `SocBus::adc_set_raw(pin, raw)` supplies a post-attenuation 12-bit count instead.
The last setter wins. Raw input bypasses the voltage curve and attenuation. Counts above
4095 and unsupported pins return `false` without changing the input.

`SocBus::adc_observation(pin)` returns `Some(AdcObservation { generation, raw })` for an
ADC pad and `None` for other pins. Generation starts at zero, advances once when a
conversion completes, and wraps at `u64::MAX`. Reading a register or changing the input
does not advance it. Host sources and observations survive a software reboot.
`--adc PIN` prints that snapshot at exit; `--adc-raw PIN=COUNT` is `adc_set_raw`.

| Chip | ADC1 pads | ADC2 pads | One-shot controller |
| --- | --- | --- | --- |
| S3 | GPIO1–10 | GPIO11–20 | SENS `SAR_MEAS1_CTRL2` and `SAR_MEAS2_CTRL2` |
| C3 | GPIO0–4 | GPIO5 | APB_SARADC `ONETIME_SAMPLE` |
| C6 | GPIO0–6 | None | APB_SARADC `ONETIME_SAMPLE` |

Conversions complete immediately on the START rising edge. Holding START high does
not repeat a sample. C3 and C6 implement read-only data, raw and masked done status,
and write-one-to-clear done bits. S3 keeps #165's ADC1 register and voltage behavior.
C3 ADC2 is modeled at the register level; Arduino's supported ADC2 use depends on its
IDF configuration and silicon restrictions.

The default eFuses already provide calibration versions with zero calibration differences.
No device-specific calibration dump is required. S3 ADC1 uses #165's inverse IDF 4.4 curve.
S3 ADC2 and C3 use the inverse IDF 5.5 V1 curve; C6 uses V2, selected by block revision
0.3. The reference codes, in attenuation order 0, 2.5, 6, 12 dB, are:

| Chip and unit | Reference counts | Reference millivolts |
| --- | --- | --- |
| S3 ADC1 | 3200, 2400, 1700, 900 | 850 for each attenuation |
| S3 ADC2 | 3240, 2410, 1720, 915 | 850 for each attenuation |
| C3 | 2000 for each attenuation | 400, 550, 750, 1370 |
| C6 | 2850, 2850, 2900, 2850 | 750, 1000, 1500, 2800 |

Voltage conversion chooses the nearest calibrated count in 0–4095. These are synthetic
defaults, not a measured chip transfer curve. Custom eFuses do not retune the host voltage
curve; use raw input to model a different calibration. Conversion timing, noise, continuous
ADC/DMA, interrupt delivery, and data inversion are not modeled. Waveforms use each
peripheral clock's cycle count, which restarts on a software reboot.

[EX207 validation](evidence/adc-host-2026-10-02/README.md) includes unchanged Arduino
3.3.8 firmware on all three chips and both S3 ADC units.
