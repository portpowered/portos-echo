---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 11
status: accepted
---

# Split echo-bridge into library crates

## Context

`echo-bridge` had 120,422 Rust lines in `src` on 2026-12-11, six times the cap in
[ADR 0055](0055-crate-budgets.md). Its unit-test target took 80 s to rebuild after a one-line change, and that
rebuild was on the critical path of every pull request that touched the bridge. The owner asked for the split: "yes
let's split up echo-brdige".

The owner's standing rule is one `echo-bridge` binary, with no separate binaries or child processes
([ADR 0024](0024-echo-bridge.md)).

## Decision

- **Library crates, one binary.** Parts of `echo-bridge` move into `echo-bridge-*` library crates in the
  workspace. The `echo-bridge` binary links them and dispatches to them as before. No new binary or process.
- **Behaviour and wire formats stay identical.** A split moves code; it does not change what it does.
- **Old paths keep working.** Where other crates use a moved item through `echo_bridge::`, `echo-bridge`
  re-exports it.
- **Bottom-up, one pull request at a time.** Each pull request moves one layer, lowers the `echo-bridge` ratchet in
  `crate-budgets.toml` to the new count, and updates `lanes.toml` and the docs. The moved crate must be within the
  ADR 0055 caps.
- **Dependencies point down.** A moved crate never depends on `echo-bridge`. Where moved code called back into the
  bridge, the bridge passes the call in, such as the boot launcher's clock sync. A test may still use
  `echo-bridge` as a dev-dependency.
- **The order.** First the binary's own roles, which use the library only in two places: `boot`, `install`,
  `exec` and the embedded screen APK move to `echo-bridge-install`. Then the core types and the layers above them,
  each within the cap.
- **The bottom layer, `echo-bridge-core`.** The `Error` type, the time the models are told (`bridge_time::now`, its
  measured anchor and the simulation time), the UTC timestamp format, the health listener, owner-only file creation,
  Wi-Fi setup and local media move to `echo-bridge-core`. The health listener reads the MCP grant through the
  `McpGrant` trait, which the bridge's grant service implements. The trace, the SNTP measurement that reports to it
  and the Codex Cloud tools stay in `echo-bridge` for now: the trace owns the session World
  (`bridge_world::Controller`), which sits above this layer.

## Consequences

- A change in a moved crate rebuilds that crate's tests and `echo-bridge`, not the other way round.
- `echo-bridge-install`'s one dev-dependency on `echo-bridge` (a migration test that reads the boot repair) means
  a bridge change still rebuilds install's test target. Moving `bridge_state` below it removes that.
- `targeted.yml` runs the native install transaction tests from `echo-bridge-install`'s lib test target.
- `echo-bridge-core`'s `fake` feature gives `echo-bridge`'s tests the offline health listener. The bridge's own
  tests of its kill marker and trace file modes stay in `echo-bridge`, beside the code they cover.

## Packages covered

- `echo-bridge`
- `echo-bridge-core`
- `echo-bridge-install`
