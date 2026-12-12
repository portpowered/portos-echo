---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 12
status: accepted
---

# Split echo-bridge into library crates

## Context

`echo-bridge` had 120,422 Rust lines in `src` on 2026-12-11, six times the cap in
[ADR 0055](0055-crate-budgets.md). Its unit-test target took 80 s to rebuild after a one-line change, and that
rebuild was on the critical path of every pull request that touched the bridge. The owner asked for the split: "yes
let's split up echo-brdige".

The owner's standing rule is one `echo-bridge` binary, with no separate binaries or child processes
([ADR 0024](0024-echo-bridge.md)).

## Decision

- **Library crates, one binary.** Parts of `echo-bridge` move into `echo-bridge-*` library crates in the
  workspace. The `echo-bridge` binary links them and dispatches to them as before. No new binary or process.
- **Behaviour and wire formats stay identical.** A split moves code; it does not change what it does.
- **Old paths keep working.** Where other crates use a moved item through `echo_bridge::`, `echo-bridge`
  re-exports it.
- **Bottom-up, one pull request at a time.** Each pull request moves one layer, lowers the `echo-bridge` ratchet in
  `crate-budgets.toml` to the new count, and updates `lanes.toml` and the docs. The moved crate must be within the
  ADR 0055 caps.
- **No cycles, between crates or between modules.** Cargo already refuses a cycle between crates. Inside a crate,
  a module references only modules in its own layer or below (see "Target layers"); files of one module may
  reference each other. A cycle is broken in this order of preference:
  1. **Move the item to where it belongs.** Data types, constants, catalogs and pure functions that a lower
     module needs live in that lower layer.
  2. **Split a module that mixes layers.** Its low part moves down and its high part stays.
  3. **Invert with a port the lower layer owns.** When lower code must cause an effect above it, the lower layer
     defines a trait or event (as `bridge_world`'s `CallPort` and `SessionPort` do) and the higher layer
     implements it.
  4. **Pass a function in** only when none of these fits, with a comment saying why.
  A test may still use `echo-bridge` as a dev-dependency.
- **The order.** First the binary's own roles, which use the library only in two places: `boot`, `install`,
  `exec` and the embedded screen APK move to `echo-bridge-install`. Then the layers below, from the bottom up, one
  pull request each. Each pull request breaks the cycles that cross its boundary, following the table below.
- **The bottom layer, `echo-bridge-core`.** The `Error` type, the time the models are told (`bridge_time::now`, its
  measured anchor and the simulation time), the UTC timestamp format, the health listener, owner-only file creation,
  Wi-Fi setup and local media move to `echo-bridge-core`. The health listener reads the MCP grant through the
  `McpGrant` trait, which the bridge's grant service implements. The trace, the SNTP measurement that reports to it
  and the Codex Cloud tools stay in `echo-bridge` for now: the trace owns the session World
  (`bridge_world::Controller`), which sits above this layer.
- **Layer 1, `echo-bridge-world`.** The session World (`bridge_world`), the trace (`bridge_trace`), the screen
  model and the face catalog move to `echo-bridge-world`. The screen model is the presentation
  (`bridge_presentation`), captions and the caption strip, the emotion clips and the reply pacing with its lip
  sync (`bridge_pacing`). The simulated clock's receipt (`clock_receipt`) moves with them: the presentation,
  the pacer and the call write to it, and its driver stays in `echo-bridge`. The kill marker (`bridge_kill`)
  moves to `echo-bridge-core`. The `Screen` handle stays in `echo-bridge`: it owns the screen server, A2UI and
  the camera, which sit above this layer. It builds the catalog (`Screen::faces`) and the caption task
  (`Screen::captions`) from the parts that moved. The Codex Cloud tools stay too: they need the embedded Codex
  (`echo-codex-embed`), which belongs in layer 3.
- **Layer 2's state half, `echo-bridge-state`.** The last-good boot state (`bridge_state`), the device-side
  connections (`bridge_connections`), the Port OS endpoint grant (`bridge_mcp`) and the in-process Muse link
  (`bridge_muse`) move to `echo-bridge-state`. The Codex credential file layout (`credentials`) moves into the
  state, and the Codex environment the state's token layout reads (`codex_env`) moves with it; installing that
  environment in the process (`codex_host::prepare_codex_env`) stays in the host. Boot is split in two: the state
  takes the run lock (`bridge_state::lock`) and repairs from last-good (`Locked::reconcile`), and the binary
  prepares embedded Codex's environment between them. The simulated-clock driver (`bridge_clock`) moves to the
  binary's `bridge_runtime`. The local HTTPS peer the bridge's MCP trust tests use moves to an `echo-bridge` test
  module (`bridge_tls_peer`).
- **Layer 2's host half, `echo-bridge-host`.** The screen's settings host and store (`bridge_settings`), the
  operator commands' parsing and preparation (`bridge_operator`), the Codex host configuration
  (`bridge_operator::codex_host`: `HostOptions`, the generation launch and the Settings sign-in's account run), the
  command-line input (`bridge_input`), the runner skills (`runner_skills`), the prompts (`prompts`) and the
  owner-only home files they read (`notes_files`) move to `echo-bridge-host`. The input moves whole: the checks it
  runs read the grant settings in the state and the origins and skills beside it. The binary runs the operator
  commands (`bridge_runtime::operator`): the kill switch, the command-line sign-in with its screen, and
  `codex tools --json`, whose declarations read the voice's session catalog. The settings service
  (`SettingsService`), which drives the Port OS endpoint runtime beside the settings inbox, moves up to the
  endpoint and takes the screen's camera exchange and screen commands instead of the `Screen`.
- **Layer 3, `echo-bridge-wake`.** The wakes (`bridge_wake`) with the session admission and parking hub
  (`bridge_wake::admission`), the timers and loops (`bridge_wake::cron`) and the file upload tool
  (`bridge_wake::upload`), the camera and its frame bus (`bridge_camera`), the bridge's speaker
  (`bridge_speaker`), the prompt tools (`bridge_notes`) and the Codex Cloud tools (`bridge_cloud`) move to
  `echo-bridge-wake`. No production reference from them reached above layer 3 once the wake layer's upward edges
  were broken, so the move needed no new port. Three tests that go through a layer above stay in `echo-bridge`,
  beside that layer: the vision view on the camera's frame bus (`bridge_vision`), the speaker's reply mix measured
  by the reply's lip sync (`bridge_runtime`'s reply lips tests), and the upload tool's T3 cases through the voice
  tools (`bridge_voice`).
- **Layer 4, `echo-bridge-endpoint`.** The Port OS endpoint (`bridge_endpoint`) with the settings service that
  drives it (`SettingsService`), A2UI (`bridge_a2ui`) and the camera view (`bridge_vision`) move to
  `echo-bridge-endpoint`. No production reference from them reached above layer 4, so the move needed no new port;
  only tests did. The endpoint hub's tests, which run the voice runtime's endpoint fixture
  (`bridge_voice::endpoint_fixture`), stay in `echo-bridge` beside it (`bridge_voice::endpoint_tests`). Its two
  configuration tests, which need no voice, move down with the endpoint (`bridge_endpoint::config_tests`).
- **Layer 5, `echo-bridge-codex`.** The call engine (`bridge_codex`): signaling, the joint media call, the
  realtime and text paths and the tool session move to `echo-bridge-codex`, and `echo-bridge` re-exports it as
  `echo_bridge::bridge_codex`. No production reference from it reached above layer 5, so the move needed no new
  port. The move is mechanical: files move whole, and only paths, visibility and imports change. The call tests
  that run the voice owner (`bridge_voice::{conversation, tool_conversation, serve}`) stay in `echo-bridge` beside
  it (`bridge_voice::codex_tests`); a test file that held both kinds is split by test.
- **Layer 6's session half, `echo-bridge-voice-session`.** The voice session (`bridge_voice`): the run loop, its
  controller and capture source, listening, the earcon, the session's tools and policy and the voice view, with the
  screen server handle (`bridge_screen`) and the health endpoint (`bridge_health`) below it. The voice owner
  (admission, configuration, entry, host, runtime, kill, recovery, remote admission, call audio) stays in
  `echo-bridge` for now: its `bridge_voice` (`voice_owner.rs`) re-exports the session's and adds its own. The move
  is mechanical: files move whole, and only paths, visibility and imports change. The session's tests that the
  owner's tests reach (`discovery_tests`, the loop-listen reservation tests) stay with the owner; they reach the
  session's capture source through its `fake` items.
- **Layer 6's owner half, `echo-bridge-voice`.** The voice owner (`bridge_voice`: admission, configuration, entry,
  host, runtime, kill, recovery, remote admission, call audio) and the bridge's SNTP clock (`bridge_time`) move to
  `echo-bridge-voice`, and `echo-bridge` re-exports both as `echo_bridge::{bridge_voice, bridge_time}`. The owner's
  `bridge_voice` (`voice_owner.rs`) still re-exports the session's whole. The move is mechanical: files move whole,
  and only paths, visibility and imports change. The call tests that run the owner (`codex_tests`) move with it.
  The endpoint hub's tests stay in `echo-bridge`, declared at its root (`endpoint_tests`), and serve the voice
  through the owner's `fake` fixture.

