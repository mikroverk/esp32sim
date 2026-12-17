#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Collect and check the Cardputer ADV fixture's serial output."""

import argparse
from array import array
import json
import math
from pathlib import Path
import re
import statistics
import sys
import time
import wave


def record(port, lines, seconds, command=b"", stop=None):
    if command:
        port.write(command)
    deadline = time.monotonic() + seconds
    found = []
    while time.monotonic() < deadline:
        line = port.readline().decode("ascii", errors="replace").strip()
        if line.startswith("ADV "):
            lines.append(line)
            found.append(line)
            if stop and stop in line:
                break
    return found


def fields(lines, kind, phase=None):
    for line in reversed(lines):
        if line.startswith(f"ADV {kind} "):
            values = dict(item.split("=", 1) for item in line.split()[2:])
            if phase is None or values.get("phase") == phase:
                return values
    return {}


def imu_axis_up(imu, axis):
    if imu.get("enabled") != "1" or imu.get("raw_ok") != "1":
        return False
    try:
        x, y, z = map(float, imu.get("accel", "").split(","))
    except ValueError:
        return False
    axes = (x, y, z)
    lateral = math.hypot(*(value for index, value in enumerate(axes) if index != axis))
    # Allow sensor error and a slightly uneven surface while checking sign and axis.
    return axes[axis] > 0 and lateral < 0.30 and 0.75 < math.hypot(*axes) < 1.25


def check_snapshot(lines, require_readback=False):
    target = fields(lines, "target")
    display = fields(lines, "display")
    codec = fields(lines, "codec")
    codec_burst = fields(lines, "codec-burst")
    end = lines.index("ADV snapshot-end") if "ADV snapshot-end" in lines else len(lines)
    imu = fields(lines[:end], "imu")
    keypad_boot = fields(lines, "tca", "boot")
    keypad = fields(lines, "tca", "ready")
    gram = fields(lines, "gram")
    bmi = "ADV bmi addr=69 ack=1 id=24" in lines[:end]
    checks = {
        "board_and_memory": target == {"adv": "1", "flash": "8388608", "psram": "0"},
        "display_geometry": display.get("width") == "240" and display.get("height") == "135",
        "keypad_initialized": (keypad_boot.get("low_ok") == "1"
                               and keypad.get("low_ok") == "1"
                               and keypad.get("pullup_ok") == "1"
                               and keypad.get("regs2c") == "00,00,00"
                               and keypad.get("irq") == "1"),
        "codec_identity": codec.get("ack") == "1" and codec.get("id") == "8311",
        "codec_single_byte_read": codec_burst.get("ack") == "1" and codec_burst.get("data") == "83ff",
        "imu_at_rest": bmi and imu_axis_up(imu, 2),
    }
    if require_readback:
        checks["display_readback"] = gram.get("count") == "24" and gram.get("mismatches") == "0"
    return checks


def check_inputs(lines, all_keys=False):
    held = set()
    downs = set()
    ups = set()
    saw_chord = False
    g0_edges = []
    for line in lines:
        match = re.fullmatch(r"ADV key row=(\d+) col=(\d+) down=([01])", line)
        if match:
            row, col, down = map(int, match.groups())
            if down:
                downs.add((row, col))
                held.add((row, col))
                saw_chord |= {(2, 0), (2, 2)} <= held
            else:
                ups.add((row, col))
                held.discard((row, col))
        if line.startswith("ADV g0 "):
            g0_edges.append(line)
    checks = {
        "fn_a_and_release": saw_chord and not held,
        "g0_press_release": g0_edges == ["ADV g0 down=1", "ADV g0 down=0"],
    }
    if all_keys:
        all_positions = {(row, col) for row in range(4) for col in range(14)}
        checks["all_56_key_presses_and_releases"] = downs == ups == all_positions
    return checks


