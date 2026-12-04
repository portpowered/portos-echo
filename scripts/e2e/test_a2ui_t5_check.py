"""The A2UI device recipe's checker against synthetic traces: counts and structure only."""

import io
import ipaddress
import json
import pathlib
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import a2ui_t5_check as checker  # noqa: E402


def trace(*rows):
    """Rows as the bridge writes them: no seq, one JSON object per line."""
    return [json.dumps({"elapsed_ms": at * 1000, **row}) + "\n" for at, row in enumerate(rows)]


def run(prompt, lines, since=0):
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

    def test_the_mark_counts_lines_not_seq(self):
        # The mark is the trace's line count; an old delegation sits on line 1.
        rows = trace({"event": "delegation.created"}, *GALLERY)
        self.assertIn("FAIL 1 delegation.created (delegations=2)", run("gallery", rows)[1])
        self.assertEqual(run("gallery", rows, since=1)[0], 0)

    def test_unparsable_lines_are_skipped(self):
        status, _ = run("gallery", ["not json\n", "\n", *trace(*GALLERY)])
        self.assertEqual(status, 0)


class Voice(unittest.TestCase):
    def test_next_moves_the_gallery_in_the_page(self):
        rows = trace(
            {"event": "delegation.created"},
            {"event": "screen_control", "action": "next"},
            {"event": "a2ui.sent", "kind": "callRendererFunction"},
            {"event": "a2ui.action", "name": "echo.gallery", "routed": "bridge"},
            surface("updated"),
        )
        self.assertEqual(run("next", rows), (0, [
            "PASS screen_control next",
            "PASS 1 callRendererFunction sent",
            "PASS echo.gallery routed in the bridge",
            "PASS surface updated",
            "PASS 1 delegation.created",
            "PASS 0 screen_render calls",
        ]))
        redrawn = rows + trace(*([{}] * 5), {"event": "a2ui.tool", "name": "screen_render", "ok": True})[5:]
        status, lines = run("next", redrawn)
        self.assertEqual(status, 1)
        self.assertIn("FAIL 0 screen_render calls (calls=1)", lines)

    def test_close_by_voice(self):
        rows = trace({"event": "screen_control", "action": "close"}, surface("deleted", reason="voice"))
        self.assertEqual(run("close", rows), (0, ["PASS screen_control close", "PASS surface deleted by voice"]))
        self.assertEqual(run("close", trace(surface("deleted", reason="touch")))[0], 1)

    def test_idle(self):
        self.assertEqual(run("idle", trace(surface("deleted", reason="idle")))[0], 0)
        self.assertEqual(run("idle", trace(surface("deleted", reason="replaced")))[0], 1)


