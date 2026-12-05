"""Offline tests for run-realtime.py's gates: load wait, order, pins, inputs and campaign checks."""
import copy
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('run_realtime', Path(__file__).with_name('run-realtime.py'))
realtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(realtime)


class Clock:
    def __init__(self):
        self.now = 0.0

    def __call__(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class LoadGateTests(unittest.TestCase):
    def test_no_limit_does_not_wait(self):
        self.assertEqual(realtime.quiet(None, 10, load=lambda: (99, 0, 0)), 0.0)

    def test_waits_until_the_load_falls(self):
        clock, loads = Clock(), iter([12, 11, 9])
        waited = realtime.quiet(10, 60, load=lambda: (next(loads), 0, 0), clock=clock, sleep=clock.sleep)
        self.assertEqual(waited, 10.0)

    def test_gives_up_after_the_bound(self):
        clock = Clock()
        with self.assertRaisesRegex(realtime.LoadGateTimeout, 'stayed at or above 10 for 30'):
            realtime.quiet(10, 30, load=lambda: (11, 0, 0), clock=clock, sleep=clock.sleep)
        self.assertEqual(clock.now, 30)

    def test_samples_the_load_during_a_capture(self):
        loads = iter(range(100))
        with realtime.LoadSampler(0.001, load=lambda: (next(loads), 0, 0)) as sampler:
            pass
        self.assertGreaterEqual(sampler.summary()['samples'], 2, 'at the start and at the end')

    def test_rejects_unusable_gate_arguments(self):
        with tempfile.TemporaryDirectory() as tmp:
            for args in (['--max-load', '0'], ['--max-load', '-1'], ['--max-wait', '0'], ['--candidate', '--unpinned'], ['--rounds', '0']):
                with self.subTest(args=args):
                    run = subprocess.run([sys.executable, str(Path(__file__).with_name('run-realtime.py')), str(Path(tmp) / 'out'), *args],
                                         capture_output=True, text=True)
                    self.assertEqual(run.returncode, 2, run.stderr)
                    self.assertFalse((Path(tmp) / 'out').exists(), 'nothing is prepared before the arguments hold')


class OrderTests(unittest.TestCase):
    def test_rotation_puts_every_workload_in_every_position(self):
        workloads = realtime.DEFAULT
        orders = [realtime.round_order(workloads, r) for r in range(1, len(workloads) + 1)]
        for position in range(len(workloads)):
            self.assertEqual(sorted(order[position] for order in orders), sorted(workloads))
        self.assertEqual(orders[0], workloads)
        self.assertEqual(realtime.round_order(workloads, len(workloads) + 1), workloads)


def row(workload='busy-poll-esp32', **changes):
    base = {'workload': workload, 'browser': 'Chrome/158', 'v8': '15.8', 'wasmSha256': 'w', 'consoleSha256': 'c',
            'instructions': 100, 'board': 'esp32dev', 'flashMb': 4, 'psramMb': 0, 'cpuHz': 240e6,
            'provenance': {'sha256': {'asset/app': 'a'}}}
    return {**base, **changes}


class CampaignTests(unittest.TestCase):
    def test_accepts_one_browser_and_matching_runs(self):
        realtime.check_campaign([row(), row(), row('delay-s3', instructions=7, board='none', flashMb=8, cpuHz=240e6)])

    def test_rejects_a_browser_or_build_change_between_workloads(self):
        for field, value in (('browser', 'Chrome/159'), ('v8', '15.9'), ('wasmSha256', 'x')):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, f'{field} changed during the campaign'):
                realtime.check_campaign([row(), row('delay-s3', **{field: value})])

    def test_rejects_runs_of_a_workload_that_disagree(self):
        for field, value in (('instructions', 101), ('consoleSha256', 'd'), ('psramMb', 4), ('cpuHz', 160e6)):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, f'{field} differs between rounds'):
                realtime.check_campaign([row(), row(**{field: value})])
        with self.assertRaisesRegex(ValueError, 'inputs changed'):
            realtime.check_campaign([row(), row(provenance={'sha256': {'asset/app': 'b'}})])

    def test_board_and_memory_must_be_the_defined_ones(self):
        realtime.check_definition('busy-poll-s3', row('busy-poll-s3', board='none', flashMb=8, psramMb=0))
        with self.assertRaisesRegex(ValueError, 'psramMb 2, defined as 0'):
            realtime.check_definition('busy-poll-s3', row('busy-poll-s3', board='none', flashMb=8, psramMb=2))


