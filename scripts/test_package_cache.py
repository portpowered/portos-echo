"""T1 witnesses for the release dist's build directories: the default cold work directory and `--cache-dir`."""

import contextlib
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest

import package_cache
from package_screen import BundleError

OLD = 1_000_000_000
USAGE = 'usage: package_cache.py armv7-dir <cache directory> | record-source <target> | source-times <target>'
LOCK = '''version = 4

[[package]]
name = "pagable"
version = "0.4.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{pagable}"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{serde}"
'''


def mtime(path):
    return path.stat().st_mtime


class Fixture:
    """A fake checkout and home beside a cache, none of them under a user directory on Linux."""

    def __init__(self, base):
        self.root, self.home, self.cache = base / 'checkout', base / 'home', base / 'cache'
        self.home.mkdir()
        for name in package_cache.ARMV7_INPUTS:
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text(name + ' v1\n')
        self.lock(pagable='a' * 64, serde='b' * 64)
        self.prepared = {}
        for name in ('codex-embed-one', 'codex-embed-two'):
            source = self.root / '.cache' / name / 'codex-rs/core/src'
            source.mkdir(parents=True)
            (source / 'lib.rs').write_text('// ' + name + '\n')
            self.prepared[name] = source / 'lib.rs'
        self.activate('codex-embed-one')

    def lock(self, **checksums):
        (self.root / 'Cargo.lock').write_text(LOCK.format(**checksums))

    def activate(self, name):
        link = self.root / '.cache/codex-embed'
        if link.is_symlink():
            link.unlink()
        link.symlink_to(name, target_is_directory=True)

    def age(self):
        for path in self.prepared.values():
            os.utime(path, (OLD, OLD))

    def helper(self, work):
        """What `prepare-codex-embed-armv7.sh` leaves behind when it completes."""
        work.mkdir()
        (work / 'cargo-config.toml').write_text('paths = []\n')
        os.utime(work / 'cargo-config.toml', (OLD, OLD))
        (work / 'ready').touch()