class Map(unittest.TestCase):
    def test_with_a_key(self):
        rows = trace(CATALOG, {"event": "maps.route", "status": "ok", "travel": "drive"}, surface("created", "Map"))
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
        rows = trace(page("media_paused", reason="listening"), {"event": "reply.played"}, page("media_resumed"))
        self.assertEqual(run("wake-video", rows), (0, [
            "PASS media paused at listening, before the reply",
            "PASS turn completed (reply.played)",
            "PASS media resumed after the pause",
            "PASS reply start: not traced",
        ]))

    def test_the_device_order_resume_before_reply_played_passes(self):
        # Device 2026-12-04: paused, resumed, then reply.played; the bridge
        # writes reply.played after it settles the turn.
        rows = trace(page("media_paused", reason="listening"), page("media_resumed"), {"event": "reply.played"})
        self.assertEqual(run("wake-video", rows), (0, [
            "PASS media paused at listening, before the reply",
            "PASS turn completed (reply.played)",
            "PASS media resumed after the pause",
            "PASS reply start: not traced",
        ]))

    def test_a_traced_reply_start_bounds_the_resume(self):
        rows = trace(page("media_paused", reason="listening"), {"event": "reply.started"},
                     page("media_resumed"), {"event": "reply.played"})
        self.assertEqual(run("wake-video", rows), (0, [
            "PASS media paused at listening, before the reply",
            "PASS turn completed (reply.played)",
            "PASS media resumed after the pause",
            "PASS reply start: traced",
            "PASS media resumed after the reply started",
        ]))
        early = trace(page("media_paused", reason="listening"), page("media_resumed"),
                      {"event": "reply.started"}, {"event": "reply.played"})
        status, lines = run("wake-video", early)
        self.assertEqual(status, 1)
        self.assertIn("FAIL media resumed after the reply started (started=1 resumed=1)", lines)

    def test_pause_after_the_reply_played_fails(self):
        rows = trace({"event": "reply.played"}, page("media_paused", reason="listening"), page("media_resumed"))
        status, lines = run("wake-video", rows)
        self.assertEqual(status, 1)
        self.assertIn("FAIL media paused at listening, before the reply (paused=1 started=0 played=1)", lines)

    def test_a_resume_before_the_pause_fails(self):
        rows = trace(page("media_resumed"), page("media_paused", reason="listening"), {"event": "reply.played"})
        status, lines = run("wake-video", rows)
        self.assertEqual(status, 1)
        self.assertIn("FAIL media resumed after the pause (paused=1 resumed=1)", lines)

    def test_a_turn_without_a_reply_fails(self):
        rows = trace(page("media_paused", reason="listening"), page("media_resumed"))
        status, lines = run("wake-video", rows)
        self.assertEqual(status, 1)
        self.assertIn("FAIL turn completed (reply.played) (played=0)", lines)
        self.assertIn("FAIL media paused at listening, before the reply (paused=1 started=0 played=0)", lines)

    def test_an_ended_video_closes(self):
        rows = trace(page("media_playing"), page("media_ended"), surface("deleted", reason="ended"))
        self.assertEqual(run("video-end", rows), (0, [
            "PASS media_ended traced",
            "PASS surface deleted after the video ended",
            "PASS deleted after media_ended",
        ]))
        status, lines = run("video-end", trace(page("media_playing"), surface("deleted", reason="idle")))
        self.assertEqual(status, 1)
        self.assertIn("FAIL media_ended traced (ended=0)", lines)


def device(argv, stdin=""):
    output = io.StringIO()
    saved = sys.stdin
    sys.stdin = io.StringIO(stdin)
    try:
        with redirect_stdout(output):
            status = checker.main(argv)
    finally:
        sys.stdin = saved
    return status, output.getvalue().splitlines()


MEMINFO = """Applications Memory Usage (in Kilobytes):
                   Pss  Private  Private  SwapPss      Rss
                 Total    Dirty    Clean    Dirty    Total
        TOTAL   183442   150000     2000        0   250000
"""


class Memory(unittest.TestCase):
    def test_total_pss_from_the_table(self):
        self.assertEqual(device(["pss"], MEMINFO), (0, ["183442"]))

    def test_total_pss_from_the_summary_line(self):
        self.assertEqual(checker.pss_kb(" TOTAL PSS:   99100   TOTAL RSS: 200000\n"), 99100)

    def test_no_total(self):
        self.assertEqual(device(["pss"], "No process found\n"), (1, ["none"]))


def sampled(uid, destination, port=443, table="tcp"):
    """A sampler line: the address as /proc/net prints it, 32-bit words in little-endian order."""
    packed = ipaddress.ip_address(destination).packed
    if table.endswith("6") and len(packed) == 4:
        packed = bytes(10) + b"\xff\xff" + packed
    text = "".join(packed[at:at + 4][::-1].hex().upper() for at in range(0, len(packed), 4))
    return f"{table} {uid} {text}:{port:04X}\n"


