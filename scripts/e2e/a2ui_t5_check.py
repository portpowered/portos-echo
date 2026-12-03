"""PASS/FAIL checker for the A2UI device recipe (design 2026-12-02-a2ui-screen.md, section 6.4).

Reads the bridge's JSONL trace on stdin and checks the rows after a mark
(`--since SEQ`) against one prompt's expected events. It prints one line per
item, `PASS <item>` or `FAIL <item> (<counts>)`, and exits 1 when any item
fails. It reads only event names, ops, reasons, component counts and
sequence numbers; it never prints a trace value.
"""

import argparse
import json
import sys

PROMPTS = ("gallery", "next", "close", "map", "video", "wake-video", "idle")
VIDEO_PLAYING_MS = 15_000


def rows_after(lines, since):
    rows = []
    for line in lines:
        line = line.strip()
        if not line:
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(row, dict) and isinstance(row.get("seq"), int):
            rows.append(row)
    return [row for row in rows if row["seq"] > since], rows


def named(rows, event, **fields):
    return [row for row in rows if row.get("event") == event and all(row.get(k) == v for k, v in fields.items())]


def components(row):
    value = row.get("components")
    return value if isinstance(value, dict) else {}


def created_with(rows, name):
    return [row for row in named(rows, "a2ui.surface", op="created") if components(row).get(name) == 1]


def item(results, label, ok, counts=""):
    results.append((label, bool(ok), counts))


def map_offered(everything):
    catalog = named(everything, "a2ui.catalog")
    return bool(catalog) and catalog[-1].get("map") is True


def gallery(rows, results):
    item(results, "1 delegation.created", len(named(rows, "delegation.created")) == 1,
         f"delegations={len(named(rows, 'delegation.created'))}")
    renders = named(rows, "a2ui.tool", name="screen_render")
    item(results, "screen_render called, last call valid", renders and renders[-1].get("ok") is True,
         f"calls={len(renders)}")
    surfaces = created_with(rows, "Gallery")
    images = [row.get("images") for row in surfaces]
    item(results, "1 Gallery surface of 3 to 12 images",
         len(surfaces) == 1 and isinstance(images[0], int) and 3 <= images[0] <= 12,
         f"surfaces={len(surfaces)} images={images[0] if surfaces else 0}")
    ids = {row.get("surface_id") for row in surfaces}
    rendered = [row for row in named(rows, "a2ui.page", report="rendered") if row.get("surface_id") in ids]
    item(results, "page rendered the gallery", rendered, f"rendered={len(rendered)}")


def next_picture(rows, results):
    item(results, "screen_control next", named(rows, "screen_control", action="next"))
    item(results, "surface updated", named(rows, "a2ui.surface", op="updated"))
    item(results, "0 delegation.created", not named(rows, "delegation.created"),
         f"delegations={len(named(rows, 'delegation.created'))}")


def close(rows, results):
    item(results, "screen_control close", named(rows, "screen_control", action="close"))
    item(results, "surface deleted by voice", named(rows, "a2ui.surface", op="deleted", reason="voice"))


def route_map(rows, results, offered):
    item(results, "maps key: " + ("present" if offered else "absent"), True)
    maps = created_with(rows, "Map")
    if offered:
        routes = named(rows, "maps.route", status="ok")
        item(results, "1 maps.route ok", len(routes) == 1, f"routes={len(routes)}")
        item(results, "1 Map surface", len(maps) == 1, f"maps={len(maps)}")
        return
    calls = named(rows, "a2ui.tool", name="maps_route")
    item(results, "0 maps_route calls", not calls, f"calls={len(calls)}")
    item(results, "no Map surface", not maps, f"maps={len(maps)}")
    item(results, "spoken answer", named(rows, "reply.played"))


def video(rows, results):
    surfaces = created_with(rows, "WebVideo")
    item(results, "1 WebVideo surface", len(surfaces) == 1, f"surfaces={len(surfaces)}")
    if not surfaces:
        item(results, "media_playing within 15 s", False, "surfaces=0")
        return
    start = surfaces[0].get("elapsed_ms", 0)
    playing = [row for row in named(rows, "a2ui.page", report="media_playing")
               if 0 <= row.get("elapsed_ms", 0) - start <= VIDEO_PLAYING_MS]
    item(results, "media_playing within 15 s", playing, f"playing={len(playing)}")


def first(found):
    return found[0]["seq"] if found else None


def wake_video(rows, results):
    paused = named(rows, "a2ui.page", report="media_paused", reason="listening")
    started = named(rows, "reply.started")
    played = named(rows, "reply.played")
    resumed = named(rows, "a2ui.page", report="media_resumed")
    item(results, "media paused at listening, before the reply starts",
         paused and started and first(paused) < first(started),
         f"paused={len(paused)} started={len(started)}")
    item(results, "turn completed (reply.played)", played, f"played={len(played)}")
    item(results, "media resumed after the reply",
         resumed and played and resumed[-1]["seq"] > first(played), f"resumed={len(resumed)}")


def idle(rows, results):
    item(results, "surface deleted by idle", named(rows, "a2ui.surface", op="deleted", reason="idle"))


def check(prompt, lines, since):
    rows, everything = rows_after(lines, since)
    results = []
    if prompt == "gallery":
        gallery(rows, results)
    elif prompt == "next":
        next_picture(rows, results)
    elif prompt == "close":
        close(rows, results)
    elif prompt == "map":
        route_map(rows, results, map_offered(everything))
    elif prompt == "video":
        video(rows, results)
    elif prompt == "wake-video":
        wake_video(rows, results)
    else:
        idle(rows, results)
    return results


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("prompt", choices=PROMPTS)
    parser.add_argument("--since", type=int, default=-1, help="the trace seq recorded by `a2ui-t5.sh mark`")
    args = parser.parse_args(argv)
    results = check(args.prompt, sys.stdin, args.since)
    for label, ok, counts in results:
        print(("PASS " if ok else "FAIL ") + label + ("" if ok or not counts else f" ({counts})"))
    return 0 if all(ok for _, ok, _ in results) else 1


if __name__ == "__main__":
    sys.exit(main())
