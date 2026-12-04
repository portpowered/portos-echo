---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: accepted for B2
---

# ADR 0050 B2 Port OS and timers in World; the core tick runs as on_tick

## Context

The single-binary plan (section 2.4, B2 acceptance) moves the Port OS and timer subsystems into World and runs the
core tick as `on_tick`. Before this change, the Port OS grant kept its access fence in atomics and a mutex beside the
auth client: whether the committed grant is blocked, the scope generation, the denied tool scopes and the trace and
screen failure latches. The trace writer ran its own deadline task, and no other subsystem had a tick.

## Decision

Two pure crates depend only on `echo-core-api`:

- `echo-sub-portos` owns each open grant owner's fence in a fixed table of `MAX_GRANTS` (4) generational slots: the
  blocked flag, the scope generation, the denied tool scopes (at most `MAX_SCOPE_DENIALS`, 64, with tool names of at
  most 128 bytes; later denials are counted, not kept) and the two failure latches. It emits `RecordRelink` for the
  first unauthorized answer since the grant was last admitted and `RecordScopeDenial` for the first denial of a tool
  and scope in the current generation. A denial from an earlier generation or while blocked changes nothing. A trace
  failure blocks the grant; a screen failure only latches. Opening a fifth owner retires the oldest one.
- `echo-sub-timers` keeps the core tick's record: the tick count and the last tick, which spaces the next tick at
  least `CORE_TICK` (100 ms, 10 Hz) after the last.

World steps device, the voice slot (session, pacer, call, delegation, tools), Port OS, timers and trace, in that
order. `World::tick` is the core tick: it runs Port OS, timers and trace `on_tick` in step order at the earliest
deadline those subsystems report (`World::core_deadline`). The trace writer's ticker now sleeps until that core
deadline and runs the core tick, so a buffered trace row still drains one `TICK` after it was admitted. The device and
the voice slot keep their own wakes, so no reply frame or mouth change waits for the core tick.

The grant service holds a `GrantPort`, opened on the World of the trace it records to. Each call takes the state lock
for one step, releases it and then records the returned command, so no World borrow crosses an await or the grant's
trace lock. Dropping the grant retires its slot, and a retired or unknown handle reads as blocked. Link, refresh,
unlink, relink and scope-denial behaviour, the health and link status, trace rows and the Settings presentation are
unchanged. No public schema, trace record, wire format or dependency exemption changes.

## Deferred

- The endpoint runtime's Settings status and its voice `View` stay in their watch channels; they move with the
  endpoint service's commands.
- The grant's operation ids and its reload latch stay in the service, as request bookkeeping.
- The cron service, the persistent timer store and its due events (owner answer 5, 2026-11-22) join the timers
  reducer when that service lands; until then no timer has a deadline of its own.
- The delegation interrupt deadline still applies at the service's RPC fence (ADR 0047).

## Packages covered

- `echo-sub-portos` (new local workspace package)
- `echo-sub-timers` (new local workspace package)