PACKAGES = [
    "package:org.portos.echoscreen uid:10071\n",
    "package:com.amazon.device.software.ota uid:10042\n",
    "package:com.amazon.device.software.ota.override uid:10043\n",
    "package:com.amazon.shared uid:1000\n",
    "package:android uid:1000\n",
]


class Egress(unittest.TestCase):
    def check(self, log, skew=0.4, addresses=("198.51.100.7",)):
        return checker.egress(log, PACKAGES, set(addresses), skew)

    def test_proc_net_addresses_decode(self):
        self.assertEqual(str(checker.remote_address("057100CB")), "203.0.113.5")
        self.assertEqual(str(checker.remote_address("0000000000000000FFFF0000057100CB")), "203.0.113.5")
        self.assertEqual(str(checker.remote_address("B80D0120000000000000000001000000")), "2001:db8::1")

    def test_loopback_and_unset_remotes_are_left_out(self):
        log = [sampled(10071, "127.0.0.1"), sampled(10071, "::1", table="tcp6"),
               sampled(10071, "0.0.0.0", port=0, table="udp"), sampled(10071, "127.0.0.1", table="tcp6")]
        self.assertEqual(checker.connections(log), [])

    def test_counts_per_uid_and_a_pass(self):
        # Each sample repeats the open sockets; a distinct uid, address and port counts once.
        log = [sampled(10071, "203.0.113.5"), sampled(10071, "203.0.113.5"), sampled(10071, "203.0.113.5", 80),
               sampled(10071, "203.0.113.6", table="tcp6"), sampled(1000, "2001:db8::9", 53, "udp6"),
               sampled(1000, "127.0.0.1"), "unrelated line\n"]
        report, results = self.check(log)
        self.assertEqual(report, [
            "uid 1000 (com.amazon.shared +1): 1 destinations, 1 connections",
            "uid 10071 (org.portos.echoscreen): 2 destinations, 3 connections",
        ])
        self.assertTrue(all(ok for _, ok, _ in results))

    def test_an_ota_connection_fails(self):
        _, results = self.check([sampled(10043, "203.0.113.5")])
        self.assertEqual(results[0], ("OTA packages made 0 connections", False, "uids=2 connections=1"))

    def test_an_update_host_destination_fails(self):
        _, results = self.check([sampled(10071, "198.51.100.7", table="tcp6")])
        self.assertEqual(results[1][1:], (False, "addresses=1 matches=1"))
        _, results = self.check([sampled(10071, "2001:db8::7", table="tcp6")], addresses=("2001:DB8:0::7",))
        self.assertEqual(results[1][1:], (False, "addresses=1 matches=1"))

    def test_no_resolved_update_address_cannot_pass(self):
        _, results = self.check([], addresses=())
        self.assertFalse(results[1][1])

    def test_clock_skew(self):
        self.assertTrue(self.check([], skew=-1.9)[1][2][1])
        self.assertEqual(self.check([], skew=2.5)[1][2], ("device clock within 2 s of the PC", False, "skew=+2.5s"))

    def test_the_command_prints_counts_only(self):
        with tempfile.TemporaryDirectory() as folder:
            log = pathlib.Path(folder, "egress.log")
            log.write_text(sampled(10071, "203.0.113.5"), encoding="utf-8")
            packages = pathlib.Path(folder, "packages.txt")
            packages.write_text("".join(PACKAGES), encoding="utf-8")
            status, lines = device(["egress", str(log), str(packages), "--device-time", "100.5",
                                    "--pc-time", "100", "--update-host", "update.invalid",
                                    "--update-address", "198.51.100.7"])
        self.assertEqual(status, 0)
        self.assertEqual(lines, [
            "uid 10071 (org.portos.echoscreen): 1 destinations, 1 connections",
            "PASS OTA packages made 0 connections",
            "PASS no destination is a Fire OS update host",
            "PASS device clock within 2 s of the PC",
        ])
        self.assertFalse(any("203.0.113" in line for line in lines))


if __name__ == "__main__":
    unittest.main()