@unittest.skipUnless(sys.platform == 'linux', 'the dist builds on Linux only')
class DistDirsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix='dist-cache-', dir='/tmp')
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name)
        self.fixture = Fixture(self.base)

    def dirs(self, cache_dir, work=None):
        return package_cache.dist_dirs(cache_dir, work or self.base / 'work', self.fixture.root, self.fixture.home)

    def test_default_builds_cold_inside_the_work_directory(self):
        work = self.base / 'work'
        with self.dirs(None, work) as dirs:
            self.assertEqual(dirs, package_cache.DistDirs(work / 'cargo-home', work / 'bridge-target',
                                                          work / 'setup-target', work / 'codex-embed'))
        self.assertFalse(self.fixture.cache.exists())
        self.assertFalse((self.fixture.root / '.cache/codex-armv7').exists())

    def test_cache_directory_holds_fixed_paths_across_dists(self):
        cache = self.fixture.cache
        with self.dirs(cache, self.base / 'first') as first:
            pass
        with self.dirs(cache, self.base / 'second') as second:
            pass
        self.assertEqual(first, second)
        self.assertEqual(first, package_cache.DistDirs(cache / 'cargo-home', cache / 'bridge-target',
                                                       cache / 'setup-target', cache / 'codex-armv7'))
        self.assertEqual(cache.stat().st_mode & 0o777, 0o700)

    def test_cache_directory_must_stay_out_of_checkout_and_home(self):
        refused = (Path('relative/cache'), self.fixture.root / 'target/dist-cache', self.fixture.home / '.cache/dist',
                   Path('/home/someone/dist-cache'), Path('/Users/someone/dist-cache'))
        for value in refused:
            with self.subTest(value=str(value)), self.assertRaises(BundleError):
                package_cache.cache_root(value, self.fixture.root, self.fixture.home)
        self.assertEqual(package_cache.cache_root(self.fixture.cache, self.fixture.root, self.fixture.home),
                         self.fixture.cache)

    def test_a_second_dist_on_the_same_cache_is_refused(self):
        with self.dirs(self.fixture.cache):
            with self.assertRaises(BundleError) as refused, self.dirs(self.fixture.cache):
                pass
        self.assertEqual(str(refused.exception), 'cache directory is in use by another dist')
        with self.dirs(self.fixture.cache) as dirs:
            self.assertEqual(dirs.cargo_home, self.fixture.cache / 'cargo-home')

    def test_armv7_overrides_are_kept_while_their_inputs_match(self):
        cache = self.fixture.cache
        with self.dirs(cache) as dirs:
            self.assertFalse(dirs.codex_armv7.exists())
            self.fixture.helper(dirs.codex_armv7)
        config = cache / 'codex-armv7/cargo-config.toml'
        # An Echo-only lock change leaves the two vendored crates, and so the overrides, alone.
        self.fixture.lock(pagable='a' * 64, serde='c' * 64)
        with self.dirs(cache):
            self.assertEqual(mtime(config), OLD)
        changes = (lambda: self.fixture.lock(pagable='d' * 64, serde='c' * 64),
                   lambda: (self.fixture.root / package_cache.ARMV7_INPUTS[2]).write_text('patch v2\n'),
                   lambda: (cache / 'codex-armv7/ready').unlink())
        for change in changes:
            change()
            with self.dirs(cache) as dirs:
                self.assertFalse(dirs.codex_armv7.exists())
                self.fixture.helper(dirs.codex_armv7)
            with self.dirs(cache):
                self.assertEqual(mtime(config), OLD)

    def test_prepared_codex_source_keeps_its_mtimes_until_the_dist_switches_source(self):
        cache, one, two = self.fixture.cache, *self.fixture.prepared.values()
        self.fixture.age()
        with self.dirs(cache):
            pass
        self.assertGreater(mtime(one), OLD)
        self.assertEqual((cache / 'codex-source').read_text(), 'codex-embed-one')
        self.fixture.age()
        with self.dirs(cache):
            pass
        self.assertEqual((mtime(one), mtime(two)), (OLD, OLD))
        # Back to an older prepared source behind the same link: Cargo must see it as changed.
        for name, path in (('codex-embed-two', two), ('codex-embed-one', one)):
            self.fixture.age()
            self.fixture.activate(name)
            with self.dirs(cache):
                pass
            self.assertGreater(mtime(path), OLD)
            self.assertEqual((cache / 'codex-source').read_text(), name)

    def test_cache_directory_needs_a_prepared_codex_source(self):
        (self.fixture.root / '.cache/codex-embed').unlink()
        with self.assertRaises(BundleError) as refused, self.dirs(self.fixture.cache):
            pass
        self.assertEqual(str(refused.exception), 'run make prepare-codex-embed first')

    def test_ci_entry_point_keeps_restored_overrides_only_for_the_same_inputs(self):
        cache, previous = self.base / 'ci-cache', os.getcwd()
        os.chdir(self.fixture.root)
        self.addCleanup(os.chdir, previous)

        def armv7_dir():
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                package_cache.main(['armv7-dir', str(cache)])
            return printed.getvalue()

        work = cache / 'codex-armv7'
        self.assertEqual(armv7_dir(), f'{work}\n')
        self.assertFalse(work.exists())
        self.fixture.helper(work)
        self.assertEqual(armv7_dir(), f'{work}\n')
        self.assertEqual(mtime(work / 'cargo-config.toml'), OLD)
        self.fixture.lock(pagable='d' * 64, serde='b' * 64)
        self.assertEqual(armv7_dir(), f'{work}\n')
        self.assertFalse(work.exists())
        with self.assertRaises(SystemExit) as usage:
            package_cache.main(['armv7-dir'])
        self.assertEqual(str(usage.exception), USAGE)


