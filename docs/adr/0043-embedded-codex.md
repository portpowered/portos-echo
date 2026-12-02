---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: proposed; runtime and dependency closure pending
---

# Embedded Codex source and generation ownership

B0 prepares the same Codex release family as the standalone ARM build.
`make prepare-codex-embed` restores the commit recorded in
[embedded-source.toml](../../third_party/codex/embedded-source.toml). The helper
verifies the fetched commit and workspace version, then applies the
[Codex ARM source preparation](0028-codex-armv7.md) and exact version
requirements for private Cargo paths. The prepared checkout is disposable.
Its cache key includes the commit and the preparation script digest.
`CODEX_EMBED_REFRESH=1 make prepare-codex-embed` stages the newest permitted
stable release for reconciliation. Publish its source identity and the
reconciled Cargo lock together after verifying both target graphs.

The prepared source carries the upstream Apache-2.0 license and NOTICE.
The linked distribution needs both texts. The combined closure audit and the
distribution's attribution review are pending.

## Runtime boundary

The child remains the default. The optional in-process app server uses the
same bridge RPC lifecycle and an exclusive home lease for its generation.
Supply a custom Codex CA through `CODEX_CA_CERTIFICATE` in the launch
environment before the runtime starts. Keep certificate and hostname
verification active for provider calls and the sideband.

Each embedded generation has a dedicated task draining facade events into a
bounded bridge queue. Overflow retires that generation. Trace the number
of drained events per second and the bridge queue's high-water mark for that
generation, without event payloads.

The upstream facade worker drains the lower runtime queue into an unbounded
channel. The lower runtime can discard notifications outside its reliable set
if that bounded queue saturates before the facade drains it. These two queue
behaviors limit what Echo can guarantee upstream. The worker normally keeps the
lower queue drained while the process is alive. The facade channel can grow if
the bridge drain goes unscheduled. On the two-worker runtime, a prolonged stall
of the drain falls under the bridge watchdog and boot supervision. B1's
coordinator-run Echo witness will inform whether upstream bounds are needed.
See the [facade worker](https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/app-server-client/src/lib.rs#L293-L404)
and [runtime overflow handling](https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/app-server/src/in_process.rs#L872-L894).

## Deferred

- An instance-scoped Codex CA API.
- A bounded event stream option on the Codex facade.
- An observable saturation signal from the upstream `in_process` runtime.
