"""The A2UI device recipe's checker against synthetic traces: counts and structure only."""

import io
import json
import pathlib
import sys
import unittest
from contextlib import redirect_stdout

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import a2ui_t5_check as checker  # noqa: E402


def trace(*rows):
    return [json.dumps({"seq": seq, "elapsed_ms": seq * 1000, **row}) + "\n" for seq, row in enumerate(rows)]


def run(prompt, lines, since=-1):
    output = io.StringIO()
    stdin = sys.stdin
    sys.stdin = io.StringIO("".join(lines))
    try:
        with redirect_stdout(output):
            status = checker.main([prompt, "--since", str(since)])
    finally:
        sys.stdin = stdin
    return status, output.getvalue().splitlines()


def surface(op, name=None, reason=None, **fields):
    row = {"event": "a2ui.surface", "op": op, "surface_id": "s-1", **fields}
    if name:
        row["components"] = {name: 1}
    if reason:
        row["reason"] = reason
    return row


def page(report, **fields):
    return {"event": "a2ui.page", "report": report, "surface_id": "s-1", **fields}


CATALOG = {"event": "a2ui.catalog", "map": True}
GALLERY = (
    CATALOG,
    {"event": "delegation.created"},
    {"event": "a2ui.tool", "name": "screen_render", "ok": False, "error": "Url img"},
    {"event": "a2ui.tool", "name": "screen_render", "ok": True},
    surface("created", "Gallery", images=4),
    page("rendered", component="Gallery"),
)


class Gallery(unittest.TestCase):
    def test_passes_on_a_rendered_gallery(self):
        status, lines = run("gallery", trace(*GALLERY))
        self.assertEqual(lines, [
            "PASS 1 delegation.created",
            "PASS screen_render called, last call valid",
            "PASS 1 Gallery surface of 3 to 12 images",
            "PASS page rendered the gallery",
        ])
        self.assertEqual(status, 0)

    def test_too_many_images_fail_with_counts_only(self):
        rows = trace(*GALLERY[:4], surface("created", "Gallery", images=24))
        status, lines = run("gallery", rows)
        self.assertEqual(status, 1)
        self.assertIn("FAIL 1 Gallery surface of 3 to 12 images (surfaces=1 images=24)", lines)
        self.assertIn("FAIL page rendered the gallery (rendered=0)", lines)
        self.assertFalse(any("img" in line for line in lines))

    def test_rows_before_the_mark_are_ignored(self):
        status, lines = run("gallery", trace(*GALLERY), since=10)
        self.assertEqual(status, 1)
        self.assertIn("FAIL 1 delegation.created (delegations=0)", lines)

    def test_unparsable_lines_are_skipped(self):
        status, _ = run("gallery", ["not json\n", "\n", *trace(*GALLERY)])
        self.assertEqual(status, 0)


class Voice(unittest.TestCase):
    def test_next_needs_no_delegation(self):
        rows = trace({"event": "screen_control", "action": "next"}, surface("updated"))
        self.assertEqual(run("next", rows)[0], 0)
        status, lines = run("next", rows + trace({}, {}, {"event": "delegation.created"})[2:])
        self.assertEqual(status, 1)
        self.assertIn("FAIL 0 delegation.created (delegations=1)", lines)

    def test_close_by_voice(self):
        rows = trace({"event": "screen_control", "action": "close"}, surface("deleted", reason="voice"))
        self.assertEqual(run("close", rows), (0, ["PASS screen_control close", "PASS surface deleted by voice"]))
        self.assertEqual(run("close", trace(surface("deleted", reason="touch")))[0], 1)

    def test_idle(self):
        self.assertEqual(run("idle", trace(surface("deleted", reason="idle")))[0], 0)
        self.assertEqual(run("idle", trace(surface("deleted", reason="replaced")))[0], 1)


class Map(unittest.TestCase):
    def test_with_a_key(self):
        rows = trace(CATALOG, {"event": "maps.route", "status": "ok", "mode": "drive"}, surface("created", "Map"))
        status, lines = run("map", rows, since=0)
        self.assertEqual(status, 0)
        self.assertEqual(lines[0], "PASS maps key: present")

    def test_without_a_key(self):
        rows = trace({"event": "a2ui.catalog", "map": False}, {"event": "reply.played"})
        status, lines = run("map", rows, since=0)
        self.assertEqual(status, 0)
        self.assertEqual(lines, ["PASS maps key: absent", "PASS 0 maps_route calls", "PASS no Map surface",
                                 "PASS spoken answer"])

    def test_without_a_key_a_map_fails(self):
        rows = trace({"event": "a2ui.catalog", "map": False}, surface("created", "Map"), {"event": "reply.played"})
        self.assertIn("FAIL no Map surface (maps=1)", run("map", rows)[1])


class Video(unittest.TestCase):
    def test_playing_within_fifteen_seconds(self):
        rows = trace(surface("created", "WebVideo"), page("media_playing"))
        self.assertEqual(run("video", rows)[0], 0)

    def test_playing_too_late(self):
        rows = trace(surface("created", "WebVideo"), *([{}] * 16), page("media_playing"))
        self.assertIn("FAIL media_playing within 15 s (playing=0)", run("video", rows)[1])

    def test_wake_pauses_then_resumes(self):
        rows = trace(page("media_paused", reason="listening"), {"event": "reply.started"},
                     {"event": "reply.played"}, page("media_resumed"))
        self.assertEqual(run("wake-video", rows)[0], 0)

    def test_pause_after_the_reply_started_fails(self):
        rows = trace({"event": "reply.started"}, page("media_paused", reason="listening"),
                     {"event": "reply.played"}, page("media_resumed"))
        status, lines = run("wake-video", rows)
        self.assertEqual(status, 1)
        self.assertIn("FAIL media paused at listening, before the reply starts (paused=1 started=1)", lines)


if __name__ == "__main__":
    unittest.main()
