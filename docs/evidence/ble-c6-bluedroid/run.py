#!/usr/bin/env python3
"""EX275: unchanged ESP-IDF Bluedroid examples on the C6 against the virtual BLE controller.

Each build directory holds EXAMPLE/build from `idf.py set-target CHIP && idf.py build` of
examples/bluetooth/bluedroid/ble/EXAMPLE. With --base (the emulator before the change) it also checks
that the base refuses the C6 Bluedroid builds, and that every --nimble build (a C6 bleprph build
directory) prints the same output on both emulators, wall-clock figures in the stop line aside.
Logs go to --output; the summary is printed as JSON.
"""
import argparse, hashlib, json, pathlib, re, subprocess, sys

APPS = {"gatt_server": "gatt_server_demos", "gatt_client": "gatt_client_demo", "gatt_security_server": "sec_gatts_demo"}
SCRIPTS = {
    "server": "0.5 ble connect\n0.6 ble discover\n1.0 ble read 0x002a\n1.1 ble subscribe 0x002b\n"
              "1.3 ble write 0x002a 68656c6c6f\n1.5 ble disconnect\n",
    "reboot": "0.6 poke 600b1034 80000000\n1.2 ble connect\n1.3 ble read 0x002a\n",
    "security": "0.6 ble connect\n0.8 ble discover\n1.4 ble read 0x002a\n",
}
# (name, chip, example, script, seconds, extra arguments, [ble]/HCI lines on stderr in order, guest console in order)
RUNS = [
    ("c6-gatt_server", "c6", "gatt_server", "server", 2.2, ["--no-reboot"], [
        'advertising name="ESP_GATTS_DEMO" service=00ee service=00ff',
        "connected handle=0x0001 guest=peripheral", "service start=0x0028 end=0x002b uuid=00ff",
        "discovery complete", "read handle=0x002a value=deedbeef",
        "notification handle=0x002a value=000102030405060708090a0b0c0d0e", "write complete handle=0x002b",
        "write complete handle=0x002a", "disconnected", 'advertising name="ESP_GATTS_DEMO"'], [
        "GATTS_DEMO: Advertising start successfully", "GATTS_DEMO: Connected, conn_id 0, remote 02:53:49:00:00:02",
        "GATTS_DEMO: Notification enable", "GATTS_DEMO: 68 65 6c 6c 6f",
        "GATTS_DEMO: Disconnected, remote 02:53:49:00:00:02, reason 0x13", "GATTS_DEMO: Advertising start successfully"]),
    ("c6-gatt_server-reboot", "c6", "gatt_server", "reboot", 1.8, [], [
        'advertising name="ESP_GATTS_DEMO"', 'advertising name="ESP_GATTS_DEMO"',
        "connected handle=0x0001", "read handle=0x002a value=deedbeef"], [
        "GATTS_DEMO: Advertising start successfully", "rst:0x3 (LP_SW_HPSYS)", "GATTS_DEMO: Advertising start successfully",
        "GATTS_DEMO: Connected"]),
    ("c6-gatt_client", "c6", "gatt_client", None, 3.0, ["--no-reboot", "--ble-nearby", "name=ESP_GATTS_DEMO", "--debug", "ble"], [
        "scan report name=esp32sim service=180f", 'scan report addr=fe:fc:18:d0:af:fe rssi=-60 name="ESP_GATTS_DEMO"',
        "[ble] rx [04, 0f, 04, 12, 01, 0d, 20]"], [
        "GATTC_DEMO: Scanning start successfully", "GATTC_DEMO: Device found ESP_GATTS_DEMO",
        "BT_HCI: opcode=0x200d, status= 12: Invalid Param", "GATTC_DEMO: Open failed, status 133"]),
    ("c6-gatt_security_server", "c6", "gatt_security_server", "security", 2.5, ["--no-reboot", "--debug", "ble"], [
        "[ble] tx [01, 06, 20, 0f, 00, 01, 00, 01, 00, 02,", 'advertising service=0d18 name="ESP_BLE_SECURITY"',
        "connected handle=0x0001", "discovery complete", "read handle=0x002a value="], [
        "SEC_GATTS_DEMO: Local privacy config successfully", "SEC_GATTS_DEMO: Advertising start successfully",
        "SEC_GATTS_DEMO: Connected", "SEC_GATTS_DEMO: Pairing failed, reason 0x52", "SEC_GATTS_DEMO: Bonded devices number zero"]),
    ("s3-gatt_client", "s3", "gatt_client", None, 3.0, ["--no-reboot", "--ble-nearby", "name=ESP_GATTS_DEMO", "--debug", "ble"], [
        "[ble] rx [04, 0f, 04, 12, 01, 0d, 20]"], ["GATTC_DEMO: Device found ESP_GATTS_DEMO", "GATTC_DEMO: Open failed, status 133"]),
    ("s3-gatt_security_server", "s3", "gatt_security_server", "security", 2.5, ["--no-reboot", "--debug", "ble"], [
        "[ble] tx [01, 06, 20, 0f, 00, 01, 00, 01, 00, 02,", 'advertising service=0d18 name="ESP_BLE_SECURITY"'], [
        "SEC_GATTS_DEMO: Pairing failed, reason 0x52"]),
]
NIMBLE_SCRIPT = "0.5 ble connect\n0.6 ble discover\n1.0 ble read 0x002a\n"
ROMS = {"c6": "esp32c6_rev0_rom.elf", "s3": "esp32s3_rev0_rom.elf"}
ANSI = re.compile(r"\x1b\[[0-9;]*m")
HCI = re.compile(r"\[ble\] (?:tx|rx) \[[^]]*\]")


