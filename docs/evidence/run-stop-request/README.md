# EX281: a callback ends `Machine::run` at a round boundary (`StopRequest`)

A host that links esp32sim and must answer the guest's events within a latency (a peer process
behind a board or a BLE controller) cannot learn of an event before `run` returns: callbacks have
no way to end it. Such a host cuts every run into slices no longer than its latency. This receipt
measures what a slice costs esp32sim, and what `Machine::stop_request` changes.

Base: upstream main `150539ed`; the branch was later rebased on `cbbc7a7b` and measured again
there (below). Apple M2 Pro (10 cores), macOS, rustc 1.100.1, release builds.
The machine was shared with other work during every series; the load average is in each
`cpu-main-branch.txt` line (4 to 17). All series alternate their arms, so the arms share the load.

## The workload

ESP-IDF v5.5.4 `examples/bluetooth/bluedroid/ble/gatt_server`, unchanged, built for the classic
ESP32 (`idf.py set-target esp32`, default sdkconfig: BLE only, 160 MHz, `CONFIG_FREERTOS_HZ=100`).
It runs with the VHCI controller (`enable_ble`, as `--ble`), from the mask ROM.

| File | SHA-256 |
| --- | --- |
| `gatt_server_demos.bin` | `4620772096ec82d3e9804b230212775f3c25a3cdbe3178b2b0afcf31ae0d59d9` |
| `gatt_server_demos.elf` | `e5ab40b612a52440a834d5d1836843d0d1464b51817831d7e8bdbb3ba0c75364` |
| `bootloader.bin` | `e1f05c8f36cafc90be873d07d6838da4537d9bc5b92f9961304aadda8fca16fa` |
| `partition-table.bin` | `7f00b6c042a89b15b0cac534f82ed988caf29278ff5700b0c511eb1b5bb7c820` |
| `esp32_rev300_rom.elf` (esp-rom-elfs 20241011) | `920b70635440517866aab2230964a570d2cf2b676658d93c52fbac108c1cca31` |

The same three images, written by an ESP32-D0WD-V3 (revision v3.1) farm board's flasher with those
hashes, boot on silicon and log the same application lines in the same order as in the emulator
(`GATTS_DEMO` and `main_task`, 18 lines). Silicon logs three `BTDM_INIT` lines more, from the
controller the emulator substitutes, and starts advertising at 941 ms against the emulator's 350 ms:
the board calibrates its PHY first, which the emulator does not model. The board's Bluetooth MAC
line is left out of this receipt.

## The harness

`esp32/examples/slice_cost.rs`:

```sh
cargo build --release -p esp32 --example slice_cost
target/release/examples/slice_cost esp32_rev300_rom.elf BUILD_DIR gatt_server_demos MODE 1 20 [traffic]
```

It boots in 1 ms slices to t = 1 s (advertising starts at 0.35 s), then times 20 emulated seconds
of this thread's CPU (`CLOCK_THREAD_CPUTIME_ID`):

- `slice100`, `slice1000`: `max_cycles` stepped by 100 µs or 1 ms, `run(u64::MAX)` each time. A
  host that cannot be told about an event must use slices as short as its latency.
- `event100`: slices end at each whole emulated millisecond. The controller (the machine's own,
  wrapped) asks for a stop when the guest sends a packet; the host then ends the next slice at the
  packet's cycle + 100 µs, where a peer's answer would be due.
- `empty<N>`: N calls with nothing to run.
- `traffic`: the virtual peer connects at 1 s and reads handle 0x002a every 50 ms (800 packets
  from the guest in 20 s). Without it the guest only advertises.

## Before: what a slice costs (`150539ed` plus the harness)

`slice-cost-before.txt`, 5 alternating pairs, CPU seconds per 20 emulated seconds:

| Slices | Calls | Runs | Median |
| --- | ---: | --- | ---: |
| 100 µs | 200 000 | 0.1646 0.1620 0.1613 0.1604 0.1613 | 0.1613 |
| 1 ms | 20 000 | 0.1473 0.1491 0.1465 0.1454 0.1444 | 0.1465 |

Both: instructions `[5848579, 2345254]` (core 0, core 1), console 4 177 bytes, FNV-1a
`d3b30a4907799372`. The 180 000 extra calls cost 0.0148 s, about 82 ns each, +10 % on this idle
image. A call with nothing to run costs about 39 ns (`empty-run.txt`, 3 × 200 000 calls); sampling
60 million of them (`sample`, 1 ms) put about 58 % in `drain_console`, 15 % in rebuilding
`stub_bloom`/`probe_bloom` and `set_boundaries` on both cores and 6 % in `web_poll_input`. The rest
of a slice's cost is, by inference and not profiled separately, the extra loop iteration a slice
end forces (an idle skip cut short, one more `after_round`). A cheaper `run` entry would save a
few tens of ns of that per call; a host's own per-call work is not measured here, and it is
multiplied by the calls just the same, so the calls are what to remove.

