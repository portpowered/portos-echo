"""T1: sourced ARMv7 embed-preparation helpers with explicit command fakes and private files.

No network or compilation. The release kit's ARMv7 echo-bridge build remains separate release evidence.
"""

import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/prepare-codex-embed-armv7.sh"


class PrepareHelperTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="codex helper ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.work = self.root / "work tree"
        self.repo = self.root / "repository"
        self.repo.mkdir()

    def call(self, code, **values):
        env = dict(os.environ, CODEX_ARMV7_SOURCE_ONLY="1", TEST_WORK=str(self.work), TEST_REPO=str(self.repo))
        env.update(values)
        setup = '. "$0"\nrepo="$TEST_REPO"\nwork="$TEST_WORK"\n'
        return subprocess.run(["sh", "-c", setup + code, str(SCRIPT)],
                              env=env, text=True, capture_output=True, timeout=10)

    def assert_failed(self, result, diagnostic=None):
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        if diagnostic:
            self.assertIn(diagnostic, result.stderr)

    def test_entry_point_requires_the_prepared_source(self):
        script = self.repo / "scripts" / SCRIPT.name
        script.parent.mkdir()
        script.write_bytes(SCRIPT.read_bytes())
        result = subprocess.run(["sh", str(script)], text=True, capture_output=True, timeout=10,
                                env=dict(os.environ, ECHO_CODEX_ARMV7_WORK_DIR=str(self.work)))
        self.assert_failed(result, "prepare-codex-embed-armv7: run make prepare-codex-embed first")
        self.assertEqual(result.stdout, "")
        self.assertFalse(self.work.exists())

    def lock(self, checksum, version="0.4.1"):
        lock = self.root / "Cargo.lock"
        lock.write_text('[[package]]\nname = "pagable"\n'
                        f'version = "{version}"\n'
                        'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                        f'checksum = "{checksum}"\n')
        return lock

    def test_pagable_refuses_a_stale_lock(self):
        self.work.mkdir()
        lock = self.lock("0" * 64, version="0.4.2")
        result = self.call(f'curl() {{ touch "$work/downloaded"; }}; codex_pagable "{lock}"')
        self.assert_failed(result, "pagable step is stale: the release locks pagable 0.4.2")
        self.assertFalse((self.work / "downloaded").exists())

    def test_pagable_checksum_patch_and_private_override(self):
        self.work.mkdir()
        original = ('\n' * 738 + '#[cfg(target_pointer_width = "32")]\n'
                    'static_assertions::assert_eq_size!(PagableArcInner<[usize; 4]>, [usize; 12]);\n')
        archive = self.root / "download.crate"
        with tarfile.open(archive, "w:gz") as bundle:
            entry = tarfile.TarInfo("pagable-0.4.1/src/pagable_arc.rs")
            entry.size = len(original.encode())
            bundle.addfile(entry, io.BytesIO(original.encode()))
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        patches = self.repo / "third_party/codex/patches"
        patches.mkdir(parents=True)
        patch = patches / "0003-pagable-arm-layout.patch"
        patch.write_bytes((SCRIPT.parent.parent / "third_party/codex/patches" / patch.name).read_bytes())
        lock = self.lock("0" * 64)
        code = f'curl() {{ cp "$TEST_ARCHIVE" "$work/pagable.crate"; }}; codex_pagable "{lock}"'
        self.assert_failed(self.call(code, TEST_ARCHIVE=str(archive)), "FAILED")
        self.assertFalse((self.work / "vendor").exists())
        locked = self.lock(checksum).read_text()
        result = self.call(code, TEST_ARCHIVE=str(archive))
        self.assertEqual(result.returncode, 0, result.stderr)
        patched = (self.work / "vendor/pagable-0.4.1/src/pagable_arc.rs").read_text()
        self.assertEqual(patched, '\n' * 738 +
                         '#[cfg(all(target_pointer_width = "32", not(target_arch = "arm")))]\n'
                         'static_assertions::assert_eq_size!(PagableArcInner<[usize; 4]>, [usize; 12]);\n'
                         '#[cfg(all(target_pointer_width = "32", target_arch = "arm"))]\n'
                         'static_assertions::assert_eq_size!(PagableArcInner<[usize; 4]>, [usize; 10]);\n')
        self.assertEqual((self.work / "cargo-config.toml").read_text(),
                         'paths = [' + json.dumps(str(self.work / "vendor/pagable-0.4.1")) + ']\n')
        self.assertEqual(lock.read_text(), locked)


if __name__ == "__main__":
    unittest.main()
