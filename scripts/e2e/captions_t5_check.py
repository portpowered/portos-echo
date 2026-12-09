#!/usr/bin/env python3
"""T5 captions check (design 2026-12-02-agent-captions, section 7.2).

Reads the `caption.reply` rows of one device session from a copy of the bridge
trace and prints one PASS or FAIL line per item. It prints counts, booleans
and language tags only, never text, and exits 1 when any item fails.

    python3 scripts/e2e/captions_t5_check.py --trace <copy> --from-line <n> --phase c1|c2

`--from-line` is the trace's line count before the first prompt (`wc -l`):
only the rows after it are read.
"""

import argparse
import json
import sys

ENVELOPE = {"event", "elapsed_ms", "provider_auth_mode", "run_id"}
FIELDS = {
    "lines",
    "pieces",
    "dropped",
    "skipped",
    "joined",
    "annotated",
    "lang",
    "lead_ms",
    "shown_ms",
    "cps",
    "behind_ms",
    "ahead_ms",
    "taken",
    "cleared",
}
COUNTS = ("lines", "pieces", "dropped", "skipped", "joined", "annotated")
# Each timing field and its keys, all counts of milliseconds or characters a second.
SPREADS = {
    "lead_ms": {"p50", "max"},
    "shown_ms": {"min", "p50", "max"},
    "cps": {"p50", "max"},
    "behind_ms": {"p50", "max"},
    "ahead_ms": {"p50", "max"},
}
LANGS = {"und", "ja", "zh-hans", "zh-hant", "ko"}
# Only these clear the strip: a barge-in cut and the reply's end keep the last event up.
REASONS = {"mute", "end", "hidden"}
PROMPTS = {"c1": ("P1", "P2"), "c2": ("P1", "P2", "P3", "P4", "P5")}
MIN_LINES = {"P1": 2, "P2": 1, "P3": 1, "P4": 1, "P5": 1}
LANG = {"P1": ["und"], "P2": ["und"], "P3": ["ja"], "P4": ["zh-hans"], "P5": ["ko"]}
CUT_ROWS = {"barge.cut"}
RUN_START = "run.started"
LEAD_P50_MAX_MS = 2000
LEAD_MAX_MS = 5000
# The reading speeds the strip holds each event for (Netflix Timed Text Style Guide),
# plus one for rounding; the median, as a cut ends an event early.
READING_CPS = {"und": 17, "ja": 8, "zh-hans": 9, "zh-hant": 9, "ko": 12}


def is_count(value):
    return type(value) is int and value >= 0


def structured(row):
    """Only the documented keys, each a number, a boolean or a language tag."""
    if not FIELDS <= set(row) <= FIELDS | ENVELOPE:
        return False
    spreads = all(
        isinstance(row[name], dict) and set(row[name]) == keys and all(is_count(value) for value in row[name].values())
        for name, keys in SPREADS.items()
    )
    return (
        all(is_count(row[key]) for key in COUNTS)
        and type(row["taken"]) is bool
        and isinstance(row["lang"], list)
        and all(tag in LANGS for tag in row["lang"])
        and isinstance(row["cleared"], list)
        and all(reason in REASONS for reason in row["cleared"])
        and spreads
        and is_count(row["elapsed_ms"])
    )


def read(path, start):
    """The rows after line `start`, as (event, row); unreadable lines count."""
    rows, unreadable = [], 0
    with open(path, encoding="utf-8") as trace:
        for number, line in enumerate(trace, 1):
            if number <= start:
                continue
            try:
                row = json.loads(line)
            except ValueError:
                unreadable += 1
                continue
            if isinstance(row, dict) and isinstance(row.get("event"), str):
                rows.append((row["event"], row))
            else:
                unreadable += 1
    return rows, unreadable


