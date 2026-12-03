#!/bin/sh
# Coordinator only: the camera T5 run on a paired Echo (camera design section 6).
#
#   camera-t5.sh mark                       print the trace offset to check from
#   camera-t5.sh check PHASE OFFSET [--heard FILE] [--count N]
#
# PHASE is open (shutter open, "what do you see?"), shuttered (shutter closed,
# the same question), other (a snapshot of another Port OS endpoint) or bench
# (N snapshots with the shutter open). Speak the phase's turn through the Ring
# after `mark`, then run `check`: it waits for the turn to finish, reads only
# the bridge trace rows written after the mark and prints numbers and PASS or
# FAIL. No frame is read, pulled or kept: the trace holds sizes and capture
# metadata, and the screen app measured the image on the Echo.
#
# Environment: ADB (default adb; ANDROID_SERIAL picks the Echo), ECHO_TRACE
# (default /data/local/echo/private/bridge.trace), CAMERA_T5_WAIT seconds
# (default 120).
set -eu

adb_cmd=${ADB:-adb}
trace=${ECHO_TRACE:-/data/local/echo/private/bridge.trace}
wait_s=${CAMERA_T5_WAIT:-120}
here=$(cd "$(dirname "$0")" && pwd)

case $trace in /data/*/bridge.trace) ;; *)
  echo "camera-t5: ECHO_TRACE must be a bridge.trace under /data" >&2
  exit 2
  ;;
esac

# adbd on the Echo already runs as root and the Echo has no su binary, so
# commands go through plain adb shell; su wraps them only when adb shell is
# not root (a debug image with a non-root adbd).
uid=
probe() {
  uid=$("$adb_cmd" shell id -u | tr -d '\r')
}

device() {
  if [ "$uid" = 0 ]; then
    "$adb_cmd" shell "$1" | tr -d '\r'
  else
    "$adb_cmd" shell "su -c '$1'" | tr -d '\r'
  fi
}

size() {
  value=$(device "stat -c %s $trace")
  case $value in '' | *[!0-9]*)
    echo "camera-t5: cannot read the trace size" >&2
    exit 2
    ;;
  esac
  printf '%s\n' "$value"
}

# Rows after the mark; a rotation since the mark reads the rest of the
# rotated file first.
segment() {
  now=$(size)
  if [ "$now" -ge "$1" ]; then
    device "tail -c +$(($1 + 1)) $trace"
  else
    device "tail -c +$(($1 + 1)) $trace.1; cat $trace"
  fi
}

case ${1:-} in
  mark)
    probe
    size
    ;;
  check)
    [ $# -ge 3 ] || {
      echo "usage: camera-t5.sh check PHASE OFFSET [--heard FILE] [--count N]" >&2
      exit 2
    }
    phase=$2
    offset=$3
    shift 3
    case $offset in '' | *[!0-9]*)
      echo "camera-t5: OFFSET is the number printed by mark" >&2
      exit 2
      ;;
    esac
    probe
    count=10
    case "$*" in *--count*) count=$(printf '%s\n' "$*" | sed -n 's/.*--count \([0-9][0-9]*\).*/\1/p') ;; esac
    waited=0
    until segment "$offset" | python3 -B "$here/camera_t5.py" "$phase" --ready --count "$count"; do
      if [ "$waited" -ge "$wait_s" ]; then
        echo "camera-t5: the $phase turn did not finish within ${wait_s}s; checking what is there" >&2
        break
      fi
      sleep 2
      waited=$((waited + 2))
    done
    segment "$offset" | python3 -B "$here/camera_t5.py" "$phase" "$@"
    ;;
  *)
    echo "usage: camera-t5.sh mark | check PHASE OFFSET [--heard FILE] [--count N]" >&2
    exit 2
    ;;
esac
