---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 11
status: survey; merged into the wakes plan, Part 2
---

# Implicit state machines and where a model checker pays

Status: survey, 2026-12-09. Read-only: nothing here changes code.

This note answers one question: which of our state machines would a TLA+ model checker (TLC or Apalache) actually
help, and what should we use for the rest? The survey read the World reducers, the async voice and call shells,
and the camera, install and peripheral code. Paths are relative to `crates/`.

## Summary

- **About 30 state machines.** Most are explicit enums. Many also carry hidden state in `bool`/`Option` fields that
  combine with the enum: the session `Run` alone has a 6-phase enum plus about ten implicit flags.
- **Five deserve a TLA+ spec.** Each has several independent actors or crash points, a timer or window, and an
  invariant that is not local to one function:
  1. remote admission and the device link;
  2. the session reply/cut/receipt lifecycle and speaker ownership;
  3. the delegation and tool hand-off;
  4. the shutter, camera stream and vision pipeline;
  5. the planned wake, park and presence machine.
- **Pure reducers are better tested in Rust.** An exhaustive or property test over a small, bounded event alphabet
  is cheaper than a spec, needs no translation, and never drifts. The device-link reducer is the clearest case:
  such a test finds its bug straight away.
- **Some bugs need no tool at all.** A few suspicions are single await points or `select!` orderings. A
  deterministic Rust test with a paused clock and controlled polling reproduces them directly.
- **Cheapest win first:** `World::check` runs only when a witness is attached
  (`echo-bridge/src/bridge_voice/controls/world/mod.rs:148-152`). Running it in debug builds and in every bridge
  test would turn several of the gaps below into failing tests.

## Bugs and suspicions found

"Confirmed" means I re-read the code and the sequence is reachable in the reducer or loop as written. Whether
production sends that exact sequence is not proven. Everything else is a suspicion from reading.

The paths and line numbers are those of 2026-12-09. The session, delegation and timers reducers and the cron service
have since moved to portos-rs (ADR 0046): `echo-sub-session`'s `run.rs`, `turn.rs`, `barge.rs` and `dispatch.rs` are
now `portos-session/src/reducer/`, and `echo-sub-delegation`'s reducer is `portos-session/src/delegation.rs`. The
`echo-sub-*` crates keep the World adapters.

| # | Where | Finding | Status |
| --- | --- | --- | --- |
| 1 | `echo-core-api/src/device.rs:73-120` | The order `Connected` → `Registered{false}` (link Paused) → `RunOpened` with the mic unmuted sets `capture_open = true` while Paused. `echo-sub-device`'s own `check` (`lib.rs:24-43`) rejects that state. `Registered{false}` doesn't close capture, and `CaptureChanged{open}` is applied unconditionally, so it can open capture while muted or with no run. | Confirmed |
| 2 | `echo-bridge/src/bridge_voice/recovery/remote_admission.rs:182-215` | The router admits a remote capture while `now < deadline` (`echo-wyoming/src/wyoming_route.rs:48-62`). The bridge's `capture()` loop is `biased`, with `sleep_until(deadline)` above `events.recv()`. An admitted `RunOpened` still queued at the deadline is never read: `matched` stays `None`, `end_run` is skipped, and the device run stays open until the device ends it. | Confirmed |
| 3 | `echo-sub-delegation/src/lib.rs:116-155` | `cancel()` marks the pending request cancelled but leaves it pending, and `request()` refuses while anything is pending. If `Settled` never comes, every later tool request is refused, and World has no deadline for it (`next_deadline` is `None`). `finish()` also clears the turn without clearing `pending`, so a late `Settled` may answer inside the next turn. | Confirmed (liveness gap) |
| 4 | `echo-bridge/src/bridge_connections/login.rs:226` | `login_completed` matches the pending attempt by name only. Saying "connect Notion" twice lets the first attempt's late completion settle the second attempt. The test `second_connect_cancels_the_first` covers different names only. | Confirmed by reading |
| 5 | `echo-screen-server/src/camera/stream.rs:131-140` | `Guard::drop` drops `StreamStop` when the event queue is full (the comment accepts this). Suspicion: the Java client still thinks it is streaming and rejects the next `stream` event (`NativeCameraClient.java:178`). That tears down the event connection, and its reconnect delay never resets. | Suspicion |
| 6 | `echo-sub-session/src/run.rs:179-222` | `cut()` and `cut_settled()` have no phase guard. A cut while Listening, or a second `CutSettled`, adds a phantom receipt. That receipt later swallows a real `ReplyPlayed`, and the run waits on a receipt that never comes. `played()` mutates state before returning an error. | Suspicion |
| 7 | `echo-sub-call/src/lib.rs:29-37`; `echo-bridge` `call_media.rs:244-250` | Once a call is Closing, it leaves only on `PeerClosed`, which is sent after `peer.close().await`. If that future is cancelled, the call stays Closing, and every later attach gets no handle. | Suspicion |
| 8 | `bridge_codex/call_text/agent_first.rs:222-227` | `take_agent_sdp()` runs, then `apply_answer` is awaited inside `MediaCall::next`. That future is polled in a `select!` with a 20 ms silence branch, so a cancel loses the SDP and the voice never connects. | Suspicion |
| 9 | `bridge_endpoint/snapshot/native.rs`, `echo-camera/src/evdev.rs` | Two readers share one evdev fd: `shutter_now()` drains it while the `watch_switch` task waits on edge readiness. The close edge can be consumed before the watcher sees it, so frames keep flowing until the next switch event. | Suspicion |
| 10 | `bridge_vision/view.rs:166`, `latest.rs:19-54` | `latest.jpg` is removed only on Shuttered, not on Unknown, so it can keep being attached while the shutter state is unknown. One fixed path is shared by every view, so an old call's view can delete a new call's frame. | Suspicion |
| 11 | `bridge_state/store_io.rs:246-261` | Last-good is published as rename `current` → dated, then rename temp → `current`, with no directory fsync. A crash between the two leaves no `current`, and boot restore reads only `current`. It heals at the next save; the installer's `exchange` would close the gap. | Suspicion (narrow) |
| 12 | `echo-svc-muse/src/link.rs:73,118` | A transient refresh failure exits the retry loop for the whole bridge generation. Separately, a crash between the server rotating the token and our persisting it leaves a revoked token, and there is no fence like the Port OS grant guard. | Suspicion |
| 13 | `bridge_codex/call_text/mod.rs:232-235` | A queued screen text dropped on refusal or a missed reply leaves no trace row. | Suspicion |
| 14 | `bridge_trace.rs:94-112` | The World ticker re-arms only on trace activity. That is fine while trace is the only reducer with deadlines. Once the planned wakes service reports deadlines, they would fire only when a trace row arrives. | Design gap for the wakes plan |

