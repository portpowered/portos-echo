# TLA+ model checking

## Run Wakes

From the repository root on Linux with Java 21 and Bash, copy the model and
configs into a disposable directory and fetch the latest official TLC release.
The jar, TLC states, and generated camera config stay outside the checkout.

```bash
scratch=$(mktemp -d)
cp specs/tla/Wakes.tla specs/tla/Wakes.cfg specs/tla/Wakes_mutant.cfg "$scratch/"
cd "$scratch"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --output tla2tools.jar https://github.com/tlaplus/tlaplus/releases/latest/download/tla2tools.jar
java --version
sha256sum tla2tools.jar
```

Run the checks separately. For each normal config expect exit `0` and
`Model checking completed. No error has been found.`

```bash
java -cp tla2tools.jar tlc2.TLC -workers auto -config Wakes.cfg Wakes.tla
sed 's/ParkedCamera = TRUE/ParkedCamera = FALSE/' Wakes.cfg > Wakes-camera-off.cfg
java -cp tla2tools.jar tlc2.TLC -workers auto -config Wakes-camera-off.cfg Wakes.tla
```

For the mutant expect exit `12` and `Error: Invariant AtMostOneCall is violated.`
The trace goes from an Active call with an armed watch to `WatchFires` with
two open calls. Both configs check the same properties.

```bash
java -cp tla2tools.jar tlc2.TLC -workers auto -config Wakes_mutant.cfg Wakes.tla
```

The [TLA+ workflow](../../.github/workflows/tla.yml) runs each normal and mutant
pair on pull requests and pushes to `main` that touch the specs or mapped Rust
files. It also checks the camera-off variant of Wakes. The logs identify the
commit, Java runtime, jar digest and TLC verdicts.

## Wakes model and Rust owners

Wakes explores interleavings in one logical session slot with three wake
entries (one durable timer, a loop, and a file or presence watch). An admitted
wake opens the call in Idle or resumes the same session in Parked. Active
delivery preserves the call. `lastDelivery` records the origin and whether
it started or injected, with a toggling bit to distinguish consecutive wakes.
`GoIdle` and `Park` are held back while a loop is armed. Closing a session
drops its scoped entries and retains the timer.

The logical timer clock and the elapsed park counter each cap at four. The
park counter keeps advancing after the timer clock saturates. Weak fairness on
`Tick`, `ParkCap` and `TimerDue` checks progress for a parked session and an
armed durable timer. `cameraOn` models the local camera hold for a presence
watch. Both policy settings are checked while owner confirmation is pending.
The bounds abstract real durations, queueing, timer persistence, shutter and
sensor behavior, and media transport.

Paths below are under `crates/`. Planned owners refer to the
[implementation plan](../../docs/superpowers/plans/2026-12-09-wakes-loops-media-bus.md).

| Model | Rust path | Role |
| --- | --- | --- |
| `WakeWord`, `StartSession`, `EndSession` | `echo-bridge/src/bridge_endpoint/{voice.rs,remote_start.rs}` | Current admission and end requests |
| `OpenCall`, `CloseTo` | `echo-bridge/src/bridge_voice/controls/world/session.rs`, `echo-sub-call/src/**` | Current call effects and lifecycle reducer |
| `DeliverWake`, `InjectWhileActive` | `echo-bridge/src/bridge_codex/call_text/**`, `echo-bridge/src/bridge_wake/**` | Current text delivery and planned wake inbox (Task 3) |
| `Tick`, `TimerDue`, `LoopTick`, `WatchFires`, `Arm`, `Cancel` | `echo-core-api/src/timers.rs`, `echo-sub-timers/src/**`, `echo-svc-cron/src/**`, `echo-config/src/config_wakes/**` | Current timer events and reducer, planned cron and wake limits (Tasks 5–7) |
| `GoIdle`, `Park`, `ParkCap`, `EndSession` | `echo-core-api/src/session.rs`, `echo-sub-session/src/**`, `echo-bridge/src/bridge_wake/**`, `echo-config/src/config_wakes/**` | Session events and idle rules, planned park transitions and cap (Task 18) |
| `cameraOn`, presence `WatchFires` | `echo-bridge/src/bridge_endpoint/snapshot/**`, `echo-svc-cron/src/**`, `echo-bridge/src/bridge_wake/**` | Current camera stream and planned presence hold (Task 19) |
| Wake and session trace observations | `echo-bridge/src/bridge_trace.rs` | Bridge trace writer |

## Trace validation scenarios

These are candidates for trace validation as their owners land. The Wakes
checks run on the model. Trace conversion and comparison are separate work.

| Scenario | Owner | Transition to compare |
| --- | --- | --- |
| `wake-remote-idle.yaml`, `wake-remote-live.yaml` | Task 3 | Remote start opens a call from Idle or injects into Active |
| `wake-timer-durable.yaml` | Task 5 | A durable timer survives restart and fires once |
| `wake-loop-alarm.yaml`, `wake-loop-capped.yaml` | Task 6 | Loop ticks keep Active until stop or cap |
| `wake-watch-file.yaml` | Task 7 | A file watch fires once |
| `wake-parked-file.yaml` | Task 18 | Park and resume with the same session ID |
| `wake-presence-back.yaml`, `wake-loop-until-looking.yaml` | Task 19 | Presence resumes a parked session or ends a loop |

The existing [session-two-turns](../../tests/scenarios/session-two-turns.yaml)
simulation is the Task 26 regression for one run with two played replies.
