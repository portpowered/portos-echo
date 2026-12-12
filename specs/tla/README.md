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

Paths below are under `crates/`. Paths that start `portos-rs:` are under
portos-rs's `crates/`, at the revision the root `Cargo.toml` pins (ADR 0046).
Planned owners refer to the
[implementation plan](../../docs/superpowers/plans/2026-12-09-wakes-loops-media-bus.md).

| Model | Rust path | Role |
| --- | --- | --- |
| `WakeWord`, `StartSession`, `EndSession` | `echo-bridge-endpoint/src/bridge_endpoint/{voice.rs,remote_start.rs}`, `echo-bridge-wake/src/bridge_wake/admission/**` | Current admission and end requests |
| `OpenCall`, `CloseTo` | `echo-bridge-world/src/bridge_world/session.rs`, `echo-sub-call/src/**` | Current call effects and lifecycle reducer |
| `DeliverWake`, `InjectWhileActive` | `echo-bridge-codex/src/bridge_codex/call_text/**`, `echo-bridge-wake/src/bridge_wake/**` | Current text delivery and planned wake inbox (Task 3) |
| `Tick`, `TimerDue`, `LoopTick`, `WatchFires`, `Arm`, `Cancel` | `portos-rs:portos-timers/src/**`, `echo-sub-timers/src/**`, `portos-rs:portos-cron/src/**`, `echo-svc-cron/src/**`, `echo-config/src/config_wakes/**` | Current timer events and reducer, planned cron and wake limits (Tasks 5–7) |
| `GoIdle`, `Park`, `ParkCap`, `EndSession` | `portos-rs:portos-session/src/{model,reducer}.rs`, `portos-rs:portos-session/src/reducer/**`, `echo-bridge-wake/src/bridge_wake/**`, `echo-config/src/config_wakes/**` | Session events and idle rules, planned park transitions and cap (Task 18) |
| `cameraOn`, presence `WatchFires` | `echo-bridge-wake/src/bridge_camera/**`, `portos-rs:portos-cron/src/presence.rs`, `echo-bridge-wake/src/bridge_wake/**` | Current camera stream and planned presence hold (Task 19) |
| Wake and session trace observations | `echo-bridge-world/src/bridge_trace.rs` | Bridge trace writer |

## Run Reply

From the repository root on Linux with Java 21 and Bash, use a fresh scratch
directory with the official TLC jar.

```bash
scratch=$(mktemp -d)
cp specs/tla/Reply.tla specs/tla/Reply.cfg specs/tla/Reply_mutant.cfg "$scratch/"
cd "$scratch"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --output tla2tools.jar https://github.com/tlaplus/tlaplus/releases/latest/download/tla2tools.jar
java --version
sha256sum tla2tools.jar
```

Run each configuration separately. The base exits `0` and reports
“Model checking completed. No error has been found.”

```bash
java -cp tla2tools.jar tlc2.TLC -workers auto -config Reply.cfg Reply.tla
java -cp tla2tools.jar tlc2.TLC -workers auto -config Reply_mutant.cfg Reply.tla
```

The mutant exits `12` and reports
“Error: Invariant DelayedReceiptNeverCompletesReplacement is violated.”
It permits `CutSettled` while Listening to claim that reply playback started.
The settlement adds cut debt without a device event. The replacement's
`Played` consumes that debt and leaves its own receipt waiting.

### Reply model and Rust owners

Reply explores one duplex run, two user cut opportunities, up to three reply
generations, a pacer queue of zero to two frames, and timers of up to four
logical ticks. One in-flight frame can outlast a cut. The pacer checks its
generation on admission and carries that tag through the FIFO and staging.
A full FIFO evicts its oldest frame on an accepted push. Audible input can
reset the barge-in quiet timer even when forwarding is held and both the
receive slot and FIFO are full. Continued audible input lets the attempt
expire without a cut. `PacerFramesMatchReply` checks the queued and staged
tags, and `FullQueueCanStillObserveAudio` checks that an audible arrival can
reset quiet at capacity while barge-in is armed.

The device FIFO records which play emitted each acknowledgment. The session
attributes acknowledgments using earcon ownership and its cut-receipt count.
Settling a cut adds debt only when reply playback started and the session
still awaits its acknowledgment. TLC compares the session's attribution to
the device FIFO.

The closure property assumes fair progress of reply completion, pacer drain,
the speaker outcome and receipt consumer, timers, and capture cleanup.
The model abstracts PCM, transport timing, and provider behavior. A base
counterexample requires a replay against the mapped Rust owner before it can
be classified as a runtime finding.

| Model | Rust path under `crates/` | Role |
| --- | --- | --- |
| `ReplyStart`, `ReplyEnd`, `SpeechSign`, `SpeechEnd` | `echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs`, `portos-rs:portos-session/src/reducer/turn.rs` | Apply ordered Realtime notices and hand off speech to the floor |
| `Cut`, `CutSettled`, `DeliverPlayed` | `portos-rs:portos-session/src/reducer/{barge,run}.rs`, `echo-bridge-voice-session/src/bridge_voice/{bridge_voice.rs,voice_source.rs,controls/voice_listen.rs}` | Spend one turn's cut, report whether reply playback started, and consume delayed receipt debt |
| `CallAudio`, `QueueFrame`, `StageFrame`, `SendFrame`, `StopOutput` | `echo-bridge-codex/src/bridge_codex/call_audio.rs`, `echo-bridge-voice-session/src/bridge_voice/voice_source.rs`, `echo-sub-pacer/src/{lib,ring}.rs` | Fence receive generations, observe audibility before queue push, evict the oldest frame at capacity, stage PCM, and drain the admitted tail |
| `EarconStart`, `PlayStart`, `DevicePlayed`, `PlayFailed` | `echo-bridge-voice-session/src/bridge_voice/{earcon/earcon.rs,bridge_voice.rs}`, `echo-wyoming/src/wyoming_session.rs` | Serialize speaker operations and deliver a single terminal outcome |
| `BargeTick`, `BargeExpires`, `HandBack`, `WaitTick` | `portos-rs:portos-session/src/reducer/{barge,wait}.rs` | Apply logical quiet, barge, idle, and hand-back waits |
| `BeginClose`, `CaptureEnded`, `FinishClose` | `portos-rs:portos-session/src/reducer/run.rs`, `echo-bridge-voice-session/src/bridge_voice/voice_session.rs` | End the device run, drain capture, and record closure |

