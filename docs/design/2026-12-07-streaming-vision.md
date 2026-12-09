---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: implemented behind `[live] protocol = "realtime"` and `[vision] stream = true` (both off by default)
---

# Streaming vision on a Realtime API call

Owner (2026-12-06): the agent should see what the Echo's camera sees during a call, as a stream rather than a
snapshot it asks for, and "we're fine if it changes the requirements for now". This lifts the earlier non-goal of
no continuous watching while a call streams. The camera rules stay as they are: the shutter wins, frames are never
stored, traced or logged, and nothing streams outside a run on a live call.

## What the model can take

Measured on 2026-12-06 with the operator's ChatGPT sign-in (`docs/program/baselines.md`, "Realtime API vision
probe"):

- `POST /v1/realtime/calls` with the ChatGPT access token and `chatgpt-account-id` creates a `gpt-realtime-2.1`
  call, and the sideband `wss://api.openai.com/v1/realtime?call_id=` attaches to it.
- An `input_image` user item is read correctly: about 323 image tokens per frame at both 640x480 and 1280x720, and
  a reply in about 1 s. Every image still in the conversation is billed again on each reply (cached at 10%).
- A WebRTC video track is accepted (answered `recvonly`), but its frames never reach the model: image tokens stay
  0 on typed and spoken turns. So streaming means sampled JPEG frames sent as image items.
- GPT-Live (Codex realtime v3) takes no image items, so a streaming call is a Realtime API (Codex realtime v2) call.

## Approaches

1. **Bridge sends frames on the call's data channel** (picked by the owner). The bridge owns the WebRTC peer and
   its `oai-events` channel, so it adds frames as `conversation.item.create` image items and deletes old ones
   itself. Codex only needs to allow v2 over WebRTC with a ChatGPT sign-in (ADR 0053, patch 0005).
2. Codex sends frames over its sideband. This needs a new app-server method and a larger Codex patch, and every
   frame crosses the app server's JSON-RPC for nothing.
3. A video track. Rejected: the model ignores it (above).

## Design

- `[live] protocol = "realtime"` opens a v2 call with `live.realtime_model` (default `gpt-realtime-2.1`) and
  `live.realtime_voice` (default `marin`). Everything else of the call (apps, MCP servers, the bridge's tools, the
  background agent hand-off, prompts, captions, barge-in) is the same as on a `live` call. Owner requirement
  (2026-12-07): the agent keeps every app and MCP tool it had before.
- `[vision] stream = true` starts `bridge_vision` while a run is open on a live realtime call (the call itself may
  stay open idle between wakes; frames do not), and only when the camera is paired and not shuttered. It
  captures 640x480 JPEG frames (quality, then size, stepped down to fit `max_frame_bytes`, under the channel's max
  message size) and sends the newest at `fps` (1.0) whatever the user's speech (owner, 2026-12-08: "generally
  speaking the images should stream each second"). It skips a frame identical to the last, and a tick that found
  none sends the app's next frame as it arrives, so the view keeps the app's own one-a-second cadence. It deletes
  all but the newest `keep_frames` (3), so each reply bills at most three images, about 970 image tokens, the same
  at any rate: the rate changes how fresh the view is and how often old items are deleted, not what a reply
  costs. A still capture pauses the stream.
- A camera end does not end the view (owner, 2026-12-08). On the Echo the screen app's camera session detached
  1.5 s into a call and reattached; the stream ended as `camera_unavailable` and the view ended with it, so the
  rest of the call and its next run streamed nothing and the runner took snapshots instead. The view now waits
  250 ms, doubling to 2 s, and starts the stream again until the run or the call ends, tracing
  `vision.stream_resumed` (the first end's reason, the starts it took and the wait). A closed shutter is waited
  out the same way (a start refuses while it stays closed). Only the call's end, a failed `oai-events` send, no
  camera path on the device or no frame budget end the view for the call. Each run streams anew.
- Each frame is one user item: a short `input_text` label ("Camera view, for context only; not a request.") and
  the `input_image`. Deleting the item removes both. The label and the item's envelope take 320 bytes of the
  channel's message, so a 64 KiB message carries a JPEG of at most 48,912 bytes.
- No frame follows the user's speech before its reply starts. From `input_audio_buffer.speech_stopped` (or
  `.committed`) until the `response.created` of the response for it, a due frame waits: the server fixes a
  reply's input when it creates the reply, so only that gap could make a frame the reply's newest item. The held
  frame goes as the reply starts, and frames keep flowing during the reply and any tool calls (since 2026-12-08;
  before, the view held them until the reply was done, which with tool calls meant many seconds without a frame).
  A reply that never starts holds frames for 1 s at most.
