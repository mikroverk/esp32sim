#!/usr/bin/env python3
"""Time one build on the realtime workloads (issue #302): emulated over wall time per chip.

    python3 tools/browser-benchmark/run-realtime.py target/realtime --rounds 5

Builds this checkout's WASM with the production policy (or takes --wasm), then runs each
workload once per round, in turn, every run in a fresh headless Chrome process, exactly as
run-pairs.py captures one arm. Each capture must pass its console checks with zero JIT
failures; every run of a workload must retire the same instruction total (the pinned one in
workloads.json, or the first run's while none is pinned) and print the same console.
The summary gives median, minimum and maximum wall time and realtime ratio per workload.

Workloads: hello-{esp32,s3} use the committed public hello images; busy-poll-* and delay-*
use examples/arduino-busy-poll, built with `pio run -d examples/arduino-busy-poll`.
Mask ROMs come from --rom-dir, ESP32SIM_ROM_DIR, web/wasm/fw or the newest esp-rom-elfs.
"""
import argparse
import importlib.util
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
_spec = importlib.util.spec_from_file_location('run_pairs', HERE / 'run-pairs.py')
pairs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pairs)

PUBLIC = ROOT / 'web/wasm/fw/public'
ROMS = {'esp32': 'esp32_rev300_rom.elf', 's3': 'esp32s3_rev0_rom.elf'}
DEFAULT = ['hello-esp32', 'busy-poll-esp32', 'delay-esp32', 'hello-s3', 'busy-poll-s3', 'delay-s3']


def find_rom(name, rom_dir):
    candidates = [rom_dir, os.environ.get('ESP32SIM_ROM_DIR'), ROOT / 'web/wasm/fw']
    for directory in filter(None, candidates):
        if (Path(directory) / name).is_file():
            return (Path(directory) / name).resolve()
    for base in (Path.home() / '.espressif/tools/esp-rom-elfs', Path.home() / '.platformio/packages/tool-esp-rom-elfs'):
        found = sorted(base.glob(f'**/{name}'))
        if found:
            return found[-1].resolve()
    raise SystemExit(f'{name}: pass --rom-dir or set ESP32SIM_ROM_DIR')


def images(workload, build):
    kind, chip = workload.rsplit('-', 1)
    if kind == 'hello':
        prefix = 'classic-hello' if chip == 'esp32' else 'hello'
        return chip, {'bootloader': PUBLIC / f'{prefix}-bootloader.bin', 'ptable': PUBLIC / f'{prefix}-ptable.bin',
                      'app': PUBLIC / f'{prefix}_world.bin'}
    env = build / f'{chip}-{kind}'
    return chip, {'bootloader': env / 'bootloader.bin', 'ptable': env / 'partitions.bin', 'app': env / 'firmware.bin'}


