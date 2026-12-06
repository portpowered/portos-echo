"""T1 tests of the Codex auto-bump: version order, the newest stable choice and the pin rewrite."""
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import codex_bump  # noqa: E402
import codex_release  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
NAMES = codex_release.host_asset_names()


def release(tag, commit='b' * 40, digests=('5' * 64, '6' * 64)):
    version = tag.removeprefix('rust-v')
    return {'tag': tag, 'version': version, 'commit': commit, 'assets': dict(zip(NAMES, digests))}


class VersionOrderTests(unittest.TestCase):
    def test_only_a_strictly_newer_stable_release_is_proposed(self):
        cases = (
            ('rust-v0.173.0', 'rust-v0.174.0', True),
            ('rust-v0.173.0', 'rust-v0.173.1', True),
            ('rust-v0.173.0', 'rust-v1.0.0', True),
            # Numeric, not lexical: 0.99 sorts before 0.173 as text.
            ('rust-v0.99.0', 'rust-v0.173.0', True),
            ('rust-v0.173.0', 'rust-v0.99.0', False),
            ('rust-v0.173.0', 'rust-v0.173.0', False),
            ('rust-v0.174.0', 'rust-v0.173.0', False),
        )
        for current, candidate, expected in cases:
            with self.subTest(current=current, candidate=candidate):
                self.assertIs(codex_bump.newer(current, candidate), expected)

    def test_tags_that_are_not_stable_releases_are_refused(self):
        for current, candidate in (('rust-v0.173.0', 'rust-v0.174.0-alpha.1'), ('rust-v0.173.0', 'latest'),
                                   ('0.173.0', 'rust-v0.174.0'), ('rust-v0.173.0', 'v0.174.0')):
            with self.subTest(candidate=candidate), self.assertRaisesRegex(ValueError, 'not a stable'):
                codex_bump.newer(current, candidate)


class NewestStableTests(unittest.TestCase):
    def pages(self, *pages):
        responses = [json.dumps(page).encode() for page in pages]
        return mock.patch.object(codex_release, 'api', side_effect=responses)

    def test_newest_skips_prereleases_drafts_and_other_tags(self):
        page = [
            {'tag_name': 'rust-v0.175.0-alpha.2', 'prerelease': True},
            {'tag_name': 'rust-v0.176.0', 'draft': True},
            {'tag_name': 'codex-cli-v9.0.0'},
            {'tag_name': 'rust-v0.99.0'},
            {'tag_name': 'rust-v0.174.0'},
            {'tag_name': 'rust-v0.173.0'},
        ]
        with self.pages(page) as api:
            self.assertEqual(codex_bump.newest_stable(), 'rust-v0.174.0')
        api.assert_called_once_with('/releases?per_page=30&page=1')

    def test_newest_reads_later_pages_and_fails_without_a_stable_release(self):
        with self.pages([{'tag_name': 'rust-v0.175.0-alpha.1', 'prerelease': True}], [{'tag_name': 'rust-v0.174.0'}]):
            self.assertEqual(codex_bump.newest_stable(), 'rust-v0.174.0')
        with self.pages([{'tag_name': 'rust-v0.175.0-alpha.1', 'prerelease': True}], []), \
                self.assertRaisesRegex(ValueError, 'no stable'):
            codex_bump.newest_stable()


class RewriteTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        shutil.copy2(ROOT / 'codex.release', self.root / 'codex.release')
        self.current = codex_release.pinned(self.root)
        environment = {key: value for key, value in os.environ.items() if key != 'CODEX_RELEASE'}
        self.enterContext(mock.patch.dict(os.environ, environment, clear=True))

    def bump(self, newest, published):
        with mock.patch.object(codex_bump, 'newest_stable', return_value=newest), \
                mock.patch.object(codex_release, 'published_release', return_value=published) as lookup, \
                mock.patch('builtins.print'):
            codex_bump.main(['write', str(self.root)])
        lookup.assert_called_once_with(newest)

    def test_write_changes_only_tag_commit_and_digests(self):
        before = (self.root / 'codex.release').read_text()
        candidate = release('rust-v999.1.0')
        self.bump('rust-v999.1.0', candidate)
        after = (self.root / 'codex.release').read_text()
        self.assertEqual(codex_release.pinned(self.root),
                         {**candidate, 'version': '999.1.0'})
        changed = [(old, new) for old, new in zip(before.splitlines(), after.splitlines()) if old != new]
        self.assertEqual(len(before.splitlines()), len(after.splitlines()))
        self.assertEqual([new for _, new in changed], [
            'tag = "rust-v999.1.0"', f'commit = "{"b" * 40}"',
            f'"{NAMES[0]}" = "{"5" * 64}"', f'"{NAMES[1]}" = "{"6" * 64}"'])

    def test_write_refuses_a_release_that_is_not_newer_or_has_no_digests(self):
        before = (self.root / 'codex.release').read_text()
        with self.assertRaisesRegex(ValueError, 'not newer'):
            self.bump(self.current['tag'], release(self.current['tag']))
        incomplete = release('rust-v999.1.0')
        del incomplete['assets'][NAMES[1]]
        with self.assertRaisesRegex(ValueError, 'publishes no SHA-256 digest'):
            self.bump('rust-v999.1.0', incomplete)
        self.assertEqual((self.root / 'codex.release').read_text(), before)

    def test_render_refuses_a_pin_file_without_exactly_one_tag_line(self):
        text = (self.root / 'codex.release').read_text()
        for broken in (text.replace('tag = ', '# tag = '), text + 'tag = "rust-v0.1.0"\n'):
            with self.subTest(broken=broken[-40:]), self.assertRaisesRegex(ValueError, 'expected one tag line'):
                codex_bump.render(broken, release('rust-v999.1.0'))

    def test_check_prints_the_comparison(self):
        with mock.patch.object(codex_bump, 'newest_stable', return_value='rust-v999.1.0'), \
                mock.patch('builtins.print') as output:
            codex_bump.main(['check', str(self.root)])
        output.assert_called_once_with(f"current={self.current['tag']}\ncandidate=rust-v999.1.0\nnewer=true")


if __name__ == '__main__':
    unittest.main()
