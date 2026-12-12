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
  # The awk on the Echo (20121220) crashes on user functions, substr(),
  # unary "!" and unary minus, so none are used here: a stack replaces
  # recursion, and each token is split off the line at an inserted newline,
  # which no record holds.
  awk -v size="$1" '
    {
      bytes+=length($0)+1
      if (bad || bytes > size) next
      for (key in meta) delete meta[key]
      rest=$0
      depth=0
      # Next token: v value, i value or "]", o key or "}", k key, c ":", n "," or closer, e none.
      want="v"
      while (1) {
        sub(/^[ \t\r]+/, "", rest)
        sub(/^("([^"\\[:cntrl:]]|\\(["\\\/bfnrt]|u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]))*"|-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?|true|false|null|.)/, "&\n", rest)
        split(rest, part, "\n")
        t=part[1]
        rest=part[2]
        if (want == "e") {
          if (t != "") bad=1
          break
        }
        if ((want == "o" && t == "}") || (want == "i" && t == "]") || (want == "n" && t == closer[depth])) {
          depth--
          want=(depth ? "n" : "e")
          continue
        }
        if (want == "n" && t == ",") {
          want=(closer[depth] == "}" ? "k" : "v")
          continue
        }
        if (want == "o" || want == "k") {
          if (t !~ /^".*"$/ || (depth == 1 && index(t, "\\"))) { bad=1; break }
          key=t
          want="c"
          continue
        }
        if (want == "c" && t == ":") {
          want="v"
          continue
        }
        if ((want != "v" && want != "i") || (depth == 0 && t != "{")) { bad=1; break }
        if (depth == 1 && key ~ /^"(event|run_id|outcome|origin)"$/) {
          if (key in meta) { bad=1; break }
          meta[key]=t
        }
        if (t == "{" || t == "[") {
          if (depth > 64) { bad=1; break }
          closer[++depth]=(t == "{" ? "}" : "]")
          want=(t == "{" ? "o" : "i")
        } else if (t ~ /^".*"$|^-?[0-9]|^(true|false|null)$/) {
          want="n"
        } else {
          bad=1
          break
        }
      }
      if (bad) next
      event=meta["\"event\""]
      if (event !~ /^"(wyoming\.run_(started|ended)|endpoint\.session_started|run\.ended|bridge\.run_completed|reply\.played|call\.start_failed|wake\.dropped)"$/) next
      run=meta["\"run_id\""]
      if (run == "" || run == "null") run="-"
      else if (run ~ /^"run-[1-9][0-9]*"$/) {
        gsub(/[^0-9]/, "", run)
        if (length(run) > 20 || (length(run) == 20 && ("x" run) > "x18446744073709551615")) next
        run="run-" run
      } else next
      detail="-"
      if (event == "\"reply.played\"" && meta["\"outcome\""] ~ /^"(played|cut)"$/) detail=meta["\"outcome\""]
      if (event == "\"wake.dropped\"" && meta["\"origin\""] != "") detail=(meta["\"origin\""] == "\"local\"" ? "local" : "other")
      gsub(/"/, "", event)
      gsub(/"/, "", detail)
      output[++count]=event "\t" run "\t" detail
      projected+=length(output[count])+1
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
