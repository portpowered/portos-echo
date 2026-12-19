#!/bin/sh
# Device-side setup support; lifecycle locking and output policy stay in the driver.
setup_observation() {
  case ${1:-} in
    setup-config | setup-pairing)
      setup_private_read "$@" 2>/dev/null || exit 1
      exit 0
      ;;
    wake-cursor | wake-check)
      setup_wake "$@" 2>/dev/null || exit 1
      exit 0
      ;;
    confirm-cursor | confirm-check)
      setup_confirmation "$@" 2>/dev/null || exit 1
      exit 0
      ;;
    install-capacity)
      case "$#:${2:-}:${3:-}" in
        2:a2: | 2:legacy: | 3:a2:strict-tmp | 3:a2:strict-api-tmp) ;;
        *) exit 1 ;;
      esac
      setup_install_capacity /data/local "$2" "${3:-}" 2>/dev/null || exit 1
      exit 0
      ;;
    install-free)
      [ "$#" = 1 ] || exit 1
      sh -c "$(setup_disk_command)"
      exit
      ;;
  esac
}

setup_private_read() {
  # Private transport only: never dispatch these reads as public CLI output.
  [ "$#" = 1 ] || return 1
  base=/data/local/echo-bridge
  test ! -L "$base" && test -d "$base" || return 1
  test ! -L "$base/private" && test -d "$base/private" || return 1
  [ "$(stat -c %u:%a "$base/private")" = 9999:700 ] || return 1
  case $1 in
    setup-config)
      file=$base/private/bridge.toml
      limit=1048576
      ;;
    setup-pairing)
      file=$base/private/screen-pairing.txt
      limit=16384
      ;;
    *) return 1 ;;
  esac
  test ! -L "$file" && test -f "$file" || return 1
  [ "$(stat -c %u:%h:%a "$file")" = 9999:1:600 ] || return 1
  bytes=$(wc -c <"$file") || return 1
  [ "$bytes" -gt 0 ] && [ "$bytes" -le "$limit" ] || return 1
  cat "$file"
}

