"""PASS/FAIL checker for the A2UI device recipe (design 2026-12-02-a2ui-screen.md, section 6.4).

Reads the bridge's JSONL trace on stdin and checks the rows after a mark
(`--since LINES`, the trace's line count when `a2ui-t5.sh mark` ran; trace rows
carry no sequence number, so rows are numbered by line order) against one
prompt's expected events. It prints one line per item, `PASS <item>` or
`FAIL <item> (<counts>)`, and exits 1 when any item fails. It reads only event
names, ops, reasons, component counts and line numbers; it never prints a
trace value.

`pss` and `egress` read the recipe's device measurements: a WebView's total
PSS, and the distinct remote endpoints per uid that the /proc/net sampler saw,
printed as counts.
"""

import argparse
import ipaddress
import json
import re
import socket
import sys

PROMPTS = ("gallery", "next", "close", "map", "video", "wake-video", "video-end", "idle")
# Where a row sits in the trace (1-based); trace rows have no seq of their own.
LINE = "_line"
VIDEO_PLAYING_MS = 15_000
OTA_PACKAGES = ("com.amazon.device.software.ota", "com.amazon.device.software.ota.override")
# Fire OS update hosts; A2UI_T5_UPDATE_HOSTS in a2ui-t5.sh replaces the list.
UPDATE_HOSTS = ("softwareupdates.amazon.com", "amzdigitaldownloads.edgesuite.net", "amzdigital-a.akamaihd.net")
CLOCK_SKEW_S = 2.0


def rows_after(lines, since):
    rows = []
    for number, line in enumerate(lines, 1):
        line = line.strip()
        if not line:
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(row, dict):
            row[LINE] = number
            rows.append(row)
    return [row for row in rows if row[LINE] > since], rows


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
    sent = named(rows, "a2ui.sent", kind="callRendererFunction")
    item(results, "1 callRendererFunction sent", len(sent) == 1, f"sent={len(sent)}")
    item(results, "echo.gallery routed in the bridge", named(rows, "a2ui.action", name="echo.gallery", routed="bridge"))
    item(results, "surface updated", named(rows, "a2ui.surface", op="updated"))
    delegations = named(rows, "delegation.created")
    item(results, "1 delegation.created", len(delegations) == 1, f"delegations={len(delegations)}")
    renders = named(rows, "a2ui.tool", name="screen_render")
    item(results, "0 screen_render calls", not renders, f"calls={len(renders)}")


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
    return found[0][LINE] if found else None


def wake_video(rows, results):
    # reply.played marks the end of the turn, not the reply's audio: the bridge
    # writes it after playback finished and the turn settled. The page resumes
    # held media when the screen leaves speaking, so its media_resumed report
    # may land before or after reply.played. Only the Wyoming journey writes
    # reply.started; the device's voice path has no row for the reply's start,
    # so there the resume is checked against the pause and the turn's reply.
    paused = named(rows, "a2ui.page", report="media_paused", reason="listening")
    started = named(rows, "reply.started")
    played = named(rows, "reply.played")
    resumed = named(rows, "a2ui.page", report="media_resumed")
    reply = started or played
    item(results, "media paused at listening, before the reply",
         paused and reply and first(paused) < first(reply),
         f"paused={len(paused)} started={len(started)} played={len(played)}")
    item(results, "turn completed (reply.played)", played, f"played={len(played)}")
    item(results, "media resumed after the pause",
         resumed and paused and resumed[-1][LINE] > first(paused),
         f"paused={len(paused)} resumed={len(resumed)}")
    item(results, "reply start: " + ("traced" if started else "not traced"), True)
    if started:
        item(results, "media resumed after the reply started",
             resumed and resumed[-1][LINE] > first(started),
             f"started={len(started)} resumed={len(resumed)}")


def video_end(rows, results):
    ended = named(rows, "a2ui.page", report="media_ended")
    item(results, "media_ended traced", ended, f"ended={len(ended)}")
    deleted = named(rows, "a2ui.surface", op="deleted", reason="ended")
    item(results, "surface deleted after the video ended", deleted, f"deleted={len(deleted)}")
    item(results, "deleted after media_ended",
         ended and deleted and first(deleted) > first(ended), f"ended={len(ended)} deleted={len(deleted)}")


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
    elif prompt == "video-end":
        video_end(rows, results)
    else:
        idle(rows, results)
    return results


def pss_kb(text):
    """The total PSS in KB from `dumpsys meminfo <pid>`, or None."""
    for pattern in (r"TOTAL PSS:\s*(\d+)", r"^\s*TOTAL\s+(\d+)"):
        found = re.search(pattern, text, re.MULTILINE)
        if found:
            return int(found.group(1))
    return None


def packages_by_uid(lines):
    """`pm list packages -U` as {uid: [package, ...]}."""
    owners = {}
    for line in lines:
        found = re.match(r"package:(\S+) uid:(\d+)", line.strip())
        if found:
            owners.setdefault(int(found.group(2)), []).append(found.group(1))
    return owners


