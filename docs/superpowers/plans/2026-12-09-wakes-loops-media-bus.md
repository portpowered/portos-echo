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
> is the lane payload. Tasks 1, 2, 4 and 16 are the coordinator's own work: contracts, a second repository, and the device checks.

**Goal:** Port OS, timers, in-session loops, watchers and any part of the Echo can wake the agent, or reach the
session that is already live. The delegate can play audio over the voice, show and edit photos, upload them to
Notion, and show the owner's camera on screen.

**Architecture:**

- **One wake inbox.** Every wake goes through it. It injects into the live call, or starts a session.
- **Port OS.** `assistant-session/start-session` gains delivery into a live session and an optional `context`.
- **Cron service.** A new service crate, `echo-svc-cron`, owns timers, schedules, loops and watchers. It posts
  "due" events into World; the `echo-sub-timers` reducer turns them into wake commands.
- **Media.** A frame bus is the only camera-stream owner. A mixer is the only speaker owner, and ducks clips under
  the voice. Pictures are files under `<home>/media`, served by the screen server.
- **Photo edit.** Uses Codex's built-in `image_gen.imagegen`.
- **Remote viewers** (`rtc-session` `SHARED`, spec 4.9) get their own plan later; see Task 17.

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

## Global Constraints

**Platform, privacy and rules**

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

**Contracts and dependencies**

- Contracts change only in the coordinator's own change (Tasks 1 and 2). A worker that finds it needs a contract
  change stops and reports.
- New dependencies: none outside `Cargo.lock`. `jiff` (0.2) and `symphonia` (0.6) are signed off here for
  `echo-svc-cron` and `echo-bridge`.
- A new crate adds its `lanes.toml` entry and the generated `Cargo.lock` change in the same lane.

**Wake inbox and Port OS**

- `context` / `params`: at most 8192 bytes of serialized JSON, an object.
- The wake inbox queue holds 8. It delivers only at a turn boundary, never during user speech, and never cuts a
  reply.

**Cron service** (`[wakes]` defaults)

- `max_durable = 32`, `max_session = 8`, `min_period_seconds = 5`, `loop_max_minutes = 30`,
  `missed_grace_seconds = 300`.
- The durable store is `<private>/cron/wakes.json`, written atomically (temp file, fsync, rename), mode 0600.
- Watcher polls: file 1 s, cloud task 15 s, presence 2 Hz. A watch's `timeout_seconds` is 10 to 7200.
- Parking: `park_max_minutes = 120`.
- The tool names, arguments, results and refusal codes are spec section 4.10, exactly. That section is the agent
  interface; a lane that wants to change it stops and reports.

**Media**

- Mixer: 24 kHz mono s16, 20 ms (480-sample) frames. Duck −12 dB with 50 ms attack and 300 ms release, soft limit
  below full scale.
- Clip download: at most 10 MiB, and at most 10 minutes of decoded audio.
- Media files: `<home>/media/photos/` and `<home>/media/images/`, mode 0600. Files older than 24 h are removed; the
  total is capped at 64 MiB, oldest first.
- Frame bus: at most 5 frames a second for JPEG readers. Any shutter change or Unknown reading ends every
  subscription.

**Traces**

- Wake text, params, image bytes, upload URLs and headers are never traced, logged or echoed in a tool result.
  Traces carry origins, ids, counts, sizes and hosts.
- New trace rows:
  - wakes: `wake.received`, `wake.delivered`, `wake.dropped`, `wake.missed`;
  - loops: `loop.started`, `loop.stopped`;
  - watchers: `watch.armed`, `watch.fired`;
  - audio: `clip.started`, `clip.ended`;
  - media: `media.saved`, `media.uploaded`.

**Commits**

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

- Modify (portos-backend):
  - `api/ci/assistant-session/1.0/messages/AssistantSessionInterfaceStartSessionMessage.yaml`
  - `.../AssistantSessionInterfaceStartSessionResponseMessage.yaml`
  - then the generated outputs (`make` targets of that repository); the published reference updates from them.
