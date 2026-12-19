#!/bin/sh
# Run on the selected device. Raw rows stay on the device, including on error.
exec 2>/dev/null
export LC_ALL=C

file_identity() {
  test ! -L "$base" && test -d "$base" &&
    test ! -L "$base/private" && test -d "$base/private" &&
    test "$(stat -c %u:%g:%a "$base/private")" = 9999:9999:700 &&
    test ! -L "$trace" && test -f "$trace" &&
    test "$(stat -c %u:%h:%a "$trace")" = 9999:1:600 &&
    test "$(stat -c %d:%i "$trace")" = "$identity"
}

prefix_matches() {
  test "$offset" -eq 0 ||
    test "$(last_byte "$offset" <"$source" | wc -l)" -eq 1 || return 1
  hash=$(take "$offset" <"$source" | sha256sum) || return 1
  test "${hash%% *}" = "$digest"
}

# Copy the first $1 bytes of stdin, a regular file, or only the last of them.
# Android 7.1's head has no -c; there toolbox dd reads whole 4 KiB blocks, then
# single bytes, and seeks to the last byte. A pipe fed that way can make
# `tail -c 1` print more than one byte (uutils), so it never reads one.
if head -c 0 </dev/null >/dev/null; then
  take() { head -c "$1"; }
  last_byte() { head -c "$1" | tail -c 1; }
else
  take() {
    { test "$(($1 / 4096))" -eq 0 || dd bs=4096 count="$(($1 / 4096))"; } &&
      { test "$(($1 % 4096))" -eq 0 || dd bs=1 count="$(($1 % 4096))"; }
  }
  last_byte() { dd bs=1 skip="$(($1 - 1))" count=1; }
fi

# Android 7.1 has no sha256sum. There the installed A2 boot binary hashes
# stdin, under the guard echo-setup uses to run it: a file of its own or a
# second link to the current or previous release in root's directories.
installed_sha256() {
  test "$owner" = a2 || return 1
  bin=$base/bin boot=$base/bin/boot
  for dir in "$base" "$bin"; do
    test ! -L "$dir" && test -d "$dir" && test "$(stat -c %u:%g:%a "$dir")" = 0:0:755 || return 1
  done
  test ! -L "$boot" && test -f "$boot" || return 1
  case $(stat -c %u:%g:%h:%a "$boot") in
    0:0:1:755) ;;
    0:0:2:755) test "$boot" -ef "$bin/current" || test "$boot" -ef "$bin/previous" || return 1 ;;
    *) return 1 ;;
  esac
  "$boot" install --sha256
}
command -v sha256sum >/dev/null || sha256sum() { installed_sha256; }

# The open trace's device:inode:owner:links:mode, and its size. Android 7.1's
# toybox stat has no -L and lstat()s the /proc link itself. There ls -L
# follows that link to the open file, so the inode, owner, links, mode and
# size are the descriptor's own. ls prints no device: -ef (stat on both, which
# follows the link) ties the descriptor to the trace path, and the path, with
# the same inode, gives it.
if stat -L -c %i / >/dev/null; then
  source_identity() { stat -L -c %d:%i:%u:%h:%a "$source"; }
  source_size() { stat -L -c %s "$source"; }
else
  listed() {
    listing=$(ls -lnLid "$source") || return 1
    set -f
    # shellcheck disable=SC2086 # fields: inode mode links uid gid size ...
    set -- $listing
    set +f
    test "$#" -ge 7 || return 1
    inode=$1 mode=$2 links=$3 uid=$4 size=$6
  }
  source_identity() {
    listed && test "$source" -ef "$trace" || return 1
    here=$(stat -c %d:%i "$trace") && test "${here#*:}" = "$inode" || return 1
    case $mode in -rw-------) mode=600 ;; esac
    printf '%s:%s:%s:%s\n' "$here" "$uid" "$links" "$mode"
  }
  source_size() { listed && printf '%s\n' "$size"; }