class SourceTimesTests(unittest.TestCase):
    """A restored CI build: sources unchanged since its recorded commit look older than it, the rest newer."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root, self.target = Path(directory.name) / 'checkout', Path(directory.name) / 'checkout/target'
        self.root.mkdir()
        self.git('init', '-q')
        self.write(a='a 1', b='b 1')
        self.commit()

    def git(self, *arguments):
        package_cache.git(self.root, '-c', 'user.name=ci', '-c', 'user.email=ci@example.invalid', *arguments)

    def write(self, **files):
        for name, text in files.items():
            (self.root / f'{name}.rs').write_text(text + '\n')

    def commit(self):
        self.git('add', '-A', '--', '*.rs')
        self.git('commit', '-q', '-m', 'change')

    def checkout_times(self):
        """A fresh checkout: every file newer than any cached build."""
        for path in self.root.glob('*.rs'):
            os.utime(path, (OLD, OLD + 1))
        return {path.stem: mtime(path) for path in self.root.glob('*.rs')}

    def times(self):
        return {path.stem: mtime(path) for path in self.root.glob('*.rs')}

    def test_unchanged_files_get_the_old_time_and_changed_ones_stay_newer(self):
        self.assertEqual(package_cache.record_source(self.target, self.root),
                         package_cache.git(self.root, 'rev-parse', 'HEAD').decode().strip())
        self.write(b='b 2', c='c 1')
        self.commit()
        self.write(a='a edited in the working tree', u='untracked')
        self.checkout_times()
        self.assertEqual(package_cache.match_source_times(self.target, self.root), 3)
        times = self.times()
        self.assertEqual(times['u'], OLD + 1)
        self.assertTrue(all(times[name] > OLD + 1 for name in 'abc'), times)
        self.git('checkout', '-q', '--', 'a.rs')
        self.checkout_times()
        self.assertEqual(package_cache.match_source_times(self.target, self.root), 2)
        times = self.times()
        self.assertEqual(times['a'], package_cache.SHARED_TIME)
        self.assertTrue(times['b'] > OLD + 1 and times['c'] > OLD + 1, times)

    def test_directories_get_the_old_time_unless_a_file_in_them_changed(self):
        for name in ('kept/deep', 'edited', 'emptied'):
            (self.root / name).mkdir(parents=True)
        for name in ('kept/deep/x.c', 'edited/y.c', 'emptied/z.c', 'emptied/w.c'):
            (self.root / name).write_text('1\n')
        self.git('add', '-A')
        self.git('commit', '-q', '-m', 'directories')
        package_cache.record_source(self.target, self.root)
        (self.root / 'edited/y.c').write_text('2\n')
        (self.root / 'emptied/z.c').unlink()
        for name in ('kept', 'kept/deep', 'edited', 'emptied'):
            os.utime(self.root / name, (OLD, OLD + 1))
        self.assertEqual(package_cache.match_source_times(self.target, self.root), 2)
        self.assertEqual(mtime(self.root / 'kept'), package_cache.SHARED_TIME)
        self.assertEqual(mtime(self.root / 'kept/deep'), package_cache.SHARED_TIME)
        self.assertGreater(mtime(self.root / 'edited'), OLD + 1)
        self.assertGreater(mtime(self.root / 'emptied'), OLD + 1)

    def test_without_a_usable_record_no_time_changes(self):
        before = self.checkout_times()
        self.assertIsNone(package_cache.match_source_times(self.target, self.root))
        self.target.mkdir()
        (self.target / package_cache.SOURCE_RECORD).write_text('0' * 40 + '\n')
        self.assertIsNone(package_cache.match_source_times(self.target, self.root))
        self.assertEqual(self.times(), before)

    def test_ci_entry_points_report_what_they_did(self):
        previous = os.getcwd()
        os.chdir(self.root)
        self.addCleanup(os.chdir, previous)

        def run(*arguments):
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                package_cache.main(list(arguments))
            return printed.getvalue()

        self.assertIn('no recorded build commit', run('source-times', 'target'))
        self.assertTrue(run('record-source', 'target').startswith('build source: '))
        self.assertEqual(run('source-times', 'target'), "source times: 0 files differ from the restored build's commit\n")
        with self.assertRaises(SystemExit) as usage:
            package_cache.main(['source-times'])
        self.assertEqual(str(usage.exception), USAGE)


if __name__ == '__main__':
    unittest.main()
