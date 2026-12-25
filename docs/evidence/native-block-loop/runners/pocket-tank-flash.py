#!/usr/bin/env python3
"""pocket-tank-flash.py REPO OUT: the 16 MB image of web/wasm/fw/pocket-tank.json (after tools/fetch-pocket-tank.sh)."""
import sys
F = sys.argv[1] + '/web/wasm/fw/'; img = bytearray(b'\xff' * (16 << 20))
for at, name in ((0, 'public/pocket-tank-bootloader.bin'), (0x8000, 'public/pocket-tank-ptable.bin'), (0x10000, 'public/pocket-tank.bin'), (0x290000, 'local/model_q4.bin')):
    b = open(F + name, 'rb').read(); img[at:at + len(b)] = b
open(sys.argv[2], 'wb').write(img)