fi

# The Echo Show 5 (Android 7.1) has no awk, and the Echo Show 8's awk
# (20121220) crashes on common constructs, so the scanner is a sed program.
# Each line must be one JSON object, as the trace writer produces. Valid
# strings are wrapped in S..T at token boundaries, then reduced to their
# literal text when it is plain ([a-z0-9_.-]), to ! when it holds an escape,
# and to # otherwise. Scalars become N (null L), whitespace goes, the top
# object becomes O..Z, and nested containers reduce innermost first to C, one
# level per pass (P marks this pass), so a pass count bounds the depth. Only
# the top object's literal keys survive, and only fixed projections escape.
# Upper-case letters stand for control bytes, which no valid JSON line holds:
# tr maps STNCOZLXP to 001-010 and 016, I to tab and R to carriage return.
# The last input line carries the byte count after S: a torn final record
# leaves text before it.
PROJECTION='$ b last
/[STNCOZLXP]/ b bad
s%"([^"\\[:cntrl:]]|\\(["\\/bfnrt]|u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]))*"%S&T%g
s%S"([a-z0-9_.-]*)"T%S\1T%g
s%S"[^T]*\\[^T]*"T%S!T%g
s%S"[^T]*"T%S#T%g
s%([,:[][ IR]*)(-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?|true|false)%\1N%g
s%([,:[][ IR]*)null%\1L%g
s%[ IR]%%g
s%^\{(.*)\}$%O\1Z%
/^O/!b bad
:reduce
t pass
:pass
s%\[\]%P%g
s%\{\}%P%g
s%\[(S[^T]*T|N|C|L)(,(S[^T]*T|N|C|L))*\]%P%g
s%\{S[^T]*T:(S[^T]*T|N|C|L)(,S[^T]*T:(S[^T]*T|N|C|L))*\}%P%g
t reduced
b members
:reduced
s%P%C%g
s%^%.%
/^\.{65}/ b bad
b reduce
:members
s%^\.*%%
/^O(S[^T]*T:(S[^T]*T|N|C|L)(,S[^T]*T:(S[^T]*T|N|C|L))*)?Z$/!b bad
/S!T:/ b bad
/SeventT:.*SeventT:/ b bad
/Srun_idT:.*Srun_idT:/ b bad
/SoutcomeT:.*SoutcomeT:/ b bad
/SoriginT:.*SoriginT:/ b bad
s%^(.*SeventT:S(wyoming\.run_started|wyoming\.run_ended|endpoint\.session_started|run\.ended|bridge\.run_completed|reply\.played|call\.start_failed|wake\.dropped)T.*)$%\1X\2%
/X/!d
t run
:run
s%^(.*Srun_idT:Srun-([1-9][0-9]*)T.*)$%\1Xrun-\2%
t numbered
s%^(.*Srun_idT:L.*)$%\1X-%
t detail
/Srun_idT:/d
s%$%X-%
b detail
:numbered
/Xrun-[0-9]{21}/d
/Xrun-([2-9][0-9]{19}|19[0-9]{18}|18[5-9][0-9]{17}|184[5-9][0-9]{16}|1844[7-9][0-9]{15}|18446[8-9][0-9]{14}|184467[5-9][0-9]{13}|1844674[5-9][0-9]{12}|18446744[1-9][0-9]{11}|184467440[8-9][0-9]{10}|1844674407[4-9][0-9]{9}|18446744073[8-9][0-9]{8}|184467440737[1-9][0-9]{7}|18446744073709[6-9][0-9]{5}|184467440737095[6-9][0-9]{4}|1844674407370955[2-9][0-9]{3}|18446744073709551[7-9][0-9]{2}|184467440737095516[2-9][0-9]|1844674407370955161[6-9])$/d
:detail
t outcome
:outcome
/Xreply\.playedX/ b played
/Xwake\.droppedX/ b dropped
s%$%X-%
b row
:played
s%^(.*SoutcomeT:S(played|cut)T.*)$%\1X\2%
t row
s%$%X-%
b row
:dropped
s%^(.*SoriginT:SlocalT.*)$%\1Xlocal%
t row
s%^(.*SoriginT:.*)$%\1Xother%
t row
s%$%X-%
:row
s%^[^X]*X%%
s%X%I%g
H
d
:bad
x
s%^%!%
x
d
:last
s%^S([0-9]+)$%ok \1%
t final
s%^.*S([0-9]+)$%torn \1%
t print
s%^.*$%bad%
b print
:final
G
:print
p'

# Read stdin through the scanner. Print the rows and "end", or "end" alone
# while the last record is still being written. Any invalid record fails.
project_rows() {
  nl='
'
  program=$(printf '%s\n' "$PROJECTION" | tr STNCOZLXPIR '\001\002\003\004\005\006\007\010\016\011\015') || return 1
  sentinel=$(printf '\001') || return 1
  # Count the bytes the scanner reads; NUL becomes a byte no record may hold.
  result=$({
    tr '\000' '\001' | { tee "/proc/self/fd/5" || printf x; } | wc -c | {
      read -r count && printf '%s%s\n' "$sentinel" "$count"
    }
  } 5>&1 | sed -n -E -e "$program") || return 1
  status=${result%%"$nl"*}
  if [ "$status" = "torn $1" ]; then
    printf 'end\n'
    return
  fi
  [ "$status" = "ok $1" ] || return 1
  rows=${result#"$status"}
  rows=${rows#"$nl"}
  case $rows in *!*) return 1 ;; esac
  rows=${rows#"$nl"}
  # The rows and "end\n" stay within the 1 MiB adb output budget.
  [ "${#rows}" -le 1048571 ] || return 1
  printf '%s%send\n' "$rows" "${rows:+$nl}"
}

# Four colon fields: device, inode and length in decimal, then the digest.
valid_cursor() {
  case $1 in '' | *[!0-9a-f:]*) return 1 ;; esac
  rest=$1
  for _ in 1 2 3; do
    field=${rest%%:*}
    [ "$field" != "$rest" ] && [ "${#field}" -le 15 ] || return 1
    case $field in 0) ;; '' | 0* | *[!0-9]*) return 1 ;; esac
    rest=${rest#*:}
  done
  [ "${#rest}" = 64 ] && case $rest in *[!0-9a-f]*) false ;; esac
}

test "$#" -eq 3 && test ! -L "$1" && test -d "$1" || exit 1
owner=$2
case $2 in
  a2) base=$1/echo ;;
  legacy) base=$1/echo-bridge ;;
  *) exit 1 ;;
esac
trace=$base/private/bridge.trace
cursor=$3
valid_cursor "$cursor" || exit 1
identity=${cursor%:*:*} tail_fields=${cursor#*:*:}
offset=${tail_fields%%:*} digest=${tail_fields#*:}
# Match the installed observer limits on the baseline and the fresh bytes.
# Length guards keep 32-bit shell arithmetic exact.
test "${#offset}" -le 8 && test "$offset" -le 67108864 && file_identity || exit 1
exec 3<"$trace"
source=/proc/$$/fd/3
test "$(source_identity)" = "$identity:9999:1:600" || exit 1
size=$(source_size) || exit 1
test "${#size}" -le 9 && test "$size" -ge "$offset" && test "$((size - offset))" -le 1048576 || exit 1
prefix_matches || exit 1
projection=$(take "$size" <"$source" | tail -c "+$((offset + 1))" | project_rows "$((size - offset))") || exit 1
prefix_matches && file_identity || exit 1
final_size=$(source_size) || exit 1
test "${#final_size}" -le 9 && test "$final_size" -ge "$size" && test "$((final_size - offset))" -le 1048576 || exit 1
printf '%s\n' "$projection"