class PinTests(unittest.TestCase):
    pin = {'instructions': 100, 'consoleSha256': 'c'}

    def test_default_mode_holds_both_pins(self):
        self.assertEqual(realtime.judge(row(), self.pin, 'default'), {'pinnedInstructions': 100, 'instructionDelta': 0})
        with self.assertRaisesRegex(ValueError, 'instruction total 99 != pinned 100'):
            realtime.judge(row(instructions=99), self.pin, 'default')
        with self.assertRaisesRegex(ValueError, 'console d differs'):
            realtime.judge(row(consoleSha256='d'), self.pin, 'default')

    def test_candidate_mode_allows_another_total_but_not_another_console(self):
        self.assertEqual(realtime.judge(row(instructions=60), self.pin, 'candidate')['instructionDelta'], -40)
        with self.assertRaisesRegex(ValueError, 'console'):
            realtime.judge(row(instructions=60, consoleSha256='d'), self.pin, 'candidate')

    def test_unpinned_mode_records_no_pin(self):
        self.assertEqual(realtime.judge(row(instructions=1, consoleSha256='z'), self.pin, 'unpinned'), {})

    def test_the_six_workloads_are_pinned(self):
        pins = realtime.pins_for(realtime.DEFAULT, 'default')
        self.assertTrue(all(p['instructions'] and len(p['consoleSha256']) == 64 for p in pins.values()))

    def test_a_missing_pin_needs_the_explicit_mode(self):
        saved = copy.deepcopy(realtime.pairs.WORKLOADS)
        try:
            realtime.pairs.WORKLOADS['delay-s3']['expectedInstructions'] = None
            with self.assertRaisesRegex(SystemExit, 'delay-s3'):
                realtime.pins_for(['delay-s3'], 'default')
            realtime.pins_for(['delay-s3'], 'candidate')   # the console pin is what a candidate keeps
            del realtime.pairs.WORKLOADS['delay-s3']['expectedConsoleSha256']
            with self.assertRaisesRegex(SystemExit, 'delay-s3'):
                realtime.pins_for(['delay-s3'], 'candidate')
            realtime.pins_for(['delay-s3'], 'unpinned')
        finally:
            realtime.pairs.WORKLOADS.clear()
            realtime.pairs.WORKLOADS.update(saved)


class InputTests(unittest.TestCase):
    def test_identifies_roms_hello_images_and_sketch_images(self):
        with tempfile.TemporaryDirectory() as tmp:
            rom = Path(tmp) / 'esp32_rev300_rom.elf'
            rom.write_bytes(b'not the ROM')
            identity = realtime.identify('rom', rom, realtime.rom_pins(), {})
            self.assertEqual((identity['pinnedBy'], identity['matchesPin']), ('tools/fetch-rom-elfs.sh', False))
            app = Path(tmp) / 'esp32-busy-poll' / 'firmware.bin'
            app.parent.mkdir()
            app.write_bytes(b'x')
            pins = realtime.sketch_pins()
            self.assertEqual(realtime.identify('app', app, {}, pins)['matchesPin'], False)
            other = Path(tmp) / 'elsewhere' / 'firmware.bin'
            other.parent.mkdir()
            other.write_bytes(b'x')
            self.assertIsNone(realtime.identify('app', other, {}, pins)['matchesPin'])
        hello = realtime.identify('app', realtime.PUBLIC / 'classic-hello_world.bin', {}, {})
        self.assertEqual((hello['pinnedBy'], hello['matchesPin']), ('committed at HEAD', True))

    def test_sketch_pins_name_the_four_environments(self):
        envs = {env for env, _ in realtime.sketch_pins()}
        self.assertEqual(envs, {'esp32-busy-poll', 'esp32-delay', 's3-busy-poll', 's3-delay'})

    def test_unidentified_inputs_stop_a_pinned_campaign(self):
        inputs = {'rom': {'path': '/r', 'pinnedBy': 'x', 'matchesPin': False}}
        with self.assertRaisesRegex(SystemExit, 'differs from its pin'):
            realtime.check_identified('w', inputs, False)
        with self.assertRaisesRegex(SystemExit, 'has no pin'):
            realtime.check_identified('w', {'app': {'path': '/a', 'pinnedBy': None, 'matchesPin': None}}, False)
        realtime.check_identified('w', inputs, True)


def exporting(*names):
    """A valid WASM module: one empty function exported under each name, then a name section."""
    def section(id_, content):
        return bytes([id_, len(content)]) + content
    exports = b''.join(bytes([len(name)]) + name.encode() + bytes([0, i]) for i, name in enumerate(names))
    return (b'\0asm\x01\0\0\0' + section(1, bytes([1, 0x60, 0, 0])) + section(3, bytes([len(names), *[0] * len(names)]))
            + section(7, bytes([len(names)]) + exports) + section(10, bytes([len(names)]) + b'\x02\x00\x0b' * len(names))
            + bytes([0, 5, 4]) + b'name')


def git(tree, *args):
    return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', *args],
                          cwd=tree, check=True, capture_output=True, text=True).stdout.strip()


