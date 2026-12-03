#!/bin/sh
# Private installer proof and explicit coordinator recovery.
setup_lab_pairs() {
  cat <<'LAB_PAIRS'
config bridge.toml f
1 trace.jsonl f
2 lab-stdin p
3 lab-holder.pid f
4 lab-stdout.log f
5 lab-stderr.log f
LAB_PAIRS
}

setup_lab_present() {
  [ -e "$1" ] || [ -L "$1" ]
}

setup_lab_entry() {
  test ! -L "$1" && test "-$2" "$1" &&
    [ "$(stat -c %u:%a:%h "$1")" = "$4:600:$3" ] &&
    stat -c %d:%i "$1"
}

setup_lab_roots() {
  local_data=$1 private=$2 installer=$3 bench=$4 bench_group=$5
  [ "$(cd -P -- "$local_data" && pwd -P)" = "$local_data" ] || return 1
  for root in "$local_data" "${private%/*}"; do
    test ! -L "$root" && test -d "$root" || return 1
    mode=$(stat -c %a "$root") && [ "$((0$mode & 022))" = 0 ] &&
      [ "$(stat -c %u "$root")" = "$installer" ] || return 1
  done
  test ! -L "$private" && test -d "$private" &&
    [ "$(stat -c %u:%g:%a "$private")" = "$bench:$bench_group:700" ]
}

setup_lab_process() (
  proc=$1 private=$2 bench=$3 holder=$4
  owner=$private/bridge.toml.lab-owner
  # Production observes procfs. Confined filesystem witnesses supply process facts.
  test ! -L "$proc" && test -r "$proc/1/stat" && test -x "$proc" || return 1
  IFS= read -r init <"$proc/1/stat" || return 1
  case $init in '1 ('*') '*) ;; *) return 1 ;; esac
  if [ "$proc" = /proc ]; then test -d "$proc/self/fd" || return 1; fi
  for process in "$proc"/[1-9]*; do
    case ${process##*/} in *[!0-9]*) continue ;; esac
    [ -d "$process" ] || continue
    if ! IFS= read -r comm <"$process/comm"; then
      test ! -d "$process" || return 1
      continue
    fi
    if [ "${process##*/}" = "$holder" ]; then
      # A live sleep must also be using this FIFO to identify the holder.
      if [ "$comm" = sleep ] && { test "$process/fd/1" -ef "$private/lab-stdin" ||
        test "$process/fd/1" -ef "$owner/2"; }; then return 2; fi
      return 1
    fi
    if [ "$comm" = echo-bridge ]; then
      executable=$(readlink "$process/exe") || return 1
      case $executable in "${private%/*}/bin/"*) return 2 ;; esac
    fi
    uid=$(stat -c %u "$process") || {
      test ! -d "$process" && continue
      return 1
    }
    # The protected private tree is accessible to the bench uid and root.
    [ "$uid" = "$bench" ] || [ "$uid" = 0 ] || continue
    if [ "$comm" = sh ] || [ "$comm" = runas ] || [ "$comm" = setsid ]; then
      cwd=$(readlink "$process/cwd") || return 1
      [ "$cwd" != "$private" ] || return 2
      args=$({ head -c 32769 "$process/cmdline" && printf '\001'; } | tr '\000' ' ') || return 1
      [ "${#args}" -le 32768 ] || return 1
      case $args in *"$(printf '\001')") ;; *) return 1 ;; esac
      case $args in *"$private"*lab-stdin*) return 2 ;; esac
    fi
    test -r "$process/fd" && test -x "$process/fd" || return 1
    for fd in "$process"/fd/*; do
      test -L "$fd" || continue
      target=$(readlink "$fd") || {
        test ! -L "$fd" && continue
        return 1
      }
      case $target in "$private/lab-stdin" | "$owner/2" | "$private/lab-stdin (deleted)" | "$owner/2 (deleted)") return 2 ;; esac
      if test "$fd" -ef "$private/lab-stdin" || test "$fd" -ef "$owner/2"; then return 2; fi
    done
  done
  [ -z "$holder" ] || [ ! -d "$proc/$holder" ]
)

setup_lab_proof() (
  local_data=$1 survivor=${2:-} observed=${3:-}
  private=$local_data/echo-bridge/private owner=$local_data/echo-bridge/private/bridge.toml.lab-owner
  if [ -z "$survivor" ] && ! setup_lab_present "$owner" && ! setup_lab_present "$private/lab-stdin" &&
    ! setup_lab_present "$private/lab-holder.pid" && ! setup_lab_present "$private/lab-stdout.log" &&
    ! setup_lab_present "$private/lab-stderr.log"; then return 0; fi
  installer=$(id -u) || return 1
  bench=9999 bench_group=9999 proc=/proc
  if [ "$local_data" != /data/local ]; then
    bench=$installer bench_group=$(id -g) proc=${local_data%/data/local}/proc
  fi
  proof=$(setup_lab_layout "$local_data" "$installer" "$bench" "$bench_group" "$survivor" "$observed") || {
    printf '%s\n' ambiguous
    return 1
  }
  holder=${proof##* }
  result=0
  setup_lab_process "$proc" "$private" "$bench" "$holder" || result=$?
  case $result in
    0) printf '%s\n' "$proof" ;;
    2)
      printf '%s\n' active
      return 1
      ;;
    *)
      printf '%s\n' ambiguous
      return 1
      ;;
  esac
)

setup_lab_layout() (
  local_data=$1 installer=$2 bench=$3 bench_group=$4 survivor=$5 observed=$6
  private=$local_data/echo-bridge/private owner=$local_data/echo-bridge/private/bridge.toml.lab-owner
  setup_lab_roots "$local_data" "$private" "$installer" "$bench" "$bench_group" || return 1
  identity=none pairs=0 holder=
  if setup_lab_present "$owner"; then
    test ! -L "$owner" && test -d "$owner" && test -r "$owner" && test -x "$owner" &&
      [ "$(stat -c %u:%a "$owner")" = "$bench:700" ] || return 1
    identity=$(stat -c %d:%i "$owner") || return 1
  fi
  for entry in "$owner"/* "$owner"/.[!.]* "$owner"/..?*; do
    setup_lab_present "$entry" || continue
    case ${entry##*/} in config | 1 | 2 | 3 | 4 | 5) ;; *) return 1 ;; esac
  done
  table=$(setup_lab_pairs) || return 1
  while read -r leaf name kind; do
    left=$owner/$leaf right=$private/$name
    case $survivor:$leaf in
      lab-stdin:2)
        test ! -L "$left" && test ! -e "$left" && [ "$(setup_lab_entry "$right" p 1 "$bench")" = "$observed" ] || return 1
        continue
        ;;
      bridge.toml.lab-owner/2:2)
        test ! -L "$right" && test ! -e "$right" && [ "$(setup_lab_entry "$left" p 1 "$bench")" = "$observed" ] || return 1
        continue
        ;;
    esac
    if ! setup_lab_present "$left"; then
      case $name in bridge.toml | trace.jsonl) continue ;; esac
      ! setup_lab_present "$right" || return 1
      continue
    fi
    first=$(setup_lab_entry "$left" "$kind" 2 "$bench") && second=$(setup_lab_entry "$right" "$kind" 2 "$bench") &&
      [ "$first" = "$second" ] || return 1
    identity="$identity:$first"
    [ "$kind" = p ] || pairs=$((pairs + 1))
    if [ "$leaf" = config ]; then
      [ "$(stat -c %g "$left")" = "$bench_group" ] || return 1
    elif [ "$leaf" = 3 ]; then
      holder=$(head -c 12 "$right") || return 1
      case $holder in '' | 0* | *[!0-9]*) return 1 ;; esac
      [ "${#holder}" -le 7 ] && [ "$holder" -le 4194304 ] &&
        [ "$(stat -c %s "$right")" = "$((${#holder} + 1))" ] &&
        [ "$(tail -c 1 "$right" | wc -l)" = 1 ] || return 1
    fi
  done <<EOF
