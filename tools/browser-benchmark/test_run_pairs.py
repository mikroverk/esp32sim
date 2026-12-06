import copy
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('run_pairs', Path(__file__).with_name('run-pairs.py'))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class ValidationTests(unittest.TestCase):
    def setUp(self):
        self.raw = {'result': {'passed': True, 'status': 'completed', 'stopCode': 0,
                              'verdict': ' '.join([runner.comparator.SCHEMA['marker'], *[f'{key}=1' for key in runner.comparator.SCHEMA['gates']], 'ssaa_receipt=yellow']),
                              'instructions': 100, 'jit': {'failed': 0, 'compiled': 1},
                              'provenance': {'sha256': {'asset/wasm': 'hash'}}}}

    def test_clears_ambient_release_profile_overrides(self):
        env = {'CARGO_PROFILE_RELEASE_DEBUG': '2', 'CARGO_PROFILE_RELEASE_STRIP': 'none',
               'CARGO_PROFILE_RELEASE_LTO': 'false', 'CARGO_BUILD_JOBS': '4'}
        runner.clear_release_overrides(env)
        self.assertEqual(env, {'CARGO_BUILD_JOBS': '4'})

    def test_production_policy_overrides_ambient_instrumentation(self):
        env = runner.production_environment({
            'RUSTFLAGS': '--cfg profiling', 'CARGO_ENCODED_RUSTFLAGS': '-g',
            'CARGO_PROFILE_RELEASE_DEBUG': '2', 'CARGO_PROFILE_RELEASE_STRIP': 'none',
            'CARGO_PROFILE_RELEASE_LTO': 'false', 'CARGO_BUILD_JOBS': '4'})
        self.assertEqual(env['RUSTFLAGS'], '-Cllvm-args=-inline-threshold=2000')
        self.assertEqual(env['CARGO_PROFILE_RELEASE_DEBUG'], '0')
        self.assertEqual(env['CARGO_PROFILE_RELEASE_STRIP'], 'debuginfo')
        self.assertNotIn('CARGO_PROFILE_RELEASE_LTO', env)
        self.assertNotIn('CARGO_ENCODED_RUSTFLAGS', env)
        self.assertEqual(env['CARGO_BUILD_JOBS'], '4')

    def test_explicit_rustflags_experiments_survive_policy(self):
        for flags in ('', '-Ctarget-feature=+simd128'):
            with self.subTest(flags=flags):
                env = runner.production_environment({}, flags)
                self.assertEqual(env['RUSTFLAGS'], flags)
                self.assertEqual(env['CARGO_PROFILE_RELEASE_DEBUG'], '0')
                self.assertEqual(env['CARGO_PROFILE_RELEASE_STRIP'], 'debuginfo')

    def test_accepts_completed_run(self):
        self.assertEqual(runner.validate(self.raw, 100)['instructions'], 100)

    def test_rejects_invalid_runs(self):
        mutations = [('passed', False), ('status', 'stopped'), ('stopCode', 1),
                     ('instructions', 101), ('verdict', 'incomplete'), ('jit', {'failed': 1, 'compiled': 1}),
                     ('jit', {'failed': 0, 'compiled': 0}), ('provenance', {})]
        for key, value in mutations:
            with self.subTest(key=key, value=value):
                raw = copy.deepcopy(self.raw)
                raw['result'][key] = value
                with self.assertRaises(ValueError):
                    runner.validate(raw, 100)

    def test_rejects_instrumented_capture(self):
        raw = copy.deepcopy(self.raw)
        raw['result']['instrumented'] = True
        with self.assertRaises(ValueError):
            runner.validate(raw, 100)

    def test_rejects_known_diagnostic_artifacts(self):
        runner.validate_timing_build({'buildFeatures': []})
        for features in [['cpu-profile'], ['jit-profile', 'exit-stats'], ['jit-tests']]:
            record = {'artifactBuild': {'buildFeatures': features}}
            with self.subTest(features=features), self.assertRaises(ValueError):
                runner.validate_timing_build(record)