setup_wake() {
  # Only fixed projections escape these private log observers.
  wake_log=/data/local/hassmic/boot.log
  wake_parent=/data/local/hassmic
  case $1 in run-*)
    wake_parent=/data/local/echo-bridge/private
    wake_log=$wake_parent/bridge.trace
    test ! -L /data/local/echo-bridge || return 1
    test "$(stat -c %u:%h:%a "$wake_log")" = 9999:1:600 || return 1
    ;;
  esac
  test ! -L "$wake_parent" && test -d "$wake_parent" || return 1
  test ! -L "$wake_log" && test -f "$wake_log" || return 1
  identity=$(stat -c %d:%i "$wake_log") || return 1
  if [ "$1" = wake-cursor ] || [ "$1" = run-cursor ]; then
    [ "$#" = 1 ] || return 1
    bytes=$(wc -c <"$wake_log") || return 1
    # Never let an old partial record become this attempt's first wake.
    if [ "$bytes" != 0 ]; then
      [ "$(head -c "$bytes" "$wake_log" | tail -c 1 | wc -l)" = 1 ] || return 1
    fi
    digest=$(head -c "$bytes" "$wake_log" | sha256sum | awk '{print $1}') || return 1
    cursor=$identity:$bytes:$digest
  else
    [ "$#" = 2 ] || return 1
    cursor=$2
  fi
  # Validate every field before arithmetic, comparison or shell interpolation.
  case $cursor in '' | *[!0-9a-f:]*) return 1 ;; esac
  printf '%s\n' "$cursor" | awk -F: 'NF != 4 { exit 1 }
    { for (i=1; i<=3; i++) if ($i !~ /^(0|[1-9][0-9]*)$/ || length($i)>15) exit 1
      if (length($4)!=64 || $4 ~ /[^0-9a-f]/) exit 1 }' || return 1
  old_identity=${cursor%:*:*} rest=${cursor#*:*:}
  bytes=${rest%%:*} digest=${rest#*:}
  [ "$identity" = "$old_identity" ] || return 1
  setup_wake_prefix || return 1
  if [ "$1" = wake-check ] || [ "$1" = run-check ]; then
    evidence=$(setup_log_evidence "$1") || return 1
    setup_wake_prefix || return 1
    printf '%s\n' "$evidence"
  else
    printf '%s\n' "$cursor"
  fi
}

setup_log_evidence() {
  # A trailing sentinel invalidates an incomplete suffix, even after evidence.
  if [ "$1" = run-check ]; then
    { tail -c +$((bytes + 1)) "$wake_log" && printf '\001'; } | awk '
      index($0, "\001") { complete=1; if (index($0, "\001")>1) run=0; next }
      function number(value) { return length(value)<20 || (length(value)==20 && "x" value <= "x18446744073709551615") }
      /^\{"elapsed_ms":(0|[1-9][0-9]*),"event":"wyoming\.run_started","provider_auth_mode":"(chatgpt|api_key)","run_id":"run-[1-9][0-9]*"\}$/ {
        elapsed=$0; sub(/^\{"elapsed_ms":/, "", elapsed); sub(/,.*/, "", elapsed)
        sequence=$0; sub(/^.*"run_id":"run-/, "", sequence); sub(/"\}$/, "", sequence)
        if (number(elapsed) && number(sequence)) run=1 }
      END { if (!complete) exit 1; printf "run=%s\n", run ? "started" : "pending" }'
  else
    { tail -c +$((bytes + 1)) "$wake_log" && printf '\001'; } | awk '
      index($0, "\001") { complete=1; if (index($0, "\001")>1) wake=linked=0; next }
      /(^|[[:space:]])wake: COMPUTER type=2([[:space:]]|$)/ { wake=1 }
      wake && /satellite: running([[:space:]]|$)/ { linked=1 }
      /client disconnected|no Home Assistant link/ { linked=0 }
      END { if (!complete) exit 1
        printf "wake=%s\nlink=%s\n", wake ? "confirmed" : "pending", linked ? "connected" : "pending" }'
  fi
}

setup_wake_prefix() {
  test ! -L "$wake_parent" && test ! -L "$wake_log" && test -f "$wake_log" || return 1
  [ "$(stat -c %d:%i "$wake_log")" = "$old_identity" ] || return 1
  [ "$(wc -c <"$wake_log")" -ge "$bytes" ] || return 1
  [ "$(head -c "$bytes" "$wake_log" | sha256sum | awk '{print $1}')" = "$digest" ]
}

setup_confirmation() {
  if [ "$1" = confirm-cursor ]; then
    [ "$#" = 1 ] && wake=$(setup_wake wake-cursor) && run=$(setup_wake run-cursor) || return 1
    # Detect replacement/rewrite during the paired capture too.
    setup_wake wake-check "$wake" >/dev/null && setup_wake run-check "$run" >/dev/null || return 1
  else
    [ "$#" = 3 ] && wake=$(setup_wake wake-check "$2") && run=$(setup_wake run-check "$3") || return 1
  fi
  printf '%s\n' "$wake" "$run"
}

setup_disk_command() {
  # Field 4 of the last line after df's header, without awk (Android 7.1 has none).
  cat <<'DISK'
report=$(df -k /data/local 2>/dev/null) && last=${report##*'
'} && [ "$last" != "$report" ] && set -f && set -- $last && case ${4-} in ('' | *[!0-9]*) false ;; esac || exit 1
printf '%s\n' "$4"
DISK
}

setup_capacity_sum() {
  # Sum one size per line before one complete marker. mksh arithmetic is 32-bit,
  # so nine-digit limbs keep the sum exact. Sums from 2^53 fail, as with awk.
  high=0 low=0 complete=0
  while IFS= read -r line || [ -n "$line" ]; do
    case $complete:$line in 0:complete) complete=1 && continue ;; 1:* | 0: | 0:*[!0-9]*) return 1 ;; esac
    line=${line#"${line%%[!0]*}"} part=0
    [ "${#line}" -le 16 ] || return 1
    if [ "${#line}" -gt 9 ]; then part=${line%?????????} line=${line#"${line%?????????}"}; fi
    line=${line#"${line%%[!0]*}"}
    low=$((low + ${line:-0})) high=$((high + part))
    if [ "$low" -ge 1000000000 ]; then low=$((low - 1000000000)) high=$((high + 1)); fi
    [ "$high" -lt 9007199 ] || { [ "$high" = 9007199 ] && [ "$low" -lt 254740992 ]; } || return 1
  done
  [ "$complete" = 1 ] || return 1
  if [ "$high" = 0 ]; then printf '%s\n' "$low"; else printf '%s%09d\n' "$high" "$low"; fi
}

setup_capacity_tree() (
  root=$1
  shift
  test ! -L "$root" || return 1
  if [ ! -e "$root" ]; then
    printf '0\n'
    return
  fi
  {
    find "$root" \( -name '' "$@" \) -prune -o ! -type d -exec sh -c '
      for entry do
        if test ! -L "$entry" && test -f "$entry"; then
          stat -c %s "$entry" || printf "invalid\n"
        else
          printf "invalid\n"
        fi
      done' sh {} + &&
      printf 'complete\n'
  } | setup_capacity_sum
)

# This table is also compiled into the native forward installer. Patterns match
# one leaf in the given parent, and only entries of the declared kind.
setup_private_carry_policy() {
  cat <<'PRIVATE_CARRY_POLICY'
d tmp codex-home/.tmp
d tmp codex-home/tmp
d cache codex-home/cache
f sqlite codex-home/logs_*.sqlite
f sqlite codex-home/logs_*.sqlite-wal
f sqlite codex-home/logs_*.sqlite-shm
f logs bridge.log.1
f logs bridge.log.2
f trace bridge.trace.1
f trace bridge.trace.2
PRIVATE_CARRY_POLICY
}

# Source echo-install-lab-residue.sh alongside this adapter for setup_recover_lab_fifo.
setup_lab_capacity() (
  if command -v setup_lab_proof >/dev/null 2>&1; then
    setup_lab_proof "$1"
    return
  fi
  for name in bridge.toml.lab-owner lab-stdin lab-holder.pid lab-stdout.log lab-stderr.log; do
    artifact=$1/echo-bridge/private/$name
    [ -e "$artifact" ] || [ -L "$artifact" ] || continue
    printf '%s\n' ambiguous
    return 1
  done
)

setup_capacity_classes() (
  class_root=$1
  sums='' policy=$(setup_private_carry_policy) || return 1
  for wanted in tmp cache sqlite logs trace; do
    value=$({
      while read -r kind class pattern; do
        # Keep the historical diagnostics. The new tmp tree may contain links.
        [ "$class" = "$wanted" ] && [ "$pattern" != codex-home/tmp ] || continue
        entry=$class_root/$pattern
        bytes=0
        if [ "$kind" = d ]; then
          if [ ! -L "$entry" ] && [ -d "$entry" ]; then bytes=$(setup_capacity_tree "$entry") || exit 1; fi
        else
          parent=${entry%/*}
          if [ -d "$parent" ]; then
            bytes=$({
              find "$parent" -maxdepth 1 -type f -name "${entry##*/}" -exec stat -c %s {} + &&
                printf 'complete\n'
            } | setup_capacity_sum) || exit 1
          fi
        fi
        printf '%s\n' "$bytes"
      done <<EOF
$policy
EOF
      printf 'complete\n'
    } | setup_capacity_sum) || return 1
    sums="$sums${sums:+ }$value"
  done
  printf '%s\n' "$sums"
)

setup_capacity_private() (
  mode=$1
  set -- -o -path "$private/run" -o -path "$private/bridge.pid" -o -path "$private/bridge.trace" \
    -o -path "$private/stop" -o -path "$private/finished"
  if [ "$prune_api_tmp" = 1 ]; then
    set -- "$@" -o -type d -path "$private/codex-home-api-key/tmp"
  fi
  if [ -n "$residue" ]; then
    set -- "$@" -o -path "$private/bridge.toml.lab-owner" -o -path "$private/lab-stdin" \
      -o -path "$private/lab-holder.pid" -o -path "$private/lab-stdout.log" -o -path "$private/lab-stderr.log"
  fi
  policy=$(setup_private_carry_policy) || return 1
  while read -r kind class pattern; do
    if [ "$pattern" = codex-home/tmp ]; then
      [ "$prune_tmp" = 1 ] || continue
    else
      [ "$mode" = filtered ] || continue
    fi
    entry=$private/$pattern
    if [ "$kind" = d ]; then
      set -- "$@" -o -type d -path "$entry"
    else
      # find's -path wildcard can span slashes. Match only the named parent's leaves.
      set -- "$@" -o -type f -path "$entry" ! -path "${entry%/*}/*/*"
    fi
  done <<EOF
$policy
EOF
  setup_capacity_tree "$private" "$@"
)

setup_capacity_roots() {
  for root; do
    [ -e "$root" ] || [ -L "$root" ] || continue
    test ! -L "$root" && test -d "$root" && test -r "$root" && test -x "$root" || return 1
  done
}

setup_capacity_carry() (
  case $route in
    legacy)
      # The legacy installer retains private/home in place and snapshots the old release.
      for entry in bin apk scripts MANIFEST; do setup_capacity_tree "$source/$entry" || return 1; done
      ;;
    a2)
      setup_capacity_roots "$target" "$target/home" "$target/private" || return 1
      [ "$carry_private" = 0 ] || setup_capacity_private "$1" || return 1
      if [ ! -e "$target/home" ] && [ ! -L "$target/home" ]; then setup_capacity_tree "$source/home" || return 1; fi
      ;;
    *) return 1 ;;
  esac
  printf 'complete\n'
)

