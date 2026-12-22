# capture.py PORT_URL OUT SECONDS [rxcount]: reset the board through RTS (EN) and copy its console to OUT until "DONE".
# With "rxcount", answer the rxcount image's READY4/READY5/READY6 with its bursts (1000 bytes, 1000 bytes, "?\n").
import sys, time, serial
url, out, secs = sys.argv[1], sys.argv[2], float(sys.argv[3])
burst = "".join("0123456789abcdefghijklmnopqrstuvwxyz"[i % 36] for i in range(1000)).encode()
answers = {b"READY4": burst, b"READY5": burst, b"READY6": b"?\n"} if sys.argv[4:] == ["rxcount"] else {}
s = serial.serial_for_url(url, 115200, timeout=0.2, do_not_open=True)
s.dtr = False; s.rts = True; s.open(); time.sleep(0.2); s.rts = False
end, buf = time.time() + secs, b""
with open(out, "wb") as f:
    while time.time() < end:
        d = s.read(4096); f.write(d); f.flush(); buf += d
        for k in list(answers):
            if k in buf: s.write(answers.pop(k)); s.flush()
        if b"\nDONE" in buf: break
s.close()
print("captured", len(buf), "bytes", "DONE" if b"\nDONE" in buf else "TIMEOUT")
