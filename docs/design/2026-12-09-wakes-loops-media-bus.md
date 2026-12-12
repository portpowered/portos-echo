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

## 2. Baseline before the wakes plan

This table records the starting point for the plan. The operator-facing behavior is in
[configuration](../configuration.md#wakes-and-scheduling). All file paths in the table are under `crates/`.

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
        CR[portos-cron: timers, schedules, loops]
        WA[watchers: file, cloud task, motion]
        LC[any on-device component or tool]
    end
    FL --> TX
    TX --> IN
    CR --> IN
    WA --> IN
    LC --> IN
    IN[wake inbox] -->|session live| INJ[inject at the next turn boundary]
    IN -->|watch fires while parked| RE[open a call in the same session]
    IN -->|no session| ST[start a session, agent first]
    subgraph Media bus
        CAM[camera] --> FB[frame bus]
        MIC[mic PCM] --> MT[mic tap]
        MX[mixer: reply, clips, alarm, earcons] --> SPK[speaker]
    end
    FB --> V[realtime vision]
    FB --> PH[core-owned media/photos]
    PH --> HI[latest snapshot in thread history]
    HI --> IG[Codex imagegen]
    IG --> IM[core-owned media/images]
    PH --> SCR[paired screen Image /media/...]
    IM --> SCR
    PH --> UP[delegate upload_file]
    IM --> UP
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

`assistant-session` 1.0 is the existing Port OS interface. `start-session` takes `reason`, optional `initialText`,
`listen`, `context` and `whenActive`. An admitted idle start returns `STARTED`. A live text wake with
`whenActive: DELIVER` (the default) returns `DELIVERED` on the live `sessionId`. The voice sees it at the next
safe turn boundary. `whenActive: REFUSE` or a live start without text returns `BUSY`. The optional `context`
object has an 8192-byte compact JSON limit and is supplied to the agent with the text. The same interface
provides `end-session {sessionId}` and the `session-ended` event.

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

### 4.3 The cron service: timers, schedules and loops

`portos-cron` computes due times with an injected clock and uses the durable file store provided by
`echo-svc-cron`. The bridge reports due entries to World. The `portos-timers` reducer, through the
`echo-sub-timers` adapter, emits `DeliverWake`, which the inbox carries out.

| Kind | Fires | Lifetime | Store |
| --- | --- | --- | --- |
| `timer` (`at` / `in_seconds`) | once | durable: survives restarts and starts a session if none is live | `<private>/cron/wakes.json`, atomic write, mode 0600 |
| `schedule` (cron + IANA zone) | each match | durable, until cancelled, `until` or `max_fires` | same |
| `loop` (`every_seconds`, minimum 5 s by default) | repeatedly | **this session only**: ends at session end, `stop_loop`, an `until` match or the fire/time cap | memory |
| `watch` (section 4.4) | once on its condition | this session only | memory |

The five-field cron parser accepts minute, hour, day of month, month and day of week, with `*`, lists, ranges and
steps. `jiff` evaluates the expression in the specified IANA zone and uses Android's time-zone data on device.

**While a loop is armed, it holds its session open.** It can outlast the normal `voice.session_max_seconds` up to
its configured cap (`loop_max_minutes`, default 30). The loop tile's stop button or `stop_loop` removes the hold.
Ending the session explicitly, including through Port OS `end-session`, cancels its loops and watches.

Every entry carries the agent's **prompt and params** from when it was armed. This is the Claude Code model: when a
durable timer fires into a new session, the prompt explains why ("you set this at 22:10 because the user's flight
is at 09:00…").

**Caps** (`[wakes]`): 32 durable entries, 8 session entries, a 5 s minimum period. A durable fire missed during a
restart fires once if it is less than `missed_grace_seconds` late (default 300). Otherwise it is traced
`wake.missed`.

**Tools.** Section 4.10 defines them. The runner gets eight, and the voice gets `set_timer`, `list_wakes`,
`cancel_wake` and `stop_loop`.

The screen shows armed timers and a running loop as an A2UI `Timer` tile with a stop button. The A2UI design §4.6
left a place for this tile.

### 4.4 Watchers

A watcher is a session-scoped entry triggered by a condition instead of a time.

| Source | Condition | How |
| --- | --- | --- |
| `file` | a path under `<home>/workspace` or `<home>/media` is created, modified or removed | 1 s poll on the core tick, without `notify` |
| `cloud_task` | a Codex Cloud task reaches a terminal state | poll `codex_cloud_task` every 15 s (ADR 0052 client) |
| `portos` | planned Port OS attribute or event condition | refused as `unavailable` pending grant-bound event delivery |
| `presence` | motion-based `arrived` or `left` | the presence state machine (section 4.10) samples JPEGs from the frame bus |

When a watcher fires, it posts `Wake {origin: watch}` with its prompt and what it saw (`{path, kind}`,
`{taskId, status}`).

### 4.5 The media bus

Each stream has one owner and bounded, lossy fan-out, so a slow reader never slows the voice path.

- **Frame bus.** It generalizes `Newest` (`bridge_endpoint/snapshot/stream.rs`) and is the only caller of
  `Camera::stream`, since the app allows one stream.
  - Subscribers are reference-counted: the stream starts with the first and stops with the last. Cadence is the
    fastest any subscriber asks for, up to 5 fps for JPEG readers.
  - The shutter rule is enforced here, once: any change or an Unknown reading ends every subscription.
  - Realtime vision and motion detection subscribe. A local snapshot may reuse the latest fresh JPEG, and
    `/camera/latest.jpg` reads a fresh admitted JPEG without starting a stream (section 4.6).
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
- **`play_audio`** takes `path` or HTTPS `url`, with optional `volume` and `loop`, and returns `clip_id`.
  `stop_audio` takes an optional `clip_id`. WAV and MP3 decode through `symphonia`. Clips are limited to 10 MiB
  and ten minutes of decoded audio. Ogg-Opus is deferred.
- **Alarm sound.** A synthesized clip of the bridge's own, like the earcons, played through the mixer. No hassmic
  change ("no C of ours").

### 4.6 Pictures are local files

The core owns `<home>/media/photos/` and `<home>/media/images/`. The exec role owns its separate workspace.

- **Snapshot to file.** With a configured home, the local snapshot intercept can save a JPEG to
  `<home>/media/photos/<name>` and return `path` and `url` with the image.
- **Screen.** A2UI `Image` and `Gallery` can use `/media/photos/<name>`, `/media/images/<name>` and
  `/camera/latest.jpg`. The routes are read-only and require screen pairing. Missing pairing returns HTTP 401.
  Missing files and disallowed paths return HTTP 404. The camera route also returns 404 for a stale frame or a
  closed or unknown shutter. Images sourced from connection results stay refused by the rendering policy.
- **Clean-up.** The bridge removes managed photos and images older than 24 h and caps them at a combined 64 MiB,
  oldest first. Files are mode 0600.
- **Upload.** The delegate calls `upload_file` with an allowed `path` and a presigned HTTPS `upload_url` that
  accepts multipart POST. It admits regular files with one hard link under `<home>/media` or `<home>/workspace`.
  Files in `media/photos/` and `media/images/` must also resolve through the published media store.
  `headers` and `field` are optional. The default field is `file`. For Notion, call
  `create-file-upload` first, then upload and attach the file. The bridge sends the bytes directly. Traces carry
  host and size without the URL, request headers or bytes.

### 4.7 Photo edit through Codex `imagegen`

Codex's stable `image_generation` feature is on by default. The app server installs `image_gen.imagegen` for
OpenAI providers, including ChatGPT sign-in. The Echo uses that tool on its existing Codex thread.

1. Take the local snapshot, then call `image_gen` with `num_last_images_to_include: 1` and omit
   `referenced_image_paths`. The latest snapshot comes from thread history.
2. Codex writes in `codex_home` and reports the `savedPath` of the completed `ImageGenerationItem`. The bridge
   validates the path in the Codex generated-image root and copies the file into `<home>/media/images/`.
3. Use the published `/media/images/<name>` URL in an A2UI `Image` with `screen_render`. The run's dispatch-wait
   rules cover the time spent generating the result.

### 4.8 Self-view (native preview deferred)

The screen contract includes the `self_view` shape and `CameraView`. The native Camera2 preview, placement
and toggles below describe the deferred design.

The self-view is a native camera preview, not frames over SSE.

- The screen app adds a `TextureView` preview surface to the **same** Camera2 capture session that feeds the
  `ImageReader`, so the preview and the stream share one camera.
- `ScreenFrame.self_view {visible, corner, size}` is a screen-contract change. The page draws its frame, and
  `MainActivity` overlays the `TextureView` in that rectangle above the WebView.
- It is hidden when the shutter closes, under mute, and on a full-screen card.
- It is toggled by voice ("show me the camera"), by Settings, and by a `generative-ui` `CameraView` component that
  only reserves the rectangle.

The proposed preview keeps its pixels inside the app.

### 4.9 Remote viewers (later)

The Echo declares `rtc-session` with `SHARED` mode. Subscribers get the frame bus as video and the mic tap as audio
through `echo-media`'s webrtc-rs peer. None of the three journeys needs this. The frame bus and mic tap are shaped
so that it adds a consumer, not a new path.

### 4.10 The agent's interface

Two models act on wakes:

- **The voice.** This is the realtime model. It has client tools and sees the camera at 1 fps while vision
  streams.
- **The runner.** This is the Codex thread. It has dynamic tools and does the work.

The model for all of this is Claude Code:

| Claude Code | Echo |
| --- | --- |
| `ScheduleWakeup` | `set_timer` |
| `CronCreate` | `set_schedule` |
| `/loop` | `start_loop` |
| `Monitor` | `watch` |

**The prompt is the only memory.** Every entry carries a prompt written for whoever receives it. A wake may land
in a new call, with a fresh voice and a fresh runner thread. So the prompt says what to do and why, and holds any
result the user is waiting for. `update_wake` lets the runner write a result into an armed entry after it
finishes the work.

#### Tools

| Tool | Voice | Runner | Arguments | Result |
| --- | --- | --- | --- | --- |
| `set_timer` | yes | yes | `label`, `in_seconds` or `at` (RFC 3339), `prompt?`, `params?`, `speak?` | `{id, label, due, in}` |
| `set_schedule` | no | yes | `label`, `cron` (5 fields), `tz?` (IANA zone override), `prompt`, `params?`, `until?`, `max_fires?` | `{id, label, next, in}` |
| `start_loop` | no | yes | `label`, `every_seconds` (minimum 5 by default), `prompt`, `params?`, `max_minutes?` (configured cap defaults to 30), `max_fires?`, `until?: Condition` | `{id, label, every}` |
| `watch` | no | yes | `label`, `on: Condition`, `prompt`, `params?`, `timeout_seconds` (10–7200), `speak?` | `{id, label, state}` |
| `update_wake` | no | yes | `id`, `prompt?`, `params?`, `label?` | `{id}` |
| `list_wakes` | yes | yes | none | `{wakes: [{id, kind, label, next?, state, armed_by}]}` |
| `cancel_wake` | yes | yes | `id` | `{id, cancelled}` |
| `stop_loop` | yes | yes | `id?` (none: every loop in this session) | `{stopped: [id]}` |

Notes on the table:

- **Schemas.** Every schema has `additionalProperties: false`.
- **Schedule time zone.** An explicit `tz` overrides the default and is refused as `bad_zone` if it cannot be
  resolved. With `tz` omitted, `set_schedule` uses `time_zone` from `[codex]` if it resolves, or the bridge host's
  system time zone if the setting is absent or unresolved.
- **Times in results.** `due` and `next` are local times with the zone (`"07:00 Mon, Europe/London"`). `in` is a
  spoken-length duration (`"9 h 12 min"`).
- **Why the voice gets four tools.** "Set a pasta timer", "what timers do I have", "cancel it" and "I'm up" are the
  common spoken asks. A hand-off for each would cost seconds and a filler line. The voice's `set_timer` prompt
  defaults to `Timer "<label>" is done.`
- **What stays with the runner.** Schedules, loops and watches stay runner-only. Their prompts need the
  runner's context, and arming one is never urgent.
- **Lifetimes.** `set_timer` and `set_schedule` are durable. `start_loop` and `watch` last for the session
  (owner).

#### Conditions

`watch.on` and `start_loop.until` take the same object, tagged by `source`:

| `source` | Fields | Fires when | Facts it adds |
| --- | --- | --- | --- |
| `presence` | `state`: `arrived` or `left`; `min_absent_seconds?` (default 30) | motion satisfies the condition below | `{state, method, absent_seconds}` |
| `file` | `path` (under `home/workspace` or `<home>/media`); `change`: `created`, `modified` or `removed` | the change is seen on the 1 s poll | `{path, change}` |
| `cloud_task` | `task_id` | the task reaches a terminal state | `{taskId, status}` |
| `portos` | `route`, then `attribute` with `equals?`, or `event` | refused as `unavailable` | — |

**Shipped motion conditions:**

- **`arrived`:** motion resumes after the absence window, counted from arming.
- **`left`:** no motion is detected for the requested absence window.

`present` and `looking` are future conditions. A request for either returns `unavailable` with the supported
motion conditions in the reason.

A watch fires once. A `timeout_seconds` expiry fires it once with `{timedOut: true}`, so the agent always hears
back. A loop whose `until` condition fires stops with `loop.stopped {by: condition}`. Its last tick carries the
facts.

#### What the agent receives

A wake reaches the voice as one conversation item. The item has a header, the prompt, and the params block that
`wake_text` builds (section 4.1). The facts sit under a reserved `fired` key, next to the agent's own params.
For example:

````text
[Wake w_7 · watch "Back from errands" · fired 14:02 · armed 13:20 by the runner]
Motion resumed. Tell the user the inbox summary: three replies need attention today.

Parameters (for you, never read aloud):
```json
{"fired": {"presence": {"state": "arrived", "method": "motion", "absent_seconds": 2520}}}
```
````

A loop tick is spoken. Its header gives the tick number, asks for one short line unlike the earlier ticks, and says
how to stop it:

```text
[Loop w_9 · tick 4 · <ask>]
```

The ask reads "say one short new line now, unlike earlier ticks · if the user says they are up or asks to stop, call
stop_loop".

The first text of a new session lists what is still armed, one line each, so the voice can answer "what are you
waiting for?" without a tool call.

#### Refusals

A refused call returns `{error: <code>, reason: <one sentence the voice can say>}` and arms nothing. The codes:

| Code | Meaning |
| --- | --- |
| `too_many` | 32 durable or 8 session entries are already armed |
| `period_too_short` | `every_seconds` is under 15 |
| `in_past` | `at` is already past |
| `bad_cron` | the cron expression does not parse |
| `bad_zone` | the time zone is not a valid IANA zone |
| `outside_roots` | a path is outside the allowed roots |
| `no_session` | a loop was asked for with no live call |
| `unavailable` | the source or condition cannot be measured here, including `portos`, `present` and `looking` |
| `bad_arguments` | the arguments do not match the schema |

#### Sessions: active and parked

Loops and watches cannot outlive their session (owner). A session that only has watches armed does not need a
live voice call, though. A long wait with the call open costs a vision frame a second and streams the room for
nothing. So a session has two states:

- **Active.** The call is open. An armed loop keeps the session active, up to its cap (section 4.3). A loop needs
  the live voice, because each tick is spoken.
- **Parked.** When the call would end on its normal idle rules while a watch is still armed, the call closes and
  the session parks.
  - The armed watches stay, up to their timeouts, within `[wakes] park_max_minutes` (default 120).
  - Microphone audio is no longer streamed (the Echo goes back to wake-word listening), and no frames leave the
    device.
  - The screen shows a "Waiting: `<label>`" tile with a cancel button.
  - An armed presence watch can keep local motion detection on with `park_presence_camera` and a known-open
    shutter.
  - When a watch fires, it starts a call (`InjectOrStart`) in the same session.
  - A wake-word start while parked opens a call in the same session, retaining the armed watches.
  - An explicit end, the tile's cancel, Port OS `end-session` or the park cap ends the session and every entry
    in it.

#### Presence

Presence is computed locally on the Echo. The `method` fact identifies the signal used:

| `method` | Source | Gives | Available |
| --- | --- | --- | --- |
| `motion` | JPEG frame difference on the frame bus at 2 fps, reduced to 80×60 luma | `arrived`, `left` (a pet or curtain can count) | shipped |
| `face` | head boxes from the screen app's detector | `present`, `arrived`, `left` | future follow-user work |
| `looking` | head rotation and engagement | `looking` | future follow-user work |

**The presence state machine.** It is pure and runs on an injected clock:

- A JPEG sample counts as motion when the mean luma change exceeds `wakes.motion_threshold` (default 6.0).
- The reducer uses two of the last three samples for `seen` and ten seconds without a sighting for absence.
- The proposed `looking` signal would require engagement in at least two of three samples for one second.

**Rate and heat.** Motion uses the shared JPEG stream while a motion condition is armed. The bus releases the
camera when its last subscriber leaves. `frames: false` is reserved for future look-only sampling, as specified
in the [presence watcher plan](../superpowers/plans/2026-12-09-wakes-loops-media-bus.md#task-19-the-presence-watcher).

**Privacy.** These rules hold whatever the level:

- No identity: anyone counts as "someone".
- Nothing leaves the device while parked.
- The shutter stops detection. A watch stays armed and its tile says "camera covered".
- Traces carry state changes and the method, never positions or images.

A parked presence watch is an explicit local wait. It can keep detection running after the voice call closes.

#### Outside the agent: Port OS and tests

Owner rule: every capability is reachable over the endpoint, not only through the agent.

- **`reminders-provider` 1.0** (an existing Port OS interface). The Echo declares one list with id `echo`:
  - durable timers and schedules show as reminders: `title` is the label, `notes` is the prompt, and `dueDate` is
    the next fire;
  - `create-reminder` arms a timer, `delete-reminder` cancels one, and `list-reminders` lists them;
  - `update-reminder` changes `notes` or the next `dueDate`. A date at or before the bridge clock is due now.
    A recurring entry retains its cron cadence after the edited occurrence. Update and delete require the
    current `revision` and refuse a stale value with `STALE_REVISION`.

  Loops and watches are not listed, because they belong to a session.
- **`event-detection-sensor` 1.0** (later, `[wakes] publish_presence = false` by default). The Echo publishes
  `human-presence-detection-state` (`VIDEO`) while it measures presence, so Port OS automations can use it.
- **Test injection.** Simulated motion uses synthetic JPEGs through the frame bus. Test injection for look-only
  sampling remains part of the follow-user work.

#### Guidance in the prompts

Both models get these lines (voice: the four tools; runner: all eight):

- **Write every prompt for a stranger.** Say what to do, why, and the result the user is waiting for.
- **Prefer a watch to a loop.** A loop is for when the voice must act on every tick, such as pinging someone awake.
  Never loop to poll something a watch covers.
- **Use `arrived` for renewed motion after an absence.** Describe it as a motion signal.
- **Arm early, fill in late.** For "do X and tell me when I'm back", arm the watch right away, then `update_wake`
  the prompt with the result when the work is done.
- **Say what you armed and when it fires.** Then say nothing more about it until it fires.

#### The three new journeys as calls

1. **"Go triage my inbox and tell me when I'm back."**
   1. The voice hands off.
   2. The runner calls `watch {label: "Back from errands", on: {source: presence, state: arrived}, prompt:
      "Inbox triage is still running…", timeout_seconds: 7200}`, then triages.
   3. When it is done, it calls `update_wake {id, prompt: "<the summary>"}`.
   4. The idle session can park. When motion resumes after the absence window, the watch reopens a call in the
      same session and the voice says the summary.
2. **The 10:00 alarm.**
   1. A durable timer, or a Port OS flow (section 4.2), starts the session with `{kind: "alarm"}`.
   2. The voice hands off.
   3. The runner turns on the lights under its grant, plays the configured home's alarm WAV with `play_audio`
      and starts a loop with `label: "Wake-up"`, `every_seconds: 5`, `prompt: "Ask if they're up."` and
      `max_minutes: 20`.
   4. The voice calls `stop_loop` when it hears "I'm up". The loop cap also stops it. A `looking` condition
      remains deferred.
3. **"Tell me when the build's done."**
   - The runner calls `watch {on: {source: cloud_task, task_id}}`.
   - Or Claude Code, through the Port OS MCP, sends `start-session {initialText, listen: false}` when its own task
     ends. That is not an Echo tool; it reaches the same inbox (section 4.2).

## 5. The journeys end to end

**Customer wake.**

1. The customer makes a Port OS flow: `scheduler` at 10:00 → `endpoint-dispatch` `start-session` "Alarm: wake the
   user…". Or they say
   "wake me at 10" and the agent calls `set_timer`.
2. At 10:00 the inbox finds no call and starts a session, agent first.
3. The agent:
   - turns on lights as the Echo's Port OS principal;
   - starts the alarm clip with `play_audio` and `loop`;
   - calls `start_loop {label: "Wake-up", every_seconds: 5, max_minutes: 20, prompt: "check the newest frame; if asleep,
     escalate"}`.
4. Each tick is one short voice response. The clip keeps playing, ducked under the voice.
5. The user says "I'm up" and the voice calls `stop_loop`. A delegate can stop the alarm with `stop_audio`.
   The session then follows its normal end rules.

**Photo capture and edit.**

1. "Take a photo of me." The delegate takes a local snapshot and receives `path` and `url` when saved. It calls
   `screen_render` with an `Image` using `/media/photos/<name>`.
2. "Make it a watercolor." The delegate calls `image_gen` with `num_last_images_to_include: 1` and no referenced
   path, then shows the published `/media/images/<name>`.
3. "Save it to Notion." The delegate calls `create-file-upload`, then `upload_file`, then `create-pages` with the
   returned markdown.

**Remote agent message.** Claude calls `control` with `assistant-session/start-session`: "Claude: task X is
done…".

- If a conversation is going, the text is injected at the next turn boundary.
- If the Echo is idle, a session starts and the voice says it.

## 6. Tests

Tests follow the standing rules: fake clocks, the smallest test that gives the coverage, and asserted values.

### T1 (unit, paused clock, no IO)

#### Cron

- Parsing `at`, `in`, cron+zone and `every`, including DST gaps and repeats in `Europe/London` and
  `America/New_York`.
- `next_due` across a restart, the missed-fire grace, the caps.
- The store round trip in a temp dir, where a torn write keeps the last good store.

#### Timers reducer in World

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

#### Mic tap

- A stalled tap never blocks the voice path.
- A zero-allocation case in `world_alloc_t3.rs`.

**Mixer** (frames rendered for given inputs, no playback)

- The sum of a reply and a clip equals the expected samples, with the clip at −12 dB after the attack.
- The release returns to full gain in 300 ms of frames.
- Barge drops the reply source and keeps the clip.
- The limiter holds peaks under full scale.
- Lip samples come from the reply source alone.

#### Files

- The 24 h sweep under the fake clock, and the byte cap.
- The screen server refuses `..`, symlinks out of the roots, and listing.

**`upload_file`**

- The multipart shape against a loopback server.
- Headers are passed through; the URL never appears in traces.

### T2 (contract)

- `start-session` with `context` and `whenActive` round trips, and an unknown key is refused.
- The response's `delivery` is present and is `STARTED` or `DELIVERED`.
- A2UI accepts the managed `/media/photos/…` and `/media/images/…` paths and `/camera/latest.jpg`, and refuses
  other local paths.
- `ScreenFrame.self_view`.

### T3 (component, loopback)

- **Gateway test peer** (`bridge_endpoint/voice_tests.rs`):
  - `start-session` while idle starts a session (`delivery: STARTED`);
  - `start-session` during a run is delivered (`delivery: DELIVERED`, the live `sessionId`), and the fake realtime
    provider sees exactly one `conversation.item.create` and one `response.create`.
- **Screen render** (headless Chromium, `page.clock`): an `Image` from `/media/photos/…` and the `Timer` tile at a
  fixed time. Native preview and its JVM coverage belong to the deferred self-view design.
- **Watchers:** the file watcher on a temp workspace, and the cloud-task watcher against a fake cloud client.
- **Image completion:** a scripted `savedPath` under the Codex generated-image root is copied into core-owned
  media and the bridge reports `/media/images/<name>` for display.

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
| `photo-edit-screen.yaml` | local snapshot, then a scripted `imagegen` completion, `media.saved {kind: image}` and an A2UI update for the edited image |

The sim provider (`echo-lab/src/lab_run/sim/session/provider.rs`) gets the scripted controls these need: call a
tool, stop on tick N, write a file, and emit an image-generation item.

### T4 (Port OS pilot, test principal)

- A pilot flow `scheduler` → `endpoint-dispatch` `start-session` reaches the sim bridge.
- An MCP `control` `assistant-session/start-session`, as Claude would send it, reaches the sim bridge, and the session
  state is reported back.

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
| 6 | Frame bus (vision moved onto it), snapshot `path` and `url`, `/media` and `/camera/latest.jpg` | C1 | readable video; local images on screen |
| 7 | Codex `imagegen` from thread history, copy from the Codex save root into core-owned media | 6 | photo edit |
| 8 | `upload_file` | 6 | snapshot to Notion |
| 9 | Self-view: native preview surface, page rectangle and toggles (deferred) | C1, 6 | the face cam |
| 10 | Mic tap and JPEG motion watches. Port OS event delivery and face/looking detection remain follow-ups. | 4, 6 | richer watchers |
| 11 | `rtc-session` `SHARED` remote viewers | 6, 10 | streams readable by remote systems |

Rows 1, 5 and 6 can be built in parallel. Under the one-open-PR rule they still land on main one at a time.

## 8. Non-goals

- No new wake word, and no standing gaze or presence wake. Presence fires only a watch the agent armed.
- No recording of microphone audio to disk.
- No change to hassmic's C.
- Port OS keeps owning authorization. Every new bridge tool joins the exact tool allowlist.
