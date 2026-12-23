#!/bin/bash
# mutants.sh TREE CHIP: apply each mutant to TREE, run CHIP's idle_skip test and the unit tests that go with it
cd "$1"; chip=$2; export CARGO_INCREMENTAL=0
run() { # name file perl-expression [package filter]
  cp "$2" /tmp/mut-$chip.orig; perl -0pi -e "$3" "$2"
  if cmp -s "$2" /tmp/mut-$chip.orig; then echo "$chip $1: NOT APPLIED"; return; fi
  if [ -n "$4" ]; then out=$(nice -n 19 cargo test --release -j 3 -p $4 --lib $5 2>&1); else out=$(nice -n 19 cargo test --release -j 3 -p $chip --test idle_skip 2>&1); fi
  if echo "$out" | grep -q "^error"; then if echo "$out" | grep -q "test result: FAILED"; then echo "$chip $1: caught ($(echo "$out" | grep -c 'FAILED$'))"; else echo "$chip $1: BUILD ERROR"; echo "$out" | grep -A5 '^error' | head -8; fi; else echo "$chip $1: SURVIVED"; fi
  cp /tmp/mut-$chip.orig "$2"
}
P=$chip/src/periph.rs S=$chip/src/soc.rs
if [ $chip = esp32c3 ]; then
  run "no RTC watchdog" $P 's/ \|\| self\.rtc\.ram\.read\(0x90\) & \(1 << 31\) != 0 \|\| self\.i2s_rx/ || self.i2s_rx/'
  run "no deep sleep" $P 's/self\.rtc\.deep_sleep \|\| self\.rtc\.ram/self.rtc.ram/'
  run "no I2S" $P 's/ \|\| self\.i2s_rx \|\| self\.ledc/ || self.ledc/'
  run "no LEDC" $P 's/ \|\| self\.ledc\.untimed_interrupt\(\)//'
  run "no UART pins" $S 's/p\.untimed_activity\(\) \|\| \(self\.uart_pins && !self\.board_edges\)/p.untimed_activity()/'
  run "no Wi-Fi bound" $S 's/if p\.wifi\.link\.on_air\(\) \{/if false {/'
else
  run "no deep sleep" $P 's/self\.lpsys\.deep_sleep \|\| self\.mcpwm/self.mcpwm/'
  run "no MCPWM" $P 's/ \|\| self\.mcpwm\.clock_enabled//'
  run "no I2S" $P 's/ \|\| self\.optional\.i2s0\.rx_running\(\) \|\| self\.ledc/ || self.ledc/'
  run "no LEDC" $P 's/ \|\| self\.ledc\.untimed_interrupt\(\)//'
  run "no Wi-Fi bound" $S 's/if p\.wifi_mac\.link\.on_air\(\) \{/if false {/'
fi
run "no SOF bound" $S 's/if let Some\(due\) = p\.usb\.sof_due\(\) \{ limit = limit\.min\(due\); \}//'
run "limit 0" $S 's/u64::from\(u32::MAX >> 1\)/0/'
run "due rounds not kept a chunk short" esp-periph/src/device.rs 's/due\.saturating_sub\(chunk \+ 1\)/(due + chunk)/'
run "SOF backlog" esp-periph/src/usb_serial_jtag.rs 's/self\.sof_acc %= self\.sof_period/self.sof_acc -= self.sof_period/'
if [ $chip = esp32c3 ]; then
  run "no queued BLE event" $chip/src/ble_lc.rs 's/!s\.kicks\.is_empty\(\)\)/false \&\& s.raw == 0)/' esp32c3 ble_lc
  run "NAT flows not seen" esp-soc/src/nat.rs 's/self\.hostfwd != 0 \|\| !self\.tcp\.is_empty\(\) \|\| !self\.udp\.is_empty\(\)/self.hostfwd != 0 || !self.tcp.is_empty()/' esp-soc wifi
  run "listeners not seen" esp-soc/src/nat.rs 's/self\.hostfwd != 0 \|\| //' esp-soc wifi
  run "waiting frames not seen" esp-soc/src/wifi.rs 's/if !self\.eth_rx\.is_empty\(\) \|\| !self\.eth_tx/if !self.eth_tx/' esp-soc wifi
fi
