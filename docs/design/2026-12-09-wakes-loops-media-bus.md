---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: proposal, revised with the owner's answers of 2026-12-09
---

# Wakes, loops and a shared media bus

## 1. What the owner asked for

The owner wants three kinds of wake, and media to go with them:

1. **Remote start with parameters.** A customer, through Port OS, starts the agent with a request and its
   parameters.
2. **Agent-set wakes.** The agent sets its own timer or alarm to be started again later. If a session is already
   live, the wake is delivered into that session instead.
3. **In-session loops and watchers.** While a session is open, the agent can arm a repeating wake ("every 5 s") or
   a watcher ("when this file appears", "when this cloud task finishes"). This works like Claude Code's `/loop`,
   `ScheduleWakeup` and `Monitor`: the agent is woken with its own prompt.

On top of these, the delegate agent can:

- play audio on the Echo's speaker;
- take a snapshot and record it in Notion;
- show the owner's own camera ("face cam") on screen, placed like the clock;
- edit a photo and show the edited picture on screen.

The main idea: **the primary audio and video streams can be read by secondary systems and written into by them**,
and **the agent can arm loops that wake it again**.

The owner's three journeys:

- **Customer wake.** The customer sets an alarm for 10:00. At 10:00 the agent is told to wake the user. The room
  may be dark. It checks whether the user is awake and keeps pinging every 5 s, watching the camera, until they are
  up.
- **Photo capture and edit.** "Take a photo of me", then "change it with your image edit tool". The delegate edits
  the photo and shows the result on screen.
- **Remote agent messages the voice agent.** When a Claude task finishes, Claude messages the Echo through the
  Port OS MCP, and the voice agent tells the user.

### Owner's answers (2026-12-09)

- **Who may message the Echo.** Inside the Echo, anyone: every on-device component and tool may post a wake.
  From outside, standard Port OS authorization decides; the Echo adds no second gate.
- **Camera images.** They may be uploaded whenever the agent can do it. There is no extra host allowlist or origin
  check.
- **Clips.** They play at the same time as the voice, with the voice ducking them.
- **Loops.** They do not outlive a session. One-shot timers and schedules stay durable (they are what starts a new
  session later).
- **Lights.** An alarm may turn on lights. It acts as whichever Port OS principal is active on the Echo (the grant
  owner's link).
- **Messages.** Use Port OS's existing agent interface, `assistant-session` (owner pointed at `start-session` in the
  public reference), rather than a new one (section 4.2).
- **Pictures.** Point at local files. There is no new URI scheme (section 4.6).
- **Photo edit.** It goes through Codex's own image tool, not Port OS image generation (section 4.7).

## 2. What exists today

All file paths are under `crates/`.

| Need | Today | Gap |
| --- | --- | --- |
| Remote start | `assistant-session/start-session {reason, initialText?, listen?}` (`echo-bridge/src/bridge_endpoint/commands.rs`, `remote_start.rs`), Port OS's agent interface | Refused `BUSY` while a session is live; no structured parameters |
| Deliver into a live call | The A2UI route sends to the live call's `CallInbox`, or starts a session (`bridge_a2ui/route.rs`) | Only screen actions use it |
| Speak injected text | `realtime_text_turn` (`conversation.item.create` then `response.create`) on v2; `appendText` on v3 (`bridge_codex/call_text/mod.rs`) | One pending text at a time |
| Timers | `echo-sub-timers` counts core ticks. The `echo-svc-cron` service (single-binary plan §2.4, ADR 0050 "Deferred") is not built | Everything |
| Async push-back | None. Results return only inside a turn | Everything |
| Microphone | One owner: `MicrophoneRun::recv` → `voice_source.rs` → media peer | No fan-out |
| Camera | The screen app's Camera2 stream → `Camera::stream` (one per app connection) → `Newest` and `<private>/vision/latest.jpg` → realtime vision. Port OS `snapshot/get-snapshot`, served locally | Only runs while vision runs; no subscribers |
| Speaker | One owner per playback (`play_with_timeout`); earcons wait for idle | No mixing, no clips |
| Screen images | A2UI `Image` takes `https://` only (`echo-screen-contract/src/a2ui/validate.rs`) | Local files cannot be shown |
| Camera preview | None | Everything |
| Notion | Connector and device MCP. Notion's `create-file-upload` returns a short-lived URL for one multipart POST | Nothing sends bytes to it |
| Image edit | Codex 0.174 (the pin) has `image_gen.imagegen`. It generates, and edits local files through `referenced_image_paths`, for OpenAI providers. The result is an `ImageGenerationItem` with `savedPath` | Not yet confirmed in the embedded build's tool list |
| Port OS scheduling | Flows with a `scheduler` node (cron or RRULE, IANA zone) and `endpoint-dispatch` | Ready |
| Port OS live media | `rtc-session` with `SHARED` subscribers | Not declared by the Echo |