def audio_stats(path):
    with wave.open(str(path), "rb") as wav:
        if wav.getsampwidth() != 2:
            raise ValueError("expected 16-bit signed PCM")
        channels, rate = wav.getnchannels(), wav.getframerate()
        pcm = array("h", wav.readframes(wav.getnframes()))
    if sys.byteorder != "little":
        pcm.byteswap()
    samples = pcm[::channels]
    peak = max(map(abs, samples), default=0)
    if not peak:
        return {"sample_rate_hz": rate, "peak": 0, "tone_hz": None, "active_ms": 0}
    active = [i for i, sample in enumerate(samples) if abs(sample) >= peak * 0.1]
    start, end = active[0], active[-1]
    margin = min(rate // 40, (end - start) // 8)
    rising = [i for i in range(start + margin + 1, end - margin)
              if samples[i - 1] <= 0 < samples[i]]
    periods = [y - x for x, y in zip(rising, rising[1:])]
    return {
        "sample_rate_hz": rate,
        "peak": peak,
        "tone_hz": round(rate / statistics.median(periods), 1) if periods else None,
        "active_ms": round(1000 * (end - start + 1) / rate, 1),
    }


def capture(args):
    import serial
    from serial.tools import list_ports

    port_name = args.port
    if not port_name:
        matches = [port.device for port in list_ports.comports()
                   if port.vid == 0x303A and port.pid == 0x1001]
        if len(matches) != 1:
            raise ValueError("connect one ESP32-S3 USB Serial/JTAG device or pass --port")
        port_name = matches[0]

    lines = []
    observations = {}
    port = serial.Serial(baudrate=115200, timeout=0.1, write_timeout=1)
    port.port, port.dtr, port.rts = port_name, True, False
    with port:
        if not args.automatic:
            input("Set the Cardputer flat with the screen facing up, then press Enter. ")
        for _ in range(5):
            if record(port, lines, 1, b"?", "ADV snapshot-end")[-1:] == ["ADV snapshot-end"]:
                break
        else:
            raise ValueError("no fixture response on USB, check it has been flashed and booted")
        record(port, lines, 1, b"d", "ADV gram")
        if args.automatic:
            record(port, lines, 1, b"i", "ADV imu")
        checks = check_snapshot(lines, args.require_readback)
        if not args.automatic:
            print("Hold Fn, tap A, release Fn, then tap G0. I’ll record for 15 seconds.", flush=True)
            inputs = record(port, lines, 15, stop="ADV g0 down=0")
            checks.update(check_inputs(inputs))
            observations["imu_face_up"] = fields(lines[:lines.index("ADV snapshot-end")], "imu")
            # Name the edge touching the table with the keyboard oriented for typing.
            for pose, edge, axis in [("bottom_edge", "bottom long", 1), ("left_edge", "left short", 0)]:
                input(f"Set the Cardputer on its {edge} edge, hold it still, then press Enter. ")
                samples = record(port, lines, 1, b"i", "ADV imu")
                imu = fields(samples, "imu")
                observations[f"imu_{pose}"] = imu
                checks[f"imu_{pose}_axis_up"] = imu.get("fresh") == "1" and imu_axis_up(imu, axis)
        if not args.automatic:
            print("Listen for a short tone on the Cardputer.", flush=True)
        if args.tone or not args.automatic:
            record(port, lines, 1, b"t", "ADV tone")
            checks["tone_accepted"] = fields(lines, "tone").get("ok") == "1"
        if not args.automatic:
            observations["display_correct"] = input("Corners red/green on top, blue/yellow below? [y/n] ").strip().lower() == "y"
            answer = input("Did you hear the tone? [s]peaker, [h]eadphones, [n]either: ").strip().lower()
            observations["tone_heard"] = {"s": "speaker", "h": "headphones", "n": "neither"}.get(answer, "unanswered")
    return {"checks": checks, "observations": observations, "serial": lines}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", "--out", type=Path, default=Path("cardputer-adv-check.json"))
    parser.add_argument("--port", help="physical USB serial port (auto-detected by default)")
    parser.add_argument("--automatic", "--probe", action="store_true", help="collect USB checks without interactive input")
    parser.add_argument("--tone", action="store_true", help="play the physical test tone during automatic capture")
    parser.add_argument("--require-readback", action="store_true", help="require ST7789 panel-memory readback")
    parser.add_argument("--emulator-log", type=Path, help="check CLI output instead of using USB")
    parser.add_argument("--wav", type=Path, help="also check the emulator's captured tone")
    parser.add_argument("--all-keys", action="store_true", help="expect all 56 physical key positions in the emulator log")
    args = parser.parse_args()

    if args.emulator_log:
        lines = [line.strip() for line in args.emulator_log.read_text(errors="replace").splitlines()
                 if line.startswith("ADV ")]
        checks = check_snapshot(lines, args.require_readback)
        checks.update(check_inputs(lines, args.all_keys))
        checks["tone_accepted"] = fields(lines, "tone").get("ok") == "1"
        result = {"checks": checks, "serial": lines}
        if args.wav:
            audio = audio_stats(args.wav)
            result["audio"] = audio
            checks["tone_pcm"] = (audio["tone_hz"] is not None and 950 <= audio["tone_hz"] <= 1050
                                  and 180 <= audio["active_ms"] <= 300)
    else:
        result = capture(args)

    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result["checks"], indent=2))
    print(f"Saved {args.output}")
    return 0 if all(result["checks"].values()) else 1


if __name__ == "__main__":
    sys.exit(main())
