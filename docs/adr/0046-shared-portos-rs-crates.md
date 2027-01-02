---
author: Port OS Team
owner: Port OS Team
last modified: 2027, january, 2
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

Echo depends on nine `portos-rs` crates:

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
- `portos-jsonrpc`: bounded JSONL framing, request admission and correlation, and caller-driven stream or
  in-process IO. The envelope dialect is a type parameter, and Echo uses `Codex`.
- `portos-codex`: the Codex app-server wire types, thread settings, MCP connection and `ChatGPT` connector
  entries, and the supervisor of one private Codex home and its generations.
- `portos-inference` checks the active thread, turn and call IDs for dynamic tools. Echo enables no
  optional features and retains its catalog, budgets, authorization, tool execution and Codex IO.

`echo-contracts`, `echo-core-api`, `echo-mcp-auth` and `echo-svc-cron` re-export the moved items under their
existing paths. `echo-sub-session`, `echo-sub-delegation` and `echo-sub-timers` stay as World's adapters: each
implements `Subsystem` by handing its own `Event` variant and command slot to the portos-rs reducer.
`echo-svc-cron` keeps the file that holds the durable entries (`FileStore`, Unix permissions). `echo-codex`
re-exports the Codex client under its old module paths (`codex_codec`, `codex_rpc`, `codex_io`,
`codex_protocol`, `codex_connections`, `codex_supervisor`). It keeps Echo's exec environment id,
`EXEC_ENVIRONMENT_ID`, which `ThreadSettings::with_exec_environment` now takes as an argument. Echo's command
handlers, its state reports, World, its configuration and the embedded Codex stay in Echo. The embedded Codex
is `echo-codex-embed`, built from the `codex.release` source pin. portos-rs pins no Codex source.

Echo takes the crates as git dependencies on `https://github.com/portpowered/portos-rs`, pinned by `rev` to
one `portos-rs` commit in the root `Cargo.toml`; `deny.toml` allows that git source. Moving to a newer
`portos-rs` commit is a reviewed change to the nine revs and `Cargo.lock`. The crates add no third-party
packages: every dependency they use is already in Echo's lock.

## Packages covered

portos-types, portos-auth, portos-device, portos-session, portos-timers, portos-cron, portos-jsonrpc, portos-codex, portos-inference