Feasible: yes. What is missing is four owners, each generalizing something that exists today:

- a **wake inbox**;
- a **cron service**;
- a **media bus** (camera, microphone, mixer);
- **local file serving** for the screen.

## 3. Approaches considered

**Where wakes and loops live.**

| Approach | For | Against |
| --- | --- | --- |
| **A. On-device cron service plus one wake inbox (chosen)** | Matches the owner's 2026-11-22 answer 5 ("timers on the device"). Works offline. 5 s loops stay local and cheap. Tests run under the paused clock | A new service crate and store |
| B. Everything in Port OS flows | No Echo code for alarms | The agent would write Port OS flows over MCP. 5 s loops would go through the cloud. Flows have no idea of a session |
| C. The delegate sleeps inside its Codex turn | No new service | Holds a turn and budget open. Dies with the generation. Burns delegate tokens on every tick |

A covers everything the agent arms. Port OS flows stay the customer's way to set alarms from the app. A flow sends
`assistant-session/start-session` to the Echo, which lands in the same inbox.

**How loop ticks are handled.** A tick goes to the **voice** model, not the delegate. The voice already sees one
camera frame a second through realtime vision. A tick is one developer item plus `response.create`, so it costs one
short spoken response. Heavy work (edits, Notion) stays with the delegate.

## 4. The design

```mermaid
flowchart LR
    subgraph Sources
        TX[Port OS assistant-session/start-session]
        FL[Port OS flow: scheduler → endpoint-dispatch]
        CR[echo-svc-cron: timers, schedules, loops]
        WA[watchers: file, cloud task, Port OS event]
        LC[any on-device component or tool]
    end
    FL --> TX
    TX --> IN
    CR --> IN
    WA --> IN
    LC --> IN
    IN[wake inbox] -->|session live| INJ[inject at the next turn boundary]
    IN -->|no session| ST[start a session, agent first]
    subgraph Media bus
        CAM[camera] --> FB[frame bus]
        MIC[mic PCM] --> MT[mic tap]
        MX[mixer: reply, clips, alarm, earcons] --> SPK[speaker]
    end
    FB --> V[realtime vision]
    FB --> SV[self-view]
    FB --> PH[photos in home/workspace]
    PH --> IG[Codex imagegen]
    IG --> PH
    PH --> SCR[screen Image /files/...]
    PH --> UP[upload_file → Notion]
    DEL[delegate tools] --> MX
```

### 4.1 The wake inbox

A new owner in `echo-bridge` (`bridge_wake/`) generalizes `bridge_a2ui/route.rs`. Every source sends one `Wake`:

```text
Wake { id, origin: portos | timer | schedule | loop | watch | screen | local,
       text,             // what the agent is told
       params: JSON,     // ≤ 8 KiB, given to the agent, never spoken
       speak: bool,      // false: context only, no response
       mode: inject_or_start | inject_only,
       loop_id? }
```

Delivery:

- **Live call.** The wake is delivered at the next turn boundary, never during user speech, and never cuts a reply.
  With `speak`, it is a developer item plus `response.create` on v2, or `appendText` then a text turn on v3.
  Without `speak`, it is the item alone. The queue is bounded at 8.
- **No live call.** The existing remote-admission path starts a session, agent first. `initialText` is the wake
  text followed by a params block.
