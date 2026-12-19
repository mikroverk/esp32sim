#!/usr/bin/env python3
"""pocket-tank-image.py FW_DIR OUT: the 16 MB flash image of EX233's pocket-tank runs: the committed
bootloader (0x0), partition table (0x8000) and app (0x10000) from FW_DIR/public and the model from
FW_DIR/local (tools/fetch-pocket-tank.sh) at 0x290000, the rest 0xff."""
import sys
fw, out = sys.argv[1], sys.argv[2]
img = bytearray(b'\xff' * (16 << 20))
for off, name in [(0, 'public/pocket-tank-bootloader.bin'), (0x8000, 'public/pocket-tank-ptable.bin'),
                  (0x10000, 'public/pocket-tank.bin'), (0x290000, 'local/model_q4.bin')]:
    data = open(f'{fw}/{name}', 'rb').read()
    img[off:off + len(data)] = data
open(out, 'wb').write(img)
