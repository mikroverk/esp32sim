#!/usr/bin/env python3
"""Time one build on the realtime workloads (issue #302): emulated over wall time per chip.

    python3 tools/browser-benchmark/run-realtime.py target/realtime --rounds 6 --max-load 6

Builds this checkout's WASM with the production policy (or takes --wasm), checks that it is a
timing artifact (no DWARF, name section kept, no diagnostic export; a supplied WASM, and a build
record beside it, before anything is written), then runs each workload once
per round, every run in a fresh headless Chrome process, exactly as run-pairs.py captures one arm.
The order of the workloads rotates by one place each round.

Inputs are identified before timing: the mask ROMs against tools/fetch-rom-elfs.sh, the hello
images against this checkout's committed files, the sketch images against
examples/arduino-busy-poll/SHA256SUMS. Each capture must pass its console checks (exact line
counts, tick numbering and millisecond steps) with zero JIT failures.

Modes:
  default      every run must retire the pinned instruction total and print the pinned console
               (workloads.json); unidentified inputs are refused.
  --candidate  for a build that is meant to change the instruction total (an exact time-skip, for
               example): the total may differ from the pin and is reported with its difference,
               but the console must still equal the pinned console byte for byte, and every run of
               a workload must retire the same total.
  --unpinned   exploration: no pins, unidentified inputs allowed; runs of a workload must still
               agree with each other. Not evidence of a pinned workload.

Guest seconds are the emulator's modeled time: cycles counted by its timing model divided by the
chip clock (cpuHz), not silicon time. The realtime ratio is guest seconds over wall seconds.

--max-load holds each capture until the 1-minute load average is below the limit, for at most
--max-wait seconds (then the campaign stops); the load is also sampled while each capture runs.
summary.json keeps local paths; receipt.json is the same record with them removed, and only the
number of untracked files in the tree status, for evidence.
"""
import argparse
import hashlib
import importlib.util
import json
import os
import platform
from pathlib import Path
import re
import statistics
import subprocess
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
_spec = importlib.util.spec_from_file_location('run_pairs', HERE / 'run-pairs.py')
pairs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pairs)

SCHEMA = 'run-realtime-v2'
PUBLIC = ROOT / 'web/wasm/fw/public'
SKETCH = ROOT / 'examples/arduino-busy-poll'
ROMS = {'esp32': 'esp32_rev300_rom.elf', 's3': 'esp32s3_rev0_rom.elf'}
DEFAULT = ['hello-esp32', 'busy-poll-esp32', 'delay-esp32', 'hello-s3', 'busy-poll-s3', 'delay-s3']
HARNESS = ['run-realtime.py', 'run-pairs.py', 'compare-runs.py', 'serve.py', 'capture-battery.mjs',
           'battery.html', 'battery.mjs', 'battery-worker.mjs', 'workloads.json']


class LoadGateTimeout(RuntimeError):
    pass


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


def rom_pins(script=ROOT / 'tools/fetch-rom-elfs.sh'):
    # The fetch script's ROMS="..." list: one "<name> <sha256>" per line.
    block = re.search(r'^ROMS="([^"]*)"', script.read_text(), re.M).group(1)
    return dict(line.split() for line in block.splitlines() if line.strip())


def sketch_pins(sums=SKETCH / 'SHA256SUMS'):
    pins = {}
    for line in sums.read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        parts = Path(name).parts
        if parts[:2] == ('.pio', 'build'):
            pins[parts[2:]] = digest   # (env, file)
    return pins


def committed_sha(path):
    # The file's bytes at HEAD, when it is committed in this checkout.
    try:
        relative = path.resolve().relative_to(ROOT).as_posix()
        blob = subprocess.check_output(['git', 'cat-file', 'blob', f'HEAD:{relative}'], cwd=ROOT, stderr=subprocess.DEVNULL)
    except (ValueError, subprocess.CalledProcessError):
        return None
    return hashlib.sha256(blob).hexdigest()


def identify(kind, path, roms, sketch):
    """What pins this input, and whether the file matches it."""
    digest = pairs.sha(path)
    if kind == 'rom':
        source, pinned = 'tools/fetch-rom-elfs.sh', roms.get(path.name)
    elif path.resolve().is_relative_to(PUBLIC):
        source, pinned = 'committed at HEAD', committed_sha(path)
    else:
        source, pinned = 'examples/arduino-busy-poll/SHA256SUMS', sketch.get((path.parent.name, path.name))
    return {'path': str(path), 'sha256': digest, 'pinnedBy': source if pinned else None,
            'matchesPin': None if pinned is None else digest == pinned}