## Target layers

On 2026-12-11 (main `df02bc11`), 22 of `echo-bridge`'s top-level modules, 101,283 of its 103,914 `src` lines, were
one strongly connected component: each could reach every other through `crate::` references. Only the time, Wi-Fi,
audio and spine modules sat outside it. Ordered to need the fewest upward references, 63 of the 393 distinct items
that production code uses across modules point upward. Breaking those 63 removes every cycle. The layers, bottom
first; each crate stays within ADR 0055's 20,000-line cap:

| Layer | Crate | Modules | About |
| --- | --- | --- | --- |
| 0 | `echo-bridge-core` | `Error`, time and UTC format, owner-only files, audio, Wi-Fi, media files, health, kill marker | 2k |
| 1 | `echo-bridge-world` | session World, trace, screen model (presentation, captions, reply pacing and lips), face catalog, simulated-clock receipt | 11k |
| 2 | `echo-bridge-state` | state, connections, Port OS endpoint grant (`bridge_mcp`), Muse, Codex credential layout | 9k |
| 2 | `echo-bridge-host` | settings, operator, command-line input, Codex host configuration, runner skills, prompts | 11k |
| 3 | `echo-bridge-wake` | session admission and parking, camera frame bus, wakes, speaker, notes, Codex Cloud | 14k |
| 4 | `echo-bridge-endpoint` | Port OS endpoint and its settings service, A2UI, vision | 12k |
| 5 | `echo-bridge-codex` | the realtime and text call engine | 13k |
| 6 | `echo-bridge-voice-session` | the voice session: run loop, controller, source, listening, earcon, tools and policy, view, screen handle, health | 17k |
| 6 | `echo-bridge-voice` | the voice owner: admission, configuration, entry, host, runtime, kill, recovery; SNTP clock | 15k |
| 7 | `echo-bridge` | `main`, wiring, the simulated-clock driver | 2k |

