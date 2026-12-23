---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: proposed; design approved by the owner 2026-12-02, not yet submitted to the factory
---

# The Echo's camera through Port OS

Owner (2026-12-02): the agent should not get a separate camera tool. Taking a picture "should just be a port OS call
to take a snapshot that gets mapped to a device side invocation".

## 1. Intent

Two things, one mechanism:

- **Port OS can see through the Echo.** Any Port OS client asks the Echo endpoint for `snapshot/get-snapshot` and gets
  one JPEG. This exists today ([ADR 0033](../adr/0033-native-camera-shutter.md),
  [decisions 2026-11-21](../program/decisions.md)).
- **The agent on the Echo can see what the Echo sees.** It uses the same Port OS call it would use for any other
  camera, aimed at its own endpoint. The bridge serves that call from the local camera instead of sending it through
  Port OS and back.

### Goals

- "What am I holding?" → the agent snapshots its own endpoint, looks at the picture and answers.
- The agent can also look through other Port OS cameras (a Ring, a TV's screen) and actually see the picture.
- One camera rule for every caller: capture only on request, refuse while the physical shutter is closed, microphone
  mute does not block, no frame is kept.

- The frame is usable: exposure has settled, the whole field of view is in it, and the trace proves both without
  anyone viewing it (section 5).

### Non-goals

- A bridge-owned `look`, `camera` or `snapshot` tool. There is no new tool name.
- Continuous watching, video or live view from the Echo.
- Face or object recognition on the device, and gaze wake (single-binary plan item 7; blinking is on hold).
- Any change on the Port OS side.

### Anti-goals

- A frame stored anywhere: a trace, a receipt, a log, the workspace or a file on disk.
- A second camera code path with its own shutter or deadline rules.
- A Port OS answer and a local answer that look different to the agent.

## 2. What exists today

| Piece | Where | State |
| --- | --- | --- |
| Endpoint snapshot | `bridge_endpoint/commands.rs` handles `snapshot` / `get-snapshot` through `snapshot::Camera::reply` | Built and deployed; the on-device check was waiting on pairing |
| Shutter and capture | `Camera` (`bridge_endpoint/snapshot/mod.rs`): fresh shutter reading, the board's capture window (3 s on athena, 6 s on cronos and on a board with no fact, `echo_camera::Board`), one capture at a time, `MAX_SNAPSHOT_BYTES` 4 MiB | Shared by every caller |
| The Echo's endpoint id | `remember_endpoint` in `bridge_endpoint/mod.rs`, stored after pairing | Known to the bridge |
| Agent's Port OS calls | `Mcp::call` in `bridge_voice/controls/voice_tools.rs` | Forwards every call to Port OS |
| Tool result to the model | `Dispatcher::dispatch` in `echo-delegation/src/codex_dispatch.rs` | Stringifies the whole MCP result into one `InputText`; an image arrives as base64 text |
| Image content for Codex | `ToolContent::InputImage { image_url }` in `portos-rs:portos-codex/src/protocol.rs` | Defined, never used |
| Trace of tool results | `bridge_trace/native_tools.rs` copies `contentItems` into the trace | Would record a frame once images pass through |

Port OS's `control` tool returns a snapshot (`waitForResult: true`) as "a separate image content block in the tool
result, not in the structured body".

## 3. Approaches considered

| Approach | Trade-off | Outcome |
| --- | --- | --- |
| A bridge-owned `look` tool | Simple and fast, but a second way to reach a camera and a tool name outside Port OS | Rejected by the owner |
| Port OS round trip only: the agent calls Port OS, Port OS calls the Echo endpoint, the frame comes back | No bridge mapping code; but a cloud round trip for a camera on the same device, and the frame leaves the device twice | Kept as the fallback path (section 4.1) |
| **Port OS call, served on the device** when it targets the Echo itself | A small interception and an id comparison; same answer shape, no round trip | **Chosen** |

## 4. Design

### 4.1 Device-side mapping

In `Mcp::call`, before forwarding, the bridge checks whether the call is the Port OS `control` tool with:

- `message` naming `snapshot/get-snapshot` (compact or full reference, with or without `@version`), and
- `id` naming the Echo's own endpoint (compact `me/ep/<base64url UUID>` or full form).

When both match, the bridge does not call Port OS. It calls the same `Camera::reply` the endpoint handler uses, with
the call's `payload` as the `get-snapshot` body. The result goes back to the agent in the MCP shape Port OS returns
for a snapshot: the structured body as text and the JPEG as one `image` content block (`mimeType` `image/jpeg`). A
refusal (shutter closed, camera busy, deadline missed, unsupported) returns the same error text and `isError` that
the Port OS path would show.

Anything else goes to Port OS unchanged. That includes a snapshot of another device, and a `query`-selected target
even if the query matches the Echo. Such a call still reaches the Echo's endpoint handler through Port OS, so it
still works, just more slowly.

The local path keeps the agent's Port OS rules. It still requires a linked grant and passes the same
`PortosPermissions` check as a forwarded `control` call. It records the same tool attempt and completion receipts.

### 4.2 Images reach the model as images

`Dispatcher::dispatch` maps each MCP content block:

- `text` → `ToolContent::InputText`
- `image` → `ToolContent::InputImage` with a `data:<mimeType>;base64,<data>` URL
- anything else → `InputText` of that block's JSON, as today

This applies to every Port OS tool result, so Ring and TV snapshots become visible too. Codex's own `view_image`
stays off: the picture arrives in the tool result, not in the workspace.

### 4.3 No frame is kept

Wherever a tool result is written to a trace or receipt (`native_tools.rs`, `tool_receipts.rs`), an `inputImage` item
is replaced by a placeholder carrying only its media type and byte length. The frame lives only in memory, for the
one tool result.

### 4.4 Who sees the picture

The voice delegates to the runner, which makes the Port OS call. The runner thread gets the image and describes it;
the voice speaks the answer. The voice model never receives the frame.

## 5. The capture at the camera HAL

The agent is only useful if the frame is. Today's capture returns a JPEG of the right size, but nothing has checked
that it is well exposed, and the code cannot tell.

### 5.1 What the Echo's HAL reports

Read on 2026-12-02 with `dumpsys media.camera` and `getevent -lp` (read-only; no capture):

| Property | Camera 0 (the configured `camera.id`) |
| --- | --- |
| HAL | Camera provider 2.4, device 3.4, hardware level `LIMITED` |
| Capabilities | `BACKWARD_COMPATIBLE`, `MANUAL_POST_PROCESSING`, `READ_SENSOR_SETTINGS` |
| Sensor | Front facing, 4224x3136 active array (4:3), BGGR, orientation 0 |
| Focus | Fixed: AF mode `OFF` only, one focal length |
| Exposure | AE `OFF` and `ON`; no AE lock; no exposure compensation; exposure 0.1 ms to 400 ms; target fps ranges 10 to 15 |
| Flash | None |
| JPEG sizes | 320x240, 640x480, 1280x720, 1920x1088, 2560x1920, 3264x2448, 3840x2160, 4096x2304, 4096x3072, 4224x3136 |
| Face detection | `OFF` and `SIMPLE` |
| Shutter | `SW_CAMERA_LENS_COVER` on `gpio-keys`, the device `echo-camera` selects |

Camera 1 is also front facing with the same active array and no 4224x3136 JPEG size. What it is for is unknown, and
nothing uses it.

The screen app holds `android.permission.CAMERA` (granted).

### 5.2 Gaps

1. **No exposure convergence.** `AndroidStillCapture` opens the camera, configures a session with only the JPEG
   surface and sends one `TEMPLATE_STILL_CAPTURE` request. No frame runs before it, so auto-exposure starts from its
   default. On a `LIMITED` HAL with AE on, the first frame is often dark or off-colour.
2. **The capture result is ignored.** Only `onCaptureFailed` is handled. The `TotalCaptureResult` carries
   `CONTROL_AE_STATE`, `SENSOR_EXPOSURE_TIME` and `SENSOR_SENSITIVITY`. These say whether the frame is usable without
   anyone viewing it, and the camera rule forbids viewing it.
3. **A 16:9 crop of a 4:3 sensor.** `Mode.largest` caps at 1920x1080, which drops 1920x1088 and picks 1280x720. That
   frame loses about a quarter of the sensor's height. Under the cap, only 640x480 shows the whole field of view.
4. **One manual capture is the only device evidence.** The 2026-11-21 baseline recorded a 1280x720 JPEG and nothing
   about exposure or timing against the 3 s window.

### 5.3 Fixes

1. **Warm up, then capture.** The session gets a second, small YUV output (640x480, two buffers, frames discarded).
   A repeating `TEMPLATE_PREVIEW` request on it runs auto-exposure. The still is taken when `CONTROL_AE_STATE` reports
   `CONVERGED`, or after a frame cap, or when the time left drops to the still's reserve, whichever comes first. A
   capture that did not converge is still returned, and its result says so. The app gets what is left of the
   bridge's window (`remainingMs`), at most 10 s; until 2026-12-23 that was at most 3 s. 2026-12-20 gave slow
   boards a 6 s window, and 2026-12-23 gave the reply's upload its own budget after the capture and the still the
   whole window less 500 ms for its result's return, with a third of it, at least 1 s, as the still's reserve
   (below).
2. **Report the capture result.** The app sends the still's AE state, exposure time, sensitivity, the number of
   warm-up frames and its open, configured, converged and captured times with the JPEG. These go over the paired
   screen exchange (`CameraWire`), are covered by its HMAC proof and are written to the bridge trace beside the
   snapshot's size. They are numbers only, never pixels. The Port OS snapshot contract does not change.
3. **Full field of view.** Capture 2560x1920 (4:3) and scale it in the app to 1440x1080 before encoding. If that
   misses the time budget on the device, fall back to today's 1280x720 and record which one ran. This is my call;
   640x480 keeps the full view without scaling but is likely too small to read text or labels.

## 6. Acceptance

| Tier | Check |
| --- | --- |
| T3 | A `control` call naming the Echo's own endpoint and `snapshot/get-snapshot` never reaches the Port OS mock; the result has one `image` block and the Port OS-shaped body |
| T3 | The same call naming another endpoint, or using `query`, reaches the Port OS mock unchanged |
| T3 | Shutter closed → the same refusal as the endpoint handler, `isError` true, no capture started |
| T3 | An MCP `image` block becomes `InputImage` with a `data:image/jpeg;base64,` URL; text stays `InputText` |
| T3 | The trace and receipts for a snapshot call contain no base64 image data, only media type and size |
| T3 (JVM, `CameraTest`) | Warm-up ends on `CONVERGED`; on the frame cap; and on the time reserve, with the still still taken. Each case reports its AE state and frame count |
| T3 (JVM, `CameraTest`) | Cancellation and failure during warm-up release the YUV reader, session, device and JPEG reader in order |
| T3 (JVM, `CameraTest`) | The 1440x1080 mode is chosen from a 2560x1920 source; without one, 1280x720 is chosen |
| T3 | `camera-vectors.tsv` gains a result vector with the capture fields; the bridge rejects a result whose fields fail the proof |
| T3 | Through the dispatcher, `control` naming this Echo comes back as one `InputImage` whose data URL decodes to the camera's exact bytes; Port OS sees no `control` call; the trace has no frame (`t3_own_snapshot_reaches_the_model_as_the_cameras_exact_bytes`) |
| T3 | A tool result that hands the model an image leaves one `item/tool/image` row with the media type and decoded size, never the frame |
| T3 (JVM, `CameraTest`) | The decoded size and luma mean and spread of the sent JPEG end the signed capture report; black, white and two-tone samples give the expected luma |
| T3 | While paired with a camera, the assembled runner instructions carry one own-endpoint line naming the stored id in compact form and the `control` call that snapshots it, and the voice is told to hand a request to look to the runner; unpaired, or without a camera, neither is added (`own_endpoint_guidance_names_the_compact_id_only_while_paired_with_a_camera`, `admitted_instructions_name_the_own_endpoint_only_while_paired`) |
| T0 (`scripts/e2e/test_camera_t5.py`) | The T5 checks pass a lit local still handed to the model, and fail a black, blown or flat frame, an unsettled or slow still, other bytes handed to the model, a Port OS-served snapshot, a refusal in the reply, and any frame in the trace |
| T5 (coordinator) | Section 6.1: the end-to-end proof that a capture works, from the trace and from numbers the app measured on the Echo |

### 6.1 End-to-end T5 proof

Owner (2026-12-03): test end to end that the capture actually works, not only that the code merged. The camera
rule still holds: no frame is viewed, saved or pulled off the Echo. The proof comes from the trace and from numbers
the screen app measures on the device:

- After encoding, the app decodes the JPEG it is about to send and adds `decoded=WxH;luma_mean=N;luma_sd=N` to the
  signed capture report. Luma is BT.601 over a 1-in-4 grid, rounded down. A JPEG that does not decode fails the
  capture with `CAMERA_ERROR`. The bridge writes the report to `endpoint.snapshot_capture` as `capture.image`.
- A tool result that hands the model an image writes `item/tool/image` with each image's type, media type and
  decoded size. A delegated call's `delegation.tool` row shows the same placeholder.
- `scripts/e2e/camera-t5.sh` reads only the trace rows written after a mark, through adb, and prints numbers and
  PASS or FAIL. `scripts/e2e/camera_t5.py` holds the expected values. Reply text, from a delegated answer or from
  the operator's `--heard` file, is scanned for refusal markers and never printed.

Run it after the install, with the bridge paired and the screen app restarted. For each phase, run
`camera-t5.sh mark`, speak the turn through the Ring, then run `camera-t5.sh check PHASE OFFSET`:

| Phase | Turn | Must print |
| --- | --- | --- |
| `open` | Shutter open, lit room: "what do you see?" | `local_served=1`, `captures=1`, `output=1440x1080`, `jpeg_bytes` 40000 to 1500000 and equal to the local row, `ae` converged, locked or flash_required (converged in a dark scene; the camera has no flash), `warmup=<reason>/<frames>` with 1 to 15 frames, `exposure_ns` 100000 to 200000000, `iso` 50 to 6400, `source=2560x1920`, `decoded=1440x1080`, `luma_mean` 30 to 225, `luma_sd` at least 10, `duration_ms` and `encoded_ms` at most 3000, `model_input_image=True` (an `inputImage` of `image/jpeg` with exactly `jpeg_bytes`), `reply_after_image=True`, `reply_played=True`, `refusal_markers=0`, `frame_in_trace=0` |
| `shuttered` | Shutter closed: "what do you see?" | `local_refused=SHUTTERED`, `captures=0`, `model_images=0`, `reply_played=True`, `frame_in_trace=0` |
| `other` | "What does the Ring camera see?" | `control_calls` at least 1, `portos_completed` at least 1, `local_served=0`, `captures=0`, `reply_played=True`, `frame_in_trace=0` |
| `bench` | Ten "what do you see?" turns, shutter open | `snapshots=10`, `ae_settled` at least 9/10, `within_3s=10/10`; the per-still numbers it prints go to `baselines.md` |

Each phase ends `camera-t5 PHASE: PASS (n/n)`. The bench numbers also set the warm-up frame cap and the still's
time reserve (section 7).

### 6.2 How the agent learns its own endpoint

The first camera T5 (release d9de92f1, 2026-12-03) found a gap the scripted T3 model could not show. Asked "what do
you see?", the voice delegated, the runner called `endpoint_query` and then answered without any `control` call:
the trace had no `endpoint.snapshot_local` or `endpoint.snapshot_capture` row. Neither prompt mentioned the camera,
and nothing told the agent which Port OS endpoint is the Echo itself.

The owner then used the Echo in person the same day. By voice, they taught the agent about its camera, and the
runner rewrote both prompts with `prompt_write`. After that the local snapshot worked, but each turn took 13 to 14 s
from delegation to answer:

| Turn | Before `control` | Capture | After the image |
| --- | --- | --- | --- |
| A, 14.0 s | `endpoint_query` by its own endpoint id at +2.7 s returned no results; a second `endpoint_query` by model (about 10k characters) at +5.2 s; `control` at +9.5 s | 1.31 s | 3.1 s |
| B, 13.1 s | `endpoint_query` by its own id at +2.4 s (2.9k characters); `control` at +8.0 s | 1.46 s: open 14 ms, configured 189, AE settled 777, captured 1190, encoded 1343; `ae=flash_required/searching`; 1440x1080, about 135 KB | 3.7 s |

About 5 to 9 s of each turn is model round trips spent finding its own endpoint. The capture itself fits the 3 s
window.

### 2026-12-20: a longer window for slow boards

On cronos (Echo Show 5 2nd gen, Camera1 HAL behind the Camera2 shim at LEGACY) two `get-snapshot` tries ended in
`TIMEOUT` at 3001 ms though the capture succeeded both times: open 306 to 454 ms, configured 391 to 554 ms, warm-up
ended by the reserve after 10 frames at 1452 to 1528 ms, captured 1892 ms, encoded 2246 to 2255 ms, a 142 KB
1440x1080 JPEG. The capture reached the bridge 2.8 to 2.9 s after the command and the reply to Port OS missed the 3 s
window by 110 to 200 ms. Port OS waits 30 s, so the limit was ours.

The window is now a board fact (`echo_camera::Board::capture_window`): athena keeps 3 s; cronos, checkers, crown and
any board with no fact get 6 s. It bounds the snapshot from the command's arrival to the reply's upload
(`transport/uplink.rs`; since 2026-12-23 only to the capture's end, below), the agent's own snapshot and the still in
`echo-setup doctor`'s self-check (whose whole run is at most 6 + 5 = 11 s). The app still got at most 3 s
(`remainingMs`, bounded on both sides of the screen exchange), so its warm-up and the image it returned did not
change; the rest of the window held the delivery to the app, the decode and the upload. Since 2026-12-23 the app gets
the whole window (below).

### 2026-12-23: the upload gets its own budget

On cronos, about 6 minutes after a reboot with a load average near 13, a `get-snapshot` ended in `TIMEOUT` at 6000 ms
though the capture succeeded: the still was ready 3.2 s after the command (`endpoint.snapshot_capture`, encoded at
2676 ms, a JPEG of about 95 KB). The roughly 130 KB base64 reply then had only the 2.8 s left of the same 6 s window.
The upload missed it, and the `TIMEOUT` sent after it reached Port OS, so the link worked. A retry 20 s later answered
in 2688 ms. Port OS returned `PROVIDER_TIMEOUT` to the caller; it waits 30 s itself. The trace did not say how the
upload ended.

The capture keeps its board window. The upload now starts when the capture ends and runs until the command's reply
deadline less 2 s (`TIMEOUT_RESERVE` in `transport/uplink.rs`). That deadline is the gateway's 10 s reply window from
the command's arrival (`portos-device` `REPLY_WINDOW`, which also bounds its repeat filter), so the image has until
about 8 s after the command: at least 2 s after a full 6 s capture, and 4.8 s after the cronos capture above. The 2 s
left are for the small `TIMEOUT` body. An upload that expires, or that Port OS refuses (a non-5xx status other than
404), answers `TIMEOUT` at once. One that Port OS answers 404 has no caller waiting, so nothing follows it. A media
fence that moves during the upload still answers `CAMERA_BUSY`. The app's 3 s (`remainingMs`) did not change here;
the next section lifts it.

Each upload is traced once as `endpoint.snapshot_reply`: `outcome` (`answered`, `unrouted`, `refused`, `expired`, or
`fenced`), `http_status` (404 for `unrouted`, the status for `refused`; `portos-device` does not return the 2xx of
`answered`), `upload_ms`, `budget_ms` and `body_bytes`, never the image. `portos-device` does not say whether an
expired upload met 5xx answers or request timeouts; that would need a change there.

### 2026-12-23: the still gets the whole window

On cronos on the same release, about 90 s after a reboot with a load average near 12, the first `get-snapshot`
ended in `TIMEOUT` at 3575 ms with no `endpoint.snapshot_capture` row and no `endpoint.snapshot_reply`. Android's
camera log showed another client release camera 0 about 1.2 s after the command, the screen app open it 0.12 s later
and close it 2.4 s after that, about 3.6 s after the command. The app had given up: the still's budget on the screen
exchange (`remainingMs`) was cut to 3 s on both sides, well under the board's 6 s window, so a cold capture that also
waited for the other client had no room. A retry 20 s later answered in 3200 ms (encoded at 2383 ms, upload 215 ms).

The still now gets what is left of the bridge's capture deadline, up to 10 s: `STILL_BUDGET_MAX` in
`crates/echo-screen-server/src/camera/mod.rs` and `CameraWire.MAX_STILL_MS` in the app, kept equal. That covers a
6 s window whole. The app clamps a larger value to its cap rather than refusing it.

Apps built before this change refuse a `remainingMs` above 3000 and drop the event stream, so the bridge must not
send them more. The app therefore names its cap when it attaches, in `X-Echo-Camera-Still-Max-Ms: 10000`. The header
is not part of the attach proof, so an older bridge, which ignores it, still verifies the attach. The bridge takes
the smaller of that value and its own cap; an app that sends no header gets at most 3000 ms
(`LEGACY_STILL_BUDGET`), as before, and a malformed one is refused. So every mix is safe: a new app with an old
bridge is sent at most 3000; an old app with a new bridge is sent at most 3000; only a new pair uses the whole
window. A changed header can only move the still's budget within the bridge's cap.

With more time, the warm-up on a slow board may now run to its 15-frame cap instead of being ended by the reserve
1 s before a 3 s budget, so a still there can be taken a little later and better exposed. The T5 `open` row's
`duration_ms` and `encoded_ms` limit of 3000 does not change here.

The app does not poll or wait for a busy camera. It opens the camera at once; Android's camera service may first
evict another client, or the open fails at once with `busy`. (The release just before the app's open in the log
above was not another client: it was cameraserver's own read of the Camera1 parameters, below.) A still that arrives
while the app's own stream runs closes that stream's capture first (`NativeCameraClient.pauseStream`). Both happen
inside the still's budget, which now has the room for them.

Two other 3 s bounds stay. `STALE_UPLOAD_TIMEOUT` bounds only the body read of a result whose capture has already
ended; a live still's body runs to its capture deadline. The 3 s in `camera/stream.rs` bounds the body read of one
stream frame, not a still.

### 2026-12-23: the first still after a reboot

On cronos (0.3.2-dev.10, main bd389793), about 75 s after a reboot with a load average near 16, the first
`get-snapshot` still ended in `TIMEOUT` at 6006 ms; every later one answered in about 3.2 s. Android's log for the
first one, with the command at about 27.45 s:

| Time (s) | What happened |
| --- | --- |
| 27.54 | The screen app's `CameraManager` connects to the camera service |
| 27.59 | `CameraService::connect` for package "cameraserver", camera 0, Camera API 1 |
| 28.56 to 28.91 | The ISP clock comes on, the sensor opens and initializes, the ISP is released |
| 28.95 | The camera service disconnects its own client (the cameraserver process) |
| 29.29 | The app: "Using legacy camera HAL", then its own connect |
| 29.79 to 30.80 | Configuring, idle, then the warm-up preview |
| 33.09 to 33.33 | The still's parameters are set and the capture starts |
| 33.45 | The bridge's 6 s capture deadline; the app's client disconnects at 33.62 |

The dev.9 failure showed the same connect by "cameraserver" just before the app's. No later still has it.

**Cause, from AOSP 7.1.2.** `CameraManager.getCameraCharacteristics` (frameworks/base) asks a camera with no
Camera2 HAL for `ICameraService.getLegacyParameters` and builds the characteristics from them; it caches nothing,
and `openCameraDeviceUserAsync` reads the characteristics itself before it connects. In frameworks/av,
`CameraService::getLegacyParametersLazy` returns the camera's cached `CameraState` shim parameters when there are
any. Otherwise it runs `initializeShimMetadata`. That calls `connectHelper` with API 1, the internal package name
"cameraserver" and `shimUpdateOnly`. It opens the HAL, stores `Client::getParameters()` with
`CameraState::setShimParams` and disconnects before the read returns. Any API 1 connect, the app's own legacy one
included, refreshes the cache. It is cleared only when the camera turns `NOT_PRESENT` (`onDeviceStatusChanged`).
So the HAL open happens once in each cameraserver process's life, on the first characteristics read. The app made
that read inside the still's budget: `SingleShot` asks the backend for its modes first. Here that read took 1.75 s
(27.54 to 29.29), so the warm-up started at 30.80 instead of about 29.05.

**The app reads the characteristics when it attaches.** The bridge's reply to the app's attach names the still
camera in `X-Echo-Camera-Warm` (`camera/warm.rs`), but only while the camera may open: `Mute::allows_warm` refuses
while the Echo is muted unless the board's mute is known to be microphone-only. The bridge sets this gate when it
binds the endpoint's camera (`Runtime::bind_camera`); before that, or on a bridge older than this change, the
reply names no camera. After the signed `ready` event the app passes the named camera to
`AndroidStillCapture.warm`. That reads its characteristics once on a thread of its own and keeps them for the life
of the process (`FACTS`); each still read them about six times, and on a LEGACY HAL each read rebuilt them from
the Camera1 parameters. No device, session or frame is opened by the app. cameraserver closes its HAL open before
the read returns, so nothing holds the camera. A still that starts meanwhile proceeds: its first characteristics
read waits on `CameraManager`'s lock until the warm-up's read returns, the read it would otherwise have made
itself. A failure writes one line, `EchoCamera: camera warm-up failed: <reason>`, and changes nothing.

Three cases still pay the one-time read inside a still: the app attached while the Echo was muted (the reply
named no camera, so the first still after unmuting pays it, as before), the app attached in the moment between the
screen server's start and the endpoint's camera bind, and cameraserver restarted after the app attached.

**The app ends its warm-up early enough.** The bridge computes `remainingMs` when it writes the capture event;
the app starts its clock when it reads it. So the app's deadline trails the bridge's by the delivery delay, and the
result's upload comes after that. With 1 s kept for the still, the app's still could start too late for its image
to reach the bridge in time. In the trace the warm-up ran from 30.80 to 33.09. The log does not show whether the
15-frame cap or the reserve ended it, since the LEGACY shim applies a still up to about 0.5 s after the request.
The capture started at 33.33, 0.12 s before the bridge's deadline at 33.45. Two changes, each skew-safe on its
own and neither a wire change:

- The bridge keeps `RESULT_RESERVE` (500 ms) off `remainingMs` (`camera/wire.rs`), for the event's delivery and the
  result's upload. The app's image, or its own `timeout`, then arrives before the capture deadline. An app with no
  `X-Echo-Camera-Still-Max-Ms` still gets at most 3000 ms: on a 6 s board that cap still applies, and on athena's
  3 s window it gets 2500 ms, where it captured in about 1.4 s. A capture deadline within 500 ms sends no event.
- The app keeps a third of its budget for the still, at least 1 s (`SingleShot.reserve`): 1833 ms of the 5500 a new
  bridge sends for a 6 s window, 2000 ms of an older bridge's 6000, and 1000 ms of 3000 or less, as before.

With both, the warm-up on cronos ends at least 2.33 s before the bridge's deadline. On 2026-12-20 the still took
about 0.8 s from its start to the encoded JPEG; in this loaded trace it needed more than 0.5 s for the capture
alone. With the parameter read moved to attach, the warm-up there starts about 1.75 s earlier and usually ends on
its frame cap or on convergence before the reserve.

T1 and JVM tests: the attach reply names the camera only while the bound gate allows, never for a refused id, and a
second bind cannot widen the first (`camera::warm`). `Mute::allows_warm` refuses while muted on cronos and on a
board with no fact, and allows a microphone-only mute (`check_tests`). `remainingMs` is the deadline less 500 ms, up to
the app's cap (`camera::tests`). In `StillCaptureTest`, the client warms exactly the named camera once per attach,
and nothing for no header or a malformed one; on a fake clock a 5500 ms still ends its warm-up by the reserve at
3667 ms. On the device, after the next deploy and a reboot, the first snapshot's camera log should show no
"cameraserver" connect between the command and the app's own connect.

So the call admission now adds one line to each prompt while this Echo is paired and has a camera
(`OwnCamera::guidance`, joined by `Tools::append_guidance` in `admitted_instructions`):

- The runner hears that this device is Port OS endpoint `me/ep/<id>`. The id is the paired id in compact form, so
  the principal never enters the prompt. It also hears that the camera faces the room in front of the screen, and
  to look by calling `control` directly on that id with `snapshot/get-snapshot`, payload
  `{"responseFormat":"BASE64"}`, `waitForResult` true and a new `idempotencyKey`. It is told not to look itself up
  with `endpoint_query` first. A closed-shutter refusal means it says the camera is covered. Other cameras, such as
  a Ring or a TV, are found with `endpoint_query` and snapshotted the same way.
- The voice hears that a request to look or see, such as "what am I holding" or "read this", goes to the
  background agent with the user's words, and that it never says it can't see.

The lines are runtime context, not prompt text. They join the admitted prompts after the prompt files are read, as
the session and Muse guidance do. So a `prompt_write` can neither remove nor duplicate them, and the owner's edited
prompts stay byte for byte. Unpaired, or without a camera, neither line is added. The id is runtime data: it
reaches the model's instructions only, never a trace, a document or a test (tests use synthetic ids). The prompt
seeds do not change. The next camera T5 proves that the real model makes the call first.

Open points from the same evidence:

- **Own id in `endpoint_query`.** The bridge stores the id as the endpoint routes API returns it
  (`associatedEndpointId`, the full `port1/principals/<principal>/endpoints/<uuid>` form). Port OS MCP tools return
  and accept compact `me/ep/...` references. An `endpoint_query` filter on `id` with the full form, or with any form
  the owner dictated, probably matches nothing, which would explain the empty result. This was not checked against
  Port OS: workers do not use real accounts. The local `control` path accepts both forms, and the instruction now
  gives the compact one, so the agent no longer needs that query.
- **Runner effort.** `codex.delegate_effort` is unset on the Echo, so the model's default applies.
  `bridge.example.toml` already recommends `"low"`. Setting it in the device config would shorten each model round
  trip. That is an operator setting, so the default does not change here.
- **Frame size.** A 1440x1080 JPEG of about 135 KB costs well under a second to upload. By estimate it is about 1k
  to 1.5k image tokens, depending on how the model scales it. Codex's `inputImage` has no detail setting. A smaller
  frame, such as 1024x768, saves tokens but not round trips. It is a camera app and T5 threshold change (section 6.1
  expects `output=1440x1080`), so it is left as a follow-up option.

## 7. Left to the builder

- Where the endpoint `Camera` handle and the stored endpoint id are shared into `Mcp`. Both already live in the
  bridge runtime.
- Exact parsing of compact and full endpoint and message references. Match Port OS's documented forms; when unsure,
  do not map and let the call go to Port OS.
- How the local result's structured body is built from `SnapshotReply`, so that it matches what Port OS relays.
- Image size: frames are at most 4 MiB JPEG, within the 8 MiB MCP limit (PR 388). Whether the runner model needs a
  smaller frame is a T5 measurement, not a design change.
- The warm-up frame cap and the still's time reserve. Start from about 15 frames (1 to 1.5 s at 10 to 15 fps) and a
  reserve measured on the device for one still, then set both from the T5 run.
- The JPEG quality setting, and how the app scales 2560x1920 to 1440x1080 within the budget.
- Which wire fields are required and which may be absent, so an older app still pairs with a newer bridge or fails
  closed. A wire change is a contract change: stop and report it in the lane.
- Camera 1 stays unused. Identifying it is out of scope.
