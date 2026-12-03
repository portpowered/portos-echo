#!/bin/sh
# The A2UI device recipe (design 2026-12-02-a2ui-screen.md, section 6.4).
# The coordinator runs it on the bench with adb to the Echo. It never plays
# audio, never touches the Ring camera and prints counts and PASS/FAIL lines,
# never trace values, addresses or memory dumps.
set -eu

ADB=${ADB:-adb}
DEVICE_ROOT=${ECHO_DEVICE_ROOT:-/data/local/echo}
TRACE=$DEVICE_ROOT/private/bridge.trace
MARK=${A2UI_T5_MARK:-${TMPDIR:-/tmp}/a2ui-t5.mark}
APP=org.portos.echoscreen
EGRESS_PREFIX=a2ui-t5-egress:
EGRESS_LOG=/data/local/tmp/a2ui-t5-egress.log
EGRESS_PID=/data/local/tmp/a2ui-t5-egress.pid
EGRESS_COLLECTOR=/data/local/tmp/a2ui-t5-egress.sh
EGRESS_RULE="OUTPUT ! -o lo -m conntrack --ctstate NEW -j LOG --log-prefix $EGRESS_PREFIX --log-uid"
here=$(cd "$(dirname -- "$0")" && pwd)

usage() {
  cat <<'EOF'
usage: a2ui-t5.sh preflight [--bridge FILE]
       a2ui-t5.sh mark
       a2ui-t5.sh check gallery|next|close|map|video|wake-video|idle
       a2ui-t5.sh memory LABEL [MINUTES]     (default 10 minutes, a sample every 30 s)
       a2ui-t5.sh egress start|check|stop
       a2ui-t5.sh rollback
Environment: ADB (default adb; ANDROID_SERIAL picks the Echo), ECHO_DEVICE_ROOT
(default /data/local/echo), A2UI_T5_MARK, A2UI_T5_UPDATE_HOSTS (space-separated
Fire OS update hosts for `egress check`; the checker has defaults).
EOF
}

# As root on the Echo, the convention of camera-t5.sh: the bridge's files
# are root's. Commands passed here hold no single quote.
device() {
  "$ADB" shell "su -c '$1'" | tr -d '\r'
}

# Whether a root command succeeds on the Echo (tr would hide its status).
device_ok() {
  answer=$("$ADB" shell "su -c '$1' >/dev/null 2>&1 && echo yes || echo no" | tr -d '\r')
  [ "$answer" = yes ]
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
  device "cat $TRACE"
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
    have=$(device "sha256sum $DEVICE_ROOT/bin/current" | cut -d' ' -f1)
    line "$(check_result test "$want" = "$have")" "bridge build matches the given binary"
  else
    line 1 "bridge build matches the given binary (no --bridge)"
  fi
  installed=$(device "stat -c %Y $DEVICE_ROOT/bin/current")
  app=$(device "pidof $APP" | cut -d' ' -f1)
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
  previous=$(device "test -f $DEVICE_ROOT/bin/previous && echo ok || echo no")
  line "$(check_result test "$previous" = ok)" "previous release on the device for rollback"
  return "$failed"
}

# The WebView's renderer: a sandboxed process when the WebView runs one,
# else the app's own process (single-process WebView).
renderer_pid() {
  found=$(device "ps -A -o PID,NAME" | awk '/sandboxed_process/ { print $1; exit }')
  if [ -n "$found" ]; then printf '%s\n' "$found"; else printf '%s\n' "$1"; fi
}

pss() {
  device "dumpsys meminfo $1" | python3 "$here/a2ui_t5_check.py" pss || true
}

