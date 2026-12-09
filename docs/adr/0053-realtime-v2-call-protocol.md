---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: proposed
---

# Realtime API (v2) calls through the embedded Codex app server

## Status

Proposed. Owner decision 2026-12-06: streaming vision runs on `gpt-realtime-2.1`.

## Context

Streaming vision adds camera frames to the voice conversation as image items. GPT-Live (Codex realtime v3, the
backend `quicksilver` route) takes no image items; the Realtime API (Codex realtime v2) does. The pinned release
`rust-v0.174.0` already speaks v2 on its sideband: the `background_agent` hand-off, transcripts, speech start and
the response queue. But it refuses v2 over WebRTC, sends a v2 call to the backend route, which takes v1 and v3
only, and sends a `session.update` on the sideband that would reset the call's voice. It takes no per-call voice.
It also relays every `conversation.item.added`, including image items another client added to the conversation.

## Decision

`[live] protocol` selects the call's protocol: `live` (default, unchanged) or `realtime`, with
`live.realtime_model` (default `gpt-realtime-2.1`) and `live.realtime_voice` (default `marin`). The bridge sends
`thread/realtime/start` with `version: "v2"`, the model and the voice, and no initial items. The call's protocol
is readable as `MediaCall::protocol()`; vision runs only under `Realtime`.

Patch `0005-realtime-v2-webrtc-chatgpt.patch`, applied by `prepare_source.py --embed` to the embedded source only:

- creates a v2 WebRTC call on the Platform route at the sideband's API base (`https://api.openai.com/v1` by
  default), with the API's multipart body and no `quicksilver` intent, under the session's own sign-in;
- sends no sideband `session.update` for v2, since the call carries its session from creation;
- adds an optional `voice` to `thread/realtime/start`, applied to `session.audio.output.voice`, and an optional
  `reasoningEffort`, applied to `session.reasoning.effort`; the bridge sends `live.realtime_effort` (default
  `minimal`, owner 2026-12-08) there;
- drops `conversation.item.added` and `.created` items whose content holds an `input_image`: they are not the
  app server's to relay; the vision path adds and deletes them itself;
- sends a v2 hand-off's answer even when its turn completes before the realtime task drains the queue. The
  release drops it as stale once the completion clears the active hand-off, so the model hears only the fixed
  acknowledgement. Only another active hand-off now makes queued output stale;
- sends a v2 `conversation.item.create` whose role is developer with the system role instead.

v1 and v3 behave as before. The patch is checked against the pristine release before any edit is written, so a
release that moves its context stops preparation.

Consequences: a `realtime` call speaks in `realtime_voice`, not the ChatGPT account's voice. A text start's text
goes on the call's own `oai-events` channel as a user item, followed by `response.create`, so the voice answers it
(Codex's appendText asks for no reply). With the camera view on, `response.create` waits for the view's first frame,
at most 2 s, so the voice sees the camera before it answers. Server voice activity detection interrupts replies
itself. The bridge also reads that channel: `input_audio_buffer.speech_started` and `.speech_stopped` become the
call's speech start and end, and the sideband's relayed speech start is dropped, so a user turn starts once. That
start takes the same barge-in path as a V3 call's sign: one cut per user turn, and the bridge drops its queued reply
audio at once. A reply ends only after `output_audio_buffer.stopped` and a short tail (the transcript's end can
arrive about 400 ms, or on a long reply many seconds, before the audio's). Only the response whose audio the server
last started can end that wait: a late stop or transcript end of a reply a barge cancelled is held with the next
reply's end, never releases it. A reply's end waits at most 10 s for that report, and 2 s past the last audible
frame while the server still sends the reply. The camera view streams only while a run is open: a call kept for
`live.session_idle_seconds` between wakes has no stream, and the next run starts a new one. A wake's context refresh
reaches the voice as a system item (patch 0005); the Realtime API refuses the developer role with an error that ends
the call. As each run opens and closes, the call writes `call.uplink` for the phase that ended (the wait before the
run, or the run): its uplink frames, the first one's offset, the RTP packets written, the server events received by
type, and whether the server's last speech report was a start it never ended. A v3 call counts no server events.

Turned down:

- Creating the call from the bridge, outside Codex: the bridge would then own sign-in, hand-off and tools, which
  the app server owns today.
- The backend route with v2: the pinned client refuses v2 sessions there (`validate_avas_session_config`).

## Packages covered

None.