- **Ordering and clean-up.**
  - Wakes from one origin are delivered first in, first out.
  - A loop tick replaces its own older unsent tick, so a slow turn never piles up "check again" messages.
  - At session end, undelivered `inject_only` wakes are dropped.
- **Traces.** `wake.received {origin, mode}`, `wake.delivered {via: inject|start}` and `wake.dropped {reason}`,
  never the text.

Inside the Echo any component may post a wake (owner). The A2UI route becomes one more source.

### 4.2 Port OS: `assistant-session/start-session` is the agent interface

`assistant-session` 1.0 is Port OS's interface for invoking an agent on a device. The Echo already declares and
implements it. Today it has `start-session {reason, initialText?, listen?}`, `end-session {sessionId}` and the
`session-ended` event, and a start is "refused while busy, muted or disabled". Two additions make it the entry point
for every remote wake. Both change one shared contract, so they land in one coordinator change, in Port OS
(`api/ci/assistant-session/1.0`, and the published reference) and in `echo-contracts::endpoint`:

1. **Deliver into a live session.**
   - **Today:** a start with `initialText` while a session is live is refused.
   - **After the change:** the text is delivered into that session at its next turn boundary. The response carries
     the live session's `sessionId` and `state`, plus a new `delivery: STARTED | DELIVERED`. An optional
     `whenActive: DELIVER | REFUSE` (default `DELIVER`) keeps today's behaviour for a caller that asks for it.
   - **Unchanged:** a start without `initialText` while live is still refused `BUSY`, since there is nothing to
     deliver.
2. **Parameters.** An optional `context` object (at most 8 KiB of JSON). It is given to the agent with the text and
   never spoken.

The Echo turns each start into `Wake {origin: portos, mode: inject_or_start, speak: true, params: context}`. Who may
send it stays Port OS's authorization. Port OS's generic `text/text` interface is not used: it carries only
`{text}`, and `assistant-session` is the interface agents already use for the Echo.

What this enables:

- **Claude journey.** Claude calls the Port OS MCP `control` tool with `assistant-session/start-session`
  `{reason: "claude-code task done", initialText: "Claude: task X is done…", listen: false}` on the Echo's route. An
  optional Claude Code hook in the `portos` plugin (`portos-backend/plugins/portos`) sends it when a task stops.
- **Customer alarm from the app.** A flow sends `scheduler` (time, zone) → `endpoint-dispatch`
  `assistant-session/start-session {reason: "alarm", initialText: "Alarm: wake the user up. The room may be
  dark…", context: {kind: "alarm", label}}`. No Echo code is needed beyond the inbox.

### 4.3 The cron service: timers, schedules and loops (`echo-svc-cron`)

This is the service the single-binary plan names. It owns the store, computes due times and posts `TimerDue {id}`
into World. The `echo-sub-timers` reducer reacts and emits `DeliverWake`, which the inbox carries out. Clock and
store are injected.

| Kind | Fires | Lifetime | Store |
| --- | --- | --- | --- |
| `timer` (`at` / `in`) | once | durable: survives restarts and starts a session if none is live | `<private>/cron/wakes.json`, atomic write |
| `schedule` (cron + IANA zone) | each match | durable, until cancelled, `until` or `max_fires` | same |
| `loop` (`every` N s, ≥ 5 s) | repeatedly | **this session only** (owner): ends at session end, `stop_loop`, `max_fires` or `max_minutes` | memory |
| `watch` (section 4.4) | once on its condition | this session only | memory |

**While a loop is armed, it holds its session open.** It counts as activity, as `extend_session` does, up to the
loop's own cap, `loop_max_minutes` (default 30), even past `voice.session_max_seconds`. The session's end (explicit
"stop", Port OS `end-session`, the stop button on the loop tile, or the cap) cancels its loops and watches.

