"""micropython-flash.py FIRMWARE OUT: a 4 MiB flash image with the MicroPython ESP32_GENERIC image at 0x1000."""
import sys
data = bytearray(b"\xff" * (4 << 20))
image = open(sys.argv[1], "rb").read()
data[0x1000:0x1000 + len(image)] = image
open(sys.argv[2], "wb").write(data)
