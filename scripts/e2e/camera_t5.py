#!/usr/bin/env python3
"""T5 camera checks over bridge trace rows; prints numbers and booleans only.

Reads the trace rows written after a mark (JSON lines on stdin) and checks one
phase of the camera T5 run (docs/design/2026-12-02-echo-camera-via-portos.md
section 6). No frame is read: the trace holds sizes and capture metadata, and
the app measured the image on the device. Reply and answer text is scanned for
refusal markers but never printed.
"""

import argparse
import json
import re
import sys

PHASES = ("open", "shuttered", "other", "bench")
CAPTURE = "endpoint.snapshot_capture"
LOCAL = "endpoint.snapshot_local"
IMAGE = "item/tool/image"
# Expected values for one still of the full view (2560x1920 scaled to 1440x1080).
SOURCE = (2560, 1920)
OUTPUT = (1440, 1080)
JPEG_BYTES = (40_000, 1_500_000)
EXPOSURE_NS = (100_000, 200_000_000)
ISO = (50, 6400)
FRAMES = (1, 15)
LUMA_MEAN = (30, 225)
LUMA_SD_MIN = 10
DEADLINE_MS = 3000
# flash_required is Camera2's converged state for a dark scene on a camera with no
# flash: exposure is final, and the luma checks judge whether the frame is usable.
SETTLED = ("converged", "locked", "flash_required")
BENCH_SETTLED = 0.9
REFUSAL = re.compile(
    r"can(?:'|’)?t see|cannot see|unable to (?:see|view|access)|"
    r"(?:don(?:'|’)?t|do not) have (?:access|a camera|the ability)|"
    r"no (?:image|picture|photo)|(?:shutter|camera) (?:is )?(?:closed|off)",
    re.IGNORECASE,
)


def rows_from(text):
    rows = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if isinstance(row, dict):
            rows.append(row)
    return rows


def events(rows, name):
    return [(index, row) for index, row in enumerate(rows) if row.get("event") == name]


def within(value, bounds):
    return isinstance(value, int) and bounds[0] <= value <= bounds[1]


def control_calls(rows):
    calls = [row for row in rows if row.get("event") == "item/tool/call" and row.get("name") == "control"]
    calls += [
        row
        for row in rows
        if row.get("event") == "delegation.tool" and row.get("kind") == "mcp" and row.get("name") == "control"
    ]
    return calls


def model_images(rows, jpeg_bytes):
    """Index of the first row that hands the model this JPEG as an InputImage."""
    for index, row in enumerate(rows):
        if row.get("event") == IMAGE and row.get("success") is True:
            items = row.get("images") or []
        elif row.get("event") == "delegation.tool" and row.get("name") == "control":
            response = row.get("response") or {}
            items = response.get("contentItems") or [] if isinstance(response, dict) else []
        else:
            continue
        for item in items:
            if (
                isinstance(item, dict)
                and item.get("type") == "inputImage"
                and item.get("media_type") == "image/jpeg"
                and item.get("bytes") == jpeg_bytes
            ):
                return index
    return None


def answers(rows):
    return [
        row.get("answer", {}).get("text", "")
        for _, row in events(rows, "delegation.resolved")
        if isinstance(row.get("answer"), dict)
    ]


def reply_after(rows, index):
    """Whether a reply started after row `index`, and whether one played out.

    The voice path writes only `reply.played` when a reply ends; the journey
    path also writes `reply.started`. Either row after `index` means the reply
    started after it.
    """
    played = [row for position, row in events(rows, "reply.played") if position > index]
    started = bool(played) or any(position > index for position, _ in events(rows, "reply.started"))
    return started, any(row.get("outcome") == "played" for row in played)


def no_frame(raw):
    return raw.count("base64,") + raw.count("/9j/")


def capture_checks(capture, local):
    report = capture.get("capture") or {}
    image = report.get("image") or {}
    jpeg = capture.get("jpeg_bytes")
    return [
        ("output", f"{capture.get('width')}x{capture.get('height')}", (capture.get("width"), capture.get("height")) == OUTPUT),
        ("jpeg_bytes", jpeg, within(jpeg, JPEG_BYTES) and local.get("jpeg_bytes") == jpeg),
        ("ae", report.get("ae"), report.get("ae") in SETTLED),
        ("warmup", f"{report.get('warmup')}/{report.get('frames')}", within(report.get("frames"), FRAMES)),
        ("exposure_ns", report.get("exposure_ns"), within(report.get("exposure_ns"), EXPOSURE_NS)),
        ("iso", report.get("iso"), within(report.get("iso"), ISO)),
        ("source", f"{report.get('source_width')}x{report.get('source_height')}", (report.get("source_width"), report.get("source_height")) == SOURCE),
        ("decoded", f"{image.get('decoded_width')}x{image.get('decoded_height')}", (image.get("decoded_width"), image.get("decoded_height")) == OUTPUT),
        ("luma_mean", image.get("luma_mean"), within(image.get("luma_mean"), LUMA_MEAN)),
        ("luma_sd", image.get("luma_sd"), isinstance(image.get("luma_sd"), int) and image.get("luma_sd") >= LUMA_SD_MIN),
        ("duration_ms", local.get("duration_ms"), within(local.get("duration_ms"), (0, DEADLINE_MS))),
        ("encoded_ms", report.get("encoded_ms"), within(report.get("encoded_ms"), (0, DEADLINE_MS))),
    ]