class SuppliedWasmTests(unittest.TestCase):
    """From a clean checkout B, an instrumented --wasm built at a dirty revision A is refused."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        # Checkout B: the harness and the repository's .gitignore (so the bytecode a run writes is
        # ignored, as in a real checkout), committed, nothing else changed.
        self.b = self.tmp / 'b'
        listed = git(realtime.ROOT, 'ls-files', '.gitignore', 'tools/browser-benchmark', 'examples/arduino-busy-poll',
                     'tools/check-wasm-sections.mjs', 'tools/fetch-rom-elfs.sh').splitlines()
        for name in listed:
            (self.b / name).parent.mkdir(parents=True, exist_ok=True)
            (self.b / name).write_bytes((realtime.ROOT / name).read_bytes())
        git(self.b, 'init', '-q')
        git(self.b, 'add', '.')
        git(self.b, 'commit', '-qm', 'B')
        # Revision A: committed, then edited; its build is recorded the way run-pairs records one.
        self.a = self.tmp / 'a'
        self.a.mkdir()
        (self.a / 'lib.rs').write_text('fn main() {}\n')
        git(self.a, 'init', '-q')
        git(self.a, 'add', '.')
        git(self.a, 'commit', '-qm', 'A')
        (self.a / 'lib.rs').write_text('fn main() { census(); }\n')

    def built_at_a(self, name, module, features=None):
        arm = self.tmp / name
        arm.mkdir()
        (arm / 'main.wasm').write_bytes(module)
        if features is not None:
            state = realtime.pairs.tree_state(self.a)
            realtime.pairs.write_json(arm / 'build.json', {
                'commit': git(self.a, 'rev-parse', 'HEAD'), 'treeDirty': state['dirty'], 'treeStatus': state['status'],
                'suppliedWasm': None, 'buildFeatures': features, 'wasmSha256': realtime.pairs.sha(arm / 'main.wasm')})
        return arm / 'main.wasm'

    def run_b(self, out, wasm):
        env = {k: v for k, v in os.environ.items() if k != 'ESP32SIM_ROM_DIR'}
        return subprocess.run([sys.executable, str(self.b / 'tools/browser-benchmark/run-realtime.py'), str(out),
                               '--wasm', str(wasm), '--rounds', '1'], cwd=self.b, env=env, capture_output=True, text=True)

    def test_refused_with_no_summary_attributed_to_b(self):
        self.assertTrue(realtime.pairs.tree_state(self.a)['dirty'])
        census = exporting('esp32sim_run', 'esp32sim_kernel_census')
        cases = [('census export, A recorded', self.built_at_a('recorded', census, features=[]), 'diagnostic exports: esp32sim_kernel_census'),
                 ('census export, no record', self.built_at_a('bare', census), 'diagnostic exports: esp32sim_kernel_census'),
                 ('A recorded cpu-profile', self.built_at_a('declared', exporting('esp32sim_run'), features=['cpu-profile']),
                  "diagnostic build cannot be used for timing: ['cpu-profile']")]
        for name, wasm, reason in cases:
            with self.subTest(name):
                self.assertFalse(realtime.pairs.tree_state(self.b)['dirty'], 'B is a clean checkout')
                out = self.tmp / f'out-{wasm.parent.name}'
                run = self.run_b(out, wasm)
                self.assertEqual(run.returncode, 1, run.stderr)
                self.assertIn(reason, run.stderr)
                self.assertNotIn('Traceback', run.stderr)
                self.assertFalse(out.exists(), 'no summary, receipt or prepared arm')
                self.assertNotIn('realtime', run.stdout)

    def test_a_production_module_passes_the_check(self):
        realtime.check_supplied(self.built_at_a('production', exporting('esp32sim_run'), features=[]))


class ReceiptTests(unittest.TestCase):
    def test_receipt_has_no_local_paths(self):
        summary = {'build': {'tree': str(realtime.ROOT), 'suppliedWasm': '/home/someone/build/main.wasm',
                             'treeStatus': [' M tools/browser-benchmark/battery.mjs', '?? notes/private-plan.md', '?? scratch/']},
                   'runs': [{'run': '/tmp/out/1-hello-s3', 'wallSeconds': 1}],
                   'workloads': {'hello-s3': {'inputs': {'app': {'path': str(realtime.PUBLIC / 'hello_world.bin')},
                                                         'rom': {'path': '/opt/roms/esp32s3_rev0_rom.elf'}}}}}
        receipt = realtime.portable(summary)
        self.assertNotIn('tree', receipt['build'])
        self.assertEqual(receipt['build']['suppliedWasm'], 'main.wasm')
        self.assertEqual(receipt['build']['treeStatus'], [' M tools/browser-benchmark/battery.mjs'])
        self.assertEqual(receipt['build']['treeUntracked'], 2)
        self.assertNotIn('private-plan', str(receipt))
        self.assertEqual(receipt['runs'], [{'wallSeconds': 1}])
        self.assertEqual(receipt['workloads']['hello-s3']['inputs']['app']['path'], 'web/wasm/fw/public/hello_world.bin')
        self.assertEqual(receipt['workloads']['hello-s3']['inputs']['rom']['path'], 'esp32s3_rev0_rom.elf')
        self.assertNotIn(str(realtime.ROOT), str(receipt))

    def test_clean_tree_counts_no_untracked_files(self):
        receipt = realtime.portable({'build': {'treeDirty': False, 'treeStatus': []}})
        self.assertEqual(receipt['build'], {'treeDirty': False, 'treeStatus': [], 'treeUntracked': 0})


if __name__ == '__main__':
    unittest.main()
