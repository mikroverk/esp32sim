#!/usr/bin/env python3
"""flood.py SECONDS PERIOD_MS: a --script that connects the virtual peer at 0.5 s and, from 1.0 s on,
sends an ATT Write Command of 20 bytes to gatt_server's characteristic 0x002a every PERIOD_MS."""
import sys
end, period = float(sys.argv[1]), float(sys.argv[2]) / 1000
print('0.5 ble connect')
t, i = 1.0, 0
while t < end:
    print(f'{t:.4f} ble write-cmd 0x002a {bytes((i + k) & 0xff for k in range(20)).hex()}')
    t = round(t + period, 6); i += 1