# One sampler line: the /proc/net table, the socket's uid and its remote
# address:port as the kernel prints it.
SOCKET = re.compile(r"^(tcp6?|udp6?) (\d+) ([0-9A-Fa-f]{8}|[0-9A-Fa-f]{32}):([0-9A-Fa-f]{4})$")


def remote_address(text):
    """A /proc/net address: hex 32-bit words, each in the device's (little-endian) order."""
    raw = bytes.fromhex(text)
    address = ipaddress.ip_address(b"".join(raw[at:at + 4][::-1] for at in range(0, len(raw), 4)))
    return address.ipv4_mapped or address if address.version == 6 else address


def normal(text):
    """An address as the checker compares it, or None."""
    try:
        address = ipaddress.ip_address(text.split("%")[0])
    except ValueError:
        return None
    return str(address.ipv4_mapped or address if address.version == 6 else address)


def connections(lines):
    """Sorted distinct (uid, address, port) the sampler saw, loopback and unset remotes left out."""
    seen = set()
    for line in lines:
        found = SOCKET.match(line.strip())
        if not found:
            continue
        address = remote_address(found.group(3))
        if address.is_loopback or address.is_unspecified:
            continue
        seen.add((int(found.group(2)), str(address), int(found.group(4), 16)))
    return sorted(seen)


def resolve(hosts):
    """Every address the update hosts resolve to from this PC."""
    addresses = set()
    for host in hosts:
        try:
            for info in socket.getaddrinfo(host, 443, proto=socket.IPPROTO_TCP):
                addresses.add(info[4][0].lower())
        except OSError:
            continue
    return addresses


def egress(log, packages, update_addresses, skew):
    """Counts per uid and the PASS/FAIL items of the egress check."""
    owners = packages_by_uid(packages)
    seen = connections(log)
    report = []
    for uid in sorted({uid for uid, _, _ in seen}):
        names = owners.get(uid, ["?"])
        label = names[0] + (f" +{len(names) - 1}" if len(names) > 1 else "")
        count = sum(1 for each, _, _ in seen if each == uid)
        hosts = len({destination for each, destination, _ in seen if each == uid})
        report.append(f"uid {uid} ({label}): {hosts} destinations, {count} connections")
    results = []
    ota = {uid for uid, names in owners.items() if any(name in OTA_PACKAGES for name in names)}
    made = sum(1 for uid, _, _ in seen if uid in ota)
    item(results, "OTA packages made 0 connections", ota and made == 0, f"uids={len(ota)} connections={made}")
    update_addresses = {normal(address) for address in update_addresses} - {None}
    updates = len({destination for _, destination, _ in seen if destination in update_addresses})
    item(results, "no destination is a Fire OS update host", update_addresses and updates == 0,
         f"addresses={len(update_addresses)} matches={updates}")
    item(results, "device clock within 2 s of the PC", abs(skew) <= CLOCK_SKEW_S, f"skew={skew:+.1f}s")
    return report, results


def device_main(argv):
    parser = argparse.ArgumentParser(description="device measurements of the A2UI recipe")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("pss", help="total PSS in KB of `dumpsys meminfo` on stdin")
    check = commands.add_parser("egress", help="the egress check over the sampler's log")
    check.add_argument("log")
    check.add_argument("packages")
    check.add_argument("--device-time", type=float, required=True)
    check.add_argument("--pc-time", type=float, required=True)
    check.add_argument("--update-host", action="append", default=[])
    check.add_argument("--update-address", action="append", default=[])
    args = parser.parse_args(argv)
    if args.command == "pss":
        total = pss_kb(sys.stdin.read())
        print("none" if total is None else total)
        return 0 if total is not None else 1
    with open(args.log, encoding="utf-8", errors="replace") as log, \
            open(args.packages, encoding="utf-8", errors="replace") as packages:
        addresses = {address.lower() for address in args.update_address}
        addresses |= resolve(args.update_host or UPDATE_HOSTS)
        report, results = egress(log.readlines(), packages.readlines(), addresses,
                                 args.device_time - args.pc_time)
    for line in report:
        print(line)
    return emit(results)


def emit(results):
    for label, ok, counts in results:
        print(("PASS " if ok else "FAIL ") + label + ("" if ok or not counts else f" ({counts})"))
    return 0 if all(ok for _, ok, _ in results) else 1


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] in ("pss", "egress"):
        return device_main(argv)
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("prompt", choices=PROMPTS)
    parser.add_argument("--since", type=int, default=0, help="the trace line count recorded by `a2ui-t5.sh mark`")
    args = parser.parse_args(argv)
    return emit(check(args.prompt, sys.stdin, args.since))


if __name__ == "__main__":
    sys.exit(main())
