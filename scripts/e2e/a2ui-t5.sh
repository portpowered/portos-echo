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
EGRESS_LOG=/data/local/tmp/a2ui-t5-egress.log
EGRESS_PID=/data/local/tmp/a2ui-t5-egress.pid
EGRESS_SAMPLER=/data/local/tmp/a2ui-t5-egress.sh
# The kernel LOG rule an earlier recipe added; `egress stop` still removes it.
LEGACY_RULE="OUTPUT ! -o lo -m conntrack --ctstate NEW -j LOG --log-prefix a2ui-t5-egress: --log-uid"

# A directory as the PC's python3 opens it: Git Bash with MSYS_NO_PATHCONV=1
# hands python3 /c/... paths it cannot open, so ask for the Windows form there.
native() {
  (cd "$1" && { pwd -W 2>/dev/null || pwd; })
}
checker=$(native "$(dirname -- "$0")")/a2ui_t5_check.py

usage() {
  cat <<'EOF'
usage: a2ui-t5.sh preflight [--bridge FILE]
       a2ui-t5.sh mark
       a2ui-t5.sh check gallery|next|close|map|video|wake-video|video-end|idle
       a2ui-t5.sh memory LABEL [MINUTES]     (default 10 minutes, a sample every 30 s)
       a2ui-t5.sh egress start|check|stop
       a2ui-t5.sh rollback
Environment: ADB (default adb; ANDROID_SERIAL picks the Echo), ECHO_DEVICE_ROOT
(default /data/local/echo), A2UI_T5_MARK, A2UI_T5_UPDATE_HOSTS (space-separated
Fire OS update hosts for `egress check`; the checker has defaults).
EOF
}

# As root on the Echo: the bridge's files are root's. Through su when the
# Echo has it, else plain sh (adbd itself runs as root). Commands passed here
# hold no single quote.
as_root() {
  printf "if command -v su >/dev/null 2>&1; then su -c '%s'; else sh -c '%s'; fi" "$1" "$1"
}

device() {
  "$ADB" shell "$(as_root "$1")" | tr -d '\r'
}

# Whether a root command succeeds on the Echo (tr would hide its status).
device_ok() {
  answer=$("$ADB" shell "$(as_root "$1") >/dev/null 2>&1 && echo yes || echo no" | tr -d '\r')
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

# Trace rows carry no sequence number: the mark is the trace's line count.
trace_lines() {
  trace_rows | wc -l | tr -d ' '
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
  device "dumpsys meminfo $1" | python3 "$checker" pss || true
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

# The egress sampler: every 2 s it reads /proc/net/{tcp,tcp6,udp,udp6} and
# keeps each distinct "table uid remote" line, the remote as the kernel prints
# it (hex address:port). Sockets with no remote (listening, unconnected UDP)
# are left out; the checker drops loopback. It needs no firewall rule.
egress_start() {
  work=$(mktemp -d)
  cat >"$work/sampler.sh" <<EOF
#!/system/bin/sh
echo \$\$ > $EGRESS_PID
: > $EGRESS_LOG
while :; do
  for table in tcp tcp6 udp udp6; do
    while read -r sl local remote state queues timer retransmits uid rest; do
      [ "\$sl" = sl ] && continue
      case \$remote in
        00000000:0000 | 00000000000000000000000000000000:0000) ;;
        *) echo "\$table \$uid \$remote" ;;
      esac
    done < /proc/net/\$table
  done > $EGRESS_LOG.sample
  sort -u $EGRESS_LOG $EGRESS_LOG.sample > $EGRESS_LOG.next && mv $EGRESS_LOG.next $EGRESS_LOG
  sleep 2
done
EOF
  "$ADB" push "$(native "$work")/sampler.sh" "$EGRESS_SAMPLER" >/dev/null
  rm -rf "$work"
  failed=0
  device "test -f $EGRESS_PID && kill \$(cat $EGRESS_PID) 2>/dev/null; true"
  device "nohup setsid sh $EGRESS_SAMPLER </dev/null >/dev/null 2>&1 &"
  sleep 5
  running=$(device "kill -0 \$(cat $EGRESS_PID) 2>/dev/null && echo yes || echo no")
  line "$(check_result test "$running" = yes)" "egress sampler running"
  sampled=$(device "test -s $EGRESS_LOG && echo yes || echo no")
  line "$(check_result test "$sampled" = yes)" "egress sampler wrote a sample"
  return "$failed"
}

egress_check() {
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  failed=0
  running=$(check_result device_ok "kill -0 \$(cat $EGRESS_PID)")
  line "$running" "egress sampler still running (a reboot stops it)"
  device "cat $EGRESS_LOG" >"$work/log"
  device "pm list packages -U" >"$work/packages"
  before=$(python3 -c 'import time; print(time.time())')
  device_time=$(device "date +%s.%N")
  after=$(python3 -c 'import time; print(time.time())')
  case $device_time in *N* | *.) device_time=${device_time%%.*} ;; esac
  pc_time=$(python3 -c "print(($before + $after) / 2)")
  set -- --device-time "$device_time" --pc-time "$pc_time"
  for host in ${A2UI_T5_UPDATE_HOSTS:-}; do set -- "$@" --update-host "$host"; done
  files=$(native "$work")
  python3 "$checker" egress "$files/log" "$files/packages" "$@" || failed=1
  return "$failed"
}

egress_stop() {
  failed=0
  device "test -f $EGRESS_PID && kill \$(cat $EGRESS_PID) 2>/dev/null; true"
  sleep 1
  alive=$(device "test -f $EGRESS_PID && kill -0 \$(cat $EGRESS_PID) 2>/dev/null && echo yes || echo no")
  line "$(check_result test "$alive" = no)" "egress sampler stopped"
  device "rm -f $EGRESS_PID $EGRESS_LOG $EGRESS_LOG.sample $EGRESS_LOG.next $EGRESS_SAMPLER"
  device "while iptables -C $LEGACY_RULE 2>/dev/null; do iptables -D $LEGACY_RULE; done; true"
  device "while ip6tables -C $LEGACY_RULE 2>/dev/null; do ip6tables -D $LEGACY_RULE; done; true"
  return "$failed"
}

case "${1:-}" in
  preflight)
    shift
    preflight "$@"
    ;;
  mark)
    trace_lines >"$MARK"
    printf 'mark: line %s\n' "$(cat "$MARK")"
    ;;
  check)
    prompt=${2:?check needs a prompt id}
    since=$(cat "$MARK" 2>/dev/null || echo 0)
    trace_rows | python3 "$checker" "$prompt" --since "$since"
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
4. a2ui-t5.sh egress stop   (if the egress sampler still runs)
5. a2ui-t5.sh preflight --bridge <previous echo-bridge>   (the sha must match)
EOF
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