def check_identified(workload, inputs, unpinned):
    for kind, identity in inputs.items():
        if identity['matchesPin'] is False:
            problem = f"{workload} {kind}: {identity['path']} differs from its pin in {identity['pinnedBy']}"
        elif identity['matchesPin'] is None:
            problem = f"{workload} {kind}: {identity['path']} has no pin"
        else:
            continue
        if not unpinned:
            raise SystemExit(problem + ' (rebuild it, or pass --unpinned to explore)')
        print('warning: ' + problem, flush=True)


def pins_for(workloads, mode):
    pins = {w: {'instructions': pairs.WORKLOADS[w].get('expectedInstructions'),
                'consoleSha256': pairs.WORKLOADS[w].get('expectedConsoleSha256')} for w in workloads}
    if mode != 'unpinned':
        missing = [w for w, pin in pins.items() if pin['consoleSha256'] is None or (mode == 'default' and pin['instructions'] is None)]
        if missing:
            raise SystemExit(f'no pinned instruction total or console in workloads.json for {", ".join(missing)}; pass --unpinned to explore')
    return pins


def judge(row, pin, mode):
    """Hold one capture to its pins; return what the summary records about them."""
    if mode == 'unpinned':
        return {}
    if row['consoleSha256'] != pin['consoleSha256']:
        raise ValueError(f"{row['workload']}: console {row['consoleSha256']} differs from the pinned {pin['consoleSha256']}")
    if mode == 'default' and row['instructions'] != pin['instructions']:
        raise ValueError(f"{row['workload']}: instruction total {row['instructions']} != pinned {pin['instructions']}")
    return {'pinnedInstructions': pin['instructions'], 'instructionDelta': None if pin['instructions'] is None else row['instructions'] - pin['instructions']}


def round_order(workloads, round_):
    # Rotate by one place per round: over len(workloads) rounds each workload takes every position once.
    shift = (round_ - 1) % len(workloads)
    return workloads[shift:] + workloads[:shift]


def quiet(limit, max_wait, load=os.getloadavg, clock=time.monotonic, sleep=time.sleep):
    # A shared host: hold each capture until other work has settled, but not forever.
    started = clock()
    while limit is not None and load()[0] >= limit:
        if clock() - started >= max_wait:
            raise LoadGateTimeout(f'the 1-minute load average stayed at or above {limit} for {max_wait} s')
        sleep(5)
    return round(clock() - started, 1)


class LoadSampler:
    """Samples the 1-minute load average while a capture runs (at its start, then every interval)."""

    def __init__(self, interval=5.0, load=os.getloadavg):
        self.interval, self.load, self.samples = interval, load, []
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self):
        while True:
            self.samples.append(round(self.load()[0], 2))
            if self._stop.wait(self.interval):
                break

    def __enter__(self):
        self._thread.start()
        return self

    def __exit__(self, *_):
        self._stop.set()
        self._thread.join()
        self.samples.append(round(self.load()[0], 2))

    def summary(self):
        return {'samples': len(self.samples), **spread(self.samples)}


def spread(values):
    return {'median': statistics.median(values), 'min': min(values), 'max': max(values),
            'stdev': statistics.stdev(values) if len(values) > 1 else 0.0}


def check_campaign(rows):
    """Every run of the campaign in one browser and build; every run of a workload alike."""
    for field in ('browser', 'v8', 'wasmSha256'):
        values = {r[field] for r in rows}
        if len(values) != 1:
            raise ValueError(f'{field} changed during the campaign: {sorted(values)}')
    for workload in dict.fromkeys(r['workload'] for r in rows):
        mine = [r for r in rows if r['workload'] == workload]
        for field in ('consoleSha256', 'instructions', 'board', 'flashMb', 'psramMb', 'cpuHz'):
            if len({r[field] for r in mine}) != 1:
                raise ValueError(f'{workload}: {field} differs between rounds')
        if len({json.dumps(r['provenance'], sort_keys=True) for r in mine}) != 1:
            raise ValueError(f'{workload}: inputs changed within the campaign')


def check_definition(workload, row):
    # The board and memory a run used are the ones workloads.json defines.
    definition = pairs.WORKLOADS[workload]
    for field in ('board', 'flashMb', 'psramMb'):
        if field in definition and row[field] != definition[field]:
            raise ValueError(f'{workload}: ran with {field} {row[field]}, defined as {definition[field]}')


