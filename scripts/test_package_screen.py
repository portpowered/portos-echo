"""T1 witnesses for the release dist's screen proof, on fake test-binary output."""

import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import package_screen
from package_screen import WITNESS, BundleError, screen_proof, witness_ran

# The full screen_t3 run from a failed dist: another test's line split the witness's "... ok".
SPLIT = f"test {WITNESS} ... F01/F02/F05/F06/F07: seq=1..4\nok\n\ntest result: ok. 9 passed; 0 failed\n"
LOCAL_TEMP = tempfile.TemporaryDirectory  # the proof's /tmp may not exist off Linux
ALONE = f"running 1 test\ntest {WITNESS} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n"


class FakeCargo:
    """Answers the proof's commands; the screen_t3 binary prints `alone` when asked for the witness only."""

    def __init__(self, alone):
        self.alone, self.calls = alone, []

    def __call__(self, command, **_):
        self.calls.append(command)
        stdout = ''
        if '--message-format=json' in command:
            stdout = json.dumps({'reason': 'compiler-artifact', 'executable': '/bin/screen_t3',
                                 'target': {'name': 'screen_t3'}, 'profile': {'test': True}})
        elif Path(command[0]).name == 'screen_t3':
            stdout = self.alone if command[1:] == [WITNESS, '--exact'] else SPLIT
        return subprocess.CompletedProcess(command, 0, stdout=stdout)


def prove(alone):
    cargo = FakeCargo(alone)
    with patch.object(package_screen.subprocess, 'run', cargo), \
            patch.object(package_screen.tempfile, 'TemporaryDirectory',
                         lambda **kw: LOCAL_TEMP(prefix=kw['prefix'])), \
            contextlib.redirect_stdout(io.StringIO()) as printed:
        screen_proof()
    return cargo.calls, printed.getvalue()


class ScreenProofTests(unittest.TestCase):
    def test_a_split_full_run_still_passes_on_the_witness_run_alone(self):
        calls, printed = prove(ALONE)
        self.assertIn([str(Path('/bin/screen_t3').resolve()), WITNESS, '--exact'], calls)
        self.assertIn('embedded_screen_http_outside_checkout=PASS', printed)

    def test_a_witness_run_that_ran_nothing_fails(self):
        with self.assertRaisesRegex(BundleError, 'witness did not execute'):
            prove('running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 9 filtered out\n')

    def test_only_one_passed_test_counts(self):
        self.assertTrue(witness_ran(ALONE))
        self.assertFalse(witness_ran(SPLIT))
        self.assertFalse(witness_ran('test result: ok. 11 passed; 0 failed\n'))
        self.assertFalse(witness_ran('test result: FAILED. 1 passed; 1 failed\n'))


if __name__ == '__main__':
    unittest.main()