Every entry carries the agent's **prompt and params** from when it was armed. This is the Claude Code model: when a
durable timer fires into a new session, the prompt explains why ("you set this at 22:10 because the user's flight
is at 09:00…").

**Caps** (`[wakes]`): 32 durable entries, 8 session entries, a 5 s minimum period. A durable fire missed during a
restart fires once if it is less than `missed_grace_seconds` late (default 300). Otherwise it is traced
`wake.missed`.

**Tools.** These are delegate dynamic tools. `stop_loop` and `list_wakes` are also realtime client tools, so the
voice can stop a loop at once on "I'm up".

- `set_timer {at | in_seconds, prompt, params?, label?}`
- `set_schedule {cron, tz, prompt, params?, until?, max_fires?}`
- `start_loop {every_seconds, prompt, params?, max_minutes?, max_fires?}`
- `watch {source, condition, prompt, timeout_seconds}`
- `list_wakes`, `cancel_wake {id}`, `stop_loop {id}`

The screen shows armed timers and a running loop as an A2UI `Timer` tile with a stop button. The A2UI design §4.6
left a place for this tile.

### 4.4 Watchers

A watcher is a session-scoped entry triggered by a condition instead of a time.

| Source | Condition | How |
| --- | --- | --- |
| `file` | a path under `home/workspace` is created, changed or removed | 1 s poll on the core tick (no new dependency) |
| `cloud_task` | a Codex Cloud task reaches a terminal state | poll `codex_cloud_task` every 15 s (ADR 0052 client) |
| `portos_event` | a Port OS attribute or event (motion, door) | a Port OS subscription through the grant owner |
| `camera` (later) | motion or a person in frame | frame difference over the frame bus first; the on-device Amazon models later |

When a watcher fires, it posts `Wake {origin: watch}` with its prompt and what it saw (`{path, kind}`,
`{taskId, status}`).

### 4.5 The media bus

Each stream has one owner and bounded, lossy fan-out, so a slow reader never slows the voice path.

- **Frame bus.** It generalizes `Newest` (`bridge_endpoint/snapshot/stream.rs`) and is the only caller of
  `Camera::stream`, since the app allows one stream.
  - Subscribers are reference-counted: the stream starts with the first and stops with the last. Cadence is the
    fastest any subscriber asks for, up to 5 fps for JPEG readers.
  - The shutter rule is enforced here, once: any change or an Unknown reading ends every subscription.
  - Subscribers are realtime vision (moved onto the bus), photos, the camera watcher and, later, remote viewers.
    `/camera/latest.jpg` on the screen server reads the newest frame directly (section 4.6).
- **Mic tap.** It broadcasts the post-resample 16 kHz 20 ms frames from `voice_source.rs` and counts drops per
  subscriber. It is off unless something subscribes, and a subscription leaves a trace row. Nothing is written to
  disk, so the "no microphone audio kept" rule holds.
- **Mixer** (new `bridge_speaker/`). It owns the single Wyoming playback stream at 24 kHz and sums its sources each
  20 ms frame.
  - **Sources:** the voice reply, earcons, the alarm sound and delegate clips.
  - **Ducking:** while the reply source has audio, clips and the alarm are ducked (default −12 dB, with 50 ms
    attack and 300 ms release) and return to full level afterwards. The sum is soft-limited.
  - **Lip sync** still measures the reply source before mixing, so the mouth follows the voice, not the music.
  - **Barge-in** flushes the device queue as it does today. The mixer drops only the reply source, and clips resume
    after the flush (about 100 ms gap). The device's echo canceller hears the whole mix as its reference.
  - **Playback runs** while no reply is open are the mixer's own idle runs, the way the idle fanfare plays today.
- **`play_audio {path | https_url, volume?, loop?}` → `clip_id`; `stop_audio {clip_id?}`.** It decodes WAV and
  Ogg-Opus (Opus is already a dependency). MP3 and AAC need `symphonia`, with an ADR. HTTPS downloads are capped at
  10 MiB and 10 minutes of audio.
- **Alarm sound.** A synthesized clip of the bridge's own, like the earcons, played through the mixer. No hassmic
  change ("no C of ours").

### 4.6 Pictures are local files

There is no custom scheme (owner). Photos and edited images are ordinary files under the agent home's workspace,
where every party can already reach them:

- the exec role, as the shell uid, can read them;
- Codex `imagegen` can take them as `referenced_image_paths`, and its save root is set to the same directory;
- the screen server can serve them.

- **Snapshot to file.** The local snapshot intercept (`snapshot/own.rs`) also writes the JPEG to
  `home/workspace/photos/<utc>.jpg` and returns `path` with the image.
- **Screen.** The screen server serves the newest camera frame at `/camera/latest.jpg` and files under
  `/files/photos/…` and `/files/images/…`. Both sit behind the existing pairing-token admission, read-only, with no
  directory listing and no path outside those roots.
  - A2UI `Image` and `Gallery` accept these loopback paths as well as `https://`. This is a screen-contract
    validator change and lands first, in its own change.
  - Images from connection results stay refused.
- **Clean-up.** Files under `photos/` and `images/` older than 24 h are removed. The total is capped at 64 MiB,
  oldest first. A file the agent moves elsewhere in the workspace is the agent's to keep.
- **Upload: `upload_file {path, upload_url, headers, field}`.** The bridge sends one multipart POST over HTTPS. For
  Notion, the agent calls Notion's `create-file-upload`, then `upload_file`, then attaches the file with the
  returned markdown. Image bytes never go through the model. There is no host allowlist or origin gate (owner).
  Traces record the host and size, never the URL or bytes.

### 4.7 Photo edit through Codex `imagegen`

The pinned Codex (0.174) ships `image_gen.imagegen`. It generates images, and edits local files given as
`referenced_image_paths`. It is offered to OpenAI providers (the ChatGPT sign-in qualifies), and it reports an
`ImageGenerationItem` with `savedPath`.

1. **Confirm the tool is in the embedded build.** `echo-bridge codex tools --json` must list `image_gen` on the
   Echo's thread. If it is missing, turn on the extension in the embedded app server's configuration.
2. **Set the save root** to `home/workspace/images/`, so `savedPath` is servable at once.
3. **Show the result.** When the bridge sees a completed `ImageGenerationItem` with a `savedPath` under that root,
   the delegate shows it with `screen_render` (`Image` `/files/images/<name>`). The runner prompt gets one line
   saying so.
4. **Latency.** imagegen can take a minute or more. The voice says it is working, and the run's dispatch-wait rules
   already keep the session open.

No Port OS image change is needed.

### 4.8 Self-view ("face cam")

The self-view is a native camera preview, not frames over SSE.

- The screen app adds a `TextureView` preview surface to the **same** Camera2 capture session that feeds the
  `ImageReader`, so the preview and the stream share one camera.
- `ScreenFrame.self_view {visible, corner, size}` is a screen-contract change. The page draws its frame, and
  `MainActivity` overlays the `TextureView` in that rectangle above the WebView.
- It is hidden when the shutter closes, under mute, and on a full-screen card.
- It is toggled by voice ("show me the camera"), by Settings, and by a `generative-ui` `CameraView` component that
  only reserves the rectangle.

The result is 30 fps at almost no CPU cost, and pixels never leave the app.

### 4.9 Remote viewers (later)

The Echo declares `rtc-session` with `SHARED` mode. Subscribers get the frame bus as video and the mic tap as audio
through `echo-media`'s webrtc-rs peer. None of the three journeys needs this. The frame bus and mic tap are shaped
so that it adds a consumer, not a new path.

## 5. The journeys end to end

**Customer wake.**

1. The customer makes a Port OS flow: `scheduler` at 10:00 → `endpoint-dispatch` `start-session` "Alarm: wake the
   user…". Or they say
   "wake me at 10" and the agent calls `set_timer`.
2. At 10:00 the inbox finds no call and starts a session, agent first.
3. The agent:
   - turns on lights as the Echo's Port OS principal;
   - starts the alarm clip with `play_audio` and `loop`;
   - calls `start_loop {every_seconds: 5, max_minutes: 20, prompt: "check the newest frame; if asleep,
     escalate"}`.
4. Each tick is one short voice response. The clip keeps playing, ducked under the voice.
5. The user says "I'm up", or the voice judges they are awake. The voice calls `stop_loop` and `stop_audio`, and
   the session ends normally.

**Photo capture and edit.**

1. "Take a photo of me." The delegate calls `snapshot/get-snapshot` and gets `path`. It calls `screen_render` with
   `Image /files/photos/<utc>.jpg`.
2. "Make it a watercolor." The delegate calls `imagegen` with `referenced_image_paths: [path]`. It gets `savedPath`
   and shows `/files/images/<name>`.
3. "Save it to Notion." The delegate calls `create-file-upload`, then `upload_file`, then `create-pages` with the
   returned markdown.

**Remote agent message.** Claude calls `control` with `assistant-session/start-session`: "Claude: task X is
done…".

- If a conversation is going, the text is injected at the next turn boundary.
- If the Echo is idle, a session starts and the voice says it.

## 6. Tests

Tests follow the standing rules: fake clocks, the smallest test that gives the coverage, and asserted values.

### T1 (unit, paused clock, no IO)

**Cron**

- Parsing `at`, `in`, cron+zone and `every`, including DST gaps and repeats in `Europe/London` and
  `America/New_York`.
- `next_due` across a restart, the missed-fire grace, the caps.
- The store round trip in a temp dir, where a torn write keeps the last good store.

**Timers reducer in World**

- `TimerDue` produces exactly one `DeliverWake`.
- Session end cancels loops and watches and keeps timers and schedules.
- `next_deadline` equals the earliest due time.
- An armed loop extends the session up to its cap and no further.

**Wake inbox** (fake call inbox and fake remote admission)

- Live: injected at a turn boundary, never during user speech.
- Idle: started with the params block.
- Full: refused.
- Coalescing: a tick replaces its older unsent tick.
- `context` becomes `params` and is never spoken.
- A start without `initialText` while live is refused `BUSY`; `whenActive: REFUSE` restores today's refusal.

**Frame bus** (`FakeCamera`)

- The stream starts with the first subscriber and stops with the last.
- A shutter change ends every subscription.
- A stalled subscriber drops and counts frames while the others still receive.

**Mic tap**

- A stalled tap never blocks the voice path.
- A zero-allocation case in `world_alloc_t3.rs`.

**Mixer** (frames rendered for given inputs, no playback)

- The sum of a reply and a clip equals the expected samples, with the clip at −12 dB after the attack.
- The release returns to full gain in 300 ms of frames.
- Barge drops the reply source and keeps the clip.
- The limiter holds peaks under full scale.
- Lip samples come from the reply source alone.

**Files**

- The 24 h sweep under the fake clock, and the byte cap.
- The screen server refuses `..`, symlinks out of the roots, and listing.

**`upload_file`**

- The multipart shape against a loopback server.
- Headers are passed through; the URL never appears in traces.

### T2 (contract)

- `start-session` with `context` and `whenActive` round trips, and an unknown key is refused.
- The response's `delivery` is present and is `STARTED` or `DELIVERED`.
- A2UI accepts `/files/…` and `/camera/latest.jpg` and refuses other paths.
- `ScreenFrame.self_view`.

### T3 (component, loopback)

- **Gateway test peer** (`bridge_endpoint/voice_tests.rs`):
  - `start-session` while idle starts a session (`delivery: STARTED`);
  - `start-session` during a run is delivered (`delivery: DELIVERED`, the live `sessionId`), and the fake realtime provider sees exactly one
    `conversation.item.create` and one `response.create`.
- **Screen render goldens** (headless Chromium, `page.clock`): an `Image` from `/files/photos/…`, the self-view
  rectangle in each corner, and the `Timer` tile at a fixed time.
- **JVM** (`StreamCaptureTest.java`): the capture session has preview and reader outputs, and the shutter hides the
  preview.
- **Watchers:** the file watcher on a temp workspace, and the cloud-task watcher against a fake cloud client.
- **Codex embed journey** (`echo-codex-embed/tests/support/codex_journey.rs`): the thread's tool list contains
  `image_gen`, and a faked image backend returns `savedPath` under the configured root.

### T3 echo-lab scenarios

Each runs with `--driver sim` and the sim clock, and the same file runs for `cloud` and `device`.

| Scenario | Proves |
| --- | --- |
| `wake-remote-idle.yaml` | `start-session` while idle produces `wake.delivered {via: start}`, and the spoken reply contains the text |
| `wake-remote-live.yaml` | during a run it produces `wake.delivered {via: inject}` and one extra reply, with no cut |
| `wake-timer-durable.yaml` | `set_timer` 600 s, then `restart`, then advance the clock: a new session with the stored prompt |
| `wake-loop-alarm.yaml` | ticks at 5 s; the voice calls `stop_loop` on the 4th: exactly 4 `wake.delivered {origin: loop}`, `loop.stopped {by: voice}` |
| `wake-loop-capped.yaml` | with no stop, the loop ends at `max_fires`: `loop.stopped {by: cap}`, and the session ends with it |
| `wake-watch-file.yaml` | the delegate arms a file watch and the provider writes the file through exec: one wake with `{path}` |
| `audio-clip-ducked.yaml` | a clip started before a reply keeps playing; `reply.quality` shows the duck; barge keeps the clip |
| `photo-edit-screen.yaml` | snapshot `path`, then a scripted `imagegen` item with `savedPath`, then a page message with `Image /files/images/…` |

The sim provider (`echo-lab/src/lab_run/sim/session/provider.rs`) gets the scripted controls these need: call a
tool, stop on tick N, write a file, and emit an image-generation item.

### T4 (Port OS pilot, test principal)

- A pilot flow `scheduler` → `endpoint-dispatch` `start-session` reaches the sim bridge.
- An MCP `control` `assistant-session/start-session`, as Claude would send it, reaches the sim bridge, and the session state is reported
  back.

### T5 (bench, coordinator only, closing the loop through the Ring)

- The alarm loop is stopped by a spoken "I'm up".
- Photo, edit, then screen.
- A Notion page holds the image.
- A Claude task-done message is spoken.

## 7. Delivery order

Contracts come first and only from the coordinator. Each later row is one or more factory lanes.

| # | Change | Depends on | Delivers |
| --- | --- | --- | --- |
| C1 | Contracts: `assistant-session` `start-session` delivers into a live session and takes `context` (Port OS and `echo-contracts`); core-api `TimerDue` and `DeliverWake`; screen contract local paths, `self_view`, `Timer` and `CameraView` | none | the shapes |
| 1 | Wake inbox; A2UI route and `start-session` moved onto it | C1 | the Claude message; remote start with params |
| 2 | `portos` plugin hook and skill line "tell my Echo"; a flow template for alarms | 1 | the Claude journey; app-set alarms |
| 3 | `echo-svc-cron` and reducer; `set_timer`, `set_schedule`, `list_wakes`, `cancel_wake` | C1, 1 | durable agent timers |
| 4 | Loops (both sides, session hold) and watchers (file, cloud task) | 3 | in-session loops; the alarm loop |
| 5 | Mixer with ducking, `play_audio` and `stop_audio`, the alarm clip | none | concurrent audio from the delegate |
| 6 | Frame bus (vision moved onto it), snapshot `path`, `/files` and `/camera/latest.jpg` | C1 | readable video; local images on screen |
| 7 | Codex `imagegen` check, save root, prompt line | 6 | photo edit |
| 8 | `upload_file` | 6 | snapshot to Notion |
| 9 | Self-view: preview surface, page rectangle, toggles | C1, 6 | the face cam |
| 10 | Mic tap, `portos_event` and `camera` watchers | 4, 6 | richer watchers |
| 11 | `rtc-session` `SHARED` remote viewers | 6, 10 | streams readable by remote systems |

Rows 1, 5 and 6 can be built in parallel. Under the one-open-PR rule they still land on main one at a time.

## 8. Non-goals

- No new wake word or gaze wake.
- No recording of microphone audio to disk.
- No change to hassmic's C.
- Port OS keeps owning authorization. Every new bridge tool joins the exact tool allowlist.