## The five TLA+ candidates

Each spec models every independent source as its own process, with message delivery that may reorder or delay
wherever the transport allows. Counts are bounded at 2 or 3. All five fit TLC on a laptop at those bounds.

### 1. Remote admission and the device link

- **Code:**
  - `bridge_endpoint/voice.rs` (`submit`, `end`, `start_refusal`)
  - `bridge_endpoint/remote_start.rs`
  - `bridge_voice/recovery/remote_admission.rs`
  - `bridge_voice/earcon/connect/admission.rs`
  - `echo-wyoming/src/wyoming_route.rs`
- **Actors:** Port OS command jobs (start and end, concurrent), the voice task, the Wyoming router and session
  actor, the device, and a clock.
- **Windows:** `TEXT_START_WINDOW` 8 s, `MIC_START_WINDOW` 2.5 s, capture at received + 2 s, `SCREEN_START_WINDOW`
  12 s, and the 1 s end answer.
- **Safety:**
  - At most one active session.
  - A second start gets BUSY or is delivered within its window.
  - Every start gets exactly one reply.
  - Every device run the router opened is ended (`NoLeakedRun`).
  - A capture window admits at most one run.
- **Liveness:** every admitted session ends with exactly one `Ended`.
- **Expected finds:** bug 2 directly, plus the BUSY-vs-NOT_READY windows (suspicions S3 and S7 in the survey).

### 2. Reply, cut, receipts and speaker ownership

- **Code:** `echo-sub-session` (`run.rs`, `turn.rs`, `barge.rs`, `dispatch.rs`), `echo-sub-pacer`, the call's
  receive generation, `earcon/earcon.rs`, `bridge_voice.rs:207-265`, and `wyoming_session.rs` playback.
- **Actors:** the Realtime call (speech, transcript, audio, reply start and end), the device (Played and
  CaptureEnded receipts), the earcon supervisor, the pacer, and timers (barge window 2 s, quiet 500 ms, hand-back
  grace).
- **Safety:**
  - At most one cut per user turn.
  - A delayed cut receipt never completes the replacement reply.
  - The pacer queue is empty whenever the session refuses audio.
  - At most one `Play` owns the speaker.
  - Every `Play` gets exactly one outcome.
  - Each device `Played` is attributed to exactly one of earcon, cut or reply.
  - Closed implies the microphone is finished.
- **Liveness:** every run reaches Closed.
- **Expected finds:** suspicion 6 (phantom receipts), and the pacer tail race (`call_audio.rs:185-187`).

### 3. Delegation and tool hand-off

- **Code:** `echo-sub-delegation`, `echo-sub-tools`, `bridge_codex/call_tools.rs`, and the session's `Dispatch` view.
- **Actors:** the dispatcher's turns, the tool work future, cancels from the session or the user, `Bind` and
  `Release`, and the budget.