- The voice answers what the user actually said, and never describes the scene unprompted. It uses the newest
  image only when the question is about what is in view or clearly needs it (what do you see, what am I holding,
  how many fingers), and then answers at once itself. It never delegates a look, since the background agent sees
  only the same frame, and delegates only an action. Without streaming, the delegate rule stays.
- The runner takes no photo of this device during a streaming call (owner, 2026-12-08: "it still keeps checking
  the camera, it shouldn't do that"). Each hand-off carries the newest frame sent (`latest.jpg`), and the runner's
  guidance says to answer from it and never snapshot this device's camera during the call. If it snapshots
  anyway while a stream runs, the bridge answers with the stream's newest frame when it is under 2 s old and the
  shutter is open, in a few milliseconds instead of a 1.5–2 s still capture, and traces
  `endpoint.snapshot_streamed`.
- The trace records `vision.stream_started`, `stream_resumed`, `frame_sent` (bytes, size, sequence),
  `frame_pruned` and `stream_stopped`, never image data.

v2 differs from v3 in ways the bridge handles: the reply's audio ends after its transcript (the bridge waits for
`output_audio_buffer.stopped` on the data channel), speech end arrives on the data channel, a text start needs a
`response.create`, and the API refuses `developer` items (patch 0005 sends them as `system`).

Found on the Echo and handled since:

- A text start with streaming on holds its `response.create` until the first frame is sent (at most 2 s), so a
  typed "what do you see" is answered with an image.
- A reply's hold ends only on that reply's own audio end; a late end of a reply cut by barge-in no longer clips
  the next reply's tail.
- While a v2 call waits idle between runs, the uplink sends digital silence every 20 ms, never microphone audio.
  Without it a re-wake after about 45 s of uplink silence was deaf: the server raised no speech events for the
  whole run. GPT-Live calls tolerate the gap and keep today's behaviour.
- `call.uplink` traces each run's wait and run phases: frames, RTP packets, level, RTCP counters and the server
  events by type.
- The voice described the scene instead of answering the question. Two causes: with server VAD the reply is
  created right after the user's audio is committed, so a frame sent in between became the newest user item and
  the model answered the picture; and the guidance told the voice the newest image is what the camera sees now.
  The view now holds frames from the speech's end until its reply is done, labels each frame as context, and the
  guidance puts the user's question first.

## Testing

- T3 `pinned_media` realtime tests run the real Codex app server against a fake Realtime API
  (`tests/pinned_media/realtime_provider.py`): the call, a hand-off reaching an MCP tool with its result spoken,
  a text start's reply, a re-wake on a live call, reply tails and speech end.
- Unit tests cover the frame policy and its label, pruning, the steady one-a-second rate, following the app's
  cadence, the hold from the speech's end until its reply starts (the server events that drive it, and no frame
  tick sending in between), on paused clocks.
- T3 tests on the endpoint camera (fake app, real stream gate) cover a detach and reattach resuming the stream, a
  later run streaming after an earlier run's stream died, the call ending during a retry wait, and a snapshot
  during a stream answered with the streamed frame.
- T5 on the Echo: a spoken "what do you see" answered from the streamed frames (no snapshot tool call in the
  trace), a Notion question through the background agent, barge-in, and a re-wake on a live call.

## Left open

- A frame already in flight when the server reports the speech's end can still land after the commit. Inserting
  frames with `previous_item_id` before the user's item would close that window, at the cost of tracking the
  conversation's item order.
- Pausing frame uploads while reply audio arrives, if RTP loss during uploads shows up again.
- Whether to stream by default once a release carries it.