## After: stop on the event (this branch)

`slice-cost-stop.txt`, 5 alternating triplets:

| Workload | Mode | Calls | Runs | Median |
| --- | --- | ---: | --- | ---: |
| idle | `slice100` | 200 000 | 0.1700 0.1645 0.1592 0.1599 0.1895 | 0.1645 |
| idle | `slice1000` | 20 000 | 0.1593 0.1573 0.1438 0.1427 0.1460 | 0.1460 |
| idle | `event100` | 20 000 | 0.1597 0.1555 0.1427 0.1521 0.1507 | 0.1521 |
| traffic | `slice100` | 200 000 | 0.7233 0.7250 0.7247 0.7208 0.7390 | 0.7247 |
| traffic | `slice1000` | 20 000 | 0.6970 0.7052 0.7014 0.7187 0.7091 | 0.7052 |
| traffic | `event100` | 21 600 | 0.7147 0.7666 0.6995 0.6961 0.6960 | 0.6995 |

- Every run of a workload has the same instructions and console in all three modes: idle
  `[5848579, 2345254]`, `d3b30a4907799372`; traffic `[43628012, 2376342]`, 52 003 bytes,
  `dd26766fc8139cbd`.
- `event100` meets the same 100 µs answer bound as `slice100` with a tenth of the calls: 20 000
  (one per millisecond, no packets while idle), and 21 600 with traffic (one per millisecond and
  two per packet: the stop and the answer's due time).
- esp32sim's own CPU, `event100` against `slice100`: idle −7.5 %, faster in 5 of 5 triplets;
  traffic −3.5 %, faster in 4 of 5, which is within the noise. `event100` and `slice1000` do the
  same work when idle (no packet, the same calls), and differ by 4 % here: that is the noise of
  these series.

## The cost when nothing asks (main `150539ed` against this branch)

`cpu-main-branch.txt`, `/usr/bin/time -p` user seconds, 30 emulated seconds (classic also 300 s),
alternating pairs. The commands are CONTRIBUTING.md's, with `--board none` on the S3 and C6
(`web/wasm/fw/*.json`), `--chip esp32 --board esp32dev --console uart0` and the
`classic-hello-*` images for the classic ESP32, and pocket-tank as `web/wasm/fw/pocket-tank.json`
(model from `tools/fetch-pocket-tank.sh`). Instruction counts and console SHA-256 are identical in
every pair.

| Workload | Pairs | main | branch | Change | Branch slower |
| --- | ---: | ---: | ---: | ---: | ---: |
| classic hello 30 s | 5 | 0.20 | 0.21 | (one 10 ms tick) | 2/5 |
| classic hello 300 s | 7 | 2.02 | 2.02 | 0.0 % | 3/7 |
| S3 hello | 5 | 0.37 | 0.37 | 0.0 % | 0/5 |
| C3 hello, series 1 | 5 | 4.25 | 4.33 | +1.9 % | 3/5 |
| C3 hello, series 2 | 7 | 4.22 | 4.19 | −0.7 % | 2/7 |
| C6 hello | 7 | 2.38 | 2.36 | −0.8 % | 1/7 |
| pocket-tank (S3) | 5 | 59.24 | 59.05 | −0.3 % | 2/5 |

C3 series 1 ran while the load average rose from 9 to 16; series 2 is the same comparison again.
Together (12 pairs): 4.235 against 4.24, the branch slower in 5.

Before the rebase, on `150539ed` (`cpu-main-branch-last.txt`, 7 pairs each, load average 5 to 19,
instructions and console identical in every pair):

| Workload | main | branch | Change | Branch slower |
| --- | ---: | ---: | ---: | ---: |
| classic hello 30 s | 0.20 | 0.20 | 0.0 % | 2/7 |
| S3 hello | 0.37 | 0.37 | 0.0 % | 2/7 |
| C3 hello | 4.11 | 4.11 | 0.0 % | 3/7 |
| C6 hello | 2.43 | 2.36 | −2.9 % (noise) | 2/7 |

The C6 series ran while the load average rose from 5 to 18; its first pairs spread by 0.6 s.
Pocket-tank was not run again: the fixes change no native S3 path it takes (virtual quanta are off
natively).

### Rebased on `cbbc7a7b`

`cpu-main-branch-cbbc7a7b.txt`, the same commands, instructions and console identical in every
pair, load average 4 to 13:

| Workload | Pairs | main | branch | Change | Branch slower |
| --- | ---: | ---: | ---: | ---: | ---: |
| classic hello 30 s | 7 | 0.20 | 0.20 | 0.0 % | 0/7 |
| S3 hello | 7 | 0.37 | 0.37 | 0.0 % | 5/7 |
| C3 hello | 7 | 4.09 | 4.11 | +0.5 % | 5/7 |
| C6 hello | 7 | 2.33 | 2.39 | +2.6 % | 5/7 |
| pocket-tank (S3) | 5 | 63.16 | 58.38 | −7.6 % (noise: 57.5 to 65.8 s) | 3/5 |
| pocket-tank, again, main built in the same path | 7 | 59.47 | 58.55 | −1.5 % | 1/7 |

The C6 and C3 were then run more, against a main built in the branch's own path as well, and
against three variants, to tell a cost of the checks from a cost of the layout (11 pairs each).
The variants are kept as patches: `variant-no-loop-check.patch` and `variant-hostio.patch` apply to
this branch, `variant-field-only.patch` to `cbbc7a7b`; each was built with
`cargo build --release --bins` in the branch's own path and run with the commands above:

| Arms | C6 | C3 |
| --- | --- | --- |
| main (other path) / branch, main first | 2.29 / 2.31, +0.9 %, slower 11/11 | |
| main (other path) / branch, branch first | 2.31 / 2.33, +0.9 %, slower 11/11 | |
| main (same path) / branch | 2.33 / 2.35, +0.9 %, slower 11/11 | 4.04 / 4.06, +0.5 %, slower 11/11 |
| main / branch without the check at the top of `run_unmodeled`'s loop | 2.32 / 2.36, +1.7 %, slower 11/11 | |
| main / main plus only the `stop` field in `Machine`, never read | 2.32 / 2.34, +0.9 %, slower 9/11 | |
| main / branch with the flag in `HostIo` instead of `Machine` | 2.34 / 2.34, 0.0 %, slower 4/11 | 4.05 / 4.11, +1.5 %, slower 10/11 |

On this machine (M2 Pro), removing the per-round check did not remove the difference, and adding
the field alone, never read, reproduced it on the C6; moving the field into `HostIo` removed it on
the C6 and made the C3 slower instead. These series could not tell the checks' cost from the
layout's. The review of #511 measured the same variants on an Apple M5 Max and found the code in
the loop mattered there: this branch C6 +4.4 % and +4.8 %, C3 +3.5 % and +1.0 % (process CPU
cycles, 9 pairs), and the same branch with the taken branch moved out of the loop even on both.

### The taken branch out of line

The check now leaves only a load and a branch not taken in the loops; taking the request and
draining the console are in a `#[cold]`, `#[inline(never)]` function (`Machine::requested_stop`).
`cpu-cold-path.txt`: process CPU cycles and host instructions from `/usr/bin/time -l`, against
main `f4820fb1` built in the branch's own path, the CONTRIBUTING commands (S3 and classic for 300
emulated seconds), alternating pairs, guest instructions and console identical in every pair:

