"""T2 witness for carried screen packs: fetched from file: fixtures only, never the network."""

import importlib.util
from io import BytesIO
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zlib

from test_screenpacks_index import digest, load_carried, verify

ROOT = Path(__file__).resolve().parents[1]
CARRY = ROOT / "scripts/screenpacks-carry.py"
INDEX = ROOT / "scripts/screenpacks-index.py"
LIST = ROOT / "release/carried-screenpacks.json"
SUFFIX = ".screenpack.tar.gz"
REPOSITORY = "portpowered/portos-echo"
TAG = "v0.3.0"
SOURCE_TAG = "v0.1.1"


def png(red):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    pixels = zlib.compress(bytes((0, red, 64, 128, 255)))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", pixels) + chunk(b"IEND", b""))


def pack(directory, name, version, red):
    """Write a minimal pack archive and return its rest still."""
    still = png(red)
    manifest = json.dumps({"format": 1, "name": name, "version": version,
                           "character": {"rest": "rest.png"}}).encode()
    path = directory / f"{name}-{version}{SUFFIX}"
    with tarfile.open(path, "w:gz") as archive:
        for filename, content in (("pack.json", manifest), ("rest.png", still)):
            member = tarfile.TarInfo(filename)
            member.size = len(content)
            archive.addfile(member, BytesIO(content))
    return path, still


