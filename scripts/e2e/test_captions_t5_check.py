"""T0 regressions for the captions T5 checker, on synthetic trace rows."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).parent))
import captions_t5_check as check  # noqa: E402


def reply(lines, lang, cleared, annotated=0, **overrides):
    row = {
        "event": "caption.reply",
        "elapsed_ms": 10,
        "provider_auth_mode": "chatgpt",
        "lines": lines,
        "pieces": lines + 1,
        "dropped": 0,
        "skipped": 0,
        "joined": 0,
        "annotated": annotated,
        "lang": lang,
        "lead_ms": {"p50": 300, "max": 900},
        "shown_ms": {"min": 1200, "p50": 2400, "max": 3600},
        "cps": {"p50": 8, "max": 12},
        "behind_ms": {"p50": 0, "max": 200},
        "ahead_ms": {"p50": 150, "max": 300},
        "taken": True,
        "cleared": cleared,
    }
    row.update(overrides)
    return row


RUN = {"event": "run.started", "elapsed_ms": 1}


def c2_rows():
    """One run per prompt, as on the device: the bridge writes `barge.cut` just after the
    cut reply's row, and the reply to "Stop." follows in the same run. A reply's row
    closes once its last event is read, mostly before its call ends."""
    return [
        RUN,
        reply(3, ["und"], []),
        RUN,
        reply(1, ["und"], []),
        {"event": "barge.cut", "elapsed_ms": 2, "turn": 1, "trigger": "user_transcript"},
        reply(1, ["und"], ["end"]),
        RUN,
        reply(2, ["ja"], [], annotated=2),
        RUN,
        reply(1, ["zh-hans"], [], annotated=1),
        RUN,
        reply(1, ["ko"], ["end"], annotated=1),
    ]


def run(rows, phase, start=0, before=()):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "trace.jsonl"
        lines = [json.dumps(row) for row in [*before, *rows]]
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        output = io.StringIO()
        with redirect_stdout(output):
            code = check.main(["--trace", str(path), "--from-line", str(start), "--phase", phase])
    return code, output.getvalue()


class CaptionsT5Check(unittest.TestCase):
    def test_a_good_c2_session_passes_every_item(self):
        code, output = run(c2_rows(), "c2")
        self.assertEqual(code, 0, output)
        self.assertIn("PASS lang: P1=und P2=und P3=ja P4=zh-hans P5=ko", output)
        self.assertIn("PASS P2 cut: barge_cut=true kept=true", output)
        self.assertNotIn("FAIL", output)

    def test_rows_before_the_start_line_are_not_read(self):
        old = [reply(1, ["und"], ["end"])] * 3
        code, output = run(c2_rows()[:6], "c1", start=3, before=old)
        self.assertEqual(code, 0, output)
        self.assertIn("PASS one caption.reply per prompt: rows=2 prompts=2 after_cut=1", output)

    def test_a_reply_to_the_wake_alone_is_an_extra_row(self):
        rows = c2_rows()[:6]
        rows.insert(1, reply(1, ["und"], []))
        code, output = run(rows, "c1")
        self.assertEqual(code, 1)
        self.assertIn("FAIL one caption.reply per prompt: rows=3 prompts=2 after_cut=1", output)

    def test_text_in_a_row_fails_and_is_never_printed(self):
        rows = c2_rows()
        rows[1]["text"] = "Synthetic-secret-words"
        rows[3]["cps"] = {"p50": "Synthetic", "max": 1}
        rows[5]["cleared"] = ["linger"]
        code, output = run(rows, "c2")
        self.assertEqual(code, 1)
        self.assertIn("FAIL no text: rows=6 structured=3", output)
        self.assertNotIn("Synthetic", output)

    def test_a_cut_that_cleared_the_strip_fails(self):
        rows = c2_rows()
        rows[3]["cleared"] = ["mute"]
        code, output = run(rows, "c2")
        self.assertEqual(code, 1)
        self.assertIn("FAIL P2 cut: barge_cut=true kept=false", output)

    def test_values_out_of_bounds_fail_their_items(self):
        rows = c2_rows()
        rows[1]["lines"], rows[7]["dropped"], rows[1]["skipped"] = 1, 2, 3
        rows[9]["lead_ms"] = {"p50": 2500, "max": 900}
        rows[11]["cps"] = {"p50": 14, "max": 20}
        del rows[4:6]
        code, output = run(rows, "c2")
        self.assertEqual(code, 1)
        failures = (
            "FAIL lines: P1=1",
            "FAIL dropped:",
            "FAIL skipped: P1=3/joined=0",
            "FAIL lead_ms:",
            "FAIL reading speed:",
            "FAIL P2 cut: barge_cut=false",
        )
        for line in failures:
            self.assertIn(line, output)

    def test_an_unreadable_line_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trace.jsonl"
            path.write_text("not json\n", encoding="utf-8")
            with redirect_stdout(io.StringIO()) as output:
                code = check.main(["--trace", str(path), "--from-line", "0", "--phase", "c1"])
        self.assertEqual(code, 1)
        self.assertIn("FAIL trace readable: unreadable=1", output.getvalue())


if __name__ == "__main__":
    unittest.main()
