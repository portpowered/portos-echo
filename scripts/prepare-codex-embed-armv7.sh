#!/bin/sh
# Provision compile-only overrides from the combined lock before the offline build.
set -eu
repo=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$repo"
if [ ! -d .cache/codex-embed/codex-rs ]; then
  printf '%s\n' 'prepare-codex-embed-armv7: run make prepare-codex-embed first' >&2
  exit 1
fi
# Keep the copied MXC workspace outside Echo so Cargo inherits its own
# workspace package fields when loading the path override.
work=${ECHO_CODEX_ARMV7_WORK_DIR:-}
if [ -z "$work" ]; then
  work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/codex-embed-armv7.XXXXXX")
else
  # CI restores this directory together with the matching pinned compiler cache.
  [ ! -f "$work/ready" ] || {
    printf '%s\n' "$work/cargo-config.toml"
    exit 0
  }
  mkdir "$work"
fi
CODEX_ARMV7_SOURCE_ONLY=1
# shellcheck source=scripts/build-codex-armv7.sh
. "$repo/scripts/build-codex-armv7.sh"
cargo metadata --offline --locked --format-version 1 --features echo-bridge/codex-embed \
  --filter-platform armv7-linux-androideabi >"$work/metadata.json"
codex_pagable "$repo/Cargo.lock" >&2
python3 "$repo/third_party/codex/prepare_source.py" --mxc "$work" >&2
touch "$work/ready"
printf '%s\n' "$work/cargo-config.toml"