- Modify (portos-echo): `crates/echo-contracts/src/endpoint/session.rs`, `crates/echo-contracts/src/endpoint/wire.rs`
  (the `start-session` row of the error table stays), `docs/design/2026-12-05-endpoint-commands.md` (the
  `assistant-session` table).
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
  - `REMINDERS_PROVIDER = "reminders-provider"` and its five message pairs (create, list, update and delete
    reminders), mirrored from the Port OS 1.0 schema for Task 20. The Port OS side already exists.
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
  struct has today. Edit the Port OS schema YAML to match and regenerate there.
- [ ] **Step 4: Run** `cargo test -p echo-contracts` and expect PASS. In portos-backend, run its schema generation
  and the capability-interface tests it names, and expect PASS.
- [ ] **Step 5: Commit** each repository separately: `contracts: assistant-session start-session delivers into a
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
- [ ] **Step 2: Run** `cargo test -p echo-svc-cron -p echo-sub-timers -p echo-config` and expect FAIL.
- [ ] **Step 3: Implement.** The bridge's service task sleeps until `next_due` under Tokio's clock (paused in
  tests), posts `TimersEvent::Due`, and carries out `DeliverWake` with `WakeInbox::post`:
  - origin `Timer` or `Schedule`;
  - mode `InjectOrStart`;
  - text: the stored prompt plus "(set <local time>, label <label>)".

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

### Task 8: The mixer, `play_audio` and the alarm clip

**Files:**

- Create: `crates/echo-bridge/src/bridge_speaker/mod.rs`, `mixer.rs`, `clip.rs`, `alarm.rs`, `tools.rs`,
  `tests.rs`.
- Modify:
  - `crates/echo-bridge/src/bridge_voice/bridge_voice.rs` (lines 207-225: reply frames go through the mixer);
  - `crates/echo-bridge/src/bridge_voice/earcon/earcon.rs` (earcons become a mixer source);
  - `crates/echo-bridge/src/bridge_codex/call_audio.rs` (lip samples taken before the mix);
  - `crates/echo-bridge/Cargo.toml` (`symphonia` with the `wav` and `mp3` features).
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
  - The prompt line: "To edit a photo, call image_gen with `referenced_image_paths` set to the photo's `path`; then
    show the saved image with `screen_render`."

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
  - the A2UI owner: the "Waiting: <label>" tile with its cancel action;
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

### Task 20: Durable timers as Port OS reminders

**Files:**

- Modify:
  - `crates/echo-contracts/src/endpoint/capability.rs` and a new `endpoint/reminders.rs` (coordinator, in Task 1's
    change): `REMINDERS_PROVIDER` and the five messages;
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

### Task 17 (later, its own plan): remote viewers

`rtc-session` `SHARED` with the frame bus and mic tap as tracks (spec 4.9). It is out of this plan; brainstorm and
plan it once Tasks 9 and 14 have landed.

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
| el-wake-park | 18 | 7 | factory |
| el-wake-presence | 19 | 9, 18 (follow steps 2–3 for faces) | factory |
| el-wake-reminders | 20 | 1, 5 | factory |
| el-mic-tap | 14 | 7, 9 | factory |
| el-wake-docs | 15 | 3 to 14, 18 to 20 | factory |
| — | 16 | all | coordinator |

**Running in parallel.** Three chains can build at the same time, and land on main one PR at a time:

- 3 → 5 → 6 → 7 → 18 → 19 (19 also needs 9), with 20 after 5;
- 8;
- 9 → 10 → 11/12/13.

**Shared files.** Tasks 3, 5, 6, 7, 8 and 11 all add controls to the sim provider
(`echo-lab/src/lab_run/sim/session/provider.rs`). Tasks 5, 6, 7, 12 and 19 touch `voice_tools.rs` and `catalog.rs`.
Each lane rebases onto main before its final push, and two lanes touching these files never run at once.
