---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: accepted; supersedes ADR 0020 and ADR 0022
---

# ADR 0048: The Muse link runs inside echo-bridge

Muse M2 ([design](../design/2026-11-22-muse-direct-gadget.md), section 5) makes the bridge the Muse gadget.
`echo-bridge` links `echo-svc-muse` as a library and owns one `MuseLink` per runtime generation behind the
existing `AgentBackend` boundary. The separate Linux host and the `echo-muse-bridge` crate, with its
`echo-muse-daemon`, `echo-muse-report` and `echo-muse-fake-gadget` binaries, are deleted.

## Decision

- `[muse] state_dir` turns Muse on; it holds the private `pairing.json` and the task store `tasks.json`.
  `[muse] ca_file` optionally names PEM roots; otherwise the link trusts `codex.ca_file` or the system roots.
  Simulation routes (`--sim-clock`, local hosts) never fall back to the system roots.
- Pairing is a runtime operator step: `echo-bridge import-muse --config PATH --path PATH` copies the upstream
  service's `pairing.json` into `state_dir` with owner-only permissions. The SDK token is used only by the
  upstream pairing on the operator's machine; it is never printed, logged, committed or stored by the bridge.
- `ask_muse` is offered only while the link is paired. Settings reports the link status, tests it, and unpairs
  (Clear removes the pairing at once, without a restart). Settings no longer accepts a URL, CA or credential.
- The link traces `muse.link` with its state and redacted reason, never tokens. Task traces keep
  `muse.submit`, `muse.progress` and `muse.terminal`.
- Under `--sim-clock` the link's task clock is a `ControlledClock` that moves only on the
  `muse_clock {unix_seconds}` control, the in-process successor of the old daemon's `set_time` control. M7
  drives its deadline case with it and runs `echo_svc_muse::fake::FakeMuse` in the lab process.
- The callable catalogue stays `echo.report.result` only (decisions 2026-12-04).

## Consequences

The daemon's HTTPS server, client credential, Unix report socket and `musegadget` child go away, with their
TLS, `hyper` and `subtle` uses. The old `[muse] url` and `credential_file` keys load with a warning and are
ignored; the Settings overlay's old `[muse]` keys are discarded.

## Packages covered

`echo-bridge`, `echo-svc-muse`, `echo-config`, `echo-lab`.
