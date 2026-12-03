"""T0: the camera T5 checks over synthetic trace rows; no device, no frame."""

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import camera_t5  # noqa: E402

JPEG = 187_000


def capture(ae="converged", mean=118, sd=52, jpeg=JPEG):
    return {"event": "endpoint.snapshot_capture", "width": 1440, "height": 1080, "jpeg_bytes": jpeg,
            "capture": {"ae": ae, "warmup": "converged", "frames": 6, "exposure_ns": 33_333_333, "iso": 400,
                        "open_ms": 110, "configured_ms": 300, "settled_ms": 900, "captured_ms": 1200,
                        "encoded_ms": 1420, "source_width": 2560, "source_height": 1920,
                        "image": {"decoded_width": 1440, "decoded_height": 1080, "luma_mean": mean, "luma_sd": sd}}}


def local(code="OK", jpeg=JPEG, duration=1530):
    row = {"event": "endpoint.snapshot_local", "code": code, "duration_ms": duration}
    if code == "OK":
        row.update({"width": 1440, "height": 1080, "jpeg_bytes": jpeg})
    return row


def turn(*rows, image=JPEG, outcome="success", started=True):
    head = [{"event": "item/tool/call", "name": "control", "request_id": 7},
            {"event": "tools/call", "name": "control"}]
    tail = [{"event": "mcp.tool.completed", "name": "control", "server": "portos", "outcome": outcome}]
    if image is not None:
        tail.append({"event": "item/tool/image", "name": "control", "success": True,
                     "images": [{"type": "inputImage", "media_type": "image/jpeg", "bytes": image}]})
    if started:
        tail.append({"event": "reply.started"})
    tail.append({"event": "reply.played", "outcome": "played", "frames": 212})
    return "\n".join(json.dumps(row) for row in head + list(rows) + tail) + "\n"


def results(phase, raw, heard=None, count=10):
    return {name: (value, passed) for name, value, passed in camera_t5.run(phase, raw, heard, count)}


def failed(phase, raw, heard=None, count=10):
    return sorted(name for name, (_, passed) in results(phase, raw, heard, count).items() if not passed)


class Open(unittest.TestCase):
    def test_a_lit_local_still_handed_to_the_model_passes_every_check(self):
        checks = results("open", turn(capture(), local()))
        self.assertEqual([name for name, (_, ok) in checks.items() if not ok], [])
        self.assertEqual(checks["jpeg_bytes"][0], JPEG)
        self.assertEqual(checks["ae"][0], "converged")
        self.assertEqual(checks["decoded"][0], "1440x1080")
        self.assertEqual((checks["luma_mean"][0], checks["luma_sd"][0]), (118, 52))
        self.assertEqual(len(checks), 21)

    def test_a_black_blown_or_flat_frame_fails_on_luma(self):
        self.assertEqual(failed("open", turn(capture(mean=4, sd=1), local())), ["luma_mean", "luma_sd"])
        self.assertEqual(failed("open", turn(capture(mean=250, sd=3), local())), ["luma_mean", "luma_sd"])
        self.assertEqual(failed("open", turn(capture(sd=6), local())), ["luma_sd"])

    def test_a_voice_path_trace_with_only_reply_played_passes(self):
        # The voice path writes no reply.started: delegation, then reply.played.
        resolved = {"event": "delegation.resolved", "outcome": "completed", "answer": {"text": "A mug on a desk."}}
        raw = turn(capture(), local(), image=JPEG, started=False)
        rows = raw.splitlines()
        raw = "\n".join(rows[:-1] + [json.dumps(resolved), rows[-1]]) + "\n"
        checks = results("open", raw)
        self.assertEqual([name for name, (_, ok) in checks.items() if not ok], [])
        self.assertIs(checks["reply_after_image"][0], True)

    def test_a_reply_played_before_the_image_is_not_after_it(self):
        rows = [json.loads(line) for line in turn(capture(), local(), started=False).splitlines()]
        reply = rows.pop()
        image = next(i for i, row in enumerate(rows) if row["event"] == "item/tool/image")
        rows.insert(image, reply)
        raw = "\n".join(json.dumps(row) for row in rows) + "\n"
        self.assertEqual(failed("open", raw), ["reply_after_image", "reply_played"])

    def test_a_dark_scene_converged_without_flash_passes_ae(self):
        checks = results("open", turn(capture(ae="flash_required"), local()))
        self.assertEqual([name for name, (_, ok) in checks.items() if not ok], [])
        self.assertEqual(checks["ae"][0], "flash_required")

    def test_an_unsettled_exposure_or_a_slow_still_fails(self):
        self.assertEqual(failed("open", turn(capture(ae="searching"), local())), ["ae"])
        self.assertEqual(failed("open", turn(capture(ae="precapture"), local())), ["ae"])
        self.assertEqual(failed("open", turn(capture(), local(duration=3200))), ["duration_ms"])

    def test_the_model_must_be_handed_these_exact_bytes(self):
        self.assertEqual(failed("open", turn(capture(), local(), image=JPEG - 1)),
                         ["model_input_image", "reply_after_image"])
        self.assertEqual(failed("open", turn(capture(), local(), image=None)),
                         ["model_input_image", "reply_after_image"])

    def test_a_snapshot_served_by_portos_is_not_the_local_path(self):
        self.assertEqual(failed("open", turn()), ["captures", "local_served"])

    def test_a_refusal_in_the_reply_fails_and_its_text_is_never_printed(self):
        with tempfile.TemporaryDirectory() as directory:
            heard = os.path.join(directory, "heard.txt")
            with open(heard, "w", encoding="utf-8") as handle:
                handle.write("Sorry, I can't see anything right now.")
            output = io.StringIO()
            with contextlib.redirect_stdout(output), \
                    unittest.mock.patch("sys.stdin", io.StringIO(turn(capture(), local()))):
                code = camera_t5.main(["open", "--heard", heard])
        self.assertEqual(code, 1)
        self.assertIn("refusal_markers=1\tFAIL", output.getvalue())
        self.assertNotIn("see", output.getvalue())
        self.assertEqual(failed("open", turn(capture(), local()), heard="A blue mug on a desk."), [])
        self.assertEqual(failed("open", turn(capture(), local()), heard="  "), ["answer_chars"])

    def test_a_delegated_answer_is_scanned_like_a_heard_one(self):
        answer = {"event": "delegation.resolved", "outcome": "completed", "answer": {"text": "I cannot see it."}}
        self.assertEqual(failed("open", turn(capture(), local(), answer)), ["refusal_markers"])

    def test_any_frame_in_the_trace_fails(self):
        leak = {"event": "delegation.tool", "name": "control", "response": "data:image/jpeg;base64,/9j/4AAQ"}
        self.assertEqual(failed("open", turn(capture(), local(), leak)), ["frame_in_trace"])
        self.assertEqual(results("open", turn(capture(), local(), leak))["frame_in_trace"][0], 2)


