---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 3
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

Echo depends on four `portos-rs` crates:

- `portos-types`: secrets, clocks and endpoint wire types, including the route interfaces and the
  reminders-provider messages.
- `portos-auth`: discovery, DPoP, device-code linking, dynamic or first-party client registration, refresh,
  revoke and the grant store.
- `portos-device`: the device gateway link (WebSocket, close codes, backoff, keepalive), `/messages`
  delivery, command correlation by route, and the endpoint pairing exchange.
- `portos-session`: the assistant state, session origin and end reason, and the assistant-session interface
  messages.

`echo-contracts`, `echo-core-api` and `echo-mcp-auth` re-export the moved items under their existing paths.
Echo's command handlers, its state reports, the Codex client and its configuration stay in Echo.

Echo takes the crates as git dependencies on `https://github.com/portpowered/portos-rs`, pinned by `rev` to
one `portos-rs` commit in the root `Cargo.toml`; `deny.toml` allows that git source. Moving to a newer
`portos-rs` commit is a reviewed change to the four revs and `Cargo.lock`. The crates add no third-party
packages: every dependency they use is already in Echo's lock.

## Packages covered

portos-types, portos-auth, portos-device, portos-session
