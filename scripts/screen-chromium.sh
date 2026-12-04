#!/bin/sh
# Provision the pinned Playwright Chromium and the system packages it needs on a
# hosted Ubuntu runner without letting a slow APT mirror stall the job.
#
# Playwright names the packages it still needs. The .deb files an earlier run kept
# in the cache directory are installed with dpkg first, skipping the mirrors, which
# sometimes crawl at about 30 kB/s. APT then fetches only what is still missing,
# with retries and a bounded time per attempt, and keeps what it fetched for the
# next run. Installed packages are never upgraded or downgraded. The browser comes
# from Playwright's own cache (~/.cache/ms-playwright) when it is there.
#
# Usage: sh scripts/screen-chromium.sh [deb-cache-directory]
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cache=${1:-$root/.cache/screen-apt}
mkdir -p "$cache/partial"
cd "$root/web/screen"

log() {
  printf 'screen-chromium: %s\n' "$*" >&2
}

# Run a command at most twice, each run bounded, so a stalled download fails fast.
bounded() {
  limit=$1
  shift
  for try in 1 2; do
    if timeout --kill-after=10s "$limit" "$@"; then
      return 0
    fi
    log "attempt $try failed or passed $limit: $*"
  done
  return 1
}

installed() {
  [ "$(dpkg-query -W -f="\${db:Status-Status}" "$1" 2>/dev/null)" = installed ]
}

# Print the packages Playwright needs that are not installed, one per line.
missing() {
  report=$(npx --offline playwright install-deps --dry-run chromium 2>&1) || true
  case $report in
    *'All system dependencies are installed.'*) return 0 ;;
    *'Missing system dependencies'*) ;;
    *)
      printf '%s\n' "$report" >&2
      return 1
      ;;
  esac
  pending "$(printf '%s\n' "$report" | sed -n 's/^  \([a-z0-9][a-z0-9.+:-]*\)$/\1/p')"
}

# Print the packages of a list that are still not installed and configured.
pending() {
  for package in $1; do
    installed "$package" || printf '%s\n' "$package"
  done
}

words() {
  printf '%s' "$1" | tr '\n' ' '
}

fix_owner() {
  sudo chown -R "$(id -u):$(id -g)" "$cache"
}

refreshed=
refresh() {
  if [ -z "$refreshed" ]; then
    bounded 90s sudo apt-get update -o Acquire::Retries=3
    refreshed=1
  fi
}

if ! needed=$(missing); then
  log 'refreshing the APT lists to resolve the dependency list'
  refresh
  needed=$(missing)
fi

if [ -n "$needed" ]; then
  log "missing: $(words "$needed")"
  set --
  for deb in "$cache"/*.deb; do
    [ -f "$deb" ] || continue
    installed "$(dpkg-deb -f "$deb" Package)" || set -- "$@" "$deb"
  done
  if [ "$#" -gt 0 ]; then
    log "installing $# cached packages"
    # A partial dpkg install is repaired by apt-get -f below.
    sudo dpkg -i "$@" >/dev/null || log 'cached packages left dependencies unresolved'
  fi
  needed=$(pending "$needed")
fi

if [ -n "$needed" ]; then
  log "fetching: $(words "$needed")"
  set --
  for package in $needed; do
    set -- "$@" "$package"
  done
  trap fix_owner EXIT
  refresh
  # A run cut short by the bound leaves dpkg interrupted; the retry finishes it first.
  bounded 150s sudo sh -c 'dpkg --configure -a && exec apt-get "$@"' apt-get install -f -y --no-install-recommends \
    -o Acquire::Retries=3 -o Acquire::http::Timeout=20 \
    -o Dir::Cache::archives="$cache" -o APT::Keep-Downloaded-Packages=true "$@"
  needed=$(pending "$needed")
  if [ -n "$needed" ]; then
    log "still missing: $(words "$needed")"
    exit 1
  fi
fi
log 'system dependencies installed'

bounded 150s npx --offline playwright install chromium
log 'chromium installed'