def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def boot(emulator, roms, chip, build, app):
    return [emulator, "--chip", chip, "--boot", "rom", "--rom", str(pathlib.Path(roms) / ROMS[chip]),
            "--bootloader", str(build / "bootloader/bootloader.bin"), "--ptable", str(build / "partition_table/partition-table.bin"),
            "--app", str(build / f"{app}.bin"), "--elf", str(build / f"{app}.elf"), "--ble", "--flash-mb", "2", "--no-dump"]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--emulator", required=True)
    p.add_argument("--c6", required=True, help="directory holding EXAMPLE/build for esp32c6")
    p.add_argument("--s3", required=True, help="directory holding EXAMPLE/build for esp32s3")
    p.add_argument("--roms", required=True, help="directory with the ROM ELFs (esp-rom-elfs)")
    p.add_argument("--output", required=True)
    p.add_argument("--base", help="the emulator before the change")
    p.add_argument("--nimble", action="append", default=[], help="a C6 bleprph build directory (needs --base)")
    a = p.parse_args()
    if a.nimble and not a.base:
        p.error("--nimble needs --base")
    out = pathlib.Path(a.output)
    out.mkdir(parents=True, exist_ok=True)
    summary = {"emulator_sha256": sha(a.emulator), "roms": {c: sha(pathlib.Path(a.roms) / r) for c, r in ROMS.items()}, "runs": []}
    hci = {}
    for name, chip, example, script, seconds, extra, ble, serial in RUNS:
        build = pathlib.Path(getattr(a, chip)) / example / "build"
        app = APPS[example]
        command = boot(a.emulator, a.roms, chip, build, app) + ["--max-seconds", str(seconds), *extra]
        if script:
            path = out / f"{script}.script"
            path.write_text(SCRIPTS[script])
            command += ["--script", str(path)]
        result = subprocess.run(command, capture_output=True)
        stdout, stderr = (ANSI.sub("", data.decode(errors="replace")) for data in (result.stdout, result.stderr))
        text = stdout + stderr
        (out / f"{name}.log").write_text(text)
        checks = {}
        for stream, wants in ((stderr, ble), (stdout, serial)):
            at = 0
            for want in wants:
                found = stream.find(want, at)
                checks[want] = found >= 0
                at = found + len(want) if found >= 0 else at
        hci[name] = HCI.findall(text)
        stop = [line for line in text.splitlines() if line.startswith("[emu] stop:")]
        summary["runs"].append({
            "name": name, "exit_code": result.returncode, "checks": checks,
            "passed": result.returncode == 0 and all(checks.values()),
            "inputs": {f.name: sha(f) for f in [build / f"{app}.elf", build / f"{app}.bin"]},
            "first_advertising_s": float(m.group(1)) if (m := re.search(r"\[ble\] t=([0-9.]+)s advertising", stderr)) else None,
            "stop": re.sub(r"in [0-9.]+s wall = [0-9.]+ Minsn/s", "in WALL", stop[-1]) if stop else None,
        })
    if a.base:
        summary["base"] = {"emulator_sha256": sha(a.base), "c6_bluedroid": {}, "nimble_bleprph_c6": []}
        for example, app in APPS.items():
            build = pathlib.Path(a.c6) / example / "build"
            result = subprocess.run(boot(a.base, a.roms, "c6", build, app) + ["--max-seconds", "1"], capture_output=True)
            refusal = [line for line in result.stderr.decode(errors="replace").splitlines() if "requires" in line]
            summary["base"]["c6_bluedroid"][example] = {"exit_code": result.returncode, "error": refusal[-1] if refusal else None}
        path = out / "nimble.script"
        path.write_text(NIMBLE_SCRIPT)
        for build in map(pathlib.Path, a.nimble):
            outputs = []
            for emulator in (a.base, a.emulator):
                result = subprocess.run(boot(emulator, a.roms, "c6", build, "bleprph") + ["--max-seconds", "1.5", "--no-reboot", "--script", str(path)],
                                        capture_output=True)
                outputs.append(re.sub(rb"in [0-9.]+s wall = [0-9.]+ Minsn/s", b"in WALL", result.stdout + result.stderr))
            summary["base"]["nimble_bleprph_c6"].append({
                "bleprph.elf": sha(build / "bleprph.elf"), "bleprph.bin": sha(build / "bleprph.bin"),
                "output_sha256": [hashlib.sha256(o).hexdigest() for o in outputs], "lines": outputs[1].count(b"\n"),
                "identical": outputs[0] == outputs[1]})
    for example in ["gatt_client", "gatt_security_server"]:
        s3, c6 = hci[f"s3-{example}"], hci[f"c6-{example}"]
        summary[f"hci_{example}"] = {"s3_packets": len(s3), "c6_packets": len(c6),
                                     "differing": [[x, y] for x, y in zip(s3, c6) if x != y] + ([] if len(s3) == len(c6) else [["length", ""]])}
    json.dump(summary, sys.stdout, indent=1)
    print()
    base = summary.get("base", {})
    refused = all(r["exit_code"] != 0 and r["error"] and "ble_transport_to_ll_cmd_impl" in r["error"] for r in base.get("c6_bluedroid", {}).values())
    same = all(n["identical"] for n in base.get("nimble_bleprph_c6", []))
    return 0 if all(r["passed"] for r in summary["runs"]) and refused and same else 1


if __name__ == "__main__":
    sys.exit(main())