def check(rows, phase):
    """Each item as (passed, name, detail); a detail holds numbers and tags only."""
    runs, cuts = runs_and_cuts(rows)
    replies = [(index, row) for index, (event, row) in enumerate(rows) if event == "caption.reply"]
    # A reply after a cut in the same run answers the barge-in speech ("Stop."): the voice
    # loop plays it as the next reply, so it has a row, but it answers no prompt.
    answered = [(index, row) for index, row in replies if not runs[index] in cuts or index < cuts[runs[index]]]
    prompts = PROMPTS[phase]
    shaped = [structured(row) for _, row in replies]
    items = [(all(shaped), "no text", f"rows={len(replies)} structured={sum(shaped)}")]
    items.append(
        (
            len(answered) == len(prompts),
            "one caption.reply per prompt",
            f"rows={len(answered)} prompts={len(prompts)} after_cut={len(replies) - len(answered)}",
        )
    )
    if not all(shaped) or len(answered) != len(prompts):
        return items
    named = dict(zip(prompts, answered))

    def each(name, passed, value):
        details = " ".join(f"{prompt}={value(row)}" for prompt, (_, row) in named.items())
        items.append((all(passed(prompt, row) for prompt, (_, row) in named.items()), name, details))

    each("taken", lambda _, row: row["taken"], lambda row: str(row["taken"]).lower())
    each("lines", lambda prompt, row: row["lines"] >= MIN_LINES[prompt], lambda row: row["lines"])
    each("dropped", lambda _, row: row["dropped"] == 0, lambda row: row["dropped"])
    each("skipped", lambda _, row: row["skipped"] == 0, lambda row: f"{row['skipped']}/joined={row['joined']}")
    each(
        "lead_ms",
        lambda _, row: row["lead_ms"]["p50"] <= LEAD_P50_MAX_MS and row["lead_ms"]["max"] <= LEAD_MAX_MS,
        lambda row: f"{row['lead_ms']['p50']}/{row['lead_ms']['max']}",
    )
    each(
        "reading speed",
        lambda prompt, row: row["cps"]["p50"] <= READING_CPS[LANG[prompt][0]] + 1,
        lambda row: f"{row['cps']['p50']}cps/{row['shown_ms']['min']}ms",
    )
    each("lang", lambda prompt, row: row["lang"] == LANG[prompt], lambda row: ",".join(row["lang"]) or "none")
    each(
        "annotated",
        lambda prompt, row: row["annotated"] == (0 if prompt in ("P1", "P2") else row["lines"]),
        lambda row: row["annotated"],
    )
    items.append(cut(runs, cuts, named))
    return items


def runs_and_cuts(rows):
    """Each row's run number (a run begins at `run.started`) and each run's first cut row."""
    run, runs, cuts = 0, [], {}
    for index, (event, _) in enumerate(rows):
        run += event == RUN_START
        runs.append(run)
        if event in CUT_ROWS:
            cuts.setdefault(run, index)
    return runs, cuts


def cut(runs, cuts, named):
    """P2's run had a barge-in cut, and the cut kept what its strip showed.

    The bridge writes `barge.cut` just after the cut reply's row, so the cut is looked
    for anywhere in P2's run, not between P1's row and P2's.
    """
    second, row = named["P2"]
    barged = runs[second] in cuts
    kept = row["cleared"] == []
    return (barged and kept, "P2 cut", f"barge_cut={str(barged).lower()} kept={str(kept).lower()}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--trace", required=True)
    parser.add_argument("--from-line", type=int, required=True)
    parser.add_argument("--phase", choices=sorted(PROMPTS), required=True)
    args = parser.parse_args(argv)
    rows, unreadable = read(args.trace, args.from_line)
    items = [(unreadable == 0, "trace readable", f"unreadable={unreadable}")]
    items += check(rows, args.phase)
    for passed, name, detail in items:
        print(f"{'PASS' if passed else 'FAIL'} {name}: {detail}")
    return 0 if all(passed for passed, _, _ in items) else 1


if __name__ == "__main__":
    sys.exit(main())