setup_managed_api_home() (
  home=$1 marker=$1/.echo-codex-api-key-owner
  test ! -L "$home" && test -d "$home" || return 1
  # Match the Codex supervisor's check of the low permission bits.
  case $(stat -c %a "$home") in
    700 | [0-7]700) ;;
    *) return 1 ;;
  esac
  test ! -L "$marker" && test -f "$marker" && test "$(stat -c %h "$marker")" = 1 &&
    test ! -L "$home/work" && test -d "$home/work" &&
    test ! -e "$home/.echo-codex-owner" && test ! -L "$home/.echo-codex-owner" &&
    test ! -e "$home/.git" && test ! -L "$home/.git"
)

setup_install_capacity() (
  local_data=$1 route=$2 strict=${3:-}
  source=$local_data/echo-bridge target=$local_data/echo
  private=$source/private home=$source/private/codex-home
  test ! -L "$local_data" && test -d "$local_data" && test -r "$local_data" && test -x "$local_data" || return 1
  carry_private=0 prune_tmp=0 prune_api_tmp=0 residue=
  setup_capacity_roots "$source" "$private" "$home" || return 1
  if [ "$route" = a2 ]; then
    test ! -L "$home/tmp" || return 1
    residue=$(setup_lab_capacity "$local_data") || {
      case $residue in active | ambiguous) printf 'lab_residue=%s\n' "$residue" ;; *) return 1 ;; esac
      return 0
    }
    # A retired A2 private tree can coexist with a live fork owner.
    if [ ! -e "$target/private" ] && [ ! -L "$target/private" ]; then
      carry_private=1 api=$private/codex-home-api-key
      test ! -L "$api" && test ! -L "$api/tmp" || return 1
      # Use the same opt-in to pruning for both walks, even if tmp appears mid-probe.
      if [ "$strict" != strict-tmp ] && [ -d "$home/tmp" ]; then prune_tmp=1; fi
      if [ -z "$strict" ] && [ -d "$api/tmp" ] && setup_managed_api_home "$api"; then prune_api_tmp=1; fi
    fi
  fi
  free=$(sh -c "$(setup_disk_command)") || return 1
  carry=$(setup_capacity_carry full | setup_capacity_sum) || return 1
  filtered=$carry
  if [ "$carry_private" = 1 ]; then
    # Cache diagnostics can change independently while the bridge is running.
    filtered=$(setup_capacity_carry filtered | setup_capacity_sum) || return 1
  fi
  classes=$(setup_capacity_classes "$private") || return 1
  if [ "$route" = a2 ] && ! { checked=$(setup_lab_capacity "$local_data") && [ "$checked" = "$residue" ]; }; then
    printf '%s\n' 'lab_residue=ambiguous'
    return
  fi
  read -r tmp cache sqlite logs trace <<EOF
