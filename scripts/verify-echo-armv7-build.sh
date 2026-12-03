#!/bin/sh
# The same-run producer ran build-echo.sh, including its ELF inspection.
set -eu
fail() {
  printf 'build-echo: %s\n' "$1" >&2
  exit 1
}
[ "$#" -eq 1 ] || fail 'expected one prepared ARMv7 build directory'
source=$1
binary="${CARGO_TARGET_DIR:-target}/armv7-linux-androideabi/release/echo-bridge"
rm -f -- "$binary"
head=$(git rev-parse HEAD)
[ "$(cat "$source/source")" = "$head" ] || fail 'prepared ARMv7 build belongs to another commit'
mkdir -p -- "$(dirname -- "$binary")"
staged=$(mktemp "$binary.XXXXXX")
trap 'rm -f -- "$staged"' 0
install -m 755 "$source/echo-bridge" "$staged"
digest=$(sha256sum "$staged")
[ "${digest%% *}" = "$(cat "$source/sha256")" ] || fail 'prepared ARMv7 build digest differs'
mv -- "$staged" "$binary"
printf 'build-echo: verified ARMv7 echo-bridge from %s\n' "$head"