class ProvenanceTests(unittest.TestCase):
    def test_wasm_commit_only_where_the_build_is_established(self):
        built = {'suppliedWasm': None, 'commit': 'abc', 'treeDirty': False}
        self.assertEqual(runner.wasm_origin(built), ('built', 'abc'))
        self.assertEqual(runner.wasm_origin({**built, 'treeDirty': True}), ('built', None))
        supplied = {'suppliedWasm': '/x/main.wasm', 'commit': 'abc', 'treeDirty': False}
        self.assertEqual(runner.wasm_origin(supplied), ('supplied, no matching build record', None))
        for original, commit in [({'commit': 'def', 'treeDirty': False, 'suppliedWasm': None}, 'def'),
                                 ({'commit': 'def', 'treeDirty': True, 'suppliedWasm': None}, None),
                                 ({'commit': 'def'}, None),   # an older record says nothing about its tree
                                 ({'commit': 'def', 'treeDirty': False, 'suppliedWasm': '/y.wasm'}, None)]:
            with self.subTest(original=original):
                self.assertEqual(runner.wasm_origin({**supplied, 'artifactBuild': original}),
                                 ('supplied, build record matches', commit))

    def test_tree_state_counts_untracked_files_but_not_the_campaign_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            tree = Path(tmp).resolve()
            git = lambda *args: subprocess.run(['git', *args], cwd=tree, check=True, capture_output=True)
            git('init', '-q')
            (tree / 'a.txt').write_text('a')
            git('add', 'a.txt')
            git('-c', 'user.name=t', '-c', 'user.email=t@example.invalid', 'commit', '-qm', 'a')
            self.assertEqual(runner.tree_state(tree), {'dirty': False, 'status': []})
            (tree / 'out/arm').mkdir(parents=True)
            (tree / 'out/arm/build.json').write_text('{}')
            self.assertFalse(runner.tree_state(tree, tree / 'out')['dirty'])
            self.assertTrue(runner.tree_state(tree)['dirty'])
            (tree / 'new.py').write_text('')
            self.assertEqual(runner.tree_state(tree, tree / 'out')['status'], ['?? new.py'])
            (tree / 'new.py').unlink()
            (tree / 'a.txt').write_text('b')
            self.assertEqual(runner.tree_state(tree, tree / 'out')['status'], [' M a.txt'])


class PocketTankValidationTests(unittest.TestCase):
    def setUp(self):
        self.raw = {'result': {'workload': 'pocket-tank', 'passed': True, 'status': 'completed', 'stopCode': 0,
                              'verdict': None, 'checks': [{'name': 'model_decisions', 'count': 12, 'min': 10}],
                              'instructions': 100, 'jit': {'failed': 0, 'compiled': 1},
                              'provenance': {'sha256': {'asset/wasm': 'hash'}}}}

    def test_accepts_completed_run_without_a_verdict(self):
        self.assertEqual(runner.validate(self.raw, 100, 'pocket-tank')['instructions'], 100)

    def test_leaves_the_instruction_total_to_the_caller_on_request(self):
        raw = copy.deepcopy(self.raw)
        raw['result']['instructions'] = 99
        self.assertEqual(runner.validate(raw, None, 'pocket-tank')['instructions'], 99)
        with self.assertRaisesRegex(ValueError, 'instruction total'):
            runner.validate(raw, 100, 'pocket-tank')

    def test_rejects_a_check_the_battery_failed_even_with_enough_matches(self):
        raw = copy.deepcopy(self.raw)
        raw['result']['checks'] = [{'name': 'ticks', 'count': 19, 'min': 19, 'max': 19, 'passed': False}]
        with self.assertRaisesRegex(ValueError, 'checks failed'):
            runner.validate(raw, 100, 'pocket-tank')

    def test_rejects_other_workload_and_failed_checks(self):
        with self.assertRaisesRegex(ValueError, 'workload'):
            runner.validate(self.raw, 100, 'tinydraw')
        for checks in ([], [{'name': 'model_decisions', 'count': 3, 'min': 10}]):
            with self.subTest(checks=checks):
                raw = copy.deepcopy(self.raw)
                raw['result']['checks'] = checks
                with self.assertRaisesRegex(ValueError, 'checks failed'):
                    runner.validate(raw, 100, 'pocket-tank')

    def test_workloads_name_their_assets(self):
        self.assertEqual(runner.WORKLOADS['tinydraw']['assets'], ['rom', 'bootloader', 'ptable', 'app', 'elf'])
        self.assertIn('model', runner.WORKLOADS['pocket-tank']['assets'])


if __name__ == '__main__':
    unittest.main()
