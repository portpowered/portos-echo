"""Project one remote microphone start/end trace into the normal Admission model."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import sys


LIFECYCLE = {
    "wyoming.run_started": ("wyoming-open", ""),
    "run.started": ("bridge-open", ""),
    "endpoint.session_started": ("session-open", "requested"),
    "wyoming.run_ended": ("wyoming-end", ""),
    "bridge.run_completed": ("bridge-end", ""),
}
TICK_MS = 500
CAPTURE_WINDOW_TICKS = 4
MIC_WINDOW_TICKS = 5
END_WINDOW_TICKS = 2
# ReplyStart can succeed for mic only once the capture window has elapsed.
AUDIT_WINDOWS = {
    "start-session": (CAPTURE_WINDOW_TICKS * TICK_MS, MIC_WINDOW_TICKS * TICK_MS),
    "end-session": (0, END_WINDOW_TICKS * TICK_MS),
}
RUN_ID = re.compile(r"[a-zA-Z0-9_-]{1,64}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON field")
        result[key] = value
    return result


def reject_constant(_):
    raise ValueError("non-JSON number")


def rows(trace):
    with trace.open(encoding="utf-8") as source:
        elapsed = 0
        for number, line in enumerate(source, 1):
            try:
                row = json.loads(line, object_pairs_hook=unique_object, parse_constant=reject_constant)
            except ValueError as error:
                raise ValueError(f"row {number}: malformed JSON ({error.msg if isinstance(error, json.JSONDecodeError) else error})") from error
            if not isinstance(row, dict) or not isinstance(row.get("event"), str) or not row["event"]:
                raise ValueError(f"row {number}: missing event")
            current = row.get("elapsed_ms")
            if type(current) is not int or current < elapsed:
                raise ValueError(f"row {number}: invalid or backwards elapsed_ms")
            elapsed = current
            yield number, row


def audit(number, row):
    name = row.get("name")
    if not isinstance(name, str) or not name:
        raise ValueError(f"row {number}: endpoint.command missing name")
    if name not in AUDIT_WINDOWS:
        return None
    if row.get("run_id") is not None:
        raise ValueError(f"row {number}: unexpected run_id on endpoint.command")
    duration = row.get("duration_ms")
    earliest, latest = AUDIT_WINDOWS[name]
    if type(duration) is not int or not earliest <= duration <= latest:
        raise ValueError(f"row {number}: {name} duration_ms must be an integer in {earliest}..{latest}")
    if row.get("code") != "OK":
        raise ValueError(f"row {number}: {name} missing successful command outcome")
    return name, "OK"


def observe(trace):
    found = Counter()
    observations = []
    run = None
    for number, row in rows(trace):
        event = row["event"]
        if event in LIFECYCLE:
            ident = row.get("run_id")
            if not isinstance(ident, str) or not RUN_ID.fullmatch(ident):
                raise ValueError(f"row {number}: {event} missing a valid run_id")
            if run is not None and ident != run:
                raise ValueError(f"row {number}: ambiguous run attribution for {event}")
            run = ident
            kind, value = LIFECYCLE[event]
            if value and row.get("reason") != value:
                raise ValueError(f"row {number}: {event} missing reason {value}")
            observation = kind, value
        elif event == "endpoint.command":
            observation = audit(number, row)
            if observation is None:
                continue
            event = observation[0]
        else:
            continue
        if found[event]:
            raise ValueError(f"row {number}: ambiguous duplicate {event}")
        found[event] += 1
        observations.append(observation)
    for event in (*LIFECYCLE, *AUDIT_WINDOWS):
        if not found[event]:
            owner = f" for run {run}" if run is not None and event in LIFECYCLE else ""
            raise ValueError(f"missing {event}{owner}")
    return observations


REPLAY = r"""
VARIABLE matched
replayVars == <<vars, matched>>

Signal ==
    CASE runs'[1] = "wire-open" /\ runs[1] # "wire-open" -> <<"wyoming-open", 1, "">>
      [] runs'[1] = "bridge-open" /\ runs[1] # "bridge-open" -> <<"bridge-open", 1, "">>
      [] runs'[1] = "active" /\ runs[1] # "active" -> <<"session-open", 1, "requested">>
      [] runs'[1] = "wire-ended" /\ runs[1] # "wire-ended" -> <<"wyoming-end", 1, "">>
      [] runs'[1] = "ended" /\ runs[1] # "ended" -> <<"bridge-end", 1, "">>
      [] starts'[1].count # starts[1].count -> <<"start-session", 1, starts'[1].result>>
      [] ends'[1].count # ends[1].count -> <<"end-session", 1, ends'[1].result>>
      [] OTHER -> <<>>

ReplayInit == Init /\ matched = 0
ReplayNext ==
    /\ Next
    /\ starts'[1].kind = "mic"
    /\ ~NaturalClose(1)
    /\ (ends'[1].result # "pending" \/ starts[1].result = "OK")
    /\ LET event == Signal
       IN IF event = <<>> THEN UNCHANGED matched
          ELSE /\ matched < Len(Observed)
               /\ event = Observed[matched + 1]
               /\ matched' = matched + 1
ReplayPending == matched < Len(Observed)
============================================================================
"""

CONFIG = f"""INIT ReplayInit
NEXT ReplayNext
CHECK_DEADLOCK FALSE
CONSTANTS
    BiasedDeadline = FALSE
    StartJobs = {{1}}
    EndJobs = {{1}}
    TextWindow = 16
    MicWindow = {MIC_WINDOW_TICKS}
    CaptureWindow = {CAPTURE_WINDOW_TICKS}
    ScreenWindow = 24
    EndWindow = {END_WINDOW_TICKS}
INVARIANT ReplayPending
"""


def write_replay(destination, observations):
    values = ",\n    ".join(f'<<"{kind}", 1, "{value}">>' for kind, value in observations)
    module = (
        "---- MODULE AdmissionReplay ----\nEXTENDS Admission\n\n"
        f"Observed == <<\n    {values}\n>>\n"
        + REPLAY
    )
    destination.mkdir()
    written = []
    try:
        for filename, contents in (("AdmissionReplay.tla", module), ("AdmissionReplay.cfg", CONFIG)):
            path = destination / filename
            with path.open("x", encoding="utf-8", newline="\n") as output:
                written.append(path)
                output.write(contents)
    except OSError:
        for path in written:
            path.unlink()
        destination.rmdir()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("output_dir", type=Path)
    args = parser.parse_args()
    try:
        write_replay(args.output_dir, observe(args.trace))
    except (OSError, ValueError) as error:
        parser.exit(2, f"admission: {error}\n")


if __name__ == "__main__":
    main()
