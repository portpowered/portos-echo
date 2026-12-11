---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 11
status: proposed
---

# Shared Port OS client crates

## Status

Proposed.

## Context

Other Port OS clients need Echo's client-side Port OS code: endpoint wire types, the OAuth link and the
device gateway link. Each client copying that code would let the copies drift. The code that
is not Echo-specific moves to a separate workspace, `portos-rs`, which Echo depends on.

## Decision

Echo depends on six `portos-rs` crates:

- `portos-types`: secrets, clocks, the reducer contract (`Reducer`, `Broken`) and endpoint wire types,
  including the route interfaces and the reminders-provider messages.
- `portos-auth`: discovery, DPoP, device-code linking, dynamic or first-party client registration, refresh,
  revoke and the grant store.
- `portos-device`: the device gateway link (WebSocket, close codes, backoff, keepalive), `/messages`
  delivery, command correlation by route, and the endpoint pairing exchange.
- `portos-session`: the assistant state, session origin and end reason, the assistant-session interface
  messages, the in-process session model, the session reducer, and the delegated turn's vocabulary and reducer
  (generic over the kinds of tool work, which Echo names in `ToolWork`).
- `portos-timers`: wake ids, the timers events and commands, `CORE_TICK` and the core tick reducer.
- `portos-cron`: the cron service: timers, schedules, loops and watches, presence, and the durable v1
  snapshot behind its `Store` trait.

`echo-contracts`, `echo-core-api`, `echo-mcp-auth` and `echo-svc-cron` re-export the moved items under their
existing paths. `echo-sub-session`, `echo-sub-delegation` and `echo-sub-timers` stay as World's adapters: each
implements `Subsystem` by handing its own `Event` variant and command slot to the portos-rs reducer.
`echo-svc-cron` keeps the file that holds the durable entries (`FileStore`, Unix permissions). Echo's command
handlers, its state reports, the Codex client, World and its configuration stay in Echo.

Echo takes the crates as git dependencies on `https://github.com/portpowered/portos-rs`, pinned by `rev` to
one `portos-rs` commit in the root `Cargo.toml`; `deny.toml` allows that git source. Moving to a newer
`portos-rs` commit is a reviewed change to the six revs and `Cargo.lock`. The crates add no third-party
packages: every dependency they use is already in Echo's lock.

## Packages covered

portos-types, portos-auth, portos-device, portos-session, portos-timers, portos-cron