How each upward reference is broken:

| From → to: items | Fix |
| --- | --- |
| wake, A2UI → endpoint: `voice::{Voice, ParkChanges, RemoteEnd, SCREEN_START_WINDOW, unavailable}`, `remote_start::WakeStart` | Split: the endpoint's admission hub (`voice.rs`, `voice/park.rs`), its speaker link and the start's low half (`remote_start::{Start, Run, WakeStart}`) join the wakes' parking and inbox types in `bridge_wake::admission`, one module in layer 3 below the endpoint. Opening the call with the start's first text (`remote_start::open`) moved on to the call (see the Codex row below); the endpoint's old paths re-export the rest |
| wake, vision → endpoint: `OwnCamera`, `camera_stream::*`, `presence_fixture::*` | Split: the camera (its source, still capture, frame bus, own view and presence fixture) leaves the endpoint's `snapshot` for `bridge_camera` in layer 3, below the wakes; the endpoint keeps its snapshot command tests and re-exports the old paths |
| wake → endpoint: `bind_reminder_owner` | Move: the slot that publishes the voice generation's timer owner goes to `bridge_wake::admission::reminder_owner`; the endpoint scopes and reads it |
| endpoint → voice: `Notice`, `ServeNotice`, `SessionNotice` | Move to the admission module (`bridge_wake::admission`), with the `Stats` and session tool `Receipt` they carry; `bridge_voice` re-exports them |
| endpoint, settings → voice: `Faces`, `Faces::offered` | Move: the face catalog goes to layer 1; the endpoint's screen commands take it from there (`echo_bridge_world::faces::Faces`) |
| endpoint, settings → voice: `connection::{paired, signin_completed}` | Invert: pairing and settings publish a sign-in event through the World; voice plays the earcon. Settings' half is done: a completed sign-in is a host task-local signal (`bridge_settings::signin_completed`) that the voice runtime scopes and its connect earcon takes. The endpoint's half is a port it owns: a first pairing goes to the scoped `bridge_endpoint::PairedListener` (`paired_scope`), which the voice runtime's connect earcon implements and scopes beside the sign-ins; with no listener the endpoint records the skipped chime itself, as the earcon did |
| endpoint, A2UI, media → voice: `endpoint_timestamp`; codex → voice: `wake_time_context` | Move to core's `utc`: the timestamp and the pure time context (`utc::time_context`). The wake time's test seam (`TEST_WAKE_TIME`) is `#[cfg(test)]` in `echo-bridge`, so `wake_time` goes to its layer-0 shim `bridge_time`. The call builds its own wake-time context (`call_text::WakeClock`) from the zone and clock its `Options` carry (`time_zone`, `wake_time`); the bridge passes `bridge_time::now`, and its tests a pinned clock (see the wake-time row below) |
| world, operator, settings → runtime: `bridge_screen::{Screen, captions, caption_strip}`, `bridge_pacing::reply_lips::Lips` | Split: the screen model moves to layer 1; the screen server, which needs A2UI, Codex and the endpoint, stays above. The command-line sign-in, which shows its prompt on the screen, runs in the binary (`bridge_runtime::operator`); the settings service takes the camera exchange and screen commands, not the `Screen` |
| operator, settings, private → runtime: `bridge_kill` | Move to core |
| world, screen model, face catalog → mcp: `bridge_presentation::{Presentation, Face, failure_state}` | Move: the presentation is the screen model and goes to layer 1 |
| presentation → mcp: `bridge_clock::receipt::Context` | Move: the simulated clock's receipt goes to layer 1, below the presentation, pacer and call that write it; its driver goes to the binary |
| face catalog → runtime, voice: `Screen`, `Tools` (`Faces::offered`, the catalog's `impl Tools`) | Split: the catalog moves; `Screen::faces` builds it, and the voice tools' face methods stay with `Tools` |
| captions → runtime: `impl Screen { fn captions }` | Split: `captions::for_screen` builds the caption task from the server's sink; `Screen::captions` stays with the screen |
| muse → runtime: `bridge_muse_work::UNAVAILABLE` | Move to Muse |
| codex → voice: `VoicePort` | Move: the port goes to Codex, beside the media call (`bridge_codex::VoicePort`). The media call and the tool session implement it and the voice run drives it, so voice now references Codex downward; `bridge_voice` re-exports it |
| codex → runtime: `bridge_muse_work` | Move: running one admitted Muse task goes, with its tests, to the Muse tool, its only caller (`bridge_codex::call_tools::muse::muse_work`) |
| codex's test switches → its callers' tests: the fake Codex launch (`TEST_LAUNCHER`), the standalone reply's World, the Muse tool's held backend | Invert: a crate's `cfg(test)` does not reach another crate's tests, so the caller injects each. The launch (`launch`, `TEST_LAUNCHER`) goes to the voice host, which fills `HostOptions::launch`; `with_host` starts the embedded Codex. `ReplyAudio::new` takes the standalone World, which the voice source picks. The Muse tool takes its backend through a port it owns (`MuseBackend`), which every `AgentBackend` implements; the tool test hands it the held backend |
| codex, input, operator, notes → voice: `normalize_skill_arguments`, `RunnerSkills`, `default_session_catalog`, `prompts` | Move to layer 2 (host) |
| connections → codex: `CURATED_APPS`, `config_edits` | Move: the connections' Codex config edits move to `bridge_connections::config_edits`, which the call host reads |
| settings, operator → codex: `HostOptions`; operator → settings: `prepare_codex_env` | Move: the Codex host configuration joins `bridge_operator::codex_host` in layer 2 |
| endpoint, vision → codex: `MediaCall`, `Options`, `HeldReply` | Move and split: the held reply request (`HeldReply`) is what the camera view sends, so it moves to `bridge_vision` and the call builds it (`MediaCall::held_reply`). The view's call wiring splits: `bridge_vision::{prepare, start}` take the call's parts (its event channel and held reply) and the call drives them (`MediaCall::{prepare_vision, start_vision}`). Opening a remote start's call with its first text reads only the admission below and the call, so it moves to the call (`MediaCall::start_with_opening`); the endpoint's `remote_start` keeps re-exporting the admission's paths |
| endpoint → A2UI: `bridge_a2ui`, `A2ui` | Reorder: A2UI reached the endpoint only through the admission hub's re-exported paths (`bridge_endpoint::voice::{Voice, ParkChanges}`). It reads them from `bridge_wake::admission`, so A2UI is the layer below the endpoint and the endpoint's screen commands drive it downward, with no new upward reference |
| wake → codex: `ClientTool` | Move: the voice's own function tool is data the timers and the voice build; it goes to `bridge_wake::ClientTool`, and the call engine reads it through `name`, `spec` and `runner` |
| state → connections: `credentials::{adopt_legacy, file}` | Move: the credential file layout goes to state |
| trace → wake, A2UI, endpoint: `cron::NAMES`, `upload::NAME`, `Seen`, `remote_start::remote` | Move to the trace: tool names, the seen-render hashes and the remote-start marker are what it records |
| mcp → voice, runtime, Muse: `voice_entry::execute`, `Control`, `SIM_CLOCK` | Move: the simulated-clock driver (`bridge_mcp::bridge_clock`) is an entry point and goes to the binary (`bridge_runtime::bridge_clock`) |
| mcp → settings: `openai_account::Account` | Invert: the grant's operator listener serves the account's sign-in status and relink through `AccountRoutes`, a trait it owns; settings implements it |
| state → operator: `codex_host::prepare_codex_env` | Split: the state locks (`lock`) and repairs (`Locked::reconcile`); the binary prepares Codex's environment between them. The pure environment (`codex_env`, `certificates`, `CODEX_HOME`) moves to the state, whose token layout and tests read it |
| mcp → input: `loopback` | Move to core (`address::loopback`) |
| health → mcp: `impl McpGrant for Grant` | Move: the impl goes with the grant |
| input → mcp, operator, voice: `Settings::configured`, `validate_configured_origin`, `RunnerSkills` | Move: input, the operator's origin checks and the runner skills go to layer 2 together; the grant settings are in the state below |
| settings → endpoint: `Runtime`, `Control`, `OwnCamera`, `voice::local_scope`, `UNAVAILABLE` | Split: the settings service, which drives the endpoint runtime, moves up to the endpoint; the endpoint's `UNAVAILABLE` warning moves down to settings |
| operator → voice: `default_session_catalog` | Split: `codex tools --json` and its declarations are the binary's wiring (`bridge_runtime::operator`); parsing and preparation stay in the host |
| runner skills → A2UI: `ScreenSkill` | Move: the screen skill's type goes with the runner skills; A2UI builds it |
| prompts, runner skills → notes: `notes_files` | Move: the owner-only home files go to layer 2 |
| camera, speaker, upload tests → vision, lips, voice: `vision_uses_bus`, `lips_measure_reply_only`, the upload tool's T3 cases | Move: each test goes up beside the layer it goes through (`bridge_vision::bus_tests`, `bridge_pacing`'s reply lips tests, `bridge_voice::controls`' upload tests); the camera and speaker fixtures they use are `fake` items (`own_tests`, `Speaker::clip_fixture`) |
| endpoint tests → voice: `bridge_voice::endpoint_fixture` | Move: the hub's command, pairing, setup, snapshot, speaker and voice tests go up beside the fixture (`bridge_voice::endpoint_tests`); the endpoint's loopback runtime they build is a `fake` item (`Runtime::loopback`), which takes the link's exchange so the feature needs no mock dependency |
| endpoint, A2UI tests → voice: `Art`, `ServeNotice`; → runtime: `bridge_presentation` | Move: the tests read them where they live, in layer 1 (`echo_bridge_world::{faces::Art, bridge_presentation}`) and the admission module (`bridge_wake::admission::ServeNotice`) |
| endpoint TLS tests → binary tests: `bridge_tls_peer::certificate` | Move: the test certificate goes down to a `fake` item (`bridge_endpoint::fixture::certificate`), which returns an error instead of panicking; the bridge's local HTTPS peer calls it |
| codex tests → voice: `conversation`, `tool_conversation`, `serve`, the voice retry's timer fixtures | Move: the tests that run the voice owner go up beside it (`bridge_voice::codex_tests`); the signaling, peer and tool fixtures they share with the call's own tests are `fake` items (`bridge_codex::fixture`) that check the wire and return an error instead of panicking, and each crate's tests call them through shims under the old names |
| voice → runtime: `bridge_screen::{Screen, approval::Approvals}` | Move: the screen server handle (`bridge_screen`) leaves the binary's wiring for its own module, one layer below the voice and above the health listener it reads. The voice and the operator's command-line sign-in reference it downward; `bridge_runtime` still re-exports `VoiceScreen` |
| voice → runtime: `Control`, `owner_runtime`, `publish` | Move: the host control boundary and the owner's threaded runtime go to the voice entry that runs them (`bridge_voice::voice_entry`), and the stdout receipts to the voice view's module beside it (`bridge_voice::bridge_events`). `bridge_runtime` re-exports `Control` and `owner_runtime` for the clock driver and `main`. `echo-bridge` has no upward reference left |
| voice's test switch → its tests: the fake Codex launch (`voice_host::launch`, `Some` only under `cfg(test)`) | Invert: the voice owner takes the launch as a value (`Configured::with_launch`, `None` by default), so production passes `None` and no function body switches on `cfg(test)`. The tests that scope `TEST_LAUNCHER` inject `fixture_launch`, which starts the fake inside the scope and the embedded Codex outside it |
| voice's test switch → its tests: the pinned wake time (`bridge_time::wake_time`, which read `TEST_WAKE_TIME` under `cfg(test)`) | Invert: the voice reads the wake clock its call `Options` carry (`wake_time`), including the serve path's call-start context, which read the global before. Production passes `bridge_time::now`; the tests that pin `TEST_WAKE_TIME` inject `bridge_time::fixture_wake_time` |
| voice's session → admission: `ServeOptions`, whose `conversation` the session implements | Move: the serving options are plain data; they go to the session controller (`bridge_voice::session_controller`), beside the session that builds each conversation's options from them, and `bridge_voice` re-exports them |
| voice tests → runtime: the paused-clock driver (`bridge_clock::drive`) | Move: it goes to layer 1, beside the receipt the clock driver writes (`echo_bridge_world::clock_receipt::drive`); the voice tests call it there |
| operator's test switch → its tests: the screen observer (a `cfg(test)` parameter and block) | Invert: `execute_with_supervisor` always takes what to do with the bound screen (`Option<Bound>`), and production passes `None`; the sign-in tests pass a closure that takes the screen's address and actions (`Screen::release_observer`) |
| voice's test switch → its tests: the standalone reply's World (`voice_source::standalone_world`, the voice fixture's floor only under `cfg(test)`) | Invert: the voice's `Options` and `SessionOptions` carry it (`standalone_world`); the bridge passes `Controller::new`, the voice's unit tests `Controller::for_voice_fixture`, and the integration tests `Controller::new` as before |

A pull request that finds an edge this table misses follows the same order of preference and adds its row.

## Consequences

- A change in a moved crate rebuilds that crate's tests and `echo-bridge`, not the other way round.
- `echo-bridge-install`'s migration test, which reads the boot repair, depends on `echo-bridge-state`, not on
  `echo-bridge`: a bridge change no longer rebuilds install's test target.
- `targeted.yml` runs the native install transaction tests from `echo-bridge-install`'s lib test target.
- No module of `echo-bridge` may gain a new upward reference: a new feature that needs one moves the item first.
  `cargo xtask lint-shape` enforces it from `module-layers.toml`: the layer order of the crate's top-level modules,
  one module per layer, and the exact list of upward references that existed when the lint landed. The lint reads
  `crate::` and `super::` paths and `use` trees outside `#[cfg(test)]` items, so tests may reach any layer. A new
  upward reference fails, and so does a listed one that no longer occurs; the list only shrinks. Each split pull
  request moves its modules' entries out with them, and a crate split from `echo-bridge` keeps no list.
- `echo-bridge-core`'s `fake` feature gives `echo-bridge`'s tests the offline health listener. The bridge's own
  tests of its kill marker and trace file modes stay in `echo-bridge`, beside the code they cover.
- `echo-bridge-world`'s `fake` feature gives `echo-bridge`'s tests the World's and session's test constructors,
  the clock receipt's voice-test seam and drawn emote art. Tests that need a layer above stay in `echo-bridge`:
  the reply playout and lip sync tests (they use the call's `ReplyAudio`) and the face tests that go through
  the voice tools or a served screen.
- `echo-bridge-world` owns the lab's fixture binaries, `echo-lab-sim-bridge` and `echo-lab-sim-script`, and their
  T3 witness (`sim_bridge_cli`): they drive only the World witness (`bridge_world::witness::HelperWorld`). They
  never ship; `build-echo` builds only the `echo-bridge` binary. The move took `echo-bridge`'s `tests` from 20,192
  to 19,305 lines, within ADR 0055's cap, so its `tests` ratchet entry is gone.
- `echo-bridge-state`'s `fake` feature gives `echo-bridge`'s tests the grant owner's test constructor
  (`Runtime::open`), its auth client for approving a mock link and the paused-clock driver (`bridge_mcp::drive`).
  The bridge's MCP trust tests and their local HTTPS peer stay in `echo-bridge`: they go through the voice tools.
- `echo-bridge-host` has no `fake` feature. The bridge's tests start their fake Codex through `HostOptions::launch`,
  which they inject (`Configured::with_launch`, `voice_host::fixture_launch`), and the prompt admission test serves
  Settings over HTTP from its own fixture. Two `echo_bridge` paths changed: `bridge_settings::SettingsService` is
  `bridge_voice::SettingsService`, and `bridge_operator::{execute, codex_tools}` is `bridge_runtime::operator`.
- `echo-bridge-wake`'s `fake` feature gives `echo-bridge`'s tests the timer fixtures (`bridge_wake::cron::fixture`:
  a timer owner on a fixed clock, a live remote call that runs loops), the reminders' test owner, the text start's
  run, the agent's own camera over a fake source (`bridge_camera::own_tests`), the frame feed's test constructor,
  the upload tool's extra CA and a mixed speaker clip. It only adds items. Fixtures it compiles outside `cfg(test)`
  return `None` or an error instead of panicking; the tests unwrap them.
- `echo-bridge-endpoint`'s `fake` feature gives `echo-bridge`'s tests the endpoint's loopback runtime
  (`Runtime::loopback`), the test certificate (`bridge_endpoint::fixture::certificate`), the route report's refresh
  interval (`REPORT_REFRESH`), the settings service's endpoint (`SettingsService::with_endpoint`), a covered A2UI
  surface (`A2ui::cover`) and the camera view's current look (`bridge_vision::look`). It only adds items, and
  `Runtime::loopback` returns `None` instead of panicking. The items `echo-bridge` uses from the moved modules are
  `pub` instead of `pub(crate)`; `echo-bridge` still imports the modules privately.
- `echo-bridge-codex`'s `fake` feature gives `echo-bridge`'s tests the call fixtures (`bridge_codex::fixture`: the
  in-memory JSONL app server and its checked replies, the controlled and silent-voice peers, the tool host, catalog
  and budget, and a setup-trace seam) and the reply's mouth fixtures (`ReplyAudio::{try_mouth_fixture,
  try_push_pcm, try_handoff}`). It only adds items, and each returns an error instead of panicking; the bridge's
  tests unwrap them through shims under the old names (`bridge_voice::codex_tests`, `reply_fixture`). The items
  `echo-bridge` uses are `pub` instead of `pub(crate)`.
- `echo-bridge-voice-session`'s `fake` feature gives `echo-bridge`'s tests the loop-listen capture source
  (`bridge_voice::fixture::LoopSource`), a direct call to the session tools' local host (`Tools::call_local`) and
  the screen's action observer (`Screen::release_observer`). It only adds items, and each returns an error instead
  of panicking. The items the voice owner and the binary use are `pub` instead of `pub(crate)`.
  `module-layers.toml` keeps the session's own module order (health, screen, voice).
- `echo-bridge-voice`'s `fake` feature gives `echo-bridge`'s endpoint tests the owner's admission fixture
  (`bridge_voice::owner_fixture`: the in-memory media peer, the serving options and the example configuration's
  admission, re-exported as `bridge_voice::endpoint_fixture`). It only adds items, and the admission returns an
  error instead of panicking. The entry the simulated clock drives (`voice_entry::execute`) is `pub` instead of
  `pub(crate)`. `module-layers.toml` keeps the owner's own module order (time, voice).

## Packages covered

- `echo-bridge`
- `echo-bridge-codex`
- `echo-bridge-core`
- `echo-bridge-endpoint`
- `echo-bridge-host`
- `echo-bridge-install`
- `echo-bridge-state`
- `echo-bridge-voice`
- `echo-bridge-voice-session`
- `echo-bridge-wake`
- `echo-bridge-world`
