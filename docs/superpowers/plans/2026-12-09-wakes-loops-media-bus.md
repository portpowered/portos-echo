---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: proposal; waiting on the owner's review
---

# Wakes, loops and the media bus: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or
> superpowers:executing-plans to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.
> In this repository the coordinator runs each task as a factory lane (`docs/program/coordinator.md`). The task text
> is the lane payload. Tasks 1, 2, 4, 16 and 26 are the coordinator's own work: contracts, a second repository, the
> device checks, and the model-checking setup.

**Goal:** Port OS, timers, in-session loops, watchers and any part of the Echo can wake the agent, or reach the
session that is already live. The delegate can play audio over the voice, show and edit photos, upload them to
Notion, and show the owner's camera on screen. The session machines this touches are model-checked, and the four
state-machine bugs the survey confirmed are fixed first (Part 2).

**Architecture:**

- **One wake inbox.** Every wake goes through it. It injects into the live call, or starts a session.
- **Port OS.** `assistant-session/start-session` gains delivery into a live session and an optional `context`.
- **Cron service.** A new service crate, `echo-svc-cron`, owns timers, schedules, loops and watchers. It posts
  "due" events into World; the `echo-sub-timers` reducer turns them into wake commands.
- **Media.** A frame bus is the only camera-stream owner. A mixer is the only speaker owner, and ducks clips under
  the voice. Pictures are files under `<home>/media`, served by the screen server.
- **Photo edit.** Uses Codex's built-in `image_gen.imagegen`.
- **Remote viewers** (`rtc-session` `SHARED`, spec 4.9) get their own plan later; see Task 17.
- **State machines** (Part 2). Exhaustive Rust tests guard the pure reducers, with each reducer's `check` as the
  oracle. TLA+ specs under `specs/tla/`, checked by TLC on hosted CI, guard the machines with several concurrent
  actors: wakes and park first, then remote admission, then reply and cut.

**Tech stack:**

- Rust: echo-contracts, echo-screen-contract, echo-core-api, echo-config, echo-svc-cron (new), echo-sub-timers,
  echo-sub-session, echo-bridge, echo-screen-server, echo-lab.
- `jiff` for time zones and `symphonia` for clip decoding. Both are already in `Cargo.lock`.
- Java: the screen app's Camera2.
- TypeScript: the screen page.
- YAML scenarios.
- portos-backend: the capability interface schema and the `portos` plugin.

**Spec:** [docs/design/2026-12-09-wakes-loops-media-bus.md](../../design/2026-12-09-wakes-loops-media-bus.md).
Read it first. Where they differ, this plan says so under "Changes from the spec", and Task 15 updates the spec.
Part 2 argues from [the state-machine survey](../../design/2026-12-09-state-machines-tla.md); its bug numbers are
the survey's.

**Testing (owner, 2026-12-04):** verify each task on hosted CI with targeted runs, not pe-ci. pe-ci is only for
release builds and the device.

## Changes from the spec (coordinator's calls, 2026-12-09)

1. **Pictures live in `<home>/media/`, not `home/workspace`.**
   - Codex's image tool runs in the core and saves under `codex_home` (checked at `rust-v0.174.0`,
     `app-server/src/extensions.rs`). The core owns `<home>/media/`; the exec role's workspace belongs to the shell
     uid.
   - The core copies each `savedPath` into `<home>/media/images/`.
   - The screen paths are `/media/photos/<name>` and `/media/images/<name>`.
2. **`image_generation` is a stable Codex feature, on by default,** and the app server installs it for OpenAI
   providers. Task 11 only proves it is on the Echo's thread. It enables it only if it is not.
3. **Clips decode through `symphonia`, WAV and MP3.**
   - `symphonia` 0.6 is already in `Cargo.lock`, so there is no new crate. The coordinator signs off its direct use
     here.
   - Ogg-Opus clips are a follow-up.
4. **Cron expressions use our own five-field parser** (minute, hour, day of month, month, day of week; `*`, lists,
   ranges, steps), evaluated in an IANA zone with `jiff`. No cron crate is added. `jiff` reads Android's tzdata.
5. **The file watcher polls on the core tick** at 1 s, as the spec says. `notify` is not used.

## Diagrams

The session's states (spec section 4.10). Idle holds durable timers only. Active has the voice call open. Parked
has the call closed, with watches running on the Echo and nothing sent out. Task 26 model-checks this machine.

```mermaid
stateDiagram-v2
    Idle: Idle (durable timers only)
    Active: Active (call open)
    Parked: Parked (call closed)
    [*] --> Idle
    Idle --> Active: wake word, start-session, timer fires
    Active --> Parked: idle, only watches left
    Parked --> Active: watch fires, or wake word
    Active --> Idle: nothing armed, or explicit end
    Parked --> Idle: cancel, end-session, or 120 min cap
    note left of Active: stays Active on a loop tick or an injected wake
    note right of Parked: stays Parked on a presence sample or a poll
```

Parking, step by step. While Active, audio and frames go to OpenAI. While Parked, only the Echo works, and
nothing is sent.

```mermaid
flowchart TD
    ask["User asks; the runner arms a watch"] --> active["Active session<br/>voice call open"]
    active --> idle{"Call goes idle:<br/>only watches left?"}
    idle -- "no, a loop is armed" --> stay["Stays active"]
    idle -- yes --> parked["Parked<br/>call closed, camera local"]
    parked --> fires["Watch fires<br/>face seen, file, task"]
    parked --> ends["Session ends<br/>cancel or 120 min"]
    fires --> reopen["New call, same session<br/>the wake is the first message"]
    reopen -- "active again" --> active
```

## Global Constraints

### Platform, privacy and rules

- Linux is the only supported platform. Workers run tiers T0 to T4 only: never the Echo, the Ring, Notion,
  Port OS production or a real account.
- This repository is public. No secrets, account ids, serial numbers or personal details. Fixture images and audio
  are synthetic: generated gradients, tones and test patterns, never a photo of a person.
- Standing code rules: no `unwrap`, `expect`, `panic!` or `println!` outside tests; functions of at most 60 lines;
  files of at most 500 lines; **at most 10 files per module directory**.
  - `crates/echo-config/src`, `crates/echo-screen-server/src` and `crates/echo-bridge/src` already hold 10 files.
    New code there goes in a new module directory (`config_wakes/`, `media/`, `bridge_wake/` and so on).
- Tests use fake clocks (`tokio::time::pause`/`advance`, an injected clock, Playwright `page.clock`). No real sleep
  decides a pass. Assert values, not presence.
- A task's **Files** list names where its work lives; it is not an allowlist. A lane may make narrow edits to
  existing wiring that its named acceptance needs: module declarations, tool catalog registration and dispatch,
  trace writers, the idle supervisor, echo-lab sim journey registration and its oracle, and struct literals
  that a new field breaks (filled with defaults that keep current behaviour). It lists each such path in the PR
  body. Contracts, CI workflows and another lane's new modules are still off limits.

### Contracts and dependencies

- Contracts change only in the coordinator's own change (Tasks 1 and 2). A worker that finds it needs a contract
  change stops and reports.
- New dependencies: none outside `Cargo.lock`. `jiff` (0.2) and `symphonia` (0.6) are signed off here for
  `echo-svc-cron` and `echo-bridge`.
- A new crate adds its `lanes.toml` entry and the generated `Cargo.lock` change in the same lane.

### Wake inbox and Port OS

- `context` / `params`: at most 8192 bytes of serialized JSON, an object.
- The wake inbox queue holds 8. It delivers only at a turn boundary, never during user speech, and never cuts a
  reply.

### Cron service (`[wakes]` defaults)

- `max_durable = 32`, `max_session = 8`, `min_period_seconds = 5`, `loop_max_minutes = 30`,
  `missed_grace_seconds = 300`.
- The durable store is `<private>/cron/wakes.json`, written atomically (temp file, fsync, rename), mode 0600.
- Watcher polls: file 1 s, cloud task 15 s, presence 2 Hz. A watch's `timeout_seconds` is 10 to 7200.
- Parking: `park_max_minutes = 120`.
- The tool names, arguments, results and refusal codes are spec section 4.10, exactly. That section is the agent
  interface; a lane that wants to change it stops and reports.

### Media

- Mixer: 24 kHz mono s16, 20 ms (480-sample) frames. Duck −12 dB with 50 ms attack and 300 ms release, soft limit
  below full scale.
- Clip download: at most 10 MiB, and at most 10 minutes of decoded audio.
- Media files: `<home>/media/photos/` and `<home>/media/images/`, mode 0600. Files older than 24 h are removed; the
  total is capped at 64 MiB, oldest first.
- Frame bus: at most 5 frames a second for JPEG readers. Any shutter change or Unknown reading ends every
  subscription.

### Traces

- Wake text, params, image bytes, upload URLs and headers are never traced, logged or echoed in a tool result.
  Traces carry origins, ids, counts, sizes and hosts.
- New trace rows:
  - wakes: `wake.received`, `wake.delivered`, `wake.dropped`, `wake.missed`;
  - loops: `loop.started`, `loop.stopped`;
  - watchers: `watch.armed`, `watch.fired`;
  - audio: `clip.started`, `clip.ended`;
  - media: `media.saved`, `media.uploaded`.

### State machines (Part 2)

- A reducer's `check` is the oracle in every new reducer test. A sequence that breaks `check` is a finding:
  - fix it in the lane if the fix stays inside that reducer and is under 30 lines;
  - otherwise stop and report the shortest failing sequence.
- TLA+ specs live in `specs/tla/<Name>.tla` with `<Name>.cfg`.
  - TLC comes from the latest `tla2tools.jar` release. It runs on hosted CI only when `specs/tla/**` or a spec's
    mapped files change. No Cargo dependency is added.
  - Every spec ships with a mutant config (`<Name>_mutant.cfg`) that turns on a known bug. TLC must fail on it,
    which proves the invariant can bite.
  - Constants stay small: at most 2 sessions, 3 wakes and 2 turns, and clocks bounded at 4 ticks.

### Commits

- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **A wake while the user is speaking or a reply is playing.** It waits for the turn boundary. It never cuts the
   reply, and the user's speech is not lost. Pinned in Task 3 (`inject_waits_for_turn_boundary`).
2. **Bridge restart with durable timers armed, including one due during the downtime.**
   - A timer less than 300 s late fires once.
   - An older timer is traced `wake.missed` and dropped.
   - A torn store file keeps the last good one.

   Pinned in Task 5.
3. **A loop whose tick turn takes longer than its period.** Ticks coalesce to one pending tick, never a backlog.
   The loop's cap still ends it even if the voice never calls `stop_loop`. Pinned in Tasks 3 and 6.
4. **The camera shutter closing mid-loop or mid-self-view.**
   - Every frame subscriber ends, the self-view hides, and `/camera/latest.jpg` answers 404.
   - Reopening needs a fresh Open reading.

   Pinned in Tasks 9, 10 and 13.
5. **Hostile paths and sizes from the model.** These are refused with nothing read, written or sent:
   - `../`, absolute paths outside `<home>/media`, and symlinks out of the roots, in `play_audio`, `upload_file`,
     `screen_render` and the `/media` route;
   - an 11 MiB clip URL;
   - a 9 KiB `context`.

   Pinned in Tasks 1, 8, 10 and 12.

