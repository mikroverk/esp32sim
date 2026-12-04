"""Silicon baseline for the classic ESP32 ROM's UART download mode: reset into the bootloader (esptool's classic
DTR/RTS sequence), wait for `waiting for download`, send SYNC packets at a fixed gap, count the answers per packet.
usage: rom_sync.py URL ATTEMPTS GAP_MS [PACKETS]"""
import sys, time, serial

url, attempts, gap = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]) / 1000
packets = int(sys.argv[4]) if len(sys.argv) > 4 else 5
SYNC = bytes([0xc0, 0x00, 0x08, 0x24, 0x00, 0, 0, 0, 0, 0x07, 0x07, 0x12, 0x20]) + b'\x55' * 32 + b'\xc0'
REPLY = bytes([0xc0, 0x01, 0x08, 0x04, 0x00, 0x07, 0x07, 0x12, 0x20])
s = serial.serial_for_url(url, baudrate=115200, timeout=0.01)

def reset_to_bootloader():
    s.dtr = False; s.rts = True; time.sleep(0.1)     # EN low
    s.dtr = True; s.rts = False; time.sleep(0.05)    # IO0 low, EN high
    s.dtr = False

def read_for(sec):
    buf, t = b'', time.time()
    while time.time() - t < sec: buf += s.read(4096)
    return buf

results = []
for a in range(attempts):
    s.reset_input_buffer()
    reset_to_bootloader()
    buf, t = b'', time.time()
    while b'waiting for download' not in buf and time.time() - t < 3: buf += s.read(4096)
    if b'waiting for download' not in buf:
        print(a, 'no download banner', buf[-120:], flush=True); results.append(None); continue
    time.sleep(0.02)
    s.reset_input_buffer()
    per = []
    for k in range(packets):
        t0 = time.time(); s.write(SYNC); s.flush()
        got = read_for(max(gap - (time.time() - t0), 0.005))
        per.append(got.count(REPLY))
    late = read_for(0.2).count(REPLY)
    results.append(per)
    print(a, per, 'late', late, flush=True)
ok = [r for r in results if r is not None]
print(f'gap {gap*1000:.0f} ms: attempts answered {sum(1 for r in ok if any(r))}/{len(ok)}; '
      f'first SYNC answered {sum(1 for r in ok if r[0])}/{len(ok)}; '
      f'packets answered {sum(1 for r in ok for x in r if x)}/{len(ok) * packets}')