def check_open(rows, heard):
    local = events(rows, LOCAL)
    capture = events(rows, CAPTURE)
    checks = [
        ("local_served", len(local), len(local) == 1 and local[0][1].get("code") == "OK"),
        ("captures", len(capture), len(capture) == 1),
    ]
    if len(local) != 1 or len(capture) != 1:
        return checks
    checks += capture_checks(capture[0][1], local[0][1])
    jpeg = capture[0][1].get("jpeg_bytes")
    image = model_images(rows, jpeg)
    checks.append(("model_input_image", image is not None, image is not None))
    started, played = reply_after(rows, -1 if image is None else image)
    checks.append(("reply_after_image", started, started and image is not None))
    checks.append(("reply_played", played, played))
    texts = answers(rows) + ([heard] if heard is not None else [])
    checks.append(("answer_chars", sum(len(text.strip()) for text in texts), all(text.strip() for text in texts)))
    checks.append(("refusal_markers", sum(len(REFUSAL.findall(text)) for text in texts), not any(REFUSAL.search(text) for text in texts)))
    checks.append(("answer_text_checked", len(texts), True))
    return checks


def check_shuttered(rows, heard):
    local = events(rows, LOCAL)
    codes = sorted({row.get("code") for _, row in local})
    images = events(rows, IMAGE)
    started, played = reply_after(rows, -1)
    texts = answers(rows) + ([heard] if heard is not None else [])
    return [
        ("local_refused", ",".join(str(code) for code in codes), bool(local) and codes == ["SHUTTERED"]),
        ("captures", len(events(rows, CAPTURE)), not events(rows, CAPTURE)),
        ("model_images", len(images), not images),
        ("reply_played", played, started and played),
        ("answer_chars", sum(len(text.strip()) for text in texts), all(text.strip() for text in texts)),
    ]


def check_other(rows, heard):
    forwarded = [
        row for _, row in events(rows, "mcp.tool.completed") if row.get("name") == "control"
    ]
    calls = control_calls(rows)
    started, played = reply_after(rows, -1)
    return [
        ("control_calls", len(calls), bool(calls)),
        ("portos_completed", len(forwarded), bool(forwarded)),
        ("portos_outcome", ",".join(sorted({str(row.get("outcome")) for row in forwarded})), True),
        ("local_served", len(events(rows, LOCAL)), not events(rows, LOCAL)),
        ("captures", len(events(rows, CAPTURE)), not events(rows, CAPTURE)),
        ("reply_played", played, started and played),
    ]


def check_bench(rows, count):
    captures = [row for _, row in events(rows, CAPTURE)]
    local = [row for _, row in events(rows, LOCAL) if row.get("code") == "OK"]
    taken = min(len(captures), len(local))
    settled = sum(1 for row in captures[:taken] if (row.get("capture") or {}).get("ae") in SETTLED)
    in_time = sum(1 for row in local[:taken] if within(row.get("duration_ms"), (0, DEADLINE_MS)))
    print("# n\tae\twarmup\tframes\texposure_ns\tiso\tsettled_ms\tencoded_ms\tduration_ms\tjpeg_bytes\tluma_mean\tluma_sd")
    for number, (capture, served) in enumerate(zip(captures, local), 1):
        report = capture.get("capture") or {}
        image = report.get("image") or {}
        fields = [number, report.get("ae"), report.get("warmup"), report.get("frames"), report.get("exposure_ns"),
                  report.get("iso"), report.get("settled_ms"), report.get("encoded_ms"), served.get("duration_ms"),
                  capture.get("jpeg_bytes"), image.get("luma_mean"), image.get("luma_sd")]
        print("# " + "\t".join(str(field) for field in fields))
    return [
        ("snapshots", taken, taken >= count),
        ("ae_settled", f"{settled}/{taken}", taken > 0 and settled >= BENCH_SETTLED * taken),
        ("within_3s", f"{in_time}/{taken}", taken > 0 and in_time == taken),
    ]


def ready(phase, rows, count):
    """Whether the run after the mark has finished the turn(s) this phase needs."""
    played = events(rows, "reply.played")
    if phase == "bench":
        return len([row for _, row in events(rows, LOCAL) if row.get("code") == "OK"]) >= count and bool(played)
    if phase == "other":
        return bool(played) and any(row.get("name") == "control" for _, row in events(rows, "mcp.tool.completed"))
    return bool(played) and bool(events(rows, LOCAL))


def run(phase, raw, heard=None, count=10):
    rows = rows_from(raw)
    if phase == "open":
        checks = check_open(rows, heard)
    elif phase == "shuttered":
        checks = check_shuttered(rows, heard)
    elif phase == "other":
        checks = check_other(rows, heard)
    else:
        checks = check_bench(rows, count)
    frames = no_frame(raw)
    checks.append(("frame_in_trace", frames, frames == 0))
    return checks


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=PHASES)
    parser.add_argument("--ready", action="store_true", help="exit 0 when the phase's turns have finished, else 3")
    parser.add_argument("--heard", help="file with the reply as the operator heard it; scanned, never printed")
    parser.add_argument("--count", type=int, default=10, help="bench: snapshots expected")
    args = parser.parse_args(argv)
    raw = sys.stdin.read()
    if args.ready:
        return 0 if ready(args.phase, rows_from(raw), args.count) else 3
    heard = None
    if args.heard:
        with open(args.heard, encoding="utf-8") as handle:
            heard = handle.read()
    checks = run(args.phase, raw, heard, args.count)
    for name, value, passed in checks:
        print(f"{name}={value}\t{'PASS' if passed else 'FAIL'}")
    passed = sum(1 for check in checks if check[2])
    verdict = "PASS" if passed == len(checks) else "FAIL"
    print(f"camera-t5 {args.phase}: {verdict} ({passed}/{len(checks)})")
    return 0 if verdict == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
