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
    test "$(head -c "$offset" "$source" | tail -c 1 | wc -l)" -eq 1 || return 1
  hash=$(head -c "$offset" "$source" | sha256sum) || return 1
  test "${hash%% *}" = "$digest"
}

project_rows() {
  # A small JSON scanner skips nested values and recognizes only literal keys
  # from the trace writer. It never prints arbitrary input or partial frames.
  awk -v size="$1" '
    function token(    c) {
      sub(/^[ \t\r]+/, "", rest)
      if (match(rest, /^"([^"\\[:cntrl:]]|\\(["\\\/bfnrt]|u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]))*"/) ||
          match(rest, /^(-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?|true|false|null)/)) {
        c=substr(rest, 1, RLENGTH)
      } else {
        c=substr(rest, 1, 1)
      }
      rest=substr(rest, length(c)+1)
      return c
    }
    function value(t, depth,    object, closer, key, scalar) {
      if (t != "{" && t != "[")
        return t ~ /^".*"$|^-?[0-9]|^(true|false|null)$/
      if (depth > 64) return 0
      object=(t == "{")
      closer=(object ? "}" : "]")
      t=token()
      if (t == closer) return 1
      while (1) {
        if (object) {
          if (t !~ /^".*"$/ || token() != ":") return 0
          key=t
          if (depth == 0 && index(key, "\\")) return 0
          t=token()
        }
        scalar=t
        if (!value(t, depth+1)) return 0
        if (depth == 0 && key ~ /^"(event|run_id|outcome|origin)"$/) {
          if (key in meta) return 0
          meta[key]=scalar
        }
        t=token()
        if (t == closer) return 1
        if (t != ",") return 0
        t=token()
      }
    }
    function record(    event, run, seq, detail, origin) {
      event=meta["\"event\""]
      if (event !~ /^"(wyoming\.run_(started|ended)|endpoint\.session_started|run\.ended|bridge\.run_completed|reply\.played|call\.start_failed|wake\.dropped)"$/) return
      run=meta["\"run_id\""]
      seq=substr(run, 6, length(run)-6)
      if (run == "" || run == "null") run="-"
      else if (run ~ /^"run-[1-9][0-9]*"$/ &&
               (length(seq)<20 || (length(seq)==20 && "x" seq<="x18446744073709551615"))) run="run-" seq
      else return
      detail="-"
      if (event == "\"reply.played\"" && meta["\"outcome\""] ~ /^"(played|cut)"$/)
        detail=substr(meta["\"outcome\""], 2, length(meta["\"outcome\""])-2)
      if (event == "\"wake.dropped\"") {
        origin=meta["\"origin\""]
        if (origin != "") detail=(origin == "\"local\"" ? "local" : "other")
      }
      output[++count]=substr(event, 2, length(event)-2) "\t" run "\t" detail
      projected+=length(output[count])+1
    }
    {
      bytes+=length($0)+1
      if (bad || bytes > size) next
      for (key in meta) delete meta[key]
      rest=$0
      if (token() != "{" || !value("{", 0) || token() != "") bad=1
      else record()
    }
    END {
      if (bytes == size+1) { print "end"; exit }
      if (bad || bytes != size || projected+4 > 1048576) exit 1
      for (i=1; i<=count; i++) print output[i]
      print "end"
    }'
}

test "$#" -eq 3 && test ! -L "$1" && test -d "$1" || exit 1
case $2 in
  a2) base=$1/echo ;;
  legacy) base=$1/echo-bridge ;;
  *) exit 1 ;;
esac
trace=$base/private/bridge.trace
cursor=$3
case $cursor in '' | *[!0-9a-f:]*) exit 1 ;; esac
printf '%s\n' "$cursor" | awk -F: '
  NF != 4 { exit 1 }
  { for (i=1; i<=3; i++) if ($i !~ /^(0|[1-9][0-9]*)$/ || length($i)>15) exit 1
    if (length($4)!=64 || $4 ~ /[^0-9a-f]/) exit 1 }' || exit 1
identity=${cursor%:*:*} tail_fields=${cursor#*:*:}
offset=${tail_fields%%:*} digest=${tail_fields#*:}
# Match the installed observer limits on the baseline and the fresh bytes.
test "$offset" -le 67108864 && file_identity || exit 1
exec 3<"$trace"
source=/proc/$$/fd/3
test "$(stat -L -c %d:%i:%u:%h:%a "$source")" = "$identity:9999:1:600" || exit 1
size=$(stat -L -c %s "$source") || exit 1
test "$size" -ge "$offset" && test "$((size - offset))" -le 1048576 || exit 1
prefix_matches || exit 1
projection=$(head -c "$size" "$source" | tail -c "+$((offset + 1))" | project_rows "$((size - offset))") || exit 1
prefix_matches && file_identity || exit 1
final_size=$(stat -L -c %s "$source") || exit 1
test "$final_size" -ge "$size" && test "$((final_size - offset))" -le 1048576 || exit 1
printf '%s\n' "$projection"
