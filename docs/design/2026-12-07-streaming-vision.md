---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 7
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
  message size) at `fps_speaking` (1.0) while the user speaks and `fps_idle` (0.33) otherwise, skips a frame
  identical to the last, and deletes all but the newest `keep_frames` (3) so each reply bills at most three
  images. A still capture pauses the stream.
- Each frame is one user item: a short `input_text` label ("Camera view, for context only; not a request.") and
  the `input_image`. Deleting the item removes both. The label and the item's envelope take 320 bytes of the
  channel's message, so a 64 KiB message carries a JPEG of at most 48,912 bytes.
- No frame follows the user's speech before its reply. From `input_audio_buffer.speech_stopped` (or `.committed`)
  until the `response.done` of the response created for it, the view sends nothing. A response that calls a tool
  is not that reply: the one after the tool's output is. Frames sent while the user speaks stay before the
  speech's item, so the model has the view of the moment the user spoke, and the first frame after the reply, or
  after new speech starts, goes at once. A reply whose end never comes holds frames for 10 s at most.
- The voice answers what the user actually said, and never describes the scene unprompted. It uses the newest
  image only when the question is about what is in view or clearly needs it, and then answers at once without
  delegating a plain what-do-you-see. It delegates only fine detail (small text) or an action. Without
  streaming, the delegate rule stays.
- The trace records `vision.stream_started`, `frame_sent` (bytes, size, sequence), `frame_pruned` and
  `stream_stopped`, never image data.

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
- Unit tests cover the frame policy and its label, pruning, the speech rate switch, the reply hold, and the hold
  from the speech's end until its reply is done (the server events that drive it, and no frame tick sending in
  between), on paused clocks.
- T5 on the Echo: a spoken "what do you see" answered from the streamed frames (no snapshot tool call in the
  trace), a Notion question through the background agent, barge-in, and a re-wake on a live call.

## Left open

- A frame already in flight when the server reports the speech's end can still land after the commit. Inserting
  frames with `previous_item_id` before the user's item would close that window, at the cost of tracking the
  conversation's item order.
- Pausing frame uploads while reply audio arrives, if RTP loss during uploads shows up again.
- Whether to stream by default once a release carries it.