def portable(value):
    """The record without local paths: repository paths become relative, others keep their name.
    A tree status keeps its tracked changes and only the number of untracked files, whose names
    come from the developer's checkout."""
    if isinstance(value, dict):
        out = {k: portable(v) for k, v in value.items() if k not in ('run', 'tree')}
        if isinstance(value.get('treeStatus'), list):
            out['treeStatus'] = [line for line in out['treeStatus'] if not line.startswith('??')]
            out['treeUntracked'] = len(value['treeStatus']) - len(out['treeStatus'])
        return out
    if isinstance(value, list):
        return [portable(v) for v in value]
    if isinstance(value, str) and value.startswith('/'):
        path = Path(value)
        return path.relative_to(ROOT).as_posix() if path.is_relative_to(ROOT) else path.name
    return value


def timing_artifact(wasm):
    # The static production check: no DWARF, the name section kept, no diagnostic export.
    run = subprocess.run(['node', str(ROOT / 'tools/check-wasm-sections.mjs'), '--timing', str(wasm)], capture_output=True, text=True)
    if run.returncode != 0:
        errors = [line.removeprefix('Error: ') for line in run.stderr.splitlines() if line.startswith('Error: ')]
        raise SystemExit(f'{wasm}: not a timing artifact: {errors[-1] if errors else run.stderr.strip()}')
    return json.loads(run.stdout)


def check_supplied(wasm):
    """Refuse a supplied WASM before anything is prepared: it must pass the static check, and a
    build record beside it (run-pairs' build.json, matched by hash) must not name a diagnostic feature."""
    if not wasm.is_file():
        raise SystemExit(f'{wasm}: no such WASM')
    timing_artifact(wasm)
    record = wasm.resolve().with_name('build.json')
    if record.is_file():
        original = json.loads(record.read_text())
        if original.get('wasmSha256') == pairs.sha(wasm):
            try:
                pairs.validate_timing_build(original)
            except ValueError as error:
                raise SystemExit(f'{wasm}: {error} (build record {record})') from None