class Shuttered(unittest.TestCase):
    def test_a_shuttered_refusal_without_a_capture_passes(self):
        self.assertEqual(failed("shuttered", turn(local(code="SHUTTERED"), image=None)), [])
        self.assertEqual(failed("shuttered", turn(local(code="SHUTTERED"), image=None, started=False)), [])

    def test_a_capture_or_image_while_shuttered_fails(self):
        self.assertEqual(failed("shuttered", turn(capture(), local())),
                         ["captures", "local_refused", "model_images"])


class Other(unittest.TestCase):
    def test_another_endpoint_goes_to_portos_and_never_the_camera(self):
        self.assertEqual(failed("other", turn(image=None)), [])
        self.assertEqual(failed("other", turn(image=None, started=False)), [])
        self.assertEqual(results("other", turn(image=None, outcome="error"))["portos_outcome"][0], "error")

    def test_a_local_capture_for_another_endpoint_fails(self):
        self.assertEqual(failed("other", turn(capture(), local(), image=None)), ["captures", "local_served"])


class Bench(unittest.TestCase):
    def raw(self, settled, ae="converged"):
        rows = []
        for number in range(10):
            rows += [capture(ae=ae if number < settled else "searching"), local()]
        return turn(*rows, image=None)

    def test_nine_settled_of_ten_inside_three_seconds_passes(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(failed("bench", self.raw(9)), [])
        self.assertEqual(len([line for line in output.getvalue().splitlines() if line.startswith("# ")]), 11)

    def test_flash_required_counts_as_settled(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(failed("bench", self.raw(9, ae="flash_required")), [])

    def test_eight_settled_or_too_few_snapshots_fails(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(failed("bench", self.raw(8)), ["ae_settled"])
            self.assertEqual(failed("bench", self.raw(9), count=11), ["snapshots"])


class Ready(unittest.TestCase):
    def test_a_phase_waits_for_its_reply_and_rows(self):
        rows = camera_t5.rows_from(turn(capture(), local()))
        self.assertTrue(camera_t5.ready("open", rows, 10))
        self.assertFalse(camera_t5.ready("open", rows[:-1], 10))
        self.assertFalse(camera_t5.ready("open", camera_t5.rows_from(turn()), 10))
        self.assertTrue(camera_t5.ready("other", camera_t5.rows_from(turn()), 10))
        self.assertFalse(camera_t5.ready("bench", rows, 10))
        self.assertTrue(camera_t5.ready("bench", rows, 1))


if __name__ == "__main__":
    unittest.main()