class CarriedPacks(unittest.TestCase):
    def setUp(self):
        case = tempfile.TemporaryDirectory()
        self.addCleanup(case.cleanup)
        self.root = Path(case.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        shipped = [pack(self.dist, "default", TAG[1:], 10)[0], pack(self.dist, "companion", "0.2.3", 20)[0]]
        (self.dist / "SHA256SUMS").write_text(
            "".join(f"{digest(path)}  {path.name}\n" for path in shipped), encoding="ascii")
        self.source = self.root / "source" / SOURCE_TAG
        self.source.mkdir(parents=True)
        archive, still = pack(self.source, "dots", "1.0.0", 30)
        (self.source / "dots-1.0.0.preview.png").write_bytes(still)
        self.row = {"name": "dots", "version": "1.0.0", "sha256": digest(archive),
                    "license": "MIT", "source_tag": SOURCE_TAG}
        self.carried = self.root / "dist" / "carried"
        self.gallery = self.root / "gallery"

    def write_list(self, *rows):
        path = self.root / "carried-screenpacks.json"
        path.write_text(json.dumps({"version": 1, "packs": list(rows)}), encoding="utf-8")
        return path

    def run_carry(self, listing):
        return subprocess.run(
            [sys.executable, "-B", str(CARRY), "--list", str(listing), "--repository", REPOSITORY,
             "--tag", TAG, "--out", str(self.carried),
             "--source-base", (self.root / "source").as_uri() + "/"],
            capture_output=True, text=True, check=False)

    def run_index(self, listing):
        return subprocess.run(
            [sys.executable, "-B", str(INDEX), "--dist", str(self.dist), "--tag", TAG,
             "--repository", REPOSITORY, "--out", str(self.gallery),
             "--carried", str(listing), "--carried-dir", str(self.carried)],
            capture_output=True, text=True, check=False)

    def test_carried_pack_joins_the_release_index(self):
        listing = self.write_list(self.row)
        carry = self.run_carry(listing)
        self.assertEqual((carry.returncode, carry.stdout),
                         (0, f"carried dots@1.0.0={self.row['sha256']}\n"), carry.stderr)
        result = self.run_index(listing)
        self.assertEqual(result.returncode, 0, result.stderr)
        index = verify(self.gallery, self.dist, TAG, REPOSITORY, [self.row], self.carried)
        base = f"https://github.com/{REPOSITORY}/releases/download/{TAG}/"
        self.assertEqual([row["name"] for row in index["packs"]], ["companion", "default", "dots"])
        self.assertEqual(index["packs"][2], {
            "name": "dots", "version": "1.0.0", "asset_url": base + "dots-1.0.0" + SUFFIX,
            "sha256": self.row["sha256"], "preview_url": base + "dots-1.0.0.preview.png",
            "license": "MIT"})
        self.assertEqual((self.gallery / ("dots-1.0.0" + SUFFIX)).read_bytes(),
                         (self.source / ("dots-1.0.0" + SUFFIX)).read_bytes())
        self.assertNotIn("dots", (self.dist / "SHA256SUMS").read_text(encoding="ascii"))
        print("C01 " + " ".join(f"{row['name']}@{row['version']}" for row in index["packs"]), flush=True)

    def test_digest_mismatch_fails_the_release(self):
        wrong = self.row | {"sha256": "0" * 64}
        carry = self.run_carry(self.write_list(wrong))
        self.assertEqual((carry.returncode, carry.stdout), (1, ""))
        self.assertIn("dots@1.0.0: pack checksum mismatch", carry.stderr)
        self.assertFalse(self.carried.exists())
        self.assertEqual(self.run_carry(self.write_list(self.row)).returncode, 0)
        result = self.run_index(self.write_list(wrong))
        self.assertEqual((result.returncode, result.stdout), (1, ""))
        self.assertFalse(self.gallery.exists())
        print("C02 carry_exit=1 index_exit=1 staged=false", flush=True)

    def test_preview_must_equal_the_archived_rest_still(self):
        (self.source / "dots-1.0.0.preview.png").write_bytes(png(99))
        carry = self.run_carry(self.write_list(self.row))
        self.assertEqual(carry.returncode, 1)
        self.assertIn("carried preview differs", carry.stderr)
        self.assertFalse(self.carried.exists())

    def test_unlisted_archive_is_refused(self):
        listing = self.write_list(self.row)
        self.assertEqual(self.run_carry(listing).returncode, 0)
        for directory in (self.carried, self.dist):
            with self.subTest(directory=directory.name):
                extra = pack(directory, "extra", "1.0.0", 40)[0]
                result = self.run_index(listing)
                self.assertEqual((result.returncode, result.stdout), (1, ""))
                self.assertFalse(self.gallery.exists())
                extra.unlink()
        result = self.run_index(self.write_list())
        self.assertEqual(result.returncode, 1, "carried archives without a list entry")
        print("C03 unlisted carried=refused unlisted shipped=refused", flush=True)

    def test_name_collision_with_a_shipped_pack_is_refused(self):
        for rows in ([self.row | {"name": "default"}], [self.row | {"name": "companion"}],
                     [self.row, self.row | {"version": "1.0.1"}]):
            with self.subTest(names=[row["name"] for row in rows]):
                listing = self.write_list(*rows)
                carry = self.run_carry(listing)
                self.assertEqual(carry.returncode, 1)
                self.assertIn("collides", carry.stderr)
                self.assertFalse(self.carried.exists())
                self.carried.mkdir()
                result = self.run_index(listing)
                self.assertEqual((result.returncode, result.stdout), (1, ""))
                self.carried.rmdir()
        print("C04 shipped-name collision=refused duplicate=refused", flush=True)

    def test_index_refuses_a_name_the_release_ships(self):
        # The loader knows only default and companion; generation checks every pack the release ships.
        spec = importlib.util.spec_from_file_location("screenpacks_index", INDEX)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        self.carried.mkdir()
        with self.assertRaisesRegex(ValueError, "collides with a shipped pack"):
            module.generate(self.dist, TAG, REPOSITORY, self.gallery,
                            [self.row | {"name": "companion"}], self.carried)
        self.assertFalse(self.gallery.exists())

    def test_source_release_must_precede_the_release_being_built(self):
        carry = self.run_carry(self.write_list(self.row | {"source_tag": TAG}))
        self.assertEqual(carry.returncode, 1)
        self.assertIn("source release is the release being built", carry.stderr)

    def test_voice_idle_editions(self):
        """Each pinned voice pack has a continuous five-second breath and a one-shot wake."""
        voices = ROOT / "scripts/packs/voice"
        names = {"dots", "grok-bot", "meta-muse", "voice-orb"}
        rows = [row for row in load_carried(LIST) if row["name"] in names]
        self.assertEqual({row["name"] for row in rows}, names)
        for row in rows:
            path = voices / f"{row['name']}-{row['version']}{SUFFIX}"
            self.assertEqual(digest(path), row["sha256"])
            with tarfile.open(path) as pack:
                character = json.load(pack.extractfile("pack.json"))["character"]
                clip = character["states"]["idle"]["clip"]
                self.assertEqual(clip["mode"], "loop")
                wake = character["states"]["connecting"]["enter"]
                self.assertEqual(wake["mode"], "once")
                for codec in ("mp4", "webm"):
                    self.assertIn(wake[codec], pack.getnames())
                for extension in ("mp4", "webm"):
                    with self.subTest(name=row["name"], codec=extension):
                        data = pack.extractfile(clip[extension]).read()
                        info = subprocess.check_output([
                            "ffprobe", "-v", "error", "-show_frames", "-show_entries",
                            "frame=best_effort_timestamp_time", "-of", "json", "pipe:0",
                        ], input=data)
                        times = [float(f["best_effort_timestamp_time"]) for f in json.loads(info)["frames"]]
                        self.assertEqual(times, [i / 8 for i in range(40)])
                        motion = subprocess.check_output([
                            "ffmpeg", "-v", "error", "-i", "pipe:0", "-vf", "scale=192:112",
                            "-pix_fmt", "gray", "-fps_mode", "passthrough", "-f", "rawvideo", "-",
                        ], input=data)
                        size = 192 * 112
                        rest = motion[:size]
                        peak = motion[20*size:21*size]
                        final = motion[-size:]
                        self.assertGreater(sum(abs(a-b) > 8 for a, b in zip(rest, peak)), 12)
                        self.assertLess(sum(abs(a-b) for a, b in zip(rest, final)) / size, 1)

    def test_committed_list_is_valid(self):
        rows = load_carried(LIST)
        document = json.loads(LIST.read_bytes())
        self.assertEqual(rows, document["packs"])
        self.assertEqual(sorted(row["name"] for row in rows), [row["name"] for row in rows])


if __name__ == "__main__":
    if shutil.which("ffmpeg") is None:
        sys.exit("ffmpeg is required")
    unittest.main()
