---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: proposed
---

# GPT-Live calls on an API key, through the published Live API

## Status

Proposed. **Nothing described here has run against the real API, a live MCP server or an Echo.** Every check so
far used fakes. The owner accepted the design on 2026-12-24
([GPT-Live 1.2 on an API key](../design/2026-12-23-gpt-live-12-api-key-video.md)); a probe with a real key comes
before it reaches main.

This record covers what is merged on the side branch `claude/gpt-live-12`. The bridge does not start such a call
yet: that part follows in [pull request 803](https://github.com/portpowered/portos-echo/pull/803). Text marked
"follows in PR 803" is not merged.

## Context

An Echo without a ChatGPT plan needs GPT-Live under an OpenAI API key. `gpt-live-1.2` is documented only on the
Live API, `POST /v1/live/sessions`. The embedded Codex (`rust-v0.175.0`) also sends an API-key GPT-Live call to
OpenAI's platform, but to `/v1/live`, with a multipart body and the ChatGPT backend's event names. The published
API differs in its path, body, sideband address and event names.

Three more facts shape the decision:

- The published session has no tools of its own. It raises a delegation, and with `client` delegation our runner
  does the work.
- `session.delegation.created` carries an id and a time, but no task text.
- Video must be in the first offer. The API cannot add it to a running session.

The same Echo has no ChatGPT connectors, so it signs in to MCP servers itself. The pinned Codex cannot name our own
client document to a server, and takes an OAuth client secret only as text in its config file.

## Decision

### The `live_api` protocol

`[live] protocol` has a third value, `live_api`, beside `live` and `realtime`
([ADR 0053](0053-realtime-v2-call-protocol.md)). It reads `live.live_model` (default `gpt-live-1.2`),
`live.live_voice` (default `marin`) and `live.speech_eagerness` (default `medium`). It needs
`live.mode = "api_key"`; with a ChatGPT sign-in the config is refused when it loads.

Today an absent `live.protocol` still means `live` in both modes. Making `live_api` the default under an API key
follows in PR 803. A written or saved value will always win.

`echo_codex::codex_protocol::live_api_start` builds the start: a v3 WebRTC `thread/realtime/start` whose `liveApi`
object holds session fields in the API's own names. It sets `wake_policy` to speech and `idle_timeout_s` to 30, so
a quiet session drops to the standby price. Calling it from the bridge follows in PR 803.

### Codex patch 0006

`0006-live-api-and-mcp-sign-in.patch` applies after 0005, to the embedded source only. Codex still owns the call,
the sideband and the hand-off to the runner. Its core sees an ordinary v3 conversation: one new file,
`codex-api/src/endpoint/realtime_websocket/methods/live_api.rs`, translates at the edge.

| Change | Why |
| --- | --- |
| A start with `liveApi` selects the published API; it is refused unless it is v3, WebRTC and on an API key | The route is never guessed from the account, and a start without `liveApi` runs the code it ran before |
| The call is created with JSON `{session, transport}` at `/v1/live/sessions` | The release sends a multipart body to `/v1/live` |
| `initial_items` goes out as `input`, and `delegation` as exactly `{"type": "client"}` | The published body has no `initial_items` and no `ack_filler` |
| The sideband joins at `/v1/live/sessions/{id}/attach`, without the `openai-alpha` header, and a 404 is retried | The address differs, and the API may not know the session until the peer connects |
| Events with a known `event_id` are dropped | Joining replays the last 3 s |
| Both speakers' transcripts are kept, and a hand-off is built from them | The delegation event has no task text |
| Transcript Done events are made when the other speaker starts, or at a hand-off | The API has no event for the end of a transcript |
| Progress goes back as `session.thinking.append`, a result as `session.commentary.append`, with the delegation's id | The API has one event for what the voice should know and one for what it should say |
| Text goes in parts of at most 500 bytes | The API's limit is 500 tokens; this is Codex's existing splitter and stays below it |
| `session.closed` ends the call as an error unless its reason is `close_requested`; an error that names one of our events is only logged | A refused append is not the end of a call |
| `mcp_oauth_client_metadata_url` and `oauth.client_secret_env_var` | See "MCP sign-in" |

`prepare_source.py` now checks each embedded patch together with the ones before it. 0006 builds on 0005, so it
cannot match the untouched release alone.

### Client delegation without task text

The runner gets the user's latest turn, with the turns since the last hand-off as context.

- The transcript can arrive after the delegation. The hand-off waits until the user's words reach the event's
  `offset_ms`, for at most 300 ms.
- If the user has said nothing new yet, it waits up to 1.5 s for the first word, then at most 300 ms more.
- If that wait ends with nothing new, the runner gets the last request marked as old, so that no finished action
  runs twice:

  ```text
  (No new words from the user have arrived. This last request was already handed off: "<words>".
  Do only what is still undone, and never repeat a finished action.)
  ```

- If there is no earlier request either, the runner is told to ask the user to say it again.
- Words that arrive after the wait go with the next hand-off.

### The video track in the first offer

`LiveConfig::video_uplink` decides it in one place: `live_api`, `vision.stream` on, and a model known to take video
(only `gpt-live-1.2`). Any other call offers audio alone.

With `PeerConfig::video`, `echo-media` puts one `sendonly` H.264 section (Constrained Baseline,
`packetization-mode=1`) in the first offer. If the answer rejects it, the call goes on with audio only. Codex passes
the offer through unread, so patch 0006 has nothing for video. The camera link can carry the Echo's H.264 to the
bridge.

These parts are merged but not joined: no call sets `PeerConfig::video` yet. PR 803 leaves video out, and a later
bridge change connects it.

### MCP sign-in

- **`mcp_oauth_client_metadata_url`** names our own client metadata document. Codex always named OpenAI's document,
  which lists only loopback callbacks, so the Echo's own callback fell back to dynamic registration. Now a server
  that supports these documents gets our address as the client id when the callback is not loopback. Other servers
  keep dynamic registration, and an explicit `clientRegistration` in the request is obeyed. Only the app server's
  `mcpServer/oauth/login` reads the key. The bridge does not set it yet.
- **`oauth.client_secret_env_var`** names the environment variable that holds a client secret, as
  `bearer_token_env_var` does for a token. The secret of the user's own app then never reaches Codex's config file.
  Naming both this and `client_secret` is refused, and so is a variable that is not set; the error names the
  variable, never its value. The bridge's own-app connections already use it.

## Consequences

- The runner keeps every tool it has, and the runner path is the same on all three protocols.
- The voice cannot word a hand-off. The runner works from what the user said, so prompts must not teach the voice to
  write one. The prompt change follows in PR 803.
- The end of a reply cannot be read from the transcript. The bridge has to watch the audio; that follows in PR 803.
- A second delegation for the same words is marked as already handed off, even if the voice meant something new.
- Codex closes the socket right after `session.close`, so it does not read the session's final usage.
- 0006 is 867 lines and must be checked on every Codex bump, with 0005 below it. A release that moves its context
  stops preparation before anything is written.
- The patch carries no Codex tests, as 0005 carries none. CI compiles the patched crates but does not run Codex's
  own tests.

## Not proven

Checked with fakes only: the create body, attach, hand-offs, appends and close; the two MCP keys; and the video
section between two local peers. These need a real key, a live server or an Echo:

- that the API accepts our create body, our DTLS 1.2 peer and the video section;
- which clock `offset_ms` uses, and whether the user's words come before or after the delegation;
- whether attach answers 404 until the peer connects, and whether it needs more than the key as a header;
- whether commentary without a delegation id is spoken, and whether typed text sent as thinking gets a reply;
- whether an error about one append always names it; one that does not ends the call;
- whether one utterance can raise two delegations;
- whether 300 ms and 1.5 s are the right waits;
- whether real MCP servers accept our client document and callback;
- the camera encoder, its frame rate and the sound beside it on the Echo.

Turned down:

- **A direct client in the bridge.** The bridge would then rebuild the hand-off, steering and queue that Codex owns.
  It stays the fallback if the probe shows that the API does not fit Codex's v3 conversation.
- **`responses` delegation.** OpenAI would run the tools, and the Echo would lose its runner: files, shell, timers,
  faces and servers on the home network.
- **Sending the last request again unmarked when no new words arrive.** The runner would read it as a new request and
  could repeat a finished action.

## Packages covered

None.
