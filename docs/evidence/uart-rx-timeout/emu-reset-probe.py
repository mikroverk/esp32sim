# emu-reset-probe.py ESP32SIM_BIN_DIR BUILD_ROOT ROM_DIR TARGET: run the reset-probe image of TARGET in the emulator, put
# "abcde" on UART1 (--uart1-tcp) after each READY, and print its REG, RXTO and BAUD lines.
import re, socket, subprocess, sys, threading, time
bins, root, roms, t = sys.argv[1:5]
d = f"{root}/reset-{t}"
rom, exe = {"esp32": ("esp32_rev300_rom.elf", ["esp32sim", "--chip", "esp32"]), "esp32s3": ("esp32s3_rev0_rom.elf", ["esp32sim"]),
            "esp32c3": ("esp32c3_rev3_rom.elf", ["esp32sim-c3"]), "esp32c6": ("esp32c6_rev0_rom.elf", ["esp32sim-c6"])}[t]
p = subprocess.Popen([f"{bins}/{exe[0]}", *exe[1:], "--boot", "rom", "--rom", f"{roms}/{rom}", "--bootloader", f"{d}/bootloader/bootloader.bin",
    "--ptable", f"{d}/partition_table/partition-table.bin", "--app", f"{d}/uart_reset_probe.bin", "--flash-mb", "4", "--max-seconds", "40",
    "--no-dump", "--console", "usb" if t.startswith("esp32c") else "uart0", "--uart1-tcp", "127.0.0.1:0"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
timer = threading.Timer(60, p.kill); timer.start()
link, ended = None, False
def drain(s):    # what the probe sends to its own loopback
    try:
        while s.recv(4096): pass
    except OSError: pass
for line in iter(p.stdout.readline, b""):
    text = line.decode(errors="replace").rstrip()
    if m := re.search(r"UART1 on tcp ([\d.]+):(\d+)", text):
        link = socket.create_connection((m[1], int(m[2])))
        threading.Thread(target=drain, args=(link,), daemon=True).start()
    if text.startswith("READY"): time.sleep(0.05); link.sendall(b"abcde")
    if re.match(r"PROBE|UART0|REG|RXTO|BAUD|Guru", text): print(t, text, flush=True)
    if text.startswith(("DONE", "Guru")): ended = True; break
p.terminate(); p.wait(); timer.cancel()
sys.exit(0 if ended else 1)