$classes
EOF
  printf 'disk_free_kib=%s\ncarry_present_bytes=%s\ncarry_filtered_bytes=%s\n' "$free" "$carry" "$filtered"
  printf 'codex-home/.tmp_bytes=%s\ncodex-home/cache_bytes=%s\ncodex-home/logs_*.sqlite_bytes=%s\n' "$tmp" "$cache" "$sqlite"
  printf 'bridge.log_rotations_bytes=%s\nbridge.trace_rotations_bytes=%s\n' "$logs" "$trace"
  if [ -n "$residue" ]; then printf '%s\n' 'lab_residue=stopped'; fi
  if [ "$prune_tmp" = 1 ]; then printf 'codex-home/tmp_pruned=1\n'; fi
  if [ "$prune_api_tmp" = 1 ]; then printf 'codex-home-api-key/tmp_pruned=1\n'; fi
)

setup_doctor() {
  # Read-only, bounded probes. Only fixed labels and numeric observations escape.
  run_adb shell "
if test -x /data/local/hassmic/runas; then
  printf 'hassmic=ok\\n'
  if /data/local/hassmic/runas \"${run_user:?}\" \"${run_groups:?}\" nc -z -w 5 chatgpt.com 443 >/dev/null 2>&1; then
    printf 'egress=ok\\n'
  else printf 'egress=failed\\n'; fi
else printf 'hassmic=failed\\negress=failed\\n'; fi
epoch=\$(date +%s 2>/dev/null) || epoch=unavailable
case \$epoch in '' | *[!0-9]*) epoch=unavailable ;; esac
printf 'clock=%s\\n' \"\$epoch\"
free=\$($(setup_disk_command)) || free=unavailable
printf 'disk_free=%s\\n' \"\$free\"
users=\$(ps -A -o PID,USER,NAME 2>/dev/null) || users=''
user=\$(printf '%s\\n' \"\$users\" | awk '\$3 == \"echo-bridge\" { count++; user=\$2 } END { if (count == 1) print user }')
case \$user in nobody | 9999 | root | 0) ;; *) user=unavailable ;; esac
printf 'process_user=%s\\n' \"\$user\""
}

