#!/usr/bin/env python3
"""Build target/release/esp32sim with profile-guided optimisation (EX284 in docs/experiments.md).

    python tools/pgo-build.py TRAIN [ARG...]

TRAIN is a command that runs the workloads to optimise for with the emulator named by $ESP32SIM_EXE. It may start
several emulators at once. Needs `rustup component add llvm-tools` for the toolchain in use ($RUSTUP_TOOLCHAIN).
"""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True, cwd=ROOT).stdout


def build(host, target_dir, flag):
    flags = f"{os.environ.get('RUSTFLAGS', '')} {flag}".strip()
    subprocess.run(["cargo", "build", "--release", "-p", "esp32sim", "--bin", "esp32sim", "--target", host, "--target-dir", str(target_dir)],
                   check=True, cwd=ROOT, env={**os.environ, "RUSTFLAGS": flags})
    return target_dir / host / "release" / f"esp32sim{SUFFIX}"


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    host = next(line.split()[1] for line in output("rustc", "-vV").splitlines() if line.startswith("host:"))
    profdata = Path(output("rustc", "--print", "sysroot").strip()) / "lib/rustlib" / host / "bin" / f"llvm-profdata{SUFFIX}"
    if not profdata.is_file():
        sys.exit(f"{profdata} is missing: run `rustup component add llvm-tools`")
    with tempfile.TemporaryDirectory(prefix="esp32sim-pgo-") as scratch:
        raw, merged = Path(scratch) / "raw", Path(scratch) / "merged.profdata"
        trainer = build(host, ROOT / "target" / "pgo", f"-Cprofile-generate={raw}")
        subprocess.run(sys.argv[1:], check=True, env={**os.environ, "ESP32SIM_EXE": str(trainer)})
        profiles = [str(path) for path in raw.glob("*.profraw")]
        if not profiles:
            sys.exit("the training command ran no emulator from $ESP32SIM_EXE")
        subprocess.run([str(profdata), "merge", "-o", str(merged), *profiles], check=True)
        built = build(host, ROOT / "target" / "pgo", f"-Cprofile-use={merged}")
        target = ROOT / "target" / "release" / built.name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(built, target)
        print(f"wrote {target}")


if __name__ == "__main__":
    main()