| Workload | Arm | Pairs | Cycles, main → branch | Branch slower | Host instructions | Load |
| --- | --- | ---: | --- | ---: | ---: | --- |
| C6 hello 30 s | cold path | 9 | 8.671 → 8.667 G, −0.0 % | 6/9 | +0.77 % | 16 to 25 |
| C3 hello 30 s | cold path | 9 | 14.808 → 14.802 G, −0.0 % | 4/9 | +0.29 % | 19 to 21 |
| S3 hello 300 s | cold path | 7 | 13.066 → 13.109 G, +0.3 % | 3/7 | +0.63 % | 17 to 19 |
| classic hello 300 s | cold path | 7 | 6.317 → 6.325 G, +0.1 % | 4/7 | +0.09 % | 17 to 18 |
| C6 hello 30 s | before it (`afc1a2c7`) | 9 | 8.638 → 8.626 G, −0.1 % | 4/9 | +0.46 % | 63 to 95 |
| C3 hello 30 s | before it (`afc1a2c7`) | 9 | 14.960 → 15.041 G, +0.5 % | 6/9 | +0.27 % | 58 to 69 |
| C6 hello 30 s | cold path, again | 9 | 8.588 → 8.520 G, −0.8 % | 4/9 | +0.74 % | 51 to 63 |
| C3 hello 30 s | cold path, again | 9 | 14.642 → 14.760 G, +0.8 % | 6/9 | +0.28 % | 36 to 51 |

The machine was heavily loaded by other work (load average 16 to 95), so these cycle counts
resolve about a percent at best: neither form shows a cost beyond that here, and the cost the
review found before the change did not show here either. Host instructions do not depend on the
load: the C3 runs 0.28 % more with either form; the C6 0.46 % more before the change, about three
instructions per 64-instruction round as the review counted, and 0.75 % after it. Two series in
user seconds taken first, at load 9 to 71, are in the same file and were not used.