---

### Task 1: Contract: `start-session` delivers into a live session and takes `context` (coordinator)

**Files:**

- Modify (portos-backend, in Task 4's change, not this lane):
  - `api/ci/assistant-session/1.0/messages/AssistantSessionInterfaceStartSessionMessage.yaml`
  - `.../AssistantSessionInterfaceStartSessionResponseMessage.yaml`
  - then the generated outputs (`make` targets of that repository); the published reference updates from them.
- Modify (portos-echo; the lane `el-wake-contracts` does only this side):
  `crates/echo-contracts/src/endpoint/session.rs`, `crates/echo-contracts/src/endpoint/wire.rs`
  (the `start-session` row of the error table stays), `docs/design/2026-12-05-endpoint-commands.md` (the
  `assistant-session` table), and the existing `StartSession` literal in
  `crates/echo-bridge/src/bridge_a2ui/route.rs` (new fields set to `context: None`, `when_active: Deliver`, so
  behaviour is unchanged; Task 3 changes it later).
- Test: `crates/echo-contracts/tests/` (the endpoint contract tests next to the existing `StartSession` cases).

**Interfaces:**

- Produces:
  - `StartSession` gains two fields:

    ```rust
    pub struct StartSession {
        pub initial_text: Option<String>,
        pub listen: bool,
        pub reason: String,
        pub context: Option<serde_json::Map<String, serde_json::Value>>,
        pub when_active: WhenActive,
    }
    ```

    `context` is at most 8192 bytes when serialized. `when_active` defaults to `Deliver`.
  - `pub enum WhenActive { Deliver, Refuse }`, serialized `"DELIVER"` / `"REFUSE"`.
  - `StartSessionReply { session_id, state, delivery: Delivery }` with `pub enum Delivery { Started, Delivered }`,
    serialized `"STARTED"` / `"DELIVERED"`. `StartSessionReply::admitted(id, state)` keeps its signature and sets
    `Started`. Add `StartSessionReply::delivered(id, state)`.
  - `REMINDERS_PROVIDER = "reminders-provider"` and its four message pairs (create, list, update and delete
    reminders), mirrored from the Port OS 1.0 schema for Task 20 (verified 2026-12-10: the schema has exactly
    these four). The Port OS side already exists.
  - Port OS schema text for `start-session`: "Start a conversation on the device, or, while one is live, deliver
    `initialText` into it at its next turn. `whenActive: REFUSE` refuses instead. `context` is structured data
    given to the agent with the text and never spoken. A start without `initialText` is refused while busy, muted
    or disabled."

- [ ] **Step 1: Write the failing tests:**
  - `start_session_context_round_trips`: `{"reason":"r","initialText":"t","context":{"kind":"alarm"}}` decodes with
    `context["kind"] == "alarm"` and `when_active == Deliver`.
  - `start_session_context_over_8_kib_refused`: an object of 8193 serialized bytes fails, and the message names
    `context`.
  - `start_session_context_must_be_object`: `"context":[1]` fails.
  - `start_session_when_active_refuse_decodes`.
  - `start_session_unknown_key_refused`: `{"reason":"r","foo":1}` fails.
  - `start_reply_serializes_delivery`: `admitted("s1", Thinking)` gives
    `{"sessionId":"s1","state":"THINKING","delivery":"STARTED"}`, and `delivered(..)` gives `"DELIVERED"`.
- [ ] **Step 2: Run** `cargo test -p echo-contracts endpoint` and expect FAIL.
- [ ] **Step 3: Implement** the fields with `#[serde(rename_all = "camelCase", deny_unknown_fields)]`, as the
  struct has today. The Port OS schema YAML is Task 4's.
- [ ] **Step 4: Run** `cargo test -p echo-contracts -p echo-bridge` and expect PASS.
- [ ] **Step 5: Commit** `contracts: assistant-session start-session delivers into a
  live session and takes context`.

### Task 2: Contract: screen media paths, self-view, `Timer` and `CameraView` (coordinator)

**Files:**

- Modify:
  - `crates/echo-screen-contract/src/a2ui/validate.rs` (the `https` check at lines 235-246);
  - `crates/echo-screen-contract/src/lib.rs` (`ScreenFrame`, next to `hide_clock` at line 126);
  - `crates/echo-screen-contract/src/a2ui/component.rs` and `echo.rs` (two Echo-catalog components).
- Test: `crates/echo-screen-contract/tests/screen_a2ui.rs` and the `ScreenFrame` contract tests.

**Interfaces:**

- Produces:
  - **Local image URLs.** `fn local_media(url: &str) -> bool` accepts exactly:
    - `/camera/latest.jpg`;
    - `/media/photos/<name>` and `/media/images/<name>`, where `<name>` matches `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`
      and is not `.` or `..`.

    `Image` and `Gallery` items accept these or `https://`. `Video` and `AudioPlayer` stay `https://` only.
  - `pub struct SelfView { pub visible: bool, pub corner: Corner, pub size: SelfViewSize }`.
    - `Corner` is `TopLeft | TopRight | BottomLeft | BottomRight`.
    - `SelfViewSize` is `Small | Medium` (240x180 and 320x240 dp).
    - `ScreenFrame.self_view: Option<SelfView>` is `#[serde(default, skip_serializing_if = "Option::is_none")]`.
  - Echo catalog component `Timer { label: DynamicString, ends_at_ms: DynamicNumber, action: Option<Action> }`,
    whose action is the stop button.
  - Echo catalog component `CameraView { corner: Corner, size: SelfViewSize }`. It only reserves a rectangle and
    carries no URL.
  - `NAMES` grows by two. The route declaration's `supportedComponents` follows from it.
  - The screen app's `stream` event gains `look_hz: Option<u8>` (1 to 10) and `frames: bool` (default `true`),
    next to the follow-user design's `look` flag. If that flag has not landed, this change adds it too.
    `frames: false` means look samples only, with no JPEG (spec section 4.10, presence).

- [ ] **Step 1: Write the failing tests:**
  - `image_accepts_local_media_paths`: the three shapes pass.
  - `image_refuses_other_local_paths`: these are refused with `Code::Url`:
    - `/media/photos/../x`, `/media/x.jpg`, `/media/photos/`;
    - `/events`, `file:///x`, `//host/x`;
    - `/media/photos/a/b.jpg`.
  - `video_still_https_only`: a `Video` with `/media/images/a.mp4` is refused.
  - `screen_frame_self_view_round_trips`, and `screen_frame_without_self_view_omits_key` (so older pages are
    unchanged).
  - `timer_and_camera_view_in_names`, and a `NAMES` count assertion updated from 21 to 23.
- [ ] **Step 2: Run** `cargo test -p echo-screen-contract` and expect FAIL.
- [ ] **Step 3: Implement.** The generated page types (`web/screen`) are regenerated, never hand-edited.
- [ ] **Step 4: Run** `cargo test -p echo-screen-contract` and the page type check (`tsc --noEmit` in
  `web/screen`). Expect PASS.
- [ ] **Step 5: Commit** `contracts: local media paths, self-view, Timer and CameraView`.

### Task 3: The wake inbox, and `start-session` onto it

**Files:**

- Create: `crates/echo-bridge/src/bridge_wake/mod.rs`, `inbox.rs`, `text.rs`, `tests.rs`.
- Modify:
  - `crates/echo-bridge/src/bridge_endpoint/voice.rs` (`start_refusal` at 306-318: a live session with
    `initial_text` and `when_active == Deliver` is no longer refused; it goes to the inbox);
  - `crates/echo-bridge/src/bridge_endpoint/remote_start.rs` (the `delivered` reply);
  - `crates/echo-bridge/src/bridge_a2ui/route.rs` (`route` and `start` call the inbox);
  - `crates/echo-bridge/src/bridge_codex/call_text/mod.rs` (a queue of wakes in place of the single `text_pending`);
  - `crates/echo-bridge/src/bridge_trace` (the `wake.*` rows).
- Test: `bridge_wake/tests.rs`, `crates/echo-bridge/src/bridge_endpoint/voice_tests.rs`,
  `tests/scenarios/wake-remote-idle.yaml`, `tests/scenarios/wake-remote-live.yaml`, and the sim provider controls
  in `crates/echo-lab/src/lab_run/sim/session/provider.rs` and `provider.py`.

**Interfaces:**

- Consumes: Task 1's `StartSession.context`, `WhenActive` and `StartSessionReply::delivered`.
- Produces:
  - `Wake`:

    ```rust
    pub(crate) struct Wake {
        pub origin: WakeOrigin,
        pub text: String,
        pub params: Option<Map<String, Value>>,
        pub speak: bool,
        pub mode: WakeMode,
        pub loop_id: Option<WakeId>,
    }
    ```

    - `WakeOrigin` is `Portos | Timer | Schedule | Loop | Watch | Screen | Local`.
    - `WakeMode` is `InjectOrStart | InjectOnly`.
    - `WakeId(pub String)` is shared with Task 5.
  - `#[derive(Clone)] pub(crate) struct WakeInbox`, with
    `pub(crate) async fn post(&self, wake: Wake) -> Result<Delivered, WakeRefused>`.
    - `Delivered` is `{ session_id: String, via: Via }`, where `Via` is `Inject | Start`.
    - `WakeRefused` is `Busy | Muted | Disabled | NotReady | NoSession`. `NoSession` is for `InjectOnly` with no
      live call.
  - `pub(crate) fn wake_text(wake: &Wake) -> String` returns the text, then, when `params` is set, a blank line,
    `Parameters (for you, never read aloud):` and the params as pretty JSON in a fenced `json` block.
  - Live delivery is the existing `CallInbox`. Each queued wake becomes one `realtime_text_turn` on v2, or
    `appendText` plus a text turn on v3. `speak: false` sends the item without `response.create`.
  - Coalescing: a queued wake with the same `loop_id` replaces the older one in place.

- [ ] **Step 1: Write the failing tests.** These go in `bridge_wake/tests.rs`, with a fake call inbox, a fake remote
  admission and a paused clock:
  - `idle_wake_starts_a_session_with_params_block`: one start, whose `initial_text == wake_text(..)`, and
    `via == Start`.
  - `live_wake_is_injected_once`: the fake call sees exactly 1 item and 1 `response.create`, and `via == Inject`.
  - `inject_waits_for_turn_boundary`: with user speech open, nothing is sent. After `speech_stopped` and the reply's
    `played`, exactly 1 item is sent.
  - `silent_wake_sends_no_response`: `speak: false` sends 1 item and 0 `response.create`.
  - `ninth_wake_is_busy`.
  - `loop_tick_replaces_older_tick`: two queued wakes with `loop_id` `L` become 1 queued wake, with the newer text.
  - `inject_only_without_session_refused`: `Err(NoSession)`, and nothing starts.
  - `inject_only_dropped_at_session_end`: a `wake.dropped {reason: session_ended}` row.
  - `wake_text_formats_params`: exact string equality with a fixed params map.

  These go in `voice_tests.rs`, through the gateway test peer:
  - `start_session_while_live_is_delivered`: the reply has the live `sessionId` and `delivery == "DELIVERED"`.
  - `start_session_while_live_refuse_keeps_busy`: `whenActive: REFUSE` gives the error dispatch with
    `ENDPOINT_BUSY`.
  - `start_session_without_text_while_live_is_busy`.
- [ ] **Step 2: Run** `cargo test -p echo-bridge bridge_wake bridge_endpoint` and expect FAIL.
- [ ] **Step 3: Implement.** The A2UI route keeps its current behaviour through `WakeOrigin::Screen`; its existing
  tests in `bridge_a2ui/tests/` must pass unchanged. Add the sim provider controls `remote_start {text, context}`
  and `expect_items {count}`, and write the two scenarios:
  - `wake-remote-idle.yaml` expects `wake.delivered {origin: portos, via: start}` and a spoken reply containing the
    text;
  - `wake-remote-live.yaml` expects `run.started`, then a `say`, then `remote_start`, then
    `wake.delivered {via: inject}`, then exactly 2 `reply.played`, with no `reply.cut`.
- [ ] **Step 4: Run** `cargo test -p echo-bridge`, `echo-lab run tests/scenarios/wake-remote-idle.yaml --driver sim`
  and the same for `wake-remote-live.yaml`. Expect PASS, with the trace lines above.
- [ ] **Step 5: Commit** `feat(bridge): one wake inbox; start-session delivers into a live session`.

### Task 4: Port OS: "tell my Echo" and the alarm flow (coordinator, portos-backend)

**Files:**

- Modify: the `assistant-session` 1.0 `start-session` message and response schemas and their generated outputs
  (moved here from Task 1 on 2026-12-10, so each repository's change stays in that repository).
- Modify: `plugins/portos/skills/connected-home/SKILL.md` (one paragraph: to message a voice assistant, use
  `assistant-session/start-session` with `initialText`, `listen: false` for a notice, and `context` for data).
- Create:
  - `plugins/portos/hooks/notify-voice-assistant.*`: an opt-in Claude Code Stop hook. It sends one `start-session`
    to the route named by `PORTOS_NOTIFY_ROUTE`, and does nothing when that is unset.
  - A documented flow template (scheduler → endpoint-dispatch `start-session` with `context: {kind: "alarm",
    label}`) in the Port OS docs' flows guide.

**Interfaces:**

- Consumes: Task 1's schema.

- [ ] **Step 1:** That repository's plugin tests check the hook in two cases:
  - with `PORTOS_NOTIFY_ROUTE` unset, it exits 0 and sends nothing;
  - set against its local fake, it sends exactly one `start-session` with `listen: false`.
- [ ] **Step 2:** Run that repository's plugin and docs checks, and expect PASS.
- [ ] **Step 3: Commit** in portos-backend.

### Task 5: `echo-svc-cron`, the timers reducer and the timer tools

**Files:**

- Create:
  - `crates/echo-svc-cron/` (`Cargo.toml`, `src/lib.rs`, `entry.rs`, `cron_expr.rs`, `store.rs`, `due.rs`,
    `tests/`);
  - its `lanes.toml` entry (`kind = "lib"`);
  - `crates/echo-config/src/config_wakes/mod.rs` with tests;
  - `crates/echo-bridge/src/bridge_wake/cron.rs` (the service task and the four tools).
- Modify:
  - `crates/echo-core-api/src/timers.rs` and `lib.rs` (`EventKind::Timers`, `Event::Timers`, `Command::Timers`, the
    `CommandKind` entries);
  - `crates/echo-sub-timers/src/lib.rs` and `tests.rs`;
  - `crates/echo-bridge/src/bridge_voice/controls/world/mod.rs` (apply `TimersCommand`);
  - `crates/echo-bridge/src/bridge_trace.rs` (the World ticker re-arms on any reducer's deadline, not only on trace
    activity);
  - `crates/echo-bridge/src/bridge_voice/controls/voice_tools.rs` (specs and routing);
  - `crates/echo-delegation/src/codex_dispatch/catalog.rs` (reserved names).
- Test: the crate's `tests/`, `echo-sub-timers/src/tests.rs`, and `tests/scenarios/wake-timer-durable.yaml`.

**Interfaces:**

- Consumes: Task 3's `WakeInbox::post`, `Wake`, `WakeId`.
- Produces:
  - In `echo-svc-cron`, which has no subsystem or service dependencies (rule R6) and an injected clock:
    - `pub enum Scope { Session, Durable }`.
    - `pub enum Kind`:

      ```rust
      pub enum Kind {
          At(jiff::Timestamp),
          Every { period: Duration, max_fires: Option<u32>, until: Option<jiff::Timestamp> },
          Cron { expr: CronExpr, tz: jiff::tz::TimeZone, max_fires: Option<u32>, until: Option<jiff::Timestamp> },
          Watch(WatchSpec),
      }
      ```

      `WatchSpec` is defined in Task 7. In this task it is a placeholder variant, refused by `arm`.
    - `pub struct Entry`:

      ```rust
      pub struct Entry {
          pub kind: Kind,
          pub scope: Scope,
          pub prompt: String,
          pub params: Option<Map<String, Value>>,
          pub label: Option<String>,
      }
      ```

    - `pub struct Cron<S: Store>`, with:
      - `fn load(store: S, limits: Limits, now: Timestamp) -> (Self, Vec<Missed>)`;
      - `fn arm(&mut self, entry: Entry, now: Timestamp) -> Result<WakeId, CronError>`;
      - `fn cancel(&mut self, id: &WakeId) -> bool`;
      - `fn cancel_session(&mut self) -> u32`;
      - `fn list(&self) -> Vec<EntryView>`;
      - `fn next_due(&self) -> Option<Timestamp>`;
      - `fn take_due(&mut self, now: Timestamp) -> Vec<Due>`.
    - `Due` is `{ id, prompt, params, scope, loop_id: Option<WakeId> }`.
    - `CronError` is `TooMany | PeriodTooShort | InPast | BadExpr(String) | BadZone | Store`.
    - `pub trait Store { fn read(&self) -> Result<Option<Vec<u8>>, StoreError>; fn write(&self, bytes: &[u8]) ->
      Result<(), StoreError>; }`, with a `FileStore` that writes atomically with mode 0600.
    - `CronExpr::parse(&str) -> Result<CronExpr, CronError>` and
      `CronExpr::next_after(&self, at: Zoned) -> Option<Zoned>`.
  - In `echo-core-api`:
    - `TimersEvent::Due { id: WakeIdRef, session: bool }` and `TimersEvent::SessionEnded`;
    - `TimersCommand::DeliverWake { id }` and `TimersCommand::CancelSession`.
  - In `echo-config`: `[wakes]` with the Global Constraints defaults (`max_durable`, `max_session`,
    `min_period_seconds`, `loop_max_minutes`, `missed_grace_seconds`). A value outside 1..=4× the default is
    refused.
  - The runner tools `set_timer`, `set_schedule`, `update_wake`, `list_wakes` and `cancel_wake`, with the
    arguments, results and refusal codes of spec section 4.10.
    - `set_timer` takes exactly one of `at` and `in_seconds`.
    - The voice gets `set_timer`, `list_wakes` and `cancel_wake` as realtime client tools, next to
      `show_emotion`. Its `set_timer` prompt defaults to `Timer "<label>" is done.`
    - Results are JSON. `due` and `next` are local times with the zone, and `in` is a spoken-length duration.
  - `wake_text` gains the section 4.10 header line, and the `fired` params key for a watch's facts.
  - Add tests `update_wake_replaces_prompt_keeps_due`, `refusal_has_code_and_reason` (one per code) and
    `voice_client_tools_are_four` (with Task 6's `stop_loop`).

- [ ] **Step 1: Write the failing tests** (crate tests with an in-memory `Store` and fixed `Timestamp`s):
  - `in_seconds_fires_once_at_due`;
  - `cron_every_weekday_7am_london`: `0 7 * * 1-5` from a Friday 08:00 gives Monday 07:00 `Europe/London`;
  - `cron_dst_gap_skips_to_next_valid`: `30 1 * * *` in `America/New_York` on the spring-forward day gives the next
    day 01:30;
  - `cron_dst_repeat_fires_once`: a 01:30 that occurs twice fires once;
  - `cron_expr_rejects`: 6 fields, `61 * * * *`, `*/0 * * * *`;
  - `period_below_5s_refused`; `thirty_third_durable_refused`; `ninth_session_refused`;
  - `restart_reloads_durable_drops_session`;
  - `missed_under_grace_fires_once`: 299 s late gives 1 `Due` at load;
  - `missed_over_grace_reported`: 301 s late gives 0 `Due` and 1 `Missed`;
  - `torn_store_keeps_last_good`: a write of half the bytes followed by a crash before rename, then `load` returns
    the previous entries;
  - `cancel_session_keeps_durable`.

  Reducer tests in `echo-sub-timers/src/tests.rs`, under `PausedClock`:
  - `due_emits_one_deliver_wake`;
  - `session_end_emits_cancel_session`;
  - `next_deadline_is_earliest_due`.

  Ticker test in `crates/echo-bridge/src/bridge_trace.rs` tests, paused clock (survey item 14):
  - `ticker_fires_a_timers_deadline_with_no_trace_activity`: arm a timer 60 s out and enqueue no trace row.
    `advance(60 s)` gives exactly 1 `core_tick`.
  - `ticker_takes_an_earlier_deadline_armed_while_sleeping`: sleep toward 60 s, arm 10 s, then `advance(10 s)`.
    That gives 1 tick at 10 s.

  The ticker loop waits on `tick_needed` only when `core_deadline()` is `None`. Otherwise it `select!`s that notify
  against `sleep_until(deadline)`, so a new, earlier deadline re-arms the sleep.
- [ ] **Step 2: Run** `cargo test -p echo-svc-cron -p echo-sub-timers -p echo-config` and expect FAIL.
- [ ] **Step 3: Implement.** The bridge's service task sleeps until `next_due` under Tokio's clock (paused in
  tests), posts `TimersEvent::Due`, and carries out `DeliverWake` with `WakeInbox::post`:
  - origin `Timer` or `Schedule`;
  - mode `InjectOrStart`;
  - text: the stored prompt plus `"(set <local time>, label <label>)"`.

  A missed fire is traced `wake.missed`. Scenario `wake-timer-durable.yaml`:
  1. the provider calls `set_timer {in_seconds: 600}`;
  2. `restart`;
  3. `advance_clock 600`;
  4. expect `wake.delivered {origin: timer, via: start}`, with the stored prompt in the new session's first text.
- [ ] **Step 4: Run** the crate and bridge tests, and the scenario with `--driver sim`. Expect PASS.
- [ ] **Step 5: Commit** `feat: echo-svc-cron and agent timers`.

### Task 6: Loops that hold their session

**Files:**

- Modify:
  - `crates/echo-bridge/src/bridge_wake/cron.rs` (`start_loop`, `stop_loop`);
  - `crates/echo-core-api/src/session.rs` (`SessionEvent::LoopHold { until: Option<Duration> }`);
  - `crates/echo-sub-session/src/wait.rs` and `lib.rs` (a hold keeps the run open past
    `session_listen_seconds` and `session_max_seconds`, up to `until`);
  - `crates/echo-bridge/src/bridge_codex/call_realtime/client.rs` and the client-tool list next to `show_emotion`
    (`crates/echo-bridge/src/bridge_voice/controls/voice_tools/emotion.rs:269`): voice-side `stop_loop` and
    `list_wakes`;
  - the A2UI owner (`crates/echo-bridge/src/bridge_a2ui/`): the `Timer` tile while a loop runs or a timer is
    armed, and its stop action.
- Test: `bridge_wake/tests.rs`, the `echo-sub-session` tests, `tests/scenarios/wake-loop-alarm.yaml` and
  `wake-loop-capped.yaml`.

**Interfaces:**

- Consumes: Task 5's `Kind::Every`, `Cron::cancel_session` and `Due.loop_id`; Task 3's coalescing; Task 2's
  `Timer`.
- Produces:
  - `start_loop {label, every_seconds: int ≥ 5, prompt, params?, max_minutes?: 1..=30, max_fires?, until?:
    Condition}`, always `Scope::Session`, returning `{id, label, every}`.
    - The condition shape is spec section 4.10. In this task `until` accepts only `file` and `cloud_task`; Task 19
      adds `presence`.
    - A loop whose `until` fires stops with `by: condition`.
  - `stop_loop {id?}`: with no id, it stops every loop in the session. It is offered to both the delegate and the
    voice.
  - The trace rows `loop.started {id, every_s}` and `loop.stopped {id, by: voice|delegate|cap|session|screen|
    portos}`.
  - A loop wake is `Wake { origin: Loop, mode: InjectOnly, speak: true, loop_id: Some(id) }`. Its text is the
    prompt plus "(tick N)".

- [ ] **Step 1: Write the failing tests:**
  - `loop_ticks_every_period`: 5 s period and paused clock; advancing 20 s gives exactly 4 `Due`.
  - `loop_holds_session_past_max`: with `session_max_seconds = 12` and a 60 s loop cap, the run is still open at
    30 s.
  - `loop_cap_ends_loop_and_releases_hold`: at `max_minutes`, `loop.stopped {by: cap}`, and the session then ends
    by its normal idle rules.
  - `session_end_stops_loops`: Port OS `end-session` gives `loop.stopped {by: portos}`.
  - `voice_stop_loop_client_tool`: the fake realtime provider calls `stop_loop` and the loop stops with
    `by: voice`.
  - `screen_stop_action_stops_loop`.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement,** and write the scenarios:
  - `wake-loop-alarm.yaml`: the provider starts a loop at 5 s and the voice calls `stop_loop` at tick 4. Expect
    exactly 4 `wake.delivered {origin: loop}` and `loop.stopped {by: voice}`.
  - `wake-loop-capped.yaml`: with `max_fires: 3` and no stop, expect exactly 3 ticks, `loop.stopped {by: cap}`,
    then `session.ended`.
- [ ] **Step 4: Run** the tests and both scenarios with `--driver sim`. Expect PASS.
- [ ] **Step 5: Commit** `feat(bridge): in-session loops`.

### Task 7: Watchers: file, cloud task and Port OS

**Files:**

- Create: `crates/echo-svc-cron/src/watch.rs` and its tests.
- Modify:
  - `crates/echo-bridge/src/bridge_wake/cron.rs` (the `watch` tool and the poll drivers);
  - `crates/echo-bridge/src/bridge_cloud/bridge_cloud.rs` (a read-only status call for the poller);
  - the Port OS subscription through the grant owner (`bridge_mcp`), for the `portos` source.
- Test: crate tests and `tests/scenarios/wake-watch-file.yaml`.

**Interfaces:**

- Consumes: Task 5's `Cron`, and Task 6's session scope.
- Produces:
  - `pub enum WatchSpec`:

    ```rust
    pub enum WatchSpec {
        File { path: PathBuf, on: FileChange },
        CloudTask { task_id: String },
        Portos { route: String, target: PortosTarget },
    }
    pub enum PortosTarget { Attribute { name: String, equals: Option<Value> }, Event { name: String } }
    ```

    `FileChange` is `Created | Modified | Removed`.
  - Watches are always `Scope::Session` and fire once.
  - The `watch {label, on: Condition, prompt, params?, timeout_seconds, speak?}` tool (spec section 4.10).
    - This task builds the `file`, `cloud_task` and `portos` sources. A `path` must resolve under
      `home/workspace` or `<home>/media`; anything else is refused with `outside_roots`.
    - `presence` is refused `unavailable` until Task 19.
  - The fired wake carries `{path, change}`, `{taskId, status}` or `{route, name, value}` under `params.fired`.
  - Add the test `portos_attribute_equals_fires`, with a fake Port OS subscription. Task 14 no longer adds the
    `portos` source.
  - Timeout fires the wake once with `{timedOut: true}`.

- [ ] **Step 1: Write the failing tests:**
  - `file_created_fires_once`: a temp dir and a fake 1 s poll; `poll(t0)` sees no file, then the file is
    created, then `poll(t1)` gives 1 `Due`, then `poll(t2)` gives 0.
  - `file_path_outside_roots_refused`: `../x` and `/etc/hosts`.
  - `cloud_task_terminal_fires`: a fake status sequence of running, running, completed gives 1 `Due` with
    `status == "completed"`.
  - `watch_timeout_fires_timed_out`.
  - `watch_cancelled_at_session_end`.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement,** and write the scenario `wake-watch-file.yaml`: the provider arms a file watch, then
  writes the file through exec. Expect 1 `watch.fired {source: file}` and 1 `wake.delivered {origin: watch}`.
- [ ] **Step 4: Run** and expect PASS.
- [ ] **Step 5: Commit** `feat: file and cloud-task watchers`.

**Amended 2026-12-11 (coordinator), after a plan question from the watch lane.**

**Why:** Port OS has no way to deliver a watched change to the Echo today.

- Its event subscriptions deliver only by webhook to a public HTTPS address, and they refuse localhost and
  private addresses.
- A route subscription delivers only messages of an interface the Echo declares.
- A public receiver on the Echo would widen what the Echo exposes, and this plan does not do that.

**So this task builds the `file` and `cloud_task` sources only:**

- `WatchSpec::Portos` and `PortosTarget` stay as written, and the condition schema keeps `portos`.
- Arming a `portos` watch is refused `unavailable`, the same way `presence` is.
- No `bridge_mcp` subscription is built. Drop that file from the list.
- Replace the test `portos_attribute_equals_fires` with `portos_watch_refused_unavailable`. That test arms
  `{source: portos, route, attribute}` and expects the refusal, with no entry stored.

The `portos` source returns as a later task once portos-backend offers a delivery that the Echo opens itself. The
delivery must:

- run over the Echo's existing Port OS connection;
- carry attribute changes and event occurrences, each with its route, name and value;
- be bound to the Echo's grant.

`decisions.md` (Open) records the request.

### Task 8: The mixer, `play_audio` and the alarm clip

**Files:**

- Create: `crates/echo-bridge/src/bridge_speaker/mod.rs`, `mixer.rs`, `clip.rs`, `alarm.rs`, `tools.rs`,
  `tests.rs`.
- Modify:
  - `crates/echo-bridge/src/bridge_voice/bridge_voice.rs` (lines 207-225: reply frames go through the mixer);
  - `crates/echo-bridge/src/bridge_voice/earcon/earcon.rs` (earcons become a mixer source);
  - `crates/echo-bridge/src/bridge_codex/call_audio.rs` (lip samples taken before the mix);
  - `crates/echo-bridge/Cargo.toml` (`symphonia` with the `wav` and `mp3` features);
  - wiring (narrow edits): the bridge module declaration and idle supervisor hook for the speaker owner; the tool
    catalog and local dispatch (`bridge_voice/controls/voice_tools.rs`, `Tools::catalog`, `local_catalog`, and
    `voice_tools/session_host.rs` `Session::call_tool`) for `play_audio` and `stop_audio`;
    `bridge_voice/voice_view.rs` `View::reply_completed` for `reply.quality.ducked_frames`; and the echo-lab sim
    journey table (`crates/echo-lab/src/lab_run/sim/session/`) and its oracle for `audio-clip-ducked`.
- Test: `bridge_speaker/tests.rs`, the earcon tests (unchanged expectations), and
  `tests/scenarios/audio-clip-ducked.yaml`.

**Interfaces:**

- Produces:
  - `pub(crate) struct Mixer`, with:
    - `fn add(&mut self, source: Source) -> ClipId`;
    - `fn stop(&mut self, id: Option<ClipId>)`;
    - `fn next_frame(&mut self, reply: Option<&[i16; 480]>) -> [i16; 480]`.

    This is a pure function of its inputs and gain state, so it is rendered in tests.
  - `Source` is `Clip(Decoded) | Alarm | Earcon(Earcon)`.
  - `Decoded { pcm: Arc<[i16]>, looping: bool, gain: f32 }`, at 24 kHz mono.
  - `pub(crate) fn decode(bytes: &[u8], limit: Duration) -> Result<Decoded, ClipError>` for WAV or MP3. It
    resamples with the existing `PcmResampler`.
  - Tools:
    - `play_audio {path?: string, url?: https string, volume?: 0.0..=1.0, loop?: bool}`, which returns
      `{clip_id}`;
    - `stop_audio {clip_id?}`.

    A `path` must be under `<home>/media` or `home/workspace`.
  - The alarm clip is a synthesized 880/1320 Hz pattern, 0.5 s on and 0.5 s off, looping. It is built like
    `earcon/waveform.rs`.
  - The device sees one playback stream. With no reply open, the mixer runs its own idle playback run, as the
    idle fanfare does.

- [ ] **Step 1: Write the failing tests** (render frames, no playback):
  - `clip_alone_plays_at_gain`: frame samples equal the clip's samples times the volume.
  - `reply_ducks_clip_minus_12db`: after 50 ms (3 frames) of reply, the clip's contribution is ×0.251, within
    ±1 LSB.
  - `release_returns_in_300ms`: 15 frames after the reply ends, the clip is at full gain.
  - `limiter_holds_full_scale`: a full-scale reply plus a full-scale clip never exceeds `i16::MAX`, and no sample
    wraps.
  - `barge_drops_reply_keeps_clip`: after a flush, the next frame holds only the clip.
  - `lips_measure_reply_only`: the lip analyser sees reply samples identical to the un-mixed reply.
  - `alarm_loops_until_stopped`.
  - `decode_refuses_oversize`: 11 MiB gives `ClipError::TooLarge` before decoding. A WAV of 10 min 1 s gives
    `TooLong`.
  - `play_audio_path_outside_roots_refused`.
  - `idle_clip_opens_own_run`: the `echo-link` fake sees `audio-start`, chunks, then `audio-stop` with no session.
- [ ] **Step 2: Run** `cargo test -p echo-bridge bridge_speaker earcon` and expect FAIL.
- [ ] **Step 3: Implement,** and write the scenario `audio-clip-ducked.yaml`: a clip starts, then `say`, then a
  reply. Expect `reply.played`, then `clip.ended {by: end}`, and `reply.quality` `ducked_frames > 0`. A barge
  during the reply leaves the clip running (`clip.ended` comes after `reply.cut`).
- [ ] **Step 4: Run** the bridge tests, the earcon tests and the scenario. Expect PASS. `make test-alloc` stays
  green; the mixer preallocates its frame buffers.
- [ ] **Step 5: Commit** `feat(bridge): mixer with ducking; play_audio and the alarm clip`.

### Task 9: The frame bus

**Files:**

- Create: `crates/echo-bridge/src/bridge_endpoint/snapshot/bus.rs` and `bus_tests.rs`.
  `snapshot/` has 8 files, so it stays within 10.
- Modify:
  - `snapshot/stream.rs` (`Newest` becomes the bus's view);
  - `crates/echo-bridge/src/bridge_vision/mod.rs` and `view.rs` (vision subscribes instead of starting the
    stream).
- Test: `bus_tests.rs`, plus the existing `bridge_vision/vision_tests.rs` and `resume_tests.rs`, unchanged.

**Interfaces:**

- Consumes: the existing `FrameSource for Camera`.
- Produces:
  - `pub(crate) struct FrameBus`, with:
    - `fn subscribe(&self, every: Duration) -> Result<FrameSub, CameraRefusal>`;
    - `fn newest(&self, max_age: Duration) -> Option<Arc<StreamFrame>>`.
  - `FrameSub::recv().await -> Option<Arc<StreamFrame>>`. It returns `None` when the bus ends the subscription:
    on a shutter change or a camera error.
  - The stream interval is the minimum asked, and never under 200 ms. The stream stops when the last `FrameSub`
    drops.

- [ ] **Step 1: Write the failing tests** (`FakeCamera`, paused clock):
  - `first_subscriber_starts_last_stops`: start count 1, stop count 1.
  - `interval_is_fastest_asked_floor_200ms`: subscribers asking 1 s and 100 ms get a stream at 200 ms.
  - `shutter_change_ends_all`: both subscriptions return `None`, and `newest` returns `None`.
  - `stalled_subscriber_drops_counted`: one reader stalls for 10 frames, the other receives all 10, and the
    stalled reader's `dropped == 9`.
  - `vision_uses_bus`: the vision tests pass with the bus as their source.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p echo-bridge snapshot bridge_vision` and expect PASS.
- [ ] **Step 5: Commit** `feat(bridge): one frame bus for every camera reader`.

### Task 10: Media files and the `/media` and `/camera/latest.jpg` routes

**Files:**

- Create:
  - `crates/echo-screen-server/src/media/mod.rs` and `tests.rs` (the routes);
  - `crates/echo-bridge/src/bridge_wake/media.rs` (the store: save, sweep, resolve).
- Modify:
  - `crates/echo-screen-server/src/screen_http.rs` (two routes in `router`, behind the pairing-token admission);
  - `crates/echo-bridge/src/bridge_endpoint/snapshot/own.rs` (save the frame and add `path` to the result).
- Test: `media/tests.rs`, `own_tests.rs`, and a render golden in `web/screen/tests/render-snapshots/` for an
  `Image` at `/media/photos/test.jpg`.

**Interfaces:**

- Consumes: Task 2's `local_media` and Task 9's `FrameBus::newest`.
- Produces:
  - `pub(crate) struct MediaFiles`, with:
    - `fn save_photo(&self, jpeg: &[u8], at: Timestamp) -> Result<MediaPath, MediaError>`, with names
      `p-<utc yyyymmddThhmmssZ>-<4 hex>.jpg`;
    - `fn save_image(&self, from: &Path) -> Result<MediaPath, MediaError>`, which copies;
    - `fn resolve(&self, url_path: &str) -> Option<PathBuf>`, which canonicalizes and refuses anything outside the
      two roots or a symlink;
    - `fn sweep(&self, now: Timestamp) -> SweepReport`.
  - `MediaPath { file: PathBuf, url: String }`, where `url` is `/media/photos/<name>`.
  - The screen server takes a `MediaReader` trait object for files and a `LatestFrame` trait object for the
    camera, so it gains no bridge dependency.
  - Routes:
    - `GET /media/{dir}/{name}` returns 200 with `image/jpeg` or `image/png`, `Cache-Control: no-store`. Anything
      else is 404.
    - `GET /camera/latest.jpg` returns the newest frame under 2 s old. It is 404 when shuttered or stale.
  - The own-snapshot result gains `"path": "<home>/media/photos/<name>"` and `"url": "/media/photos/<name>"`.

- [ ] **Step 1: Write the failing tests:**
  - `snapshot_saves_photo_and_returns_path`: the file bytes equal the JPEG, and its mode is 0600.
  - `resolve_refuses_escape`: `..`, `%2e%2e`, a symlink to `/etc/hosts`, and a nested path all return `None`.
  - `route_needs_pairing_token`: 401 without the token.
  - `route_serves_photo`: the body equals the file.
  - `latest_jpg_404_when_shuttered`.
  - `sweep_removes_older_than_24h`: on the fake clock, the 25 h file goes and the 23 h file stays.
  - `sweep_caps_64_mib_oldest_first`.
  - The render golden `image_from_local_media`.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement.** The sweep runs on the core tick once a minute.
- [ ] **Step 4: Run** `cargo test -p echo-screen-server -p echo-bridge media snapshot`, and the render-snapshot
  suite for the new golden. Expect PASS.
- [ ] **Step 5: Commit** `feat: photos as local media files on screen`.

### Task 11: Photo edit with Codex `imagegen`

**Files:**

- Modify:
  - `crates/echo-bridge/src/bridge_codex/call_events.rs` (a completed `ImageGenerationItem`);
  - the runner prompt guidance next to the session-tool guidance (`bridge_codex/call_host/`): one line about
    edits;
  - `crates/echo-codex-embed/tests/support/codex_journey.rs`.
- Test: the journey test, a `call_events` unit test, and `tests/scenarios/photo-edit-screen.yaml`.

**Interfaces:**

- Consumes: Task 10's `MediaFiles::save_image`.
- Produces:
  - On `item/completed` with `type: imageGeneration`, `status: completed` and a `savedPath` under `codex_home`, the
    bridge calls `save_image`. It then appends a developer note to the runner turn: `Edited image saved:
    <home>/media/images/<name>, show it with Image url /media/images/<name>`.
  - A `savedPath` outside `codex_home` is ignored and traced `media.saved {outcome: refused}`.
  - The prompt line: "To edit a photo you just took, call image_gen with `num_last_images_to_include: 1` and no
    `referenced_image_paths`, straight after the snapshot; then show the saved image with `screen_render`."

**Amended 2026-12-11 (coordinator), after two plan failures:** the edit is pathless.

- **Why:** the pinned Codex reads `referenced_image_paths` through the thread's filesystem environment
  (`ext/image-generation/src/tool.rs` `request_for_call_args`). With exec off, the embedded runner has no
  filesystem environment. With exec on, that environment runs as the shell UID, which cannot read the
  core-owned 0600 photo. Widening either would breach ADR 0049.
- **What works instead:** `num_last_images_to_include` (1..=5, no paths) takes the images from history
  (`recent_images`). That includes image content in `FunctionCallOutput` / `CustomToolCallOutput` items, so no
  file read is needed.
- **The snapshot already returns the photo:** Task 10's own snapshot (`bridge_endpoint/snapshot/own.rs`
  `answer`) returns it to the runner as image content, besides saving `<home>/media/photos/<name>`.
  - First check, in the journey test, that the snapshot's image reaches the runner's history as an output image
    item.
  - If it reaches history only as a path or text, make the snapshot tool output carry the image as well, at the
    size the vision path already uses. Do not add a file reader.
- **Unchanged:** private media permissions. Exec stays off for this, and nothing new reads `<home>/media`.
- **The acceptance proves the read:** the scripted completion must check, on the loopback image backend's side,
  that the imagegen request is an **Edit** with exactly one input image. Its bytes or data URL equal the
  snapshot's, and no request field names a path. Add the test `edit_uses_last_snapshot_image_without_paths`.

- [ ] **Step 1: Write the failing tests:**
  - `thread_tools_include_image_gen`: the journey's `thread/start` tool list contains `image_gen` under ChatGPT
    auth.
  - `completed_image_copied_to_media`: a fake item with `savedPath = <codex_home>/generated/x.png` creates
    `<home>/media/images/<name>.png` with equal bytes.
  - `saved_path_outside_codex_home_refused`.
- [ ] **Step 2: Run** and expect FAIL. If `thread_tools_include_image_gen` fails because the feature is off, the
  lane sets `features.image_generation = true` in the config the bridge writes, and records that in its report.
- [ ] **Step 3: Implement,** and write the scenario `photo-edit-screen.yaml`:
  1. the provider calls the own snapshot;
  2. it emits a scripted `imageGeneration` item;
  3. it calls `screen_render` with `Image /media/images/<name>`.

  Expect `media.saved {kind: photo}`, then `media.saved {kind: image}`, then a page message whose `Image.url`
  starts with `/media/images/`.
- [ ] **Step 4: Run** and expect PASS.
- [ ] **Step 5: Commit** `feat(bridge): photo edits with Codex imagegen`.

### Task 12: `upload_file`

**Files:**

- Create: `crates/echo-bridge/src/bridge_wake/upload.rs` and its tests.
- Modify: `voice_tools.rs` (spec and routing) and `codex_dispatch/catalog.rs` (the reserved name).

**Interfaces:**

- Consumes: Task 10's `MediaFiles::resolve`.
- Produces:
  - `upload_file {path, upload_url: https string, headers?: object<string,string>, field?: string = "file"}`. It
    sends one `multipart/form-data` POST and returns `{status, body}`, where `body` is the JSON response, cut to
    16 KiB.
  - A `path` must be under `<home>/media` or `home/workspace`.
  - There is no host allowlist (owner).
  - The trace is `media.uploaded {host, bytes, status}`.

- [ ] **Step 1: Write the failing tests** against a loopback HTTPS server with the test CA:
  - `uploads_multipart_with_headers`: the server sees one part named `file`, with the filename, the content type,
    equal bytes and the given headers.
  - `non_https_refused`.
  - `path_outside_roots_refused`.
  - `trace_has_no_url`: the trace row text contains neither the URL's path nor any header value.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** and expect PASS.
- [ ] **Step 5: Commit** `feat(bridge): upload_file for presigned uploads`.

### Task 13: Self-view

**Files:**

- Modify:
  - `apps/echo-screen/src/org/portos/echoscreen/AndroidStreamCapture.java` (a second output surface in the same
    capture session);
  - `MainActivity.java` (the `TextureView` overlay, positioned from the frame's `self_view`);
  - `web/screen/src/page.ts` (the reserved rectangle and its label, hidden when `self_view` is absent);
  - the bridge screen owner (`crates/echo-bridge/src/bridge_runtime/bridge_screen/`): sets `self_view`. It is
    toggled from Settings, by a `show_self_view {visible, corner?}` delegate tool, and from a `CameraView`
    component. It is cleared on shutter, mute or a full-screen card.
- Test: `tests/echo-screen/StreamCaptureTest.java`, a render golden, and bridge screen-owner tests.

**Interfaces:**

- Consumes: Task 2's `SelfView` and `CameraView`, and Task 9's shutter signal.
- Produces:
  - `StreamCapture.setPreview(Surface surface)`, and `setPreview(null)` to remove it. It rebuilds the capture
    session with both outputs and keeps one camera open.
  - The page posts nothing for the self-view. The rectangle is drawn from the frame alone.

- [ ] **Step 1: Write the failing tests:**
  - `preview_added_to_same_session`: the JVM fake camera sees one `createCaptureSession` with 2 surfaces and one
    open camera.
  - `shutter_hides_preview`.
  - The render goldens `self_view_bottom_right_small` and `self_view_top_left_medium`, at a fixed `page.clock`
    time.
  - `self_view_cleared_on_mute` (bridge).
  - `camera_view_component_sets_self_view`.
- [ ] **Step 2: Run** `tests/echo_screen_jvm.sh`, the render suite and `cargo test -p echo-bridge bridge_screen`.
  Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same and expect PASS.
- [ ] **Step 5: Commit** `feat(screen): self-view camera tile`.

### Task 14: Mic tap

**Files:**

- Create: `crates/echo-bridge/src/bridge_voice/mic/mod.rs` and `tests.rs` (a new subdirectory; `bridge_voice/`
  is already full).
- Modify:
  - `voice_source.rs` (line 250: publish to the tap).
- Test: unit tests and `crates/echo-bridge/tests/world_alloc_t3.rs`.

**Interfaces:**

- Produces:
  - `pub(crate) struct MicTap`, with `fn subscribe(&self) -> MicSub` (bounded 50 frames, lossy, with a drop
    counter).

- [ ] **Step 1: Write the failing tests:**
  - `stalled_tap_never_blocks_voice`: the voice forwards all 100 frames while the tap holds 50 and has dropped 50.
  - `tap_off_without_subscriber`: no publish work.
  - An allocation case: zero allocations per frame with one subscriber.
- [ ] **Step 2 to Step 5:** as in the earlier tasks. Commit `feat: mic tap`.

### Task 15: Docs and the spec catch-up

**Files:**

- Modify:
  - `docs/architecture.md` (the wake inbox, cron service, mixer, frame bus and media sections);
  - `docs/configuration.md` (`[wakes]`, the tools);
  - `docs/design/2026-12-09-wakes-loops-media-bus.md` (this plan's "Changes from the spec");
  - `docs/design/2026-12-05-endpoint-commands.md` (the inventory rows for timers, loops and photos);
  - `docs/program/plan.md` (the phase list);
  - `examples/` (the `[wakes]` example).
- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** Run `make lint` (the docs index and link gates) and expect PASS.
- [ ] **Step 3: Commit** `docs: wakes, loops and media`.

### Task 16: Loopback and the T4 and T5 checks (coordinator)

- [ ] **Step 1, loopback.** On `main`, rerun every scenario named above with `--driver sim`, and expect PASS. Then
  seed one failure (delete `wake.delivered` emission) and confirm the scenarios fail.
- [ ] **Step 2, T4 on the Port OS pilot** with the test principal:
  - a pilot flow `scheduler` → `endpoint-dispatch` `start-session {context}` reaches the sim bridge;
  - an MCP `control` `start-session` returns `delivery: STARTED`, and a second one sent while live returns
    `DELIVERED`.
- [ ] **Step 3, T5 on the bench,** under the owner's standing deploy go-ahead, closing the loop through the Ring:
  - the alarm loop is stopped by a spoken "I'm up";
  - photo, then watercolor edit, then the image on screen (Echo screen snapshot, not saved);
  - a Notion page holds the image;
  - a Claude Code task-done notice is spoken.

### Task 18: Parked sessions

**Files:**

- Create: `crates/echo-bridge/src/bridge_wake/park.rs` and `park_tests.rs`.
- Modify:
  - `crates/echo-sub-session/src/wait.rs` and `lib.rs`: the idle end with watches armed parks the session instead
    of ending it;
  - `crates/echo-core-api/src/session.rs`: `SessionEvent::Parked` and `SessionEvent::Unparked`;
  - `bridge_wake/inbox.rs`: a wake for a parked session starts a call in it;
  - the A2UI owner: the "Waiting: `<label>`" tile with its cancel action;
  - `crates/echo-config/src/config_wakes/`: `park_max_minutes = 120`, allowed 1 to 480.
- Test: `park_tests.rs` and `tests/scenarios/wake-parked-file.yaml`.

**Interfaces:**

- Consumes: Task 7's watches, Task 6's session hold and Task 3's `WakeInbox`.
- Produces: the active and parked states of spec section 4.10.
  - A session parks when it would end idle with at least one watch and no loop armed.
  - While parked: the call is closed, no microphone audio streams, and no frames leave the device.
  - It ends at an explicit end, the tile's cancel, Port OS `end-session`, the last watch settling, or
    `park_max_minutes`.
  - The trace rows are `session.parked {watches}` and `session.unparked {by: wake|wake_word}`.
  - The first text of a session lists what is still armed, one line each.

- [ ] **Step 1: Write the failing tests** (paused clock, fake call):
  - `idle_with_watch_parks_not_ends`: the call closes, the session id stays, and `list_wakes` still shows the
    watch.
  - `fired_watch_opens_call_in_same_session`: the new call's first item is the wake text, and the session id is
    unchanged.
  - `wake_word_while_parked_lists_armed`: the first text lists the watch's label.
  - `park_cap_ends_session_and_watches`: at 120 min, `session.ended {reason: park_cap}` and 0 armed.
  - `explicit_end_while_parked_cancels_all`: from the tile's cancel and from Port OS `end-session`.
  - `loop_never_parks`: a session with a loop armed stays active until the loop's cap.
  - `no_uplink_while_parked`: the fake peer receives 0 audio frames and 0 image items while parked.
- [ ] **Step 2: Run** and expect FAIL.
- [ ] **Step 3: Implement,** and write the scenario `wake-parked-file.yaml`:
  1. arm a file watch;
  2. `say` nothing until idle;
  3. expect `session.parked`;
  4. write the file;
  5. expect `session.unparked {by: wake}` and `wake.delivered {origin: watch, via: start}` with the same
     session id.
- [ ] **Step 4: Run** and expect PASS.
- [ ] **Step 5: Commit** `feat(bridge): sessions park while only watches wait`.

### Task 19: The presence watcher

**Files:**

- Create:
  - `crates/echo-svc-cron/src/presence.rs` and its tests (the pure state machine);
  - `crates/echo-bridge/src/bridge_wake/presence.rs` (the motion sampler on the frame bus, the look-sample
    reader, and the camera hold).
- Modify:
  - `echo-svc-cron/src/watch.rs` (`WatchSpec::Presence`);
  - `bridge_wake/cron.rs` (the `presence` condition on `watch` and on `start_loop.until`);
  - the bridge's `stream` start (it asks for `look_hz: 2, frames: false` while only presence needs the camera).
- Test: crate tests, bridge tests, `tests/scenarios/wake-presence-back.yaml` and `wake-loop-until-looking.yaml`.

**Interfaces:**

- Consumes: Task 9's `FrameBus`, Task 18's parked state, and the follow-user design's `LookSample` and look
  injection (its steps 2 and 3).
  - Until those steps land, only `method: motion` is built.
  - `present` and `looking` are refused `unavailable`, with a reason naming `arrived` and `left` as what works.
- Produces:
  - `pub enum PresenceState { Present, Arrived, Left, Looking }`.
  - `pub enum Method { Motion, Face, Looking }`.
  - `pub struct Presence`, with:
    - `fn sample(&mut self, at: Duration, seen: bool, engaged: Option<bool>)`;
    - `fn check(&self, want: PresenceState, armed_at: Duration, min_absent: Duration) -> Option<Facts>`.

    Its rules:
    - seen is true in at least 2 of the last 3 samples;
    - absent is no sighting for 10 s;
    - looking is engaged in at least 2 of the last 3 samples, held for 1 s.
  - `Facts { state, method, absent_seconds, people }`.
  - Motion: decode each frame to 80x60 grey with `zune-jpeg` (already in `Cargo.lock`; the coordinator signs off
    its direct use). A frame is "seen" when its mean absolute difference from the previous frame is above
    `[wakes] motion_threshold` (default 6.0 of 255).
  - The camera hold: presence keeps the camera stream while a presence watch or loop condition is armed, and
    drops it when the last one settles. The shutter pauses detection: the watch stays armed, and the tile says
    "camera covered".

- [ ] **Step 1: Write the failing tests** (`Presence` on fixed `Duration`s, no IO):
  - `present_fires_at_once_when_seen`;
  - `arrived_needs_absence_first`: seen from arming, so it never fires; after 30 s unseen and then seen, it fires
    with `absent_seconds == 30`;
  - `left_after_min_absent`;
  - `looking_needs_engaged_for_1s`: 0.9 s does not fire and 1.0 s does;
  - `one_noisy_sample_ignored`: the pattern seen, unseen, seen stays present;
  - `motion_threshold`: two equal frames give not-seen, and a 30-level shift over a quarter of the frame gives
    seen.

  Bridge tests, with `FakeCamera` and a paused clock:
  - `shutter_pauses_presence`;
  - `camera_released_after_last_watch`;
  - `looking_refused_without_head_model`: `{error: "unavailable"}`, with a reason that names `arrived`.
- [ ] **Step 2: Run** `cargo test -p echo-svc-cron presence` and `cargo test -p echo-bridge presence`. Expect FAIL.
- [ ] **Step 3: Implement,** and write the scenarios:
  - **`wake-presence-back.yaml`:**
    1. arm `watch {presence: arrived}`;
    2. go idle;
    3. expect `session.parked`;
    4. inject no motion for 40 s, then motion;
    5. expect `watch.fired {method: motion}`, then `wake.delivered {via: start}`.
  - **`wake-loop-until-looking.yaml`** (runs once the follow steps land; until then it is marked `pending`):
    1. `start_loop {every_seconds: 5, until: looking}`;
    2. inject engaged looks at 22 s;
    3. expect 4 ticks, then `loop.stopped {by: condition}`.
- [ ] **Step 4: Run** and expect PASS.
- [ ] **Step 5: Commit** `feat: presence watches (motion now, faces with the follow detector)`.

**Amended 2026-12-11 (coordinator), after a plan failure at 7ae231de.**

**Why:** motion detection decodes JPEG frames, and a stream started with `frames: false` carries none. Task 2
defines `frames: false` as JPEG-free, `NativeCameraClient.selectStreamCapture` starts no JPEG capture on that path,
and `CameraTest.captureSelection` asserts it. So the motion sampler would never see a frame.

**So, while a `motion` presence watch or loop condition is armed:**

- The motion sampler subscribes to Task 9's `FrameBus` at 2 fps, like any other JPEG reader. The bus starts
  the stream with JPEG frames and picks the cadence as it does for every subscriber.
- Do not change the bridge's `stream` start. Drop that file from the list.
- Frames stay on the device: the sampler decodes them in the bridge and keeps none. Parked still means no frame
  leaves the Echo, because the call and realtime vision are closed.
- The shutter rule and the camera hold stand as written. The tile still says "camera covered".

`frames: false` with `look_hz` is reserved for look-only detection, once the follow-user `LookSample` lands. That
work belongs with the `present` and `looking` methods, not this task.

Add the bridge test `motion_sampler_reads_the_frame_bus`. With a `FakeCamera` and a paused clock, arming
`{presence: arrived}` adds one bus subscriber at 2 fps, and settling the watch removes it.

### Task 20: Durable timers as Port OS reminders

**Files:**

- Modify:
  - `crates/echo-contracts/src/endpoint/capability.rs` and a new `endpoint/reminders.rs` (coordinator, in Task 1's
    change): `REMINDERS_PROVIDER` and the four messages;
  - `crates/echo-bridge/src/bridge_endpoint/commands.rs` (declare the interface; route the messages to the cron
    service).
- Test: `bridge_endpoint/command_tests.rs`.

**Interfaces:**

- Consumes: Task 5's `Cron::arm`, `cancel` and `list`.
- Produces: one list, `listId: "echo"`, `title: "Echo"`.
  - A reminder is a durable entry: `title` is the label, `notes` is the prompt, `dueDate` is the next fire, and
    `revision` is the entry's write count.
  - `create-reminder` arms a timer, and `delete-reminder` cancels one.
  - `update-reminder` changes the due time or prompt; a `dueDate` at or before now fires the entry at once.
  - Session entries are not listed.

- [ ] **Step 1: Write the failing tests:**
  - `create_reminder_arms_timer`;
  - `list_reminders_shows_durable_only`;
  - `update_due_now_fires_once`;
  - `delete_cancels`;
  - `stale_revision_refused`.
- [ ] **Step 2 to Step 5:** as in Task 5. Commit `feat(endpoint): durable timers as reminders`.

**Amended 2026-12-11 (coordinator), after a plan failure at 122c43d5.**

**Why:** Task 20's interfaces need three things that Task 1 and Task 5 did not deliver:

- reply encoding for the reminder messages;
- a cron entry view that carries the scope and the prompt;
- a revision-checked reschedule.

Task 20 owns all three. Its file list grows to:

- `crates/echo-contracts/src/endpoint/mod.rs` and `wire.rs`:
  - one new `Reply::Reminders(Box<reminders::Reply>)` variant, which `reply_message` encodes as interface
    `REMINDERS_PROVIDER` with name `<message>-response`;
  - `reminders::Reply` is an enum with one success payload per message: `List`, `Created`, `Updated` and
    `Deleted`.
  - Refusals keep using `Reply::Error`. Add a code only if none of the existing ones fits: `STALE_REVISION`,
    with fixed text in `wire::ERRORS`.
- `crates/echo-bridge/src/bridge_wake/cron/` (the store, the service, and `management.rs`):
  - **`EntryView`** gains `scope` (durable or session) and `prompt`.
  - **`revision`:** each durable entry gains a persisted `revision: u64`. It starts at 1 and every write
    increments it. An entry read from an older store file gets 1.
  - **`Cron::reschedule`:** `reschedule(id, expected_revision, due: Option<Timestamp>, prompt: Option<String>) ->
    Result<EntryView, CronError>`. It checks the revision and writes under the store's one lock, then re-arms
    through the existing timer owner. A mismatch gives `CronError::Stale` and leaves the entry unchanged.
  - **Due now:** a `due` at or before now fires the entry once, through the same owner, with no second timer
    path.
  - **`cancel`** takes an optional expected revision with the same check.
  - The agent's existing cron tools keep their behaviour. They may show `revision`, but the tool specs must not
    require it.

**Tests:**

- The five Task 20 tests are unchanged.
- Add `reschedule_is_atomic_and_revision_checked` to the cron tests (two writers, one wins, the other gets `Stale`).
- Add `older_store_file_loads_with_revision_1`.
- Use fake clocks only.
 (later, its own plan): remote viewers

`rtc-session` `SHARED` with the frame bus and mic tap as tracks (spec 4.9). It is out of this plan; brainstorm and
plan it once Tasks 9 and 14 have landed.

## Part 2: state machines

These tasks come from [the state-machine survey](../../design/2026-12-09-state-machines-tla.md). Tasks 21 to 24
fix the four bugs it confirmed, each behind a failing test first. Task 25 makes every reducer's `check` run
everywhere. Tasks 26 to 28 add the TLA+ specs. Paths are under `crates/` unless they say otherwise.

### Task 21: Device link: capture opens only when it may (survey bug 1)

**Files:**

- Modify: `echo-core-api/src/device.rs` (`DeviceLink::apply`).
- Test: `echo-sub-device/src/tests.rs`.

**Interfaces:** none change. `check` in `echo-sub-device/src/lib.rs` is unchanged and is the oracle.

- [ ] **Step 1: Write the failing tests:**
  - `run_opened_while_paused_keeps_capture_closed`: `Connected`, `Registered{false}`, `RunOpened`, with the mic
    unmuted, gives `capture_open == false`.
  - `unregistering_closes_capture`: an open capture, then `Registered{false}`, gives `capture_open == false`.
  - `capture_changed_open_is_refused_when_muted_latched_paused_or_without_a_run`: four cases, all closed.
  - `every_sequence_of_five_events_keeps_check`:
    - The alphabet is the 10 events `Connected`, `Disconnected`, `Registered{true}`, `Registered{false}`,
      `RunOpened`, `RunClosed`, `CaptureChanged{true}`, `CaptureChanged{false}`, `MicMuteObserved{true}` and
      `MicMuteObserved{false}`, all on generation 1.
    - Every sequence up to length 5 is tried, 111,110 in all.
    - After each event, `check` returns `Ok`.
- [ ] **Step 2: Run** `cargo test -p echo-sub-device` and expect FAIL on the first, second and fourth tests.
- [ ] **Step 3: Implement.** Capture may be open only when
  `run_open && link != Paused && !mic_muted && !mute_latched`:
  - `RunOpened` sets capture to that rule;
  - `Registered{false}` closes capture;
  - `CaptureChanged{open: true}` applies only if the rule holds.
- [ ] **Step 4: Run** `cargo test -p echo-sub-device -p echo-bridge device` and expect PASS.
- [ ] **Step 5: Commit** `fix(device): capture never opens while paused, muted or without a run`.

### Task 22: Remote capture never leaks a device run (survey bug 2)

**Files:**

- Modify: `echo-bridge/src/bridge_voice/recovery/remote_admission.rs` (`capture`).
- Test: `echo-bridge/src/bridge_voice/recovery/tests/`.

**Interfaces:** none change.

- [ ] **Step 1: Write the failing tests** (paused clock, scripted link):
  - `remote_capture_admitted_at_the_deadline_is_read_and_ended`:
    - The link queues `RunOpened` for the request 1 ms before the deadline.
    - The test advances the clock to the deadline before the loop polls `events`.
    - Expected: the capture is `Matched`, or the outcome is a refusal with exactly 1 `end_run`.
    - Expected either way: the scripted device has 0 open runs.
  - `refused_capture_never_leaves_a_device_run_open`: cover lease change, gate, `ending`, and deadline. In each, a
    queued `RunOpened` gives exactly 1 `end_run`.
- [ ] **Step 2: Run** `cargo test -p echo-bridge remote_capture` and expect FAIL.
- [ ] **Step 3: Implement.** Before any `break` and before the deadline branch decides, drain the events already
  queued, using `try_recv` through `capture_event`. A match found by that drain is handled like one from
  `events.recv()`. The `end_run` after the loop then covers every refusal.
- [ ] **Step 4: Run** `cargo test -p echo-bridge remote` and the `echo-wyoming` remote-capture tests. Expect PASS.
- [ ] **Step 5: Commit** `fix(voice): a remote capture admitted at the deadline is read or ended`.

### Task 23: Delegation: a cancelled request always frees the slot (survey bug 3)

**Files:**

- Modify:
  - `echo-core-api/src/delegation.rs`: `PendingTool` gains `turn: String` and `cancelled_at: Option<Duration>`,
    on the reducer clock.
  - `echo-sub-delegation/src/lib.rs`: `cancel`, `finish`, `settle` and `next_deadline`.
  - The bridge adapter (verified 2026-12-10, main 34d29d45): `VoiceReducers::on_tick` ticks only playback today;
    it must also tick delegation. `ToolSession::next` in `crates/echo-bridge/src/bridge_codex/call_tools.rs` waits
    for the work to finish before it sends the cancellation reply; it must send the reply the reducer emits at
    the deadline instead.
  - `DelegationView` stops being `Copy` once `turn` is a `String`; the bridge replay test that copies it from a
    borrowed frame clones it instead.
- Test: `echo-sub-delegation/src/tests.rs`, and a bridge test with a paused clock.

**Interfaces:** `next_deadline` returns `cancelled_at + INTERRUPT_GRACE` (2 s) for a cancelled pending request.

- [ ] **Step 1: Write the failing tests** (`PausedClock`):
  - `cancelled_request_without_settle_frees_the_slot_after_grace`:
    - Dispatch, then cancel, then `advance(2 s)` and tick.
    - `pending` is `None`, and the request is answered once with the reply a cancelled `Settled` gets today.
    - A new `ToolRequested` is accepted.
  - `late_settle_after_the_turn_finished_is_not_answered_in_the_next_turn`: dispatch in turn A, finish A, start B,
    then `Settled` for A's request. Nothing is emitted into B, and `pending` is `None`.
  - `settle_after_the_grace_expired_is_ignored`: gives 0 commands.
  - Bridge, paused clock: `cancelled_tool_call_is_answered_once_after_grace_with_no_settle`: a delegated call is
    cancelled and its work never settles; after `advance(2 s)` the tool session sends exactly one cancellation
    reply, and the next tool request is accepted.
- [ ] **Step 2: Run** `cargo test -p echo-sub-delegation` and expect FAIL.
- [ ] **Step 3: Implement.**
  - `cancel` records `cancelled_at`.
  - The tick past the grace answers and clears the request.
  - `finish(turn)` with a pending request from that turn cancels it if it is not already cancelled. `Cancel` is
    still issued at most once.
  - `settle` ignores a request whose `turn` is not the current turn.
- [ ] **Step 4: Run** `cargo test -p echo-sub-delegation -p echo-bridge delegation` and expect PASS.
- [ ] **Step 5: Commit** `fix(delegation): a cancelled tool request frees its slot and never answers a later turn`.

### Task 24: Connections: one attempt per server (survey bug 4)

Coordinator's call: a second "connect Notion" while a Notion login is pending reuses that attempt and shows its
screen again. It does not start a second login. That way no stale completion can settle a newer attempt.

**Files:**

- Modify: `echo-bridge/src/bridge_connections/login.rs` and `owner.rs`.
- Test: `echo-bridge/src/bridge_connections/tests/connect.rs`.

**Interfaces:** the connect tool's result is unchanged. A repeat returns the pending attempt's status.

- [ ] **Step 1: Write the failing tests:**
  - `connecting_the_same_server_twice_keeps_one_attempt`: two connects for `notion` give 1 `oauthLogin` request
    to the fake app server.
  - `one_completion_gives_one_login_row`: after the two connects, one completion gives exactly 1
    `connection.login` row.
  - `second_connect_cancels_the_first` still passes for different names.
- [ ] **Step 2: Run** `cargo test -p echo-bridge connect` and expect FAIL.
- [ ] **Step 3: Implement.** In the connect path, an existing `pending` with the same `name` is re-shown and
  returned. `login_completed` is unchanged.
- [ ] **Step 4: Run** `cargo test -p echo-bridge connections` and expect PASS.
- [ ] **Step 5: Commit** `fix(connections): connecting a server twice reuses its pending login`.

### Task 25: `World::check` everywhere, and exhaustive reducer tests

**Files:**

- Modify:
  - `echo-bridge/src/bridge_voice/controls/world/mod.rs`: `check` runs after every applied event when
    `cfg(debug_assertions)` or a witness is attached. It records the first violation, exposed as
    `Controller::violation() -> Option<Broken>`.
  - The shared bridge test fixture that builds the World controller: asserts `violation() == None` when it drops.
- Test (each `every_sequence_up_to_n_keeps_check`, with n chosen to stay under 200,000 sequences):
  - `echo-sub-pacer/src/tests.rs`: `InputOpened`, `PcmPushed`, `Played`, `InputFinished`, `Cut`.
  - `echo-sub-call/src/tests.rs` and `uplink/tests.rs`: setup stages, `PeerConnected`, `ClosePeer`, `PeerClosed`,
    `Writable`, `Result{Ok, Full, Failed}`, eviction.
  - `echo-sub-trace/src/tests.rs`: rows, `TraceFlushed` with a matching and a mismatched `through`, ticks.
  - `echo-sub-portos/src/tests.rs` and `echo-sub-tools/src/tests.rs`: their event enums at bound 2.

  Each exhaustive test also asserts one liveness rule: from every reached state, a short fixed suffix of events
  returns the reducer to an idle state. Examples: `PeerClosed` leaves Closing, and a matching flush clears
  `in_flight`.

- [ ] **Step 1: Write** the fixture assertion and the exhaustive tests.
- [ ] **Step 2: Run** `cargo test -p echo-sub-pacer -p echo-sub-call -p echo-sub-trace -p echo-sub-portos
  -p echo-sub-tools -p echo-bridge`.
  - Every failure is a finding. Fix it in the lane or report it, per Global Constraints.
  - Expect the survey's suspicions to show up here: call Closing, the uplink eviction stall, and trace `in_flight`.
- [ ] **Step 3: Run again.** Expect PASS, or a report listing each shortest failing sequence that the lane did
  not fix.
- [ ] **Step 4: Commit** `test(world): run every reducer's check in debug and in all bridge tests`.

### Task 26: TLC on CI and the wakes spec (coordinator)

**Files:**

- Create:
  - `specs/tla/README.md`: how to run TLC, the spec-to-code map, and the scenario list for trace validation.
  - `specs/tla/Wakes.tla`, `Wakes.cfg` and `Wakes_mutant.cfg`.
  - `.github/workflows/tla.yml`: hosted, path-filtered, Java 21 plus `tla2tools.jar`.
- Modify:
  - `docs/design/2026-12-09-wakes-loops-media-bus.md` section 4.10, with anything TLC finds;
  - `docs/README.md`: a link to `specs/tla/README.md`.

**The model.** It follows the state diagram above:

- **Variables:**
  - `state` ∈ {Idle, Active, Parked};
  - `callOpen`;
  - `wakes`: each wake has `kind` ∈ {timer, loop, watch}, `durable`, `armed`, `cancelled` and `fired`;
  - `parkedFor` and `clock`, both bounded at 4.
- **Constant:** `ParkedCamera` ∈ {TRUE, FALSE}. Both values are checked, which covers the open owner question.
- **Actions:**
  - `WakeWord`, `StartSession`, `TimerDue`, `LoopTick`, `WatchFires`;
  - `GoIdle`, `Park`, `Cancel`, `EndSession`, `ParkCap`;
  - `InjectWhileActive`, `Tick`.
- **Safety:**
  - `AtMostOneCall`;
  - `ActiveIffCallOpen`;
  - `ParkedHoldsOnlyWatches`;
  - `CancelledNeverFires`;
  - `DueTimerFiresOnce`;
  - `InjectNeverOpensASecondCall`;
  - `CameraWhileParkedOnlyIfAllowed`.
- **Liveness**, with weak fairness on `Tick`, `ParkCap` and `TimerDue`:
  - `Parked ~> (Active \/ Idle)`;
  - `[](armed durable timer ~> fired \/ cancelled)`.
- **Mutant:** the mutant config lets `WatchFires` open a call while one is already open.

- [ ] **Step 1: Write** the spec, both configs, and the workflow.
- [ ] **Step 2: Run** `java -cp tla2tools.jar tlc2.TLC -workers auto -config Wakes.cfg Wakes.tla`. Expect
  `Model checking completed. No error has been found.`
- [ ] **Step 3: Run** the same command with `Wakes_mutant.cfg`. Expect `Invariant AtMostOneCall is violated.`
- [ ] **Step 4:** Fold any real finding into spec section 4.10 before Task 18 starts.
- [ ] **Step 5: Commit** `spec(tla): model-check wakes and parked sessions`.

### Task 27: The remote admission spec, with trace validation

**Files:**

- Create:
  - `specs/tla/Admission.tla`, `Admission.cfg` and `Admission_mutant.cfg`;
  - `specs/tla/trace/admission.py`: reads an echo-lab trace and writes a TLA+ behaviour file. Python 3.12, standard
    library only.
- Modify: `specs/tla/README.md` (map and scenarios).

**The model:**

- **Processes:** Port OS start and end jobs (2 each), the voice task, the Wyoming router, the device, and a clock.
- **Windows:** text 8, mic 2.5, capture 2, screen 12 and end 1, in half-second ticks.
- **Constant:** `BiasedDeadline`. TRUE models the loop before Task 22, FALSE the loop after it.
- **Safety:**
  - `AtMostOneActiveSession`;
  - `EveryStartGetsOneReply`;
  - `NoLeakedRun`;
  - `OneRunPerCaptureWindow`;
  - `BusyOrDeliveredInWindow`.
- **Liveness:** `Admitted ~> EndedOnce`.

- [ ] **Step 1: Write** the spec. `Admission_mutant.cfg` sets `BiasedDeadline = TRUE`.
- [ ] **Step 2: Run** TLC on `Admission.cfg` (expect no error), then on the mutant (expect `NoLeakedRun`
  violated). This confirms survey bug 2 and that Task 22 fixes it.
- [ ] **Step 3: Trace validation.** For every echo-lab scenario that issues `start-session` or `end-session`
  (listed in the README), run it with `--driver sim`, convert the trace, and check it with TLC. Expect every
  behaviour to be allowed.
- [ ] **Step 4: Commit** `spec(tla): remote admission, with trace validation`.

### Task 28: The reply, cut and speaker spec

**Files:**

- Create: `specs/tla/Reply.tla`, `Reply.cfg` and `Reply_mutant.cfg`.
- Modify: `specs/tla/README.md`.

**The model:**

- **Processes:** the Realtime call (speech, reply start, audio, reply end), the device (`Played`, `CaptureEnded`),
  the earcon, the pacer, and timers (barge window, quiet, hand-back grace).
- **State:** the `Run` phase, `cut_receipts`, `Receipt`, `Floor{spent, turn}`, the pacer queue depth (0 to 2), and
  the speaker owner.
- **Safety:**
  - `OneCutPerUserTurn`;
  - `DelayedReceiptNeverCompletesReplacement`;
  - `NoAudioQueuedWhileRefusing`;
  - `OneSpeakerOwner`;
  - `EveryPlayOneOutcome`;
  - `ClosedImpliesMicFinished`.
- **Liveness:** `Run ~> Closed`.

- [ ] **Step 1: Write** the spec. The mutant lets `CutSettled` be applied while Listening (survey suspicion 6).
- [ ] **Step 2: Run** TLC on both configs. The base config may also fail. If it does, add a failing Rust test in
  `echo-sub-session` that replays the counterexample, then stop and report: the fix is its own task.
- [ ] **Step 3: Commit** `spec(tla): reply, cut and speaker ownership`.

### Later: delegation and camera specs

Survey specs 3 (delegation hand-off) and 4 (shutter, stream and vision) follow the pattern of Tasks 27 and 28. Write
each when that code next changes.

## Order and lanes

| Lane | Task | Depends on | Owner |
| --- | --- | --- | --- |
| — | 1, 2 | none | coordinator (contracts) |
| el-wake-inbox | 3 | 1 | factory |
| — | 4 | 1 | coordinator (portos-backend) |
| el-wake-cron | 5 | 3 | factory |
| el-wake-loops | 6 | 2, 5 | factory |
| el-wake-watch | 7 | 6 | factory |
| el-speaker-mixer | 8 | none | factory |
| el-frame-bus | 9 | none | factory |
| el-media-files | 10 | 2, 9 | factory |
| el-imagegen | 11 | 10 | factory |
| el-upload | 12 | 10 | factory |
| el-self-view | 13 | 2, 9 | factory |
| el-wake-park | 18 | 7, 26 | factory |
| el-wake-presence | 19 | 9, 18 (follow steps 2–3 for faces) | factory |
| el-wake-reminders | 20 | 1, 5 | factory |
| el-mic-tap | 14 | 7, 9 | factory |
| el-wake-docs | 15 | 3 to 14, 18 to 20 | factory |
| — | 16 | all | coordinator |
| el-sm-device | 21 | none | factory |
| el-sm-remote-capture | 22 | none | factory |
| el-sm-delegation | 23 | none | factory |
| el-sm-connect | 24 | none | factory |
| el-sm-world-check | 25 | 21 | factory |
| — | 26 | none | coordinator (CI workflow, first spec) |
| el-tla-admission | 27 | 22, 26 | factory |
| el-tla-reply | 28 | 25, 26 | factory |

**Running in parallel.** Four chains can build at the same time, and land on main one PR at a time:

- 3 → 5 → 6 → 7 → 18 → 19 (19 also needs 9), with 20 after 5;
- 8;
- 9 → 10 → 11/12/13;
- Part 2: 21 → 25 → 28, and 22, 23, 24 at any time, and 26 → 27. Part 2 lands first: Tasks 21 to 24 are fixes to
  code that is live on the Echo today, and Task 26 feeds Task 18.

**Shared files.** Tasks 3, 5, 6, 7, 8 and 11 all add controls to the sim provider
(`echo-lab/src/lab_run/sim/session/provider.rs`). Tasks 5, 6, 7, 12 and 19 touch `voice_tools.rs` and `catalog.rs`.
Each lane rebases onto main before its final push, and two lanes touching these files never run at once.