def spread(values):
    return {'median': statistics.median(values), 'min': min(values), 'max': max(values),
            'stdev': statistics.stdev(values) if len(values) > 1 else 0.0}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('out', type=Path)
    p.add_argument('--workloads', nargs='+', default=DEFAULT, choices=DEFAULT)
    p.add_argument('--rounds', type=int, default=5)
    p.add_argument('--wasm', type=Path, help='an existing release WASM instead of building this checkout')
    p.add_argument('--rom-dir', type=Path)
    p.add_argument('--build-dir', type=Path, default=ROOT / 'examples/arduino-busy-poll/.pio/build')
    p.add_argument('--max-load', type=float, help='before each capture, wait until the 1-minute load average is below this')
    p.add_argument('--chrome', default=os.environ.get('CHROME', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'))
    a = p.parse_args()
    if a.rounds < 1:
        p.error('--rounds must be positive')
    out = a.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    arms, inputs = {}, {}
    for workload in a.workloads:
        chip, files = images(workload, a.build_dir.resolve())
        assets = {'rom': str(find_rom(ROMS[chip], a.rom_dir)), **{k: str(v.resolve()) for k, v in files.items()}}
        for path in assets.values():
            if not Path(path).is_file():
                p.error(f'missing {path} (build the sketch: pio run -d examples/arduino-busy-poll)')
        inputs[workload] = {k: {'path': v, 'sha256': pairs.sha(Path(v))} for k, v in assets.items()}
        assets['workload'] = workload
        # One prepared arm per workload: run-pairs' arm carries its own asset map.
        print(f'Preparing {workload}', flush=True)
        arms[workload] = pairs.prepare(out, workload, ROOT, a.wasm if a.wasm or not arms else next(iter(arms.values())) / 'main.wasm', assets)
    expected = {w: pairs.WORKLOADS[w]['expectedInstructions'] for w in a.workloads}
    rows = []
    for round_ in range(1, a.rounds + 1):
        for workload in a.workloads:
            print(f'Round {round_}/{a.rounds} {workload}', flush=True)
            waited = quiet(a.max_load)
            row = {'round': round_, 'workload': workload, 'loadWaitSeconds': waited,
                   **capture(arms[workload], out / f'{round_}-{workload}', a.chrome, expected, workload)}
            load = json.loads((out / f'{round_}-{workload}' / 'capture.json').read_text())
            row['loadBefore'], row['loadAfter'] = load['loadBefore'], load['loadAfter']
            rows.append(row)
            pairs.write_json(out / 'runs.json', rows)
            print(json.dumps({k: row[k] for k in ('round', 'workload', 'wallSeconds', 'guestSeconds', 'realtimeRatio', 'instructions')}), flush=True)
    results = {}
    for workload in a.workloads:
        mine = [r for r in rows if r['workload'] == workload]
        for field in ('consoleSha256', 'instructions', 'browser', 'v8'):
            if len({r[field] for r in mine}) != 1:
                raise ValueError(f'{workload}: {field} differs between rounds')
        if len({json.dumps(r['provenance'], sort_keys=True) for r in mine}) != 1:
            raise ValueError(f'{workload}: inputs changed within the campaign')
        results[workload] = {'runs': len(mine), 'guestSeconds': mine[0]['guestSeconds'], 'instructions': mine[0]['instructions'],
                             'pinnedInstructions': pairs.WORKLOADS[workload]['expectedInstructions'],
                             'wallSeconds': spread([r['wallSeconds'] for r in mine]),
                             'realtimeRatio': spread([r['realtimeRatio'] for r in mine]),
                             'consoleSha256': mine[0]['consoleSha256'], 'inputs': inputs[workload]}
    first = rows[0]
    summary = {'rounds': a.rounds, 'maxLoad': a.max_load, 'browser': first['browser'], 'v8': first['v8'],
               'wasmSha256': pairs.sha(arms[a.workloads[0]] / 'main.wasm'),
               'commit': pairs.command(['git', 'rev-parse', 'HEAD'], cwd=ROOT),
               'host': {'platform': platform.platform(), 'machine': platform.machine(), 'cpu': cpu_name()},
               'workloads': results, 'runs': rows}
    pairs.write_json(out / 'summary.json', summary)
    for workload, r in results.items():
        print(f"{workload:>16}: {r['guestSeconds']:5.1f} guest s, wall median {r['wallSeconds']['median']:7.3f} s "
              f"[{r['wallSeconds']['min']:.3f}–{r['wallSeconds']['max']:.3f}], realtime {r['realtimeRatio']['median']:.3f}x, "
              f"{r['instructions']:,} insns")


def capture(arm, run, chrome, expected, workload):
    # run-pairs validates against a pinned total; an unpinned workload pins itself on its first run.
    pinned = expected[workload]
    if pinned is None:
        try:
            row = pairs.capture(arm, run, chrome, -1, workload)
        except ValueError as error:
            if 'instruction total' not in str(error):
                raise
            raw = json.loads((run / 'result.json').read_text())
            expected[workload] = raw['result']['instructions']
            # Re-validate the retained capture against the total it just established.
            pairs.validate(raw, expected[workload], workload)
            if raw['result']['provenance']['sha256']['asset/wasm'] != pairs.sha(arm / 'main.wasm'):
                raise ValueError('captured WASM differs from arm artifact')
            pairs.shutil.rmtree(run / 'chrome-profile', ignore_errors=True)
            checked = pairs.comparator.read_run(run)
            r = raw['result']
            return {'consoleSha256': checked['consoleSha256'], 'browser': checked['browser'], 'v8': checked['v8'],
                    'provenance': checked['provenance'], 'wallSeconds': r['wallSeconds'], 'guestSeconds': r['guestSeconds'],
                    'realtimeRatio': r['guestSeconds'] / r['wallSeconds'], 'instructions': r['instructions'],
                    'passed': r['passed'], 'jitFailed': r['jit']['failed'], 'jitBytes': r['jit']['bytes'], 'run': str(run),
                    'pinnedByThisRun': True}
        return row
    return pairs.capture(arm, run, chrome, pinned, workload)


def quiet(limit):
    # A shared host: hold each capture until other work has settled, and record how long that took.
    started = time.monotonic()
    while limit is not None and os.getloadavg()[0] >= limit:
        time.sleep(5)
    return round(time.monotonic() - started, 1)


def cpu_name():
    try:
        return subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        return platform.processor()


if __name__ == '__main__':
    main()