$table
EOF
  case $pairs:$survivor in 5:* | 0:?*) ;; *) return 1 ;; esac
  printf '%s %s\n' "$identity" "$holder"
)

# Source this helper only under exclusive stopped-bench custody. Quarantined
# entries remain available for inspection if a later check refuses.
setup_lab_mount() {
  # Device number alone cannot distinguish bind mounts. Reject ambiguous
  # stacked mounts so mv stays on its rename path.
  LAB_MOUNT_PATH=$1 awk '
    BEGIN { path = ENVIRON["LAB_MOUNT_PATH"] }
    {
      point = $5
      gsub(/\\040/, " ", point); gsub(/\\011/, "\t", point)
      gsub(/\\012/, "\n", point); gsub(/\\134/, "\\", point)
      if (point != "/" && point != path && index(path, point "/") != 1) next
      size = length(point)
      if (size > best) { best = size; mount = $1; candidates = 0 }
      if (size == best) candidates++
    }
    END { if (candidates != 1 || mount !~ /^[0-9]+$/) exit 1; print mount }
  ' /proc/self/mountinfo
}

setup_recover_lab_fifo() (
  [ "$#" = 3 ] || return 1
  case $2 in lab-stdin | bridge.toml.lab-owner/2) ;; *) return 1 ;; esac
  case $3 in *[!0-9:]* | :* | *: | *:*:*) return 1 ;; *:*) ;; *) return 1 ;; esac
  proof=$(setup_lab_proof "$@") || return 1
  private=$1/echo-bridge/private source=$1/echo-bridge/private/$2
  owner=$private/bridge.toml.lab-owner quarantine=$1/.echo-lab-quarantine
  [ "$(stat -c %d "$1")" = "${3%%:*}" ] && ! setup_lab_present "$quarantine" || return 1
  if setup_lab_present "$owner"; then
    [ "$(stat -c %d "$owner")" = "${3%%:*}" ] || return 1
  fi
  mkdir -m 700 "$quarantine" || return 1
  [ "$(setup_lab_proof "$@")" = "$proof" ] && [ -n "$proof" ] || return 1
  mount=$(setup_lab_mount "$quarantine") && [ "$(setup_lab_mount "$source")" = "$mount" ] || return 1
  if setup_lab_present "$owner"; then
    [ "$(setup_lab_mount "$owner")" = "$mount" ] || return 1
  fi
  ! setup_lab_present "$quarantine/lab-stdin" && ! setup_lab_present "$quarantine/bridge.toml.lab-owner" || return 1
  mv -n -- "$source" "$quarantine/lab-stdin" && ! setup_lab_present "$source" &&
    [ "$(stat -c %d:%i "$quarantine/lab-stdin")" = "$3" ] || return 1
  # The leftmost identity belongs to the owner directory. Never remove
  # a directory with any remaining witnesses.
  case $proof in
    *:*:* | 'none '*) return 0 ;;
  esac
  test ! -L "$owner" && test -d "$owner" || return 1
  contents=$(find "$owner" -mindepth 1 -print) || return 1
  [ -z "$contents" ] && [ "$(stat -c %d:%i "$owner") " = "$proof" ] &&
    mv -n -- "$owner" "$quarantine/bridge.toml.lab-owner" &&
    ! setup_lab_present "$owner" &&
    [ "$(stat -c %d:%i "$quarantine/bridge.toml.lab-owner") " = "$proof" ]
)
