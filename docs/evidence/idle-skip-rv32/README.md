# EX283: the C3 and C6 skip idle time to the next deadline; the S3 keeps the chunk

[EX283](../../experiments.md#ex283). Base: main `df873fe5`. Measured code: `330f5d60`; `b32e8232` later
reordered one test, see "Where the chunk stays". This is
[EX274](../../experiments.md#ex274) (the classic ESP32) on two more buses, with one thing EX274 did
not need: a bound for work that a scheduling round does when it finds it due.

## The change

With the core in `wfi` and nothing pending, `Machine::run_unmodeled` advanced time by at most
`Soc::IDLE_CHUNK`, 64 cycles on the C3 and C6: 2.5 million rounds an emulated second.
`SocBus::idle_skip_limit` (esp32c3/src/soc.rs:120, esp32c6/src/soc.rs:104) now lets the machine go to
`next_deadline` in one step, below 2³¹ cycles (`cycles_until_timer` reads `u32::MAX` as no timer).
`IDLE_CHUNK` itself is unchanged and is still the step wherever the limit allows no more. Observers,
real-time pacing and the web UI keep the chunk as before (`Machine::idle_chunk`).

## Before the change: where an idle second goes

Main `df873fe5`, native JIT, Apple M2 Pro. "Asleep" and "idle steps" come from a build that counts
idle rounds, 20 emulated seconds (`census.txt`); CPU is the difference between a 15 s and a 5 s run,
medians of 3 (`baseline-cpu.txt`), so start-up is out of it.

| Workload | Asleep | Idle steps in 20 s | Host CPU per emulated idle second |
| --- | --- | --- | --- |
| C3 hello (`vTaskDelay`) | 99.8 % | 49,906,690 | 153 ms |
| C3 `gatt_server`, `--ble` | 99.7 % | 49,836,306 | 162 ms |
| C3 `http_request`, `--wifi` | 99.2 % | 49,599,514 | 178 ms |
| C6 hello | 99.8 % | 49,897,448 | 101 ms |
| C6 `gatt_server`, `--ble` | 99.6 % | 49,805,476 | 88 ms |
| C6 `http_request`, `--wifi` | 98.9 % | 49,468,086 | 114 ms |
| S3 hello | 99.8 % | 9,392,113 | 16 ms |
| S3 `gatt_server`, `--ble` | 99.6 % | 9,377,617 | 23 ms |
| S3 `http_request`, `--wifi` | 99.3 % | 18,659,243 | 66 ms |

CoreMark, the control, finishes after about 11 emulated seconds and then sleeps; it is timed over 5 s.

Self time of the idle `gatt_server` and `http_request` runs (macOS `sample`, 1 ms, 4 s):

| Workload | Largest shares |
| --- | --- |
| C3 `gatt_server` | `refresh_irq` 60 %, `next_deadline` 10 %, `tick` 10 %, `run_unmodeled` 5 %, `present_irqs` 5 % |
| C3 `http_request` | `refresh_irq` 53 %, `next_deadline` 11 %, `tick` 8 %, `pending_work` 7 %, `StationLink::net_step` 4 % |
| C6 `gatt_server` | `tick` 38 %, `next_deadline` 27 %, `run_unmodeled` 9 %, `deliver_board_events` 6 %, SYSTIMER `tick` 5 % |
| C6 `http_request` | `tick` 36 %, `next_deadline` 27 %, `run_unmodeled` 8 %, `StationLink::net_step` 8 % |
| S3 `gatt_server` | `run_unmodeled` 43 %, `Core::run` 18 %, `after_round` 10 %, `exec_insn` 6 % |
| S3 `http_request` | `tick_impl` 44 %, `run_unmodeled` 15 %, `refresh_tick_budget` 13 % |

All of it is the price of a round, so fewer rounds is the only change that removes it.

**The S3 is left out.** It sleeps as much, but its steps are already 512 cycles of 240 MHz (256 while
a cadence-driven device such as Wi-Fi is on, `cadence_active`), and its bus delivers device time
lazily: an idle second costs 16 to 23 ms, or 66 ms with Wi-Fi, against 153 to 178 ms on the C3. Its device
list is also the longest (GDMA-fed I2S, LCD, camera, USB-OTG, the deferral itself), and
[EX005](../../experiments.md#ex005) and [EX134](../../experiments.md#ex134) both changed output there
when one of them was missed. With Wi-Fi there is something left to gain.

## The audit

Every device with a clock in the two `device_set!` tables (`fn clock`), and everything the buses step
by themselves. "Deadline": `next_deadline` lands on its own cycle, whatever the step. "Round": done by
the first round that finds it due, so the skip is bounded in whole chunks. "Chunk": no bound, so
`idle_skip_limit` is 0 while it runs. "No time": nothing happens unless the guest or the host acts.

| Device | C3 | C6 | Verdict |
| --- | --- | --- | --- |
| SYSTIMER, three comparators | esp-periph/src/systimer.rs:93 | same | deadline |
| TIMG0/1 timers | esp-periph/src/timg.rs:234 | same | deadline |
| TIMG watchdogs (MWDT) | register storage | register storage | no time (not modelled) |
| RTC watchdog / LP watchdog | esp-periph/src/rtc_cntl.rs:42 | register storage, esp32c6/src/periph.rs:170 | C3: chunk while enabled (WDTCONFIG0 0x90 bit 31); C6: no time |
| RTC timer / LP timer | rtc_cntl.rs:175 | esp32c6/src/periph.rs:227 | counts only; its alarm matters in deep sleep |
| Deep sleep | rtc_cntl.rs:124 | esp32c6/src/periph.rs:197 | chunk: the wake is checked in the tick |
| UART host input at the line rate, receive timeout (EX279), INT_ENA latency | esp32c3/src/bus.rs:603 | esp32c6/src/bus.rs:711 | deadline |
| USB Serial/JTAG start of frame | esp-periph/src/usb_serial_jtag.rs:42 | same | round while its interrupt is enabled; otherwise only a status bit |
| LEDC | esp-periph/src/ledc.rs:331, 244 | same | a fade's end: deadline; overflow or plain-duty interrupt enabled: chunk; otherwise caught up in one tick |
| RMT | esp32c3/src/soc.rs:305 (31 cycles) | esp-periph/src/rmt_compact.rs:67 (32) | deadline, shorter than the chunk |
| I2C | esp-periph/src/i2c.rs:288 | same | deadline |
| I2S receive | esp32c3/src/bus.rs:552 | esp32c6/src/bus.rs:668 | chunk: the round feeds the DMA. `next_deadline` says 256 there, more than the chunk, so it cannot stand in |
| SPI0/1/2, AES, SHA, RSA, GDMA | esp32c3/src/bus.rs:612 | esp32c6/src/bus.rs:730 | no time: done in the round of the write |
| MCPWM | - | esp-periph/src/mcpwm.rs:148 | chunk while clocked |
| PCNT, PARLIO, ECC, SDIO slave | - | no `clock` | no time: they act on edges and writes |
| SAR ADC, RNG, RF calibration status | computed from the cycle at a read | same | no time |
| 802.15.4 radio | - | esp32c6/src/radio.rs:647 | deadline: air time, ACK, energy scan and both timers. The energy scene steps every 100 ms inside a long tick |
| BLE through HCI (`--ble`) | the guest's own task polls it | same | no time |
| BLE link controller (`--ble full`) | esp32c3/src/ble_lc.rs:784, 117 | - | deadline; chunk while an event entry waits behind the one in progress, because its due time is read only when it is taken up |
| Wi-Fi access points, virtual station, NAT | esp-soc/src/wifi.rs:967, wifi/sta.rs:237 | same | round: the next beacon, handshake, DHCP or keep-alive timer, or look at the NAT's sockets (500 us). 0 while a frame waits |
| A NAT with a flow, a DNS query or a `--hostfwd` listener, or one behind `--wifi-sta` | esp-soc/src/nat.rs:391, wifi.rs:957 | same | chunk, see below |
| The board | esp32c3/src/soc.rs:305 | esp32c6/src/soc.rs:89 | deadline (`BoardModel::next_deadline` reports every autonomous transition) |
| A board's UART replies (`BoardModel::uart_rx`) | esp32c3/src/soc.rs:303 | esp32c6/src/soc.rs:109 | deadline, if the board names one: it must count its replies in it, as `--board socket:` does. Chunk for a board with UART pins that names none, and on the C3 for one without edges, as `next_deadline` does not ask it |
| Script events | `Machine::idle_budget` | same | cut there already |

One model had to change. `UsbSerialJtag::tick` took a single start-of-frame period (250 us) off its
accumulator per call. After a long tick the rest came out one period per round, a burst of start-of-frame
bits for one skip. It now keeps the remainder; for ticks up to one period the result is the same.

The console is printed by a round too, every 65,536 cycles or so. A skip would leave text waiting until its
end, and `--exit-on` would match late, so `Machine::run_unmodeled` prints what waits before a step longer than
the chunk, and ends the run there on a match. C3 hello with `--exit-on "Restarting in 7"` stops at cycle
482,242,814; main, which waits for its next print, at 482,279,486.

**The host's clock.** A NAT's peer answers in real time. On main an idle C3 with Wi-Fi ran about 5
times faster than real time, which already made a 20 ms reply take 100 ms of guest time. With the skip
it would take many seconds, and the guest's TCP would give up. So while a flow is open, or a listener could open
one, the machine keeps the chunk and main's speed. `--net nat` with nothing open does skip.

## Why it is exact

- A device with a deadline: `Dispatch::cycles_until_deadline` is early by at most one tick of the
  device's clock (10 cycles for the SYSTIMER), then the machine steps cycle by cycle, so the event lands
  on its own cycle with any step.
- Work done by a round: main's idle rounds are 64 cycles apart, counted from the last event.
  `whole_chunks_before` (esp-periph/src/device.rs:47) returns a multiple of 64 that ends at least one
  chunk before the due cycle. The skip therefore ends on a round main also made, and the remaining steps are
  main's. Beacons carry the delivering round's time in their timestamp, so they would show a shift. It is
  not a `next_deadline`, which would also change `Machine::run_until_cycle` (Cooja, the co-processor).

## Correctness

Main `df873fe5` and `b32e8232`, both with `census.patch`, ran each workload once (`cmp.sh`). The patch
counts idle rounds and hashes, for every interrupt and exception, its bus cycle, its line and the number of
instructions executed so far. That number is the RISC-V core's `retired_count`: the CLI's own `insns` cannot
show a difference there, as it counts the cycles slept as well and so always equals the cycle count.
Instructions executed, idle and busy cycles, the trap hash, the exception and interrupt counts and the console SHA-256 are
identical in all of them (`census.txt`); only the number of idle rounds differs.

| Workload, 20 emulated seconds | Instructions executed | Interrupts | Idle rounds, main | Idle rounds, branch |
| --- | --- | --- | --- | --- |
| C3 hello | 6,373,692 | 2,019 | 49,906,690 | 10,020 |
| C3 `gatt_server` | 10,927,700 | 4,149 | 49,836,306 | 6,113 |
| C3 `http_request` | 26,083,820 | 2,893 | 49,599,514 | 131,198 |
| C3 CoreMark | 1,802,811,708 | 2,001 | 21,834,207 | 6,121 |
| C6 hello | 6,985,204 | 2,019 | 49,897,448 | 10,087 |
| C6 `gatt_server` | 12,904,219 | 4,145 | 49,805,476 | 6,066 |
| C6 `http_request` | 34,499,457 | 2,891 | 49,468,086 | 130,753 |
| C6 CoreMark | 1,803,317,691 | 2,001 | 21,826,388 | 6,116 |
| S3 `http_request` (unchanged chip) | 29,694,905 + 4,328,465 | 5,080 | 18,659,243 | 18,659,243 |

The same comparison over 9 s, with the CLI's reports on stderr compared too, agrees on sixteen more
(`more-workloads.txt`): Wi-Fi station, soft-AP (alone and with the virtual station), AP + station and
a TLS handshake on both chips; on the C3 `--ble full` with `gatt_server`, an advertiser, and a GATT
server that a script's central connects to and reads; on the C6 an 802.15.4 energy scan, Contiki-NG
and the XIAO board with a script. All sixteen agree again on `ce495212`, the commit with the review fixes (its context
moved, so one hunk of `census.patch` has to be placed by hand there).

With the default `--net nat`, the C3's `http_request` fetches its page from the Internet on both builds.
That run depends on the host's network, so its output is not compared bit for bit.

## Tests

`tests/idle_skip_rv32.rs`, included by `esp32c3/tests/idle_skip.rs` and `esp32c6/tests/idle_skip.rs`.
A guest sleeps in `wfi`; its handler stores the cycle counter of every interrupt. Each scenario runs
twice, as it is and with an observer of rounds, which keeps the chunk, and both must log the same
cycles and instructions:

- a SYSTIMER alarm every 52,429 ticks, on its cycle;
- a UART receive timeout after bytes a script sends in the middle of the sleep;
- edges a board drives on GPIO 5;
- beacons from an access point into a receive ring, alone and beside a SYSTIMER that shifts the rounds;
- the USB start-of-frame interrupt, alone and beside a SYSTIMER alarm;
- the C3's BLE link-controller timer and the C6's 802.15.4 timer 0;
- an LEDC overflow interrupt, which holds the skip at the chunk;
- the C3's RTC watchdog, which resets at its timeout to the slow tick.

A board that holds a UART reply back for 1 ms is asked for it within a chunk of its time, whether it names the
deadline (and the machine skips) or not (and it keeps the chunk). A match of `--exit-on` ends the run before
the skip.

`devices_without_a_deadline_keep_the_chunk` starts the "chunk" rows above one by one, a NAT with and without
a listener and a board on UART pins included; the LEDC has its own scenario, and NAT flows, DNS queries and a NAT behind `--wifi-sta`
are tested on `StationLink` alone. Unit tests cover
`whole_chunks_before`, `Ledc::untimed_interrupt`, `BleLc::event_queued`, the start-of-frame phase,
`StationLink::quiet_until` and `VirtualSta::idle_until` (the join steps, DHCP, the lease, the keep-alive and the
loss of beacons).

Mutants (`mutants.sh`, `mutants.txt`): 22 on the C3 and 13 on the C6, each dropping one guard,
one bound or the grid, or setting the limit to 0. All fail a test. The start-of-frame backlog passes
`idle_skip` on both chips; the unit test in `esp-periph` catches it.

## CPU time

Apple M2 Pro, macOS 27.3.1, rustc 1.100.1, release builds of both trees with the native JIT. User CPU
seconds of the whole process, start-up included; main and branch alternate, one process at a time, and
the order turns round every pair (`ab.sh`, `ab-table.py`). The console hash and interrupt count are the
same in every run of a workload. Other work on the machine kept the load average between 6 and 19, so
small differences mean little here.

| Workload | Emulated s | main median | branch median | Change | Branch slower |
| --- | --- | --- | --- | --- | --- |
| C3 hello | 20 | 2.78 | 0.05 | -98.1 % | 0/7 |
| C3 `gatt_server`, `--ble` | 20 | 2.87 | 0.13 | -95.4 % | 0/7 |
| C3 `http_request`, `--wifi` | 20 | 3.37 | 0.24 | -92.9 % | 0/7 |
| C6 hello | 20 | 1.62 | 0.05 | -96.9 % | 0/7 |
| C6 `gatt_server`, `--ble` | 20 | 1.75 | 0.15 | -91.7 % | 0/7 |
| C6 `http_request`, `--wifi` | 20 | 2.07 | 0.27 | -87.2 % | 0/7 |
| C3 Wi-Fi station | 9 | 1.65 | 0.23 | -86.2 % | 0/7 |
| C6 Wi-Fi station | 9 | 1.07 | 0.24 | -77.4 % | 0/7 |
| C3 CoreMark (never idle) | 5 | 2.50 | 2.48 | -1.0 % | 8/11 |
| C6 CoreMark (never idle) | 5 | 2.21 | 2.13 | -3.3 % | 3/11 |
| S3 hello (unchanged chip) | 20 | 0.30 | 0.30 | +1.0 % | 6/11 |
| S3 `http_request`, first series | 20 | 1.58 | 1.73 | +9.3 % | 7/11 |
| S3 `http_request`, second series | 10 | 0.88 | 0.88 | +0.1 % | 12/25 |

The first S3 `http_request` series had four branch runs above 1.9 s and one main run, so it was repeated
with 25 pairs on a quieter machine: no difference.

### Where the chunk stays

An observer, real-time pacing and the web UI keep the chunk, and so does a NAT that the host may answer. On main
the C3 and C6 answered `idle_skip_limit` with the constant 0; now they work it out, so those modes must not pay
for it in every idle round. `Machine::idle_chunk` (`esp-soc/src/machine.rs`) asked the bus first and looked at the
modes afterwards; since `cfb1f800` it asks last. For the NAT, the bus tests that first since `b32e8232`. Host
instructions retired (`insns.sh`, `host-insns.txt`; the load of the machine hardly moves them), 3 emulated
seconds, against main:

| Workload | `330f5d60` | `b32e8232` | `cfb1f800` |
| --- | --- | --- | --- |
| C3 hello, `--irq-latency` (an observer) | +3.1 % | +2.9 % | -0.5 % |
| C6 hello, `--irq-latency` | +4.4 % | +4.0 % | +0.9 % |
| C3 Wi-Fi station, `--irq-latency` | +7.0 % | +8.4 % | -0.2 % |
| C6 Wi-Fi station, `--irq-latency` | +9.8 % | +11.8 % | +0.6 % |
| C3 Wi-Fi station, `--net nat --hostfwd` | +7.4 % | +1.7 % | +2.2 % |
| C6 Wi-Fi station, `--net nat --hostfwd` | +9.9 % | +2.1 % | +2.8 % |

`--realtime`, `--web` and the browser build take the same early return; they were not measured. The CPU table
above was measured on `330f5d60`, before both changes; the next section checks the later code.

### The later code

The "Correctness" section is about `b32e8232`; `cfb1f800` changes only which test comes first. User CPU, main
against `b32e8232`, 7 alternating pairs of 9 s (`ab-later-code.txt`; load average 25 to 42): C3 hello 1.40 → 0.03 s,
C3 station 1.81 → 0.27, C6 hello 0.84 → 0.03, C6 station 1.23 → 0.27, C6 `gatt_server` 0.96 → 0.16; slower in no pair.

The S3 runs the reordered `Machine::idle_chunk` too, so pocket-tank was measured on `cfb1f800` (`ab-pocket-tank.txt`,
7 pairs of 10 s, load average 2 to 13): 19.24 → 19.04 s, -1.1 %, slower in 2 of 7. Host instructions retired: pocket-tank
+0.19 % (5 s), S3 hello +0.01 % and S3 `http_request` +0.13 % (10 s). The guest's instructions on each core, exceptions
and interrupts are the same as on main in all three.

The review fixes that followed (a UART-pin board without a deadline keeps the chunk; the console is printed before a
skip) cost between -0.03 and +0.33 % host instructions on ten C3 and C6 runs, observers and `--hostfwd` included
(`host-insns.txt`).

## Reproduce

```sh
export ROM_DIR=<ROM ELFs> FW_DIR=$PWD/web/wasm/fw/public IMAGES=<dir of <example>-<chip>/build>
cd docs/evidence/idle-skip-rv32
./base.sh <main bins> 3 5 15 c3-hello c3-gatt c3-http s3-hello > base.txt; python3 base-table.py base.txt
./ab.sh <main bins> <branch bins> 7 20 c3-hello c3-gatt c3-http c6-hello c6-gatt c6-http > ab.txt
python3 ab-table.py ab.txt
# with census.patch applied to both trees:
mkdir -p runs; ./cmp.sh <main census bins> <branch census bins> 9 c3-wifi c6-wifi c3-server c6-contiki
```

`wl.sh` holds every command line. The images named `gatt_server`, `http_request` and `coremark` are
ESP-IDF v5.5.4 builds: `examples/bluetooth/bluedroid/ble/gatt_server` as shipped,
`examples/protocols/http_request` with the network name and password of `wl.sh`, and Espressif's CoreMark
component at 160 MHz. The rest is in `web/wasm/fw/public`. SHA-256 of every input: `inputs.sha256`.

## Limits

- Native CLI only: `--web`, `--realtime` (and what implies it), an observer and the browser build keep the chunk.
- One AArch64 machine; no x86-64 machine was at hand.
- A NAT with a flow or a `--hostfwd` listener costs 2 to 3 % more host instructions than main.
- An app that leaves the C3's RTC watchdog on, receives over I2S or holds a NAT flow open gains nothing.
- The C5, P4 and S31 keep the chunk: nobody has audited their buses, and there was no silicon to check against.
- A board that changes inputs on its own without reporting `next_deadline` would be seen late. That breaks the
  `BoardModel` contract, which the in-tree boards keep. For UART replies alone, a board that names no deadline at all keeps the chunk.