setup_operator() {
  if [ "${command_name:?}" = screen-setup ]; then
    setup_screen
    printf '%s\n' 'echo-install: screen ready'
    return
  fi
  case ${command_name:?} in api-key | api-key-status)
    [ "${running:?}" = 0 ] || fail 'stop the bridge before changing the API key'
    migrate_state
    if [ "$command_name" = api-key ]; then setup_api_key; else setup_api_key_status; fi
    return
    ;;
  esac
  case ${command_name:?} in
    signin | ensure-signin)
      [ "${running:?}" = 0 ] || fail 'stop the bridge before signing in'
      migrate_state
      ;;
    link)
      run_adb shell "users=\$(ps -A -o PID,USER,NAME)
printf '%s\\n' \"\$users\" | awk '\$3 == \"echo-bridge\" { count++; if (\$2 != \"nobody\" && \$2 != 9999) bad=1 } END { exit count != 1 || bad }'"
      ;;
  esac
  operator_command=$command_name
  [ "$operator_command" != ensure-signin ] || operator_command=signin
  # The bridge owns authentication and its screen presentation. Suppress all of
  # its terminal bytes; the native caller observes only authenticated screen SSE.
  run_adb shell "test -x '${device:?}/bin/echo-bridge'
test -f '${device:?}/private/bridge.toml'
test ! -L '${device:?}/private/bridge.toml'
test \"\$(stat -c %u:%h:%a '${device:?}/private/bridge.toml')\" = 9999:1:600
if test '${command_name:?}' = ensure-signin; then
  # The existing account owner checks its retained home. A successful status
  # must not reset the grant or open another sign-in screen. Neither the
  # account label nor any dependency output crosses the private transport.
  if /data/local/hassmic/runas \"${run_user:?}\" \"${run_groups:?}\" '${device:?}/bin/echo-bridge' status --config '${device:?}/private/bridge.toml' </dev/null >/dev/null 2>&1; then
    exit 0
  fi
fi
/data/local/hassmic/runas \"${run_user:?}\" \"${run_groups:?}\" '${device:?}/bin/echo-bridge' '${operator_command:?}' --config '${device:?}/private/bridge.toml' </dev/null"
  printf 'echo-install: %s completed\n' "$command_name"
}

