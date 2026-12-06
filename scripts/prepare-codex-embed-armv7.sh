#!/bin/sh
# Provision compile-only overrides from the combined lock before the offline build.
# Sourceable helpers; the entry point is guarded for focused unit checks.
set -eu

codex_fail() {
  printf 'prepare-codex-embed-armv7: %s\n' "$1" >&2
  exit 1
}

codex_pagable() {
  # The coordinator authorized only this locked crate's ARM layout assertion.
  checksum=$(
    python3 - "$1" <<'PY'
import sys
import tomllib
with open(sys.argv[1], "rb") as source:
    packages = tomllib.load(source)["package"]
package, = (p for p in packages if p["name"] == "pagable")
if (package["version"], package["source"]) != ("0.4.1", "registry+https://github.com/rust-lang/crates.io-index"):
    raise SystemExit("prepare-codex-embed-armv7: pagable step is stale: the release locks pagable " + package["version"])
print(package["checksum"])
PY
  )
  curl --fail --location --proto '=https' --tlsv1.2 \
    https://static.crates.io/crates/pagable/pagable-0.4.1.crate -o "$work/pagable.crate"
  printf '%s  %s\n' "$checksum" "$work/pagable.crate" | sha256sum -c - >&2
  mkdir "$work/vendor"
  tar -xzf "$work/pagable.crate" -C "$work/vendor"
  patch -d "$work/vendor/pagable-0.4.1" -p1 <"$repo/third_party/codex/patches/0003-pagable-arm-layout.patch"
  python3 - "$work" <<'PY'
import json
import sys
from pathlib import Path
work = Path(sys.argv[1])
(work / "cargo-config.toml").write_text(
    "paths = [" + json.dumps(str(work / "vendor/pagable-0.4.1")) + "]\n")
PY
}

codex_embed_main() {
  repo=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
  cd "$repo"
  [ -d .cache/codex-embed/codex-rs ] || codex_fail 'run make prepare-codex-embed first'
  # Keep the copied MXC workspace outside Echo so Cargo inherits its own
  # workspace package fields when loading the path override.
  work=${ECHO_CODEX_ARMV7_WORK_DIR:-}
  if [ -z "$work" ]; then
    work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/codex-embed-armv7.XXXXXX")
  else
    # CI restores this directory together with the matching pinned compiler cache.
    if [ -f "$work/ready" ]; then
      printf '%s\n' "$work/cargo-config.toml"
      return 0
    fi
    mkdir "$work"
  fi
  cargo metadata --offline --locked --format-version 1 --features echo-bridge/codex-embed \
    --filter-platform armv7-linux-androideabi >"$work/metadata.json"
  codex_pagable "$repo/Cargo.lock" >&2
  python3 "$repo/third_party/codex/prepare_source.py" --mxc "$work" >&2
  touch "$work/ready"
  printf '%s\n' "$work/cargo-config.toml"
}

if [ "${CODEX_ARMV7_SOURCE_ONLY:-0}" != 1 ]; then codex_embed_main; fi