def provenance(arm, timing):
    record = json.loads((arm / 'build.json').read_text())
    artifact = record.get('artifactBuild') or {}
    return {'harnessCommit': record['commit'], 'treeDirty': record['treeDirty'], 'treeStatus': record['treeStatus'],
            'sourcePatchSha256': pairs.sha(arm / 'source.patch'),
            'wasmOrigin': record['wasmOrigin'], 'wasmCommit': record['wasmCommit'],
            'suppliedWasm': record['suppliedWasm'], 'artifactBuildCommit': artifact.get('commit'),
            'rustc': record.get('rustc') or artifact.get('rustc'), 'rustflags': record.get('rustflags'),
            'releaseProfile': record.get('releaseProfile'), 'wasmSha256': record['wasmSha256'], 'timingArtifact': timing}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('out', type=Path)
    p.add_argument('--workloads', nargs='+', default=DEFAULT, choices=DEFAULT)
    p.add_argument('--rounds', type=int, default=6)
    p.add_argument('--wasm', type=Path, help='an existing release WASM instead of building this checkout')
    p.add_argument('--rom-dir', type=Path)
    p.add_argument('--build-dir', type=Path, default=SKETCH / '.pio/build')
    p.add_argument('--max-load', type=float, help='before each capture, wait until the 1-minute load average is below this')
    p.add_argument('--max-wait', type=float, default=900, help='seconds to wait for --max-load before stopping (default 900)')
    p.add_argument('--load-interval', type=float, default=5, help='seconds between load samples during a capture')
    mode = p.add_mutually_exclusive_group()
    mode.add_argument('--candidate', action='store_true', help='allow a changed instruction total; the console must still match its pin')
    mode.add_argument('--unpinned', action='store_true', help='explore without pins or identified inputs')
    p.add_argument('--chrome', default=os.environ.get('CHROME', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'))
    a = p.parse_args()
    if a.rounds < 1:
        p.error('--rounds must be positive')
    if a.max_load is not None and not a.max_load > 0:
        p.error('--max-load must be a positive load average')
    if not a.max_wait > 0 or not a.load_interval > 0:
        p.error('--max-wait and --load-interval must be positive')
    if a.wasm is not None:
        check_supplied(a.wasm)
    mode = 'candidate' if a.candidate else 'unpinned' if a.unpinned else 'default'
    pins = pins_for(a.workloads, mode)
    roms, sketch = rom_pins(), sketch_pins()
    out = a.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    arms, inputs = {}, {}
    for workload in a.workloads:
        chip, files = images(workload, a.build_dir.resolve())
        assets = {'rom': find_rom(ROMS[chip], a.rom_dir), **{k: v.resolve() for k, v in files.items()}}
        for path in assets.values():
            if not path.is_file():
                p.error(f'missing {path} (build the sketch: pio run -d examples/arduino-busy-poll)')
        inputs[workload] = {k: identify(k, v, roms, sketch) for k, v in assets.items()}
        check_identified(workload, inputs[workload], mode == 'unpinned')
        # One prepared arm per workload: run-pairs' arm carries its own asset map.
        print(f'Preparing {workload}', flush=True)
        wasm = a.wasm if a.wasm or not arms else next(iter(arms.values())) / 'main.wasm'
        arms[workload] = pairs.prepare(out, workload, ROOT, wasm, {**{k: str(v) for k, v in assets.items()}, 'workload': workload})
    first = arms[a.workloads[0]]
    timing = timing_artifact(first / 'main.wasm')
    build = provenance(first, timing)
    if a.wasm is not None and build['wasmCommit'] is None:
        print(f"warning: {build['wasmOrigin']}: the supplied WASM is not tied to a commit; the summary says so", flush=True)
    if build['treeDirty']:
        print('warning: the checkout has uncommitted changes; the summary records them instead of a commit', flush=True)
    rows, orders = [], []
    for round_ in range(1, a.rounds + 1):
        order = round_order(a.workloads, round_)
        orders.append(order)
        for position, workload in enumerate(order, 1):
            print(f'Round {round_}/{a.rounds} {workload}', flush=True)
            waited = quiet(a.max_load, a.max_wait)
            run = out / f'{round_}-{workload}'
            with LoadSampler(a.load_interval) as sampler:
                captured = pairs.capture(arms[workload], run, a.chrome, pins[workload]['instructions'] if mode == 'default' else None, workload)
            record = json.loads((run / 'capture.json').read_text())
            row = {'round': round_, 'position': position, 'workload': workload, 'loadWaitSeconds': waited, **captured,
                   'wasmSha256': captured['provenance']['sha256']['asset/wasm'],
                   'loadBefore': record['loadBefore'], 'loadAfter': record['loadAfter'], 'loadDuring': sampler.summary()}
            check_definition(workload, row)
            row.update(judge(row, pins[workload], mode))
            rows.append(row)
            pairs.write_json(out / 'runs.json', rows)
            print(json.dumps({k: row[k] for k in ('round', 'workload', 'wallSeconds', 'guestSeconds', 'realtimeRatio', 'instructions')}), flush=True)
    check_campaign(rows)
    results = {}
    for workload in a.workloads:
        mine = [r for r in rows if r['workload'] == workload]
        one = mine[0]
        wall = spread([r['wallSeconds'] for r in mine])
        results[workload] = {
            'runs': len(mine), 'board': one['board'], 'flashMb': one['flashMb'], 'psramMb': one['psramMb'], 'cpuHz': one['cpuHz'],
            'guestSeconds': one['guestSeconds'], 'instructions': one['instructions'],
            'pinnedInstructions': pins[workload]['instructions'], 'instructionDelta': one.get('instructionDelta'),
            'consoleSha256': one['consoleSha256'], 'pinnedConsoleSha256': pins[workload]['consoleSha256'],
            'jitInstructions': one['jitInstructions'],
            'modeledInstructionsPerGuestSecond': one['instructions'] / one['guestSeconds'],
            'instructionsPerWallSecondAtMedian': one['instructions'] / wall['median'],
            'wallSeconds': wall, 'realtimeRatio': spread([r['realtimeRatio'] for r in mine]),
            'loadDuringMedian': spread([r['loadDuring']['median'] for r in mine]),
            'inputs': inputs[workload]}
    summary = {'schema': SCHEMA, 'mode': mode, 'rounds': a.rounds, 'order': orders,
               'gate': {'maxLoad': a.max_load, 'maxWaitSeconds': a.max_wait, 'loadIntervalSeconds': a.load_interval},
               'browser': rows[0]['browser'], 'v8': rows[0]['v8'], 'build': build,
               'harnessSha256': {name: pairs.sha(HERE / name) for name in HARNESS},
               'host': {'platform': platform.platform(), 'machine': platform.machine(), 'cpu': cpu_name(), 'logicalCpus': os.cpu_count()},
               'reference': 'guestSeconds = modeled cycles / cpuHz (the emulator timing model); realtimeRatio = guestSeconds / wallSeconds',
               'workloads': results, 'runs': rows}
    pairs.write_json(out / 'summary.json', summary)
    pairs.write_json(out / 'receipt.json', portable(summary))
    for workload, r in results.items():
        print(f"{workload:>16}: {r['guestSeconds']:5.1f} guest s, wall median {r['wallSeconds']['median']:7.3f} s "
              f"[{r['wallSeconds']['min']:.3f}–{r['wallSeconds']['max']:.3f}], realtime {r['realtimeRatio']['median']:.3f}x, "
              f"{r['instructions']:,} insns")


def cpu_name():
    try:
        return subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        return platform.processor()


if __name__ == '__main__':
    main()
