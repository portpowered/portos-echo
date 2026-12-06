"""Seeded violations for lint_codex_pin: each must fail, and the repository must pass."""
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lint_codex_pin  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
LOCK = '''version = 4

[[package]]
name = "codex-core"
version = "0.173.0"

[[package]]
name = "codex-protocol"
version = "0.173.0"

[[package]]
name = "codex-registry-crate"
version = "9.9.9"
source = "registry+https://github.com/rust-lang/crates.io-index"
'''
MANIFEST = '''[package]
name = "echo-codex-embed"

[target.'cfg(target_os = "linux")'.dependencies]
codex-core = { version = ">=0.164.0", path = "../../.cache/codex-embed/codex-rs/core", optional = true }
serde_json = "1"
'''


class LintCodexPinTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        shutil.copy2(ROOT / 'codex.release', self.root / 'codex.release')
        text = (self.root / 'codex.release').read_text()
        (self.root / 'codex.release').write_text(text.replace(lint_codex_pin.codex_release.pinned(ROOT)['tag'],
                                                              'rust-v0.173.0'))
        self.write('Cargo.lock', LOCK)
        self.write(lint_codex_pin.EMBED_MANIFEST, MANIFEST)
        for path, needles in lint_codex_pin.CONSUMERS.items():
            self.write(path, ''.join(f'        run: {needle}\n' for needle in needles))
        self.write('scripts/build.sh', 'python3 scripts/codex_release.py resolve .\n')
        self.write('scripts/test_build.py', "TAG = 'rust-v0.171.0'\n")
        self.write('docs/notes.md', 'Measured at rust-v0.171.0.\n')

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def files(self):
        return [path.relative_to(self.root).as_posix() for path in self.root.rglob('*') if path.is_file()]

    def errors(self):
        return lint_codex_pin.check(self.root, self.files())

    def test_clean_fixture_passes_and_tests_and_docs_may_name_releases(self):
        self.assertEqual(self.errors(), [])

    def test_seeded_violations_fail_with_their_location(self):
        ci = '.github/workflows/ci.yml'
        sim = '.github/actions/sim/action.yml'
        cases = (
            (ci, '          CODEX_RELEASE: rust-v0.174.0\n', [f'{ci}:1: names a Codex release',
                                                              f'{ci}:1: overrides the pin']),
            (ci, '      - name: Select the newest stable Codex release\n', [f'{ci}:1: selects the newest release']),
            (sim, '        CODEX_RELEASE: ${{ steps.codex.outputs.tag }}\n', [f'{sim}:1: overrides the pin']),
            ('.github/workflows/build.yml', '      - run: CODEX_EMBED_REFRESH=1 make prepare-codex-embed\n',
             ['.github/workflows/build.yml:1: stages an unpinned embedded source']),
            ('scripts/build.sh', 'curl https://api.github.com/repos/openai/codex/releases/latest\n',
             ['scripts/build.sh:2: selects the latest release']),
            ('scripts/build.sh', 'release=rust-v0.174.0\n', ['scripts/build.sh:2: names a Codex release']),
            ('Makefile', '\tpython3 -c "import codex_release; codex_release.newest_stable()"\n',
             ['Makefile:3: selects the newest release']),
            ('third_party/codex/prepare_source.py', "RECORD = 'embedded-source.toml'\n",
             ['third_party/codex/prepare_source.py:1: reads the retired embedded-source.toml']),
        )
        for path, line, expected in cases:
            with self.subTest(path=path, line=line):
                target = self.root / path
                original = target.read_text() if target.exists() else None
                self.write(path, (original or '') + line)
                try:
                    errors = self.errors()
                    self.assertEqual(len(errors), len(expected), errors)
                    for error, prefix in zip(errors, expected):
                        self.assertTrue(error.startswith(prefix), (error, prefix))
                finally:
                    if original is None:
                        target.unlink()
                    else:
                        target.write_text(original)
        self.assertEqual(self.errors(), [])

    def test_lock_and_manifest_must_agree_with_the_pin(self):
        lock = self.root / 'Cargo.lock'
        lock.write_text(LOCK.replace('name = "codex-protocol"\nversion = "0.173.0"',
                                     'name = "codex-protocol"\nversion = "0.174.0"'))
        self.assertEqual(self.errors(), ['Cargo.lock: codex-protocol 0.174.0 differs from the pinned 0.173.0'])
        lock.write_text('version = 4\n')
        self.assertEqual(self.errors(), ['Cargo.lock: no embedded Codex packages'])
        lock.write_text(LOCK)
        manifest = self.root / lint_codex_pin.EMBED_MANIFEST
        for requirement in ('version = ">=0.174.0", path = "../../.cache/codex-embed/codex-rs/core"',
                            'version = ">=0.164.0", git = "https://github.com/openai/codex", tag = "rust-v0.174.0"',
                            'version = "=0.173.0", path = "../../.cache/codex-embed/codex-rs/core"'):
            manifest.write_text(MANIFEST.replace(
                'version = ">=0.164.0", path = "../../.cache/codex-embed/codex-rs/core"', requirement))
            with self.subTest(requirement=requirement):
                self.assertEqual(len(self.errors()), 1)
                self.assertIn('codex-core must be a prepared-source path', self.errors()[0])

    def test_consumers_must_keep_reading_the_pin_and_the_pin_must_be_valid(self):
        setup = self.root / '.github/actions/setup/action.yml'
        keyed = "        BUILD_INPUTS: ${{ hashFiles('Cargo.lock', 'codex.release') }}\n"
        setup.write_text(keyed + '        run: cargo build\n')
        self.assertEqual(self.errors(), ['.github/actions/setup/action.yml: no longer runs "make prepare-codex-embed"'])
        setup.write_text("        BUILD_INPUTS: ${{ hashFiles('Cargo.lock') }}\n        run: make prepare-codex-embed\n")
        self.assertEqual(self.errors(), ['.github/actions/setup/action.yml: no longer runs "\'codex.release\'"'])
        setup.unlink()
        self.assertEqual(len(self.errors()), 2)
        self.write('.github/actions/setup/action.yml', keyed + '        run: make prepare-codex-embed\n')
        pin = self.root / 'codex.release'
        pin.write_text(pin.read_text().replace('tag = "rust-v0.173.0"', 'tag = "latest"'))
        errors = self.errors()
        self.assertEqual(len(errors), 1)
        self.assertTrue(errors[0].startswith('codex.release: invalid pin'), errors)

    def test_repository_passes(self):
        self.assertEqual(lint_codex_pin.check(ROOT, lint_codex_pin.tracked(ROOT)), [])


if __name__ == '__main__':
    unittest.main()