setup_screen() {
  # The shell owns Android package/home selection for every native host.
  # Reapply home selection after an interrupted setup, even if pm installed it.
  run_adb shell "test ! -L /data/local/hassmic && test -d /data/local/hassmic/state
test ! -L /data/local/hassmic/state
for leaf in screen_home .echo-screen-home; do
  test ! -L /data/local/hassmic/state/\$leaf
  test ! -e /data/local/hassmic/state/\$leaf || test -f /data/local/hassmic/state/\$leaf
  test ! -e /data/local/hassmic/state/\$leaf || test \"\$(stat -c %h /data/local/hassmic/state/\$leaf)\" = 1
done
test -f '${device:?}/apk/echo-screen.apk'
# Version 2 is the first release declaring CAMERA. Keep same-signature upgrades in place.
packages=\$(pm list packages --show-versioncode org.portos.echoscreen)
if ! printf '%s\\n' \"\$packages\" | awk '\$1 == \"package:org.portos.echoscreen\" && \$2 ~ /^versionCode:[0-9]+\$/ { split(\$2, parts, \":\"); current = parts[2] >= 2 } END { exit !current }'; then
  pm install -r '${device:?}/apk/echo-screen.apk' >/dev/null
fi
pm grant org.portos.echoscreen android.permission.CAMERA >/dev/null
umask 077
printf '%s\\n' org.portos.echoscreen > /data/local/hassmic/state/.echo-screen-home
chown system:system /data/local/hassmic/state/.echo-screen-home
chmod 644 /data/local/hassmic/state/.echo-screen-home
mv -f /data/local/hassmic/state/.echo-screen-home /data/local/hassmic/state/screen_home
launched=\$(am start -n org.portos.echoscreen/.MainActivity 2>&1)
case \"\$launched\" in
  Error:* | *\"
Error:\"*) exit 1 ;;
esac"
}

setup_api_key_arguments() {
  # Fixed shape only: the root-only setup stage and one plain private leaf.
  [ "$#" = 5 ] && [ "$2" = --source ] && [ "$4" = --file ] || exit 2
  api_key_source=$3 api_key_file=$5
  case $api_key_source in /data/local/tmp/echo-setup-*/api-key) ;; *) exit 1 ;; esac
  api_key_stage=${api_key_source%/api-key}
  case ${api_key_stage#/data/local/tmp/echo-setup-} in '' | *[!0-9-]*) exit 1 ;; esac
  api_key_leaf=${api_key_file#/data/local/echo-bridge/private/}
  [ "$api_key_leaf" != "$api_key_file" ] && [ "${#api_key_leaf}" -le 64 ] || exit 1
  case $api_key_leaf in
    '' | .* | *[!A-Za-z0-9._-]* | bridge.toml | bridge.log | bridge.trace | screen-pairing.txt | launch.sh) exit 1 ;;
  esac
}

setup_api_key() {
  # The key moves from the root-only stage to the bridge user's private file.
  # Its bytes never reach argv, the log or any output.
  mark_paths_safe
  run_adb shell "source='${api_key_source:?}' target='${api_key_file:?}' stage='${device:?}/private/.install-stage'
test ! -L '${api_key_stage:?}' && test -d '${api_key_stage:?}' || exit 1
test \"\$(stat -c %u:%a '${api_key_stage:?}')\" = 0:700 || exit 1
test ! -L \"\$source\" && test -f \"\$source\" || exit 1
bytes=\$(wc -c < \"\$source\")
test \"\$bytes\" -gt 0 && test \"\$bytes\" -le 16384 || exit 1
test ! -L \"\$target\" && { test ! -e \"\$target\" || test -f \"\$target\"; } || exit 1
test ! -e \"\$stage\" && test ! -L \"\$stage\" || exit 1
umask 077
cat \"\$source\" > \"\$stage\" || exit 1
rm -f \"\$source\"
chown '${ECHO_RUN_OWNER:?}' \"\$stage\" && chmod 600 \"\$stage\" && mv -f \"\$stage\" \"\$target\""
  printf '%s\n' 'echo-install: api-key completed'
}

setup_api_key_status() {
  # Only the fixed mode line is examined; the private log is never printed.
  run_adb shell "test -x '${device:?}/bin/echo-bridge'
test ! -L '${device:?}/private/bridge.toml'
test \"\$(stat -c %u:%h:%a '${device:?}/private/bridge.toml')\" = 9999:1:600
/data/local/hassmic/runas \"${run_user:?}\" \"${run_groups:?}\" '${device:?}/bin/echo-bridge' status --config '${device:?}/private/bridge.toml' </dev/null 2>/dev/null"
  awk '$0 == "mode: api-key" { found=1 } END { exit !found }' "${log:?}" || fail 'bridge did not report API-key mode'
  printf '%s\n' 'echo-install: api-key-status completed'
}
