"""T1: the Companion clips the display shows longest code few frames a second."""

import itertools
import json
from pathlib import Path
import subprocess
import sys
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_companion_holds as holds  # noqa: E402
from test_companion_holds import render  # noqa: E402

# Frames a second a clip may code over its loop. On the Echo a playing clip
# costs about 16% of a core with nothing changing and about 3% more for each
# frame it shows a second. The idle loop is one breath at 10 fps and then a
# hold with blinks; a 10 fps loop would code 10 a second. A still pose codes
# its pose and its last frame, where its 30 fps clip coded 30 (Error measured
# about 71% of a core); the link code's loop is two seconds, so its frames
# come more often. The page shows a clip's frames as they are coded and adds
# no work of its own per frame (tests/packs/page.mjs), so these are the
# frames the display is given a second.
SHOWN = {"idle": 7, "setup": 4, "error": 2, "approval": 2, "muted": 2}


def timing(path):
    """The presentation times of the frames a clip carries, and its length, in seconds."""
    probe = json.loads(subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
         "packet=pts_time:format=duration", "-of", "json", str(path)],
        capture_output=True, check=True, text=True).stdout)
    times = sorted(float(packet["pts_time"]) for packet in probe["packets"])
    return times, float(probe["format"]["duration"])


class CompanionShown(unittest.TestCase):
    """T1: the generated pack's idle loop and still poses code at most their
    budget of frames a second, from their first frame on; each still pose's
    30 fps clip, encoded from the same frames, codes more than its budget."""

    @classmethod
    def setUpClass(cls):
        cls.packs = {"held": holds.companion(), "continuous": holds.continuous(cls)}

    def test_long_shown_clips_code_few_frames_a_second(self):
        for role, ext in itertools.product(SHOWN, ("webm", "mp4")):
            with self.subTest(role=role, codec=ext):
                times, length = timing(self.packs["held"] / f"{role}.{ext}")
                rate = len(times) / length
                # The page reveals a clip on its first frame: her pose shows as it starts.
                self.assertEqual(times[0], 0)
                # The idle loop breathes, and a still pose's loop ends on a frame of its own.
                self.assertGreater(len(times), 1)
                self.assertLessEqual(rate, SHOWN[role])
                was = "-"
                if role in render.HELD:
                    old, old_length = timing(self.packs["continuous"] / f"{role}.{ext}")
                    was = f"{len(old) / old_length:.1f}"
                    self.assertGreater(len(old) / old_length, SHOWN[role])
                print(f"SHOWN role={role} codec={ext} coded={len(times)} length_s={length:.2f} "
                      f"per_s={rate:.2f} was_per_s={was} budget={SHOWN[role]}", flush=True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
