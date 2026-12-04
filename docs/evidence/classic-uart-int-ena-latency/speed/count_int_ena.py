"""Count UART0 INT_ENA writes, and those that enable a bit the previous write did not, in a `--debug mmio` log
(stderr of esp32sim; lines `[wr] UART0+0x00c (0x3ff4000c) <- 0x...`). usage: count_int_ena.py LOG"""
import re, sys
prev = total = enabling = 0
for line in open(sys.argv[1], errors="replace"):
    m = re.search(r"\[wr\] UART0\+0x00c .*<- (0x[0-9a-f]+)", line)
    if not m: continue
    v = int(m.group(1), 16); total += 1; enabling += bool(v & ~prev); prev = v
print(f"INT_ENA writes {total}, enabling {enabling}")
