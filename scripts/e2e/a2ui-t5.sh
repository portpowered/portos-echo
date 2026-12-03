#!/bin/sh
# The A2UI device recipe (design 2026-12-02-a2ui-screen.md, section 6.4).
# The coordinator runs it on the bench with adb to the Echo. It never plays
# audio, never touches the Ring camera and prints counts and PASS/FAIL lines,
# never trace values.
set -eu

ADB=${ADB:-adb}
DEVICE_ROOT=${ECHO_DEVICE_ROOT:-/data/local/echo-bridge}
TRACE=$DEVICE_ROOT/private/bridge.trace
MARK=${A2UI_T5_MARK:-${TMPDIR:-/tmp}/a2ui-t5.mark}
here=$(dirname -- "$0")

usage() {
  cat <<'EOF'
usage: a2ui-t5.sh preflight [--bridge FILE]
       a2ui-t5.sh mark
       a2ui-t5.sh check gallery|next|close|map|video|wake-video|idle
       a2ui-t5.sh rollback
Environment: ADB (default adb), ECHO_DEVICE_ROOT, A2UI_T5_MARK.
EOF
}

device() {
  "$ADB" shell "$1" | tr -d '\r'
}

line() {
  if [ "$1" = 0 ]; then
    printf 'PASS %s\n' "$2"
  else
    printf 'FAIL %s\n' "$2"
    failed=1
  fi
}

check_result() {
  if "$@" >/dev/null 2>&1; then echo 0; else echo 1; fi
}

trace_rows() {
  device "cat '$TRACE'"
}

last_seq() {
  trace_rows | python3 -c '
import json, sys
seq = -1
for line in sys.stdin:
    try:
        seq = max(seq, int(json.loads(line).get("seq", -1)))
    except (ValueError, AttributeError):
        pass
print(seq)'
}

# Counts over the whole trace: open surfaces, unfinished runs, the catalog.
trace_state() {
  trace_rows | python3 -c '
import json, sys
open_surfaces, run, catalog = 0, None, None
for line in sys.stdin:
    try:
        row = json.loads(line)
    except ValueError:
        continue
    event = row.get("event")
    if event == "a2ui.surface" and row.get("op") == "created":
        open_surfaces += 1
    elif event == "a2ui.surface" and row.get("op") == "deleted":
        open_surfaces = max(0, open_surfaces - 1)
    elif event == "a2ui.catalog":
        catalog = row.get("map")
    if "run_id" in row:
        run = event
print(open_surfaces, "idle" if run in (None, "bridge.run_completed") else "busy",
      "none" if catalog is None else ("present" if catalog else "absent"))'
}

preflight() {
  bridge=
  if [ "${1:-}" = --bridge ]; then bridge=${2:?--bridge needs a file}; fi
  failed=0
  if [ -n "$bridge" ]; then
    want=$(sha256sum "$bridge" | cut -d' ' -f1)
    have=$(device "sha256sum '$DEVICE_ROOT/bin/echo-bridge'" | cut -d' ' -f1)
    line "$(check_result test "$want" = "$have")" "bridge build matches the given binary"
  else
    line 1 "bridge build matches the given binary (no --bridge)"
  fi
  installed=$(device "stat -c %Y '$DEVICE_ROOT/bin/echo-bridge'")
  app=$(device "pidof org.portos.echoscreen" | cut -d' ' -f1)
  started=0
  if [ -n "$app" ]; then started=$(device "stat -c %Y /proc/$app"); fi
  line "$(check_result test "$started" -gt "$installed")" "screen app restarted after the deploy"
  # shellcheck disable=SC2046 # three words: open surfaces, run state, maps key
  set -- $(trace_state)
  # a2ui.catalog is traced by the first call offered the screen tools (design 4.4).
  if [ "$3" = none ]; then
    line 0 "maps key: not traced until a call is offered the screen tools"
  else
    line 0 "maps key: $3"
  fi
  line "$(check_result test "$1" = 0)" "no surface open ($1 open)"
  line "$(check_result test "$2" = idle)" "bridge idle (no session)"
  hour=$(device "date +%H")
  line "$(check_result test "$hour" -ge 9)" "device local time 09:00 or later"
  previous=$(device "test -f '$DEVICE_ROOT/releases/previous/version' && echo ok || echo no")
  line "$(check_result test "$previous" = ok)" "previous release on the device for rollback"
  return "$failed"
}

case "${1:-}" in
  preflight)
    shift
    preflight "$@"
    ;;
  mark)
    last_seq >"$MARK"
    printf 'mark: seq %s\n' "$(cat "$MARK")"
    ;;
  check)
    prompt=${2:?check needs a prompt id}
    since=$(cat "$MARK" 2>/dev/null || echo -1)
    trace_rows | python3 "$here/a2ui_t5_check.py" "$prompt" --since "$since"
    ;;
  rollback)
    cat <<'EOF'
1. Close any surface: say "Close that." or touch the close control.
2. echo-setup rollback   (restores the previous release)
3. adb shell am force-stop org.portos.echoscreen; then start it again
4. a2ui-t5.sh egress stop   (if the egress log rule is still in place)
5. a2ui-t5.sh preflight --bridge <previous echo-bridge>   (the sha must match)
EOF
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