The [two-turn simulation](../../tests/scenarios/session-two-turns.yaml) exercises
one admitted run through the regular reply, pacer, and Wyoming paths. It checks
two played replies, one explicit Wyoming end command after idle expiry, and
zero bridge errors.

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

## Run Admission

Use the Linux and Java setup above. From the repository root, copy the model
and both configs into a fresh directory. Run the TLC commands separately.

```bash
repo=$PWD
work=$(mktemp -d)
jar="$scratch/tla2tools.jar"
mkdir "$work/model"
cp specs/tla/Admission.{tla,cfg} specs/tla/Admission_mutant.cfg "$work/model/"
cd "$work/model"
java -cp "$jar" tlc2.TLC -workers auto -config Admission.cfg Admission.tla
java -cp "$jar" tlc2.TLC -workers auto -config Admission_mutant.cfg Admission.tla
cd "$repo"
```

The normal config exits 0 and prints
“Model checking completed. No error has been found.” The mutant exits 12
with “Error: Invariant NoLeakedRun is violated.” Its shortest witness has
a device capture queued under a live reservation, followed by a clock
deadline and the old refusal path leaving the queued run unowned.

The two start jobs and two end jobs can interleave with one voice owner,
a router and its device peer. The logical clock measures half-second ticks
in phases of up to four. The text, mic, capture, screen and end windows
are respectively 16, 5, 4, 24 and 2 ticks. The text window models the
internal admission deadline in code. Program plan section 9 still says
one second for the text reply, while the existing component fixture
exercises a three-second setup. This scenario exercises mic admission.

| Model action | Rust owner |
| --- | --- |
| Start and end jobs, reply deadlines and outcomes | `crates/echo-bridge-endpoint/src/bridge_endpoint/voice.rs`, `remote_start.rs` |
| Capture reservation, deadline and refusal cleanup | `crates/echo-bridge-voice/src/bridge_voice/recovery/remote_admission.rs` |
| Correlated pipeline admission | `crates/echo-wyoming/src/wyoming_route.rs` |
| Lifecycle and command audit | `crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs`, `crates/echo-bridge-endpoint/src/bridge_endpoint/commands.rs` |

### Admission trace replay

| Sim scenario | Observation |
| --- | --- |
| [remote-admission-start-end](../../tests/scenarios/remote-admission-start-end.yaml) | One remote mic start and explicit end, two correlated replies, one terminal session report, one device run closed |

Run from the repository root with Python 3.12 and the same-head Linux
binaries. Repeat the run, conversion and TLC check for each scenario
listed in the table using fresh output directories.

```bash
make sim-prereqs
bin="${CARGO_TARGET_DIR:-target}/debug"
"$bin/echo-lab" validate tests/scenarios/remote-admission-start-end.yaml
"$bin/echo-lab" run tests/scenarios/remote-admission-start-end.yaml --driver sim \
  --bridge "$bin/echo-bridge" --out "$work/remote-admission-start-end"
python3.12 specs/tla/trace/admission.py \
  "$work/remote-admission-start-end/session.trace.jsonl" "$work/replay"
cp specs/tla/Admission.tla "$work/replay/"
cd "$work/replay"
java -cp "$jar" tlc2.TLC -workers auto -config AdmissionReplay.cfg AdmissionReplay.tla
cd "$repo"
```

The scenario asserts the Port OS command and reply IDs, the session ID
used by the end command and terminal report, and zero open device runs
before shutdown. The bridge trace carries one run ID on its lifecycle rows
and the redacted command names, codes and durations on its audit rows.
The converter checks unique attribution in this single-run journey and
validates reply durations before projecting lifecycle and command outcomes
in file order. The model allows a successful mic start reply from the capture
deadline (four half-second ticks) through the mic deadline (five ticks), so its
`duration_ms` must be 2,000–2,500 inclusive. An explicit end can reply in
0–1,000 ms inclusive. The converter normalizes the correlated run and its
command pair to the model's job labels. Gateway IDs and the hidden router
queue remain outside the trace projection.

The replay succeeds only when TLC reports exit 12 and
“Error: Invariant ReplayPending is violated.” That marker means a normal
model execution consumed the entire sequence with each next observed
action matching the trace. A completed search without the marker rejects
the replay.

For the missing-row control, remove `wyoming.run_ended` from a scratch
copy of the JSONL and convert to a fresh path. Expect exit 2 with the
missing event and run ID. For the timing control, change only `duration_ms`
on the successful `start-session` audit row to `0` in another scratch copy.
Expect exit 2 with `start-session duration_ms must be an integer in 2000..2500`
and no replay files. For the order control, copy the replay directory and
move its `wyoming-end` entry ahead of `wyoming-open` in `Observed`. TLC
must complete without the `ReplayPending` marker.
