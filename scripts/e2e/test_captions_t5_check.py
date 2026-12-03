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
        "annotated": annotated,
        "lang": lang,
        "lead_ms": {"p50": 300, "max": 900},
        "taken": True,
        "cleared": cleared,
    }
    row.update(overrides)
    return row


def c2_rows():
    return [
        {"event": "run.started", "elapsed_ms": 1},
        reply(3, ["und"], ["linger"]),
        {"event": "barge.cut", "elapsed_ms": 2, "turn": 1, "trigger": "speech"},
        reply(1, ["und"], ["cut"]),
        reply(2, ["ja"], ["linger"], annotated=2),
        reply(1, ["zh-hans"], ["linger"], annotated=1),
        reply(1, ["ko"], ["linger"], annotated=1),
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
        self.assertIn("PASS P2 cut: barge_cut=true cleared_cut=true", output)
        self.assertNotIn("FAIL", output)

    def test_rows_before_the_start_line_are_not_read(self):
        old = [reply(1, ["und"], ["end"])] * 3
        code, output = run(c2_rows()[:4], "c1", start=3, before=old)
        self.assertEqual(code, 0, output)
        self.assertIn("PASS one caption.reply per prompt: rows=2 prompts=2", output)

    def test_text_in_a_row_fails_and_is_never_printed(self):
        rows = c2_rows()
        rows[1]["text"] = "Synthetic-secret-words"
        code, output = run(rows, "c2")
        self.assertEqual(code, 1)
        self.assertIn("FAIL no text: rows=5 structured=4", output)
        self.assertNotIn("Synthetic", output)

    def test_values_out_of_bounds_fail_their_items(self):
        rows = c2_rows()
        rows[1]["lines"], rows[4]["dropped"] = 1, 2
        rows[5]["lead_ms"] = {"p50": 2500, "max": 900}
        del rows[2]
        code, output = run(rows, "c2")
        self.assertEqual(code, 1)
        for line in ("FAIL lines: P1=1", "FAIL dropped:", "FAIL lead_ms:", "FAIL P2 cut: barge_cut=false"):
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