- **Safety:**
  - Every `Dispatch(r)` gets exactly one `Answer(r)` unless its generation is retired.
  - `Cancel` is issued at most once per request.
  - An answer never lands in a later turn.
- **Liveness:**
  - A pending request always settles.
  - A refused turn is interrupted within `INTERRUPT_GRACE`.
- **Expected finds:** bug 3.

### 4. Shutter, camera stream and vision

- **Code:**
  - `echo-screen-server/src/camera/`
  - `bridge_endpoint/snapshot/` (`native.rs`, `stream.rs`, `own.rs`)
  - `bridge_vision/` (`view.rs`, `latest.rs`)
  - the Java `NativeCameraClient`
- **Actors:** the lens switch (with edge-triggered readiness and a second drainer modelled explicitly), the
  forwarder, the vision view, still snapshots, the app's event connection and its bounded queue, and run open and
  close.
- **Safety:**
  - No frame is sent to the model or written to disk after the first Closed or Unknown observation.
  - At most one stream per app session.
  - A stale stream id is ignored.
- **Liveness:** a dropped stream resumes while a run is open and the lens is Open.
- **Expected finds:** suspicions 5, 9 and 10.

### 5. Wakes, parked sessions and presence (planned, spec before code)

- **Source:** [the wakes design](2026-12-09-wakes-loops-media-bus.md) §4.10. This machine has Idle, Active and
  Parked states, plus timers, loops, watches, the presence levels and the 120-minute park cap.
- **Why first:** it is still on paper, so a bug found now costs a doc edit.
- **Safety:**
  - At most one call open.
  - A wake that fires while Active is injected into that session, never opened as a second session.
  - Parked holds only watches.
  - The camera is used while Parked only if the owner allows it.
  - A cancelled wake never fires.
- **Liveness:**
  - A Parked session reaches Active or Idle within the cap.
  - A due timer fires once (this needs the ticker fix in item 14).

## Rust tests instead of specs

| Machine | Test |
| --- | --- |
| Device link (`echo-core-api/src/device.rs`) | Exhaustive: every sequence of ≤ 5 `DeviceEvent`s, calling `check` after each. Finds bug 1. |
| Pacer input × queue, uplink backlog, trace `in_flight`, Port OS grants, tools effect table | The same exhaustive pattern, or a proptest, with each reducer's `check` as the oracle. |
| Call lifecycle (`echo-sub-call`) | Exhaustive over setup stages, plus a bridge test that drops `peer.close()` mid-await (suspicion 7). |
| Suspicions 8, 13, connections bug 4 | Deterministic tests on a current-thread runtime with a paused clock: cancel the future at the named await, then assert. |
| `store_io` publish, fresh-install steps, Muse rotation | Crash injection between steps, the pattern `slot_moves.rs` already uses for rotation. |
| Boot selection plus installer rotate/park/resume | Already covered by crash-at-each-step tests (`slot_moves.rs:76`, `bridge_only.rs:201`). A TLA+ spec is optional. |

Too simple to bother with: timers, `ClockStatus`, `Pace`, `Look`, endpoint `Status`, `PeerState`, `AgentFirst::Stage`
apart from suspicion 8, `RetryPolicy`, and the Codex restart budget.

## How to keep specs honest

A spec that drifts from the code proves nothing. The repo already has the two pieces needed to tie them together:

- **Traces.** The trace rows, and the World witness echo-lab reads (`echo-contracts/src/world_witness.rs`), are a
  record of real transitions.
- **Trace validation.** Convert an echo-lab scenario's trace into a TLA+ behaviour, then ask TLC whether the spec
  allows it. A failure means the code and the spec disagree, and one of them is wrong.
- **Spec sizes.** Keep each spec small, one per machine above. Put them under `specs/tla/`, and run TLC on hosted CI
  only when a spec or its mapped files change.

The setup cost is a tool decision:

- TLC needs a Java runtime and the `tla2tools.jar` download on CI, but no Cargo dependency.
- A Rust-native checker (`stateright`) would avoid the translation, but it is a new crate, which needs an ADR under
  the dependency rule.
- `loom` is already a dev dependency (ADR 0012), but it explores thread interleavings, not protocol states between
  actors. It doesn't replace these specs.

## Plan

This survey is merged into [the wakes, loops and media bus plan](../superpowers/plans/2026-12-09-wakes-loops-media-bus.md),
Part 2:

- **Tasks 21 to 24** fix bugs 1 to 4, each with a failing test first.
- **Task 25** runs `World::check` in debug builds and all bridge tests, and adds the exhaustive reducer tests.
- **Task 5** fixes item 14, the ticker.
- **Task 26** sets up TLC on CI and writes spec 5 (wakes and park) before Task 18.
- **Tasks 27 and 28** write specs 1 and 2, with trace validation.

Specs 3 and 4 wait until the delegation and camera code next changes.
