---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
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

Echo depends on three `portos-rs` crates:

- `portos-types`: secrets, clocks and endpoint wire types.
- `portos-auth`: discovery, DPoP, device-code linking, dynamic or first-party client registration, refresh,
  revoke and the grant store.
- `portos-device`: the device gateway link (WebSocket, close codes, backoff, keepalive), `/messages`
  delivery, command correlation by route, and the endpoint pairing exchange.

`echo-contracts`, `echo-core-api` and `echo-mcp-auth` re-export the moved items under their existing paths.
Echo's command handlers, its state reports, the Codex client and its configuration stay in Echo.

For now Echo uses path dependencies on a sibling `portos-rs` checkout. They become git dependencies pinned to
a `portos-rs` commit once that repository is published. The crates add no third-party packages: every
dependency they use is already in Echo's lock.

## Packages covered

portos-types, portos-auth, portos-device
