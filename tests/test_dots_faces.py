"""Dots offers every show_emotion face, an awake idle and a thinking state that leave and return to rest."""
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
ARCHIVE = ROOT / "scripts/packs/voice/dots-1.7.0.screenpack.tar.gz"
FACES = ["happy", "sad", "angry", "surprised", "laughing", "love", "confused", "sleepy", "wink", "thinking"]
# Mean absolute difference allowed per channel, for VP9's loss against the lossless rest PNG.
TOLERANCE = 3.0


def frame(path, last=False):
    """The first or last RGB frame of a clip or image, decoded by ffmpeg."""
    # The last frame is the final one decoded from the clip's closing fifth of a second.
    seek = ["-sseof", "-0.2"] if last else []
    out = subprocess.run(["ffmpeg", "-v", "error", "-nostdin", *seek, "-i", str(path),
                          "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True, check=True).stdout
    size = 768 * 448 * 3
    return out[-size:] if last else out[:size]


def distance(a, b):
    """Mean absolute difference over the face, where every expression draws."""
    total = count = 0
    for row in range(140, 300):
        start, end = (row * 768 + 180) * 3, (row * 768 + 420) * 3
        total += sum(abs(x - y) for x, y in zip(a[start:end], b[start:end]))
        count += end - start
    return total / count


def peak(path):
    """The frame furthest into a clip, a second in or at its middle, to show the check can fail."""
    out = subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-ss", "0.6", "-i", str(path), "-frames:v", "1",
                          "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True, check=True).stdout
    return out


class DotsFaces(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = tempfile.TemporaryDirectory()
        with tarfile.open(ARCHIVE) as archive:
            archive.extractall(cls.work.name, filter="data")
        cls.folder = Path(cls.work.name)
        cls.pack = json.loads((cls.folder / "pack.json").read_text(encoding="utf-8"))

    @classmethod
    def tearDownClass(cls):
        cls.work.cleanup()

    def test_every_face_is_a_clip_played_once(self):
        emotes = self.pack["character"]["emotes"]
        self.assertEqual(sorted(emotes), sorted(FACES))
        for face, clip in emotes.items():
            self.assertEqual(clip, {"mode": "once", "mp4": f"face-{face}.mp4", "webm": f"face-{face}.webm"})

    def test_the_awake_idle_loops_and_thinking_eases_in_and_out(self):
        states = self.pack["character"]["states"]
        self.assertEqual(states["wake"], {"clip": {"mode": "loop", "mp4": "wake.mp4", "webm": "wake.webm"}})
        thinking = states["thinking"]
        self.assertEqual({part: clip["mode"] for part, clip in thinking.items()},
                         {"enter": "once", "clip": "loop", "exit": "once"})
        # The sleeping idle and its wake gesture stay as they were.
        self.assertEqual(states["idle"]["clip"]["mode"], "loop")
        self.assertEqual(states["connecting"]["enter"]["mode"], "once")

    @unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg decodes the clips")
    def test_disabled_holds_a_grey_pose_distinct_from_sleep_and_rest(self):
        state = self.pack["character"]["states"]["disabled"]
        self.assertEqual(state, {"clip": {"mode": "loop", "mp4": "disabled.mp4", "webm": "disabled.webm"}})
        disabled = frame(self.folder / state["clip"]["webm"])
        cheek = (240 * 768 + 290) * 3
        rgb = disabled[cheek:cheek+3]
        self.assertLess(max(rgb) - min(rgb), 5)
        for other in ("rest.png", "idle.webm"):
            self.assertGreater(distance(disabled, frame(self.folder / other)), 20)
        self.assertLess(distance(disabled, frame(self.folder / "disabled.webm", last=True)), TOLERANCE)

    @unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg decodes the clips")
    def test_clips_start_and_end_on_the_rest_frame(self):
        rest = frame(self.folder / "rest.png")
        starts = [f"face-{face}" for face in FACES] + ["wake", "thinking-in"]
        ends = [f"face-{face}" for face in FACES] + ["thinking-out"]
        for name in starts:
            with self.subTest(start=name):
                self.assertLess(distance(frame(self.folder / f"{name}.webm"), rest), TOLERANCE)
        for name in ends:
            with self.subTest(end=name):
                self.assertLess(distance(frame(self.folder / f"{name}.webm", last=True), rest), TOLERANCE)
        # Each face moves away from rest in between.
        for face in FACES:
            with self.subTest(peak=face):
                self.assertGreater(distance(peak(self.folder / f"face-{face}.webm"), rest), TOLERANCE)


if __name__ == "__main__":
    unittest.main()