## Correctness

`cli/tests/stop_request.rs` and a test in each of `esp32`, `esp32s3`, `esp32c3`, `esp32c6`
`src/ble.rs`:

- A board asks for a stop from `gpio_output_at`, from `uart_tx`, from both, on the classic ESP32 and
  the S3 with both cores busy and on the C3 and C6, on six schedules: rounds, a cost model,
  approximate timing, approximate timing with frontiers, and (S3) EX177 round batches with EX133
  virtual quanta, and (S3, core 0 alone) frontiers with virtual quanta. By device time or by any
  core's own clock (CCOUNT, `mcycle`), whichever ran further, no core runs more than 64 CPU cycles
  past the event that asked (1 under the cost model; 77 with frontiers and virtual quanta, core 0
  alone, where a register access ends the solo batch before it). Device time alone shows 0 on the
  frontier path, where the core has already run the rest of its batch; an earlier version of this
  test measured only device time. Every event keeps its cycle, and the run stopped at every request
  is the run never stopped: cycle, each core's instructions and pc, every event and its cycle.
- A controller asks from `send_h4` (the guest's `esp_vhci_host_send_packet`) on the four chips, and
  on the S3 inside a virtual-quantum run, with frontiers, and with frontiers and virtual quanta:
  one stop, the same run as without the request. By core 0's CCOUNT the core ran 64 CPU cycles
  past the packet in the first three and 4096 in the last, where EX139's solo batch runs up to
  4096 instructions and the hook is inside it.
- The P4 and C6 pair (`CoSim`) and the USB host scripts' loop (`usb_host::run_machine_until`) run
  on to their target past requests from a board, and equal the run with no request.
- A board asks from `advance_to` at its own deadline while the core sleeps in `wfi` (C6), through
  `run` and `run_until_cycle`: each stop at the tick that asked.
- `run_until_cycle` returns `RunUntil::Requested` at a request, never a host event's `Yield`, and a
  request made before a call ends it before it runs anything; the browser's external quantum
  returns it; a request made between runs ends the next before it runs anything, and `clear`
  withdraws one.
- A request made in the round that reaches `max_cycles` (C6, rounds and a cost model): the run
  returns `Halted`, so does a run started with `max_cycles` still reached, and the first run with
  room returns `Requested` at the same cycle.
- The C6 network (`esp32c6/tests/net.rs`): a node whose board asks every 3 000 cycles still runs to
  each slice's end.

Mutations, each check removed once: the top of `run_unmodeled`'s loop, the virtual-quantum break,
the round-batch break, `settle_modeled_time`, `run_until_cycle`'s check, the external quantum; and
the request checked before `max_cycles` at the top of `run_unmodeled`'s loop and in
`settle_modeled_time`; the C6 network taking a request for the slice's end; the P4 and C6 pair
and the USB host loop returning on a request. Each fails at least one of these
tests. Not caught: a virtual quantum broken by a request counted against virtual quanta
(`vq_penalty`, neither raised nor cleared by it), which changes only CPU time, not the run.

## Limits

- One image, idle and with one kind of traffic, on the classic ESP32. The S3, C3 and C6 have the
  same checks (the tests above), not a slicing measurement.
- The harness measures esp32sim's CPU only. What a host spends per call is its own and is not
  measured here.
- The noise of the harness series is about 4 % (above). The cost with nothing asking differs
  between machines: 0.9 % (C6) and 0.5 % (C3) here at `cbbc7a7b`, several percent on the
  reviewer's M5 Max before the taken branch moved out of the loop, and no cost the cycle series
  above resolve after it. Host instructions still rise by 0.1 % to 0.8 %.
- Of the two tables against `150539ed`, the first was measured on an earlier form of the code (the
  request checked before `max_cycles`, `run_until_cycle` returning `Yield` for it). The second
  lacks only the C6 network's loop and `vq_penalty` left as it is on a request, neither on a path
  the hello demos take natively. The table against `cbbc7a7b` is of the code this branch has.
- `slice_cost` reads thread CPU time on 64-bit macOS and Linux only.
- A stop lands at the end of the round or batch: natively a core runs up to 64 CPU cycles past the
  event, 256 on wasm32; on the approximate paths a quantum times the CPI plus stalls; with frontiers
  and virtual quanta up to 4096 instructions for a request from a function hook. A host that needs
  the guest stopped at the event's own instruction still needs `run_until_cycle`'s host events (the
  C6 radio).
- main was built in a second worktree (another path); EX276 saw such a main make the C3 look up to
  0.9 % slower. The C3 here is within that.

## Redactions

The silicon run's log and lease record are not committed: they name the farm board and carry its
Bluetooth MAC. Only the image hashes, the chip revision and the compared log lines are kept. Paths
under the home directory are left out of the commands.
