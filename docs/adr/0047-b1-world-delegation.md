---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 3
status: accepted for B1
---

# ADR 0047 B1 delegated tool lifecycle in World

## Context

Story `sb-b1-codex-inprocess-002` moves the bridge-owned lifecycle of one delegated tool call into synchronous World
reducers. Before it, the tool session kept its active turn, pending request, deferred cancellation and session answer
flags in fields, the daily budget sat behind its own mutex and the policy reserved ledger keys without World seeing
the effect. Services keep task and transport handles, upstream authorization, Port OS clients and the journal file.

## Decision

Two pure crates depend only on `echo-core-api`:

- `echo-sub-delegation` owns one delegation generation at a time: the bounded active turn id (at most 256 bytes), the
  budget refusal with its interrupt deadline (`INTERRUPT_GRACE`, 2 s, in World monotonic time), and one pending tool
  request with its per-generation ordinal, kind (dispatch or Muse), session-answer flag and once-only cancellation.
  It emits `Interrupt`, `Dispatch`, `Cancel` and `Answer`.
- `echo-sub-tools` owns the daily budget generation (cap, UTC day, used) and the in-flight effects. `Reserve` admits
  an effect before the journal write (`WriteReservation`); only a written receipt emits `RunEffect`; a duplicate or
  failed receipt frees its slot without running; the completion or an abandoned lease frees it and counts the outcome.
  Overlapping MCP calls keep running side by side as before. The fixed table holds `MAX_EFFECTS` (64) effects, four
  times the MCP client's 16 request slots; a 65th concurrent call is denied before its journal write. This bound is
  new: before, only the client's slots limited overlapping calls, and its excess calls waited.

The controller steps device, session, pacer, call, delegation, tools and trace in that order. Each port takes the
state lock for one step, releases it and then applies the command, so no World borrow crosses an await:

- `DelegationPort` binds a generation per tool session and retires it on drop; `ToolSession` turns its Codex
  notifications into delegation events and acts only on the returned command.
- `BudgetPort` replaces the shared `DailyBudget` mutex inside `ToolBudget`; its clones share one World count.
- `EffectLease` wraps the policy's ledger reservation and effect, and reports `Abandoned` when cancellation drops it.

Every event carries its handle. An unknown or retired handle, a repeated completion or a settle for another request
changes nothing but the ignored count, so a late completion cannot reach the next call or effect. Single flight, the
budget cap, the deadline policy, effect ordering, request ids, audits and trace rows are unchanged. No public schema,
trace record, wire format or dependency exemption changes.

The P3 oracle `world_delegation_replay` drives the production ports from one tick-stamped recording on a paused
current-thread runtime, replays it in two fresh seeded Worlds, asserts the ordered commands and transitions and prints
the per-tick diff; a changed completion is reported at its tick.

## Deferred

- The Codex dispatcher in `echo-delegation` keeps its seen-turn and call-id replay guard; World adds the generation
  and request fence in front of it.
- The `echo-codex` JSON-RPC pending request table and its request ids stay in the transport adapter.
- The ledger's durable key set, failed latch and journal file stay in the service; World holds only the reservation
  outcome and the in-flight effect table.
- The tool session's deferred notification queue (32 entries) stays a service buffer.
- The Live sideband delegation runner keeps its own budget and seen ids; it is outside the in-process Codex path.
- The interrupt deadline is applied at the service's RPC fence; the global `on_tick` migration is a later story.
- The MCP request timeout stays in the MCP client, and the private witness report schema is unchanged.

## Packages covered

- `echo-sub-delegation` (new local workspace package)
- `echo-sub-tools` (new local workspace package)