# Memory with LABEL's surface open (map or video), sampled every 30 s for
# MINUTES; PASS when neither the app nor the renderer process restarted.
memory() {
  label=${1:?memory needs a label, for example map or video}
  minutes=${2:-10}
  failed=0
  # shellcheck disable=SC2046 # three words: open surfaces, run state, maps key
  set -- $(trace_state)
  line "$(check_result test "$1" = 1)" "one surface open for $label ($1 open)"
  app=$(device "pidof $APP" | cut -d' ' -f1)
  if [ -z "$app" ]; then
    line 1 "screen app running"
    return 1
  fi
  renderer=$(renderer_pid "$app")
  samples=$((minutes * 2))
  i=0
  peak_app=0
  peak_renderer=0
  while [ "$i" -le "$samples" ]; do
    a=$(pss "$app")
    r=$(pss "$renderer")
    printf 'sample %s: app %s KB, renderer %s KB\n' "$i" "$a" "$r"
    case $a in '' | *[!0-9]*) ;; *) [ "$a" -gt "$peak_app" ] && peak_app=$a ;; esac
    case $r in '' | *[!0-9]*) ;; *) [ "$r" -gt "$peak_renderer" ] && peak_renderer=$r ;; esac
    i=$((i + 1))
    if [ "$i" -le "$samples" ]; then sleep 30; fi
  done
  printf '%s: peak PSS app %s KB, renderer %s KB over %s min\n' "$label" "$peak_app" "$peak_renderer" "$minutes"
  now_app=$(device "pidof $APP" | cut -d' ' -f1)
  line "$(check_result test "$now_app" = "$app")" "screen app not restarted for $minutes min"
  now_renderer=$(renderer_pid "$now_app")
  line "$(check_result test "$now_renderer" = "$renderer")" "no renderer crash for $minutes min"
  return "$failed"
}

egress_start() {
  collector=$(mktemp)
  cat >"$collector" <<EOF
#!/system/bin/sh
echo \$\$ > $EGRESS_PID
while read -r entry; do
  case \$entry in *$EGRESS_PREFIX*) echo "\$entry" ;; esac
done </dev/kmsg >> $EGRESS_LOG
EOF
  "$ADB" push "$collector" "$EGRESS_COLLECTOR" >/dev/null
  rm -f "$collector"
  failed=0
  device "iptables -C $EGRESS_RULE 2>/dev/null || iptables -I $EGRESS_RULE"
  line "$(check_result device_ok "iptables -C $EGRESS_RULE")" "IPv4 LOG rule with the uid in place"
  device "ip6tables -C $EGRESS_RULE 2>/dev/null || ip6tables -I $EGRESS_RULE"
  line "$(check_result device_ok "ip6tables -C $EGRESS_RULE")" "IPv6 LOG rule with the uid in place"
  device "rm -f $EGRESS_LOG; nohup setsid sh $EGRESS_COLLECTOR </dev/null >/dev/null 2>&1 &"
  sleep 1
  running=$(device "kill -0 \$(cat $EGRESS_PID) 2>/dev/null && echo yes || echo no")
  line "$(check_result test "$running" = yes)" "egress collector running"
  return "$failed"
}

egress_check() {
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  failed=0
  rule=$(check_result device_ok "iptables -C $EGRESS_RULE")
  line "$rule" "LOG rule still in place (a reboot removes it)"
  device "cat $EGRESS_LOG" >"$work/log"
  device "pm list packages -U" >"$work/packages"
  before=$(python3 -c 'import time; print(time.time())')
  device_time=$(device "date +%s.%N")
  after=$(python3 -c 'import time; print(time.time())')
  case $device_time in *N* | *.) device_time=${device_time%%.*} ;; esac
  pc_time=$(python3 -c "print(($before + $after) / 2)")
  set -- --device-time "$device_time" --pc-time "$pc_time"
  for host in ${A2UI_T5_UPDATE_HOSTS:-}; do set -- "$@" --update-host "$host"; done
  python3 "$here/a2ui_t5_check.py" egress "$work/log" "$work/packages" "$@" || failed=1
  return "$failed"
}

egress_stop() {
  device "while iptables -C $EGRESS_RULE 2>/dev/null; do iptables -D $EGRESS_RULE; done"
  device "while ip6tables -C $EGRESS_RULE 2>/dev/null; do ip6tables -D $EGRESS_RULE; done"
  device "test -f $EGRESS_PID && kill \$(cat $EGRESS_PID) 2>/dev/null; rm -f $EGRESS_PID $EGRESS_LOG $EGRESS_COLLECTOR"
  failed=0
  if device_ok "iptables -C $EGRESS_RULE" || device_ok "ip6tables -C $EGRESS_RULE"; then
    line 1 "LOG rules removed"
  else
    line 0 "LOG rules removed"
  fi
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
  memory)
    shift
    memory "$@"
    ;;
  egress)
    case "${2:-}" in
      start) egress_start ;;
      check) egress_check ;;
      stop) egress_stop ;;
      *)
        usage >&2
        exit 2
        ;;
    esac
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
