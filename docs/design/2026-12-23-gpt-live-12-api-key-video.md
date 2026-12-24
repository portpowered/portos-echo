---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: proposed; design only, nothing built. Needs the owner's answers in section 10 and a coordinator probe (section 9, step 0) before PR 6
---

# GPT-Live 1.2 on an API key, with camera video and the operator's own MCP servers

The owner wants to give away a rooted Echo Show 5 (2nd gen, `cronos`). Today its voice uses a ChatGPT sign-in with
GPT-Live (Codex realtime v3, `gpt-live-1.1-codex`), or the Realtime API (v2, `gpt-realtime-2.1`) with streaming vision
as image items. API-key mode already exists (`[live] mode = "api_key"`). The owner asked for three things together:

1. the voice runs on OpenAI's **GPT-Live 1.2** under an **OpenAI API key**, so the recipient needs no ChatGPT plan;
2. the camera goes to the model as **live video on the call's WebRTC connection**, not as image items;
3. the recipient's **own MCP servers**, configured by the operator, stand in for ChatGPT connectors.

This document answers each question from the code and from OpenAI's own documentation, picks a route, and orders the
work as pull requests. No code changes here.

## 1. Summary

- **The API is the Live API, not the Realtime API.** GPT-Live 1.2 (`gpt-live-1.2`, released 2026-12-18) runs only on
  `POST /v1/live/sessions`. It takes a JSON body `{session, transport: {type: "webrtc", sdp}}`, returns 201 with
  `session.id` and the SDP answer, and is billed per minute: $0.05 active audio, **$0.07 active with video**, and
  $0.02 in standby. Video is an H.264 `m=video` section in the first offer. The session declares **no tools**: tools
  live in delegation. `client` delegation hands the task to our runner. `responses` delegation runs OpenAI's
  Responses backend, which takes `mcp` tools natively.
- **Route: keep Codex embedded and add a fourth Codex patch** for the Platform Live dialect. Use `client`
  delegation, so the Codex runner keeps every tool it has today: the bridge's dynamic tools, Port OS, saved MCP
  connections, `end_session`, faces and the hand-off image. The pinned Codex already sends API-key v3 calls to
  `/v1/live`, but in the ChatGPT backend's dialect (multipart body, `delegation.created`, `turn.done`,
  `delegation.context.append`). The published Live API differs in its path, body, sideband URL and event names.
  A direct bridge-to-OpenAI client is the fallback. ADR 0053 turned it down for the same reasons it is not
  chosen here.
- **Video stays on the bridge.** The bridge already builds the SDP offer and passes it through Codex opaque
  (`transport.sdp`). An H.264 track is a change to `echo-media` and the screen app only. The encoder is **Android's
  hardware MediaCodec AVC encoder in the screen app**, fed from the Camera2 session that already streams 640x480 YUV.
  It needs no new dependency. The target is 640x480 at 5 fps, about 300 kbps, with a keyframe every 2 s.
  Mute (which cuts the camera in the kernel on `cronos`) and the shutter stop the track.
- **MCP servers without ChatGPT get a Connections tab in Settings** (owner, 2026-12-23). It shows a carousel of
  default remote servers with their pictures, OAuth sign-in on the phone, key-based auth and add-by-address. It is
  built on the runner's `device` connections, which already sign in on a phone over the Echo's HTTPS callback in
  API-key mode. What is new is the page, a larger catalog with auth kinds and pictures, and key storage. All of it
  is independent of GPT-Live 1.2.
- **Cost guard first.** A gifted Echo spends the key owner's money. A bridge-side minute budget (per call, per day,
  per month), an idle cutoff and a dedicated OpenAI project with its own budget come **before** GPT-Live 1.2. They
  help the Realtime + vision gift Echo set up today too.

## 2. What OpenAI documents for GPT-Live 1.2

Sources: OpenAI's own pages, read on 2026-12-23. Short quotes only. Field names below were checked against each page
once. Check them again against the reference before coding.

| Topic | What the docs say | Source |
| --- | --- | --- |
| Model and API | `gpt-live-1.2`, `gpt-live-1.1`, `gpt-live-1`; the model page lists only "Live (`v1/live/sessions`)" as supported; Realtime, Responses and Chat Completions are not | [Live API](https://developers.openai.com/api/docs/live), [gpt-live-1 model](https://developers.openai.com/api/docs/models/gpt-live-1.md), [announcement](https://openai.com/index/introducing-gpt-live-1-2/) |
| Create | `POST /v1/live/sessions`, `Authorization: Bearer <key>`, JSON `{session, transport}`; WebRTC transport `{type: "webrtc", sdp}`; **201** with `session.id` and `transport.sdp` (the answer). The HTTP call starts the session: wait for `session.started` on `oai-events` | [create reference](https://developers.openai.com/api/reference/resources/live/methods/create.md), [WebRTC guide](https://developers.openai.com/api/docs/guides/voice-webrtc.md?api=live) |
| Offer | must include audio; for video, "an H.264-enabled video section in the initial offer", a `sendonly` video transceiver added before the offer; the data channel label is `oai-events`; no `audio.format` (SDP negotiates it) | WebRTC guide, create reference |
| Video limits | no resolution, frame rate or bitrate given; "GPT-Live samples and resizes incoming video frames"; H.264 is the only codec named; `replaceTrack(null)` "stops new frames", but frames already buffered may still reach a delegated model | WebRTC guide |
| Session | `model`, `instructions` (fixed after start), `audio.output.voice` (default `marin`, about 48 voices), `audio.output.gain_db`, `speech_eagerness` (low, medium, high), `wake_policy {type: "speech", vad_threshold}`, `idle_timeout_s` (5–60, standby after that long without speech), `input` (up to 128 text items), `delegation`. No turn detection, noise reduction or video object: "GPT-Live decides when to speak" | create reference, [migration guide](https://developers.openai.com/api/docs/guides/live-migration.md) |
| Delegation | `delegation.type`: `client`, `responses` or `decisions`; client delegation is `{type, acknowledgement_delay_ms}` (0–800). `session.delegation.created` announces a hand-off and "contains metadata, not task text". The client answers with `session.commentary.append` (spoken), `session.thinking.append` (context, not spoken) or `session.instructions.append`, each with `delegation_id` and up to 500 tokens of `content` | [delegation guide](https://developers.openai.com/api/docs/guides/live-delegation.md) |
| Tools and MCP | tools sit in `delegation.responses.tools`: function, `mcp` (`server_label`, `server_url`, `authorization`, `headers`, `require_approval`, `allowed_tools`, `connector_id` deprecated), `web_search`, `file_search` and others. Live "passes the MCP `authorization` and `headers`" to Responses. Approval: `mcp_approval_request` inside `response.event`, answered by `response.item.create` `{type: "mcp_approval_response", approval_request_id, approve}` and `response.create`. Over WebRTC, 1.2 passes "up to eight sampled frames per delegation" to the Responses backend | delegation guide, create reference |
| Control | client events `session.update`, `session.close`, `session.input_audio.mute`/`unmute`, `response.item.create`, `response.create`; server events `session.started`, `session.delegation.created`, `session.input_transcript.delta`, `session.output_transcript.delta`, `session.usage.updated`, `session.paused`/`resumed`, `session.closed` (`reason`: `close_requested`, `expired`, `content`, `remote_hangup`, `connection_lost`), `response.event`, `error` | [conversations guide](https://developers.openai.com/api/docs/guides/live-conversations.md) |
| Sideband | `wss://api.openai.com/v1/live/sessions/{session_id}/attach`, Bearer key, server side only; replays the last 3 s of events (deduplicate by `event_id`); can send `session.update`, the three appends, `response.item.create`, mute and `session.close` | [server controls](https://developers.openai.com/api/docs/guides/voice-server-controls.md?api=live) |
| Barge-in | full duplex; no `response.cancel`, no `output_audio_buffer.*`, and no event that says the output was interrupted. The guide tells a relay to "discard locally queued audio" itself. Interrupting speech does not cancel delegated work | conversations, server controls, delegation guides |
| Auth | a project API key on a trusted server; no Live client-secret route (ephemeral keys exist only for Realtime) | WebRTC guide |
| Pricing | `gpt-live-1.2`: active $0.05/min, active with video $0.07/min, standby $0.02/min, billed per second; a WebRTC create bills 15 s up front, credited against the session; delegated model and tool use billed separately | [pricing](https://developers.openai.com/api/docs/pricing.md), WebRTC guide |
| Limits | 128k context; past 90 % a replacement engine takes over and "Visual context does not survive summarization"; concurrency limits by tier (Free none); no WebRTC duration given (`expired` is "its duration limit") | conversations guide, gpt-live-1 model page |

Not documented, so the probe in section 9 settles them: the largest accepted resolution and frame rate, whether
the server sends PLI or FIR for keyframes, the H.264 profile it wants, the WebRTC session's longest duration, how
client delegation passes the task (if `session.delegation.created` carries no text, the client builds it from
`session.input_transcript.delta`), and whether DTLS 1.2 is still accepted. The owner decided on 2026-12-18 to stay
on webrtc-rs's DTLS 1.2.

## 3. Today's call path, as read from the code

- **Who owns what.** The embedded Codex app server owns the call's creation, its sideband, the hand-off to the
  runner thread, steering and the response queue (`crates/echo-bridge-codex/src/bridge_codex/`, `call_host`,
  `call_events`, `call_tools`). The bridge owns the WebRTC peer (`echo-media`, webrtc-rs `=0.21.1`, Opus at
  48 kHz), so it builds the SDP offer and puts it in `thread/realtime/start` as `transport.sdp`
  (`call_text/agent_first.rs`). Codex returns the answer SDP. On a v2 call the bridge also reads the call's own
  `oai-events` channel (`call_realtime`): speech start and stop, the end of reply audio, the voice's own tools and
  camera pacing.
- **Model choice.** The bridge sends no `model` for GPT-Live. Codex fills in `DEFAULT_FRAMELESS_REALTIME_MODEL =
  "gpt-live-1.1-codex"` for v3 and `gpt-realtime-1.5` for v1 and v2 (`codex-rs/core/src/realtime_conversation.rs`),
  unless `thread/realtime/start` names `model` or the config sets `experimental_realtime_ws_model`. The bridge
  names `live.realtime_model` only on v2.
- **The v3 routes in the pinned Codex (`rust-v0.175.0`).** Under a ChatGPT sign-in a v3 call goes to
  `chatgpt.com/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas` as JSON. Under an API key it
  goes to **`POST https://api.openai.com/v1/live`** as a multipart body (`sdp` and `session` parts). Its sideband
  is `wss://…/v1/live/{call_id}` (`codex-api/src/endpoint/realtime_call.rs`, `realtime_websocket/methods.rs`). Its
  parser (`protocol_frameless_bidi.rs`) speaks the backend dialect: `output_audio.delta`, `input_transcript.added`,
  `turn.done`, `delegation.created` with the task in `item.content`, and outbound `delegation.context.append` and
  `session.context.append`. None of these is the published Live API's path, body or event name (section 2). So
  `[live] mode = "api_key"` with `protocol = "live"` cannot be assumed to reach GPT-Live 1.2 today. The probe checks
  it.
- **v2 (`protocol = "realtime"`).** Patch 0005 creates the call on `/v1/realtime/calls` and adds per-call voice,
  effort, `audioInput`, `clientTools` and `handoffImagePath`. Vision sends JPEG frames as `input_image` items at
  1 fps and keeps the newest 3 (`crates/echo-bridge-endpoint/src/bridge_vision/`). Each hand-off carries
  `<private>/vision/latest.jpg`.
- **The legacy direct client.** `crates/echo-live/src/call_http.rs` still holds the old direct Live client that
  echo-lab's simulator uses. It posts JSON `{sdp, session}` to `/v1/live/sessions` with model `gpt-live-1` under a
  key. That is close to the published shape (the published body nests the SDP as `transport.sdp`). A probe can be
  built on it outside the repository.
- **Tools on GPT-Live.** The v3 voice has no function tools (decisions, 2026-12-12). Faces come from her transcript,
  and every action is a hand-off to the runner. `end_session` and `extend_session` are runner tools (architecture,
  prompts). Barge-in is the bridge's one cut per user turn, triggered by the server's speech start.
- **Camera.** The screen app's `AndroidStreamCapture` runs a Camera2 repeating YUV request at up to 640x480. It
  holds the newest image and encodes a JPEG on each tick. On `cronos` the HAL is Camera1, so Camera2 runs at
  LEGACY. The camera offers YUV up to 1280x960, and stream ticks at 1 and 2 fps were measured (baselines,
  2026-12-19). Mute cuts the camera in the kernel on `cronos` (`CAMERA_MUTED`). The shutter is an evdev switch.
  `echo-media` already registers VP8 and H.264 for the Ring stream's fan-out to the screen, and webrtc-rs 0.21 ships
  H.264 and VP8 RTP payloaders and a sample track (`TrackLocalStaticSample`).

## 4. Decision: patch the embedded Codex (option A)

| | A. Codex patch 0006: Platform Live dialect | B. Direct bridge client to `/v1/live/sessions` | C. Live `responses` delegation (OpenAI runs the tools) |
| --- | --- | --- | --- |
| Who routes a hand-off | Codex, as today | the bridge, which starts runner turns on `session.delegation.created` and appends results | OpenAI's Responses backend |
| Bridge tools, Port OS, saved MCP connections, Muse, timers, A2UI | kept (runner) | kept, but the bridge rebuilds hand-off routing, transcript carry-over, steering and the queue that Codex owns | lost, unless each is re-declared as a function tool the client answers |
| Operator's MCP servers | runner (`device` connections, LAN or internet) | runner | native `mcp` tools, but each server must be reachable from OpenAI's cloud, and each call is billed as Responses tokens |
| `end_session`, faces, hand-off image | kept | kept, rebuilt | `end_session` and faces need function tools |
| Barge-in | the bridge cuts queued audio on the server's speech report, as on v3 | same | same |
| Owner's rule: Codex and hassmic stay embedded libraries | yes | yes (no child binary either way) | yes |
| Upkeep | one more patch to re-check on each Codex bump (0005 is 544 lines) | a second call owner beside Codex, which ADR 0053 turned down | smallest code, biggest product loss |

**A.** It keeps the one call owner and every tool path. It matches how patch 0005 brought v2 in. Upstream Codex
already has an API-key `/v1/live` branch, and a comment in it marks the route shape for alignment, so the patch may
shrink or disappear on a later bump. The codex-bump job will show that.

**B is the fallback**, chosen only if the patch grows past about 900 lines or the probe shows the Platform dialect
cannot fit Codex's frameless conversation model. Signs of that: the task is not recoverable from transcripts, or
the server needs per-delegation calls that Codex cannot make.

**C is not planned.** It drops the runner that makes the Echo useful. It could come back later as a small,
self-contained "remote tools only" mode.

GPT-Live 1.2 needs `live.mode = "api_key"`. Under a ChatGPT sign-in the backend route and `gpt-live-1.1-codex` stay
as they are. Whether the ChatGPT route ever offers 1.2 is not documented.

## 5. Video

### 5.1 Encoder

| Candidate | Licence | Size | CPU on MT8163 | Verdict |
| --- | --- | --- | --- | --- |
| **Android MediaCodec AVC encoder (hardware) in the screen app** | platform API; the H.264 patent licence follows the device | 0 bytes added | hardware block; the copy into the encoder is zero-copy through an input `Surface` | **chosen**, if the probe finds the encoder (`media_codecs.xml`, an `OMX.MTK…AVC` encoder) and it runs beside the YUV reader at LEGACY |
| openh264 (Cisco), through the `openh264` Rust crate | BSD-2-Clause source. Cisco pays the H.264 royalties only for its own prebuilt binary, which must be downloaded separately; built from source, the royalties are ours | about 1 MB armv7 `.so` (to measure) | software; 640x480 at 5 fps is an unmeasured share of one A53 core on a board at load ~14 | fallback only; needs the owner's approval as a new dependency |
| libvpx VP8 | BSD-3-Clause | about 1–2 MB | software, heavier than H.264 hardware | not usable: the Live docs name only H.264 |
| x264 | GPL-2.0 | | | refused (licence) |

The encoder lives in the screen app because the camera already lives there (the bridge user cannot open the camera
itself). MediaCodec is reachable only from Java. The bridge would have to go through JNI for it, which the rules
forbid outside `ffi` crates.

### 5.2 Rate, size and shape

- **640x480 at 5 fps, about 300 kbps CBR, keyframe every 2 s, Constrained Baseline, `packetization-mode=1`.** The
  model samples and resizes frames, and the price is flat per minute, so a higher rate buys freshness only. 5 fps
  is 5x today's measured JPEG rate. The hardware encoder carries it without the per-tick JPEG cost. The probe raises
  or lowers it. `vision.video_fps` (1–15) and `vision.video_kbps` make it a setting.
- The Camera2 session gets a third output: the encoder's input `Surface` (PRIV), beside the YUV `ImageReader`. LEGACY
  guarantees PRIV with YUV at preview size. The YUV reader stays at 1 fps and only writes `latest.jpg` for hand-offs,
  since client delegation gets no frames from the server.
- The screen app sends Annex-B access units with timestamps over the existing camera link, in a new `h264` stream
  mode. The bridge writes them to a `sendonly` H.264 track in the call's peer (`TrackLocalStaticSample`, payloader
  from webrtc-rs). A PLI or FIR from the server asks the app for a keyframe
  (`MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME`).

### 5.3 Privacy and state

- The track is negotiated at every Live call, but frames flow only while a run is open and vision is on. That is
  the same rule as today's view (decisions, 2026-12-08).
- Shutter closed, mute on `cronos`, the run ending or a camera error: the bridge stops writing samples, the
  equivalent of `replaceTrack(null)`. It also appends one `session.thinking.append` ("camera off: muted"), so the
  voice does not describe a frozen picture. The Live docs warn that buffered frames may still reach a delegated
  model, so the stop happens before the shutter state is reported.
- No frame reaches a trace. As today, only sequence, size and timing do.

## 6. MCP servers without ChatGPT: a Connections tab in Settings

Owner, 2026-12-23: custom servers must work for a recipient without ChatGPT through a **Settings page for MCP
servers**. It lists default servers for remote users (Slack, Notion, Gmail and others) as a **carousel with
images**, signs in to them with **OAuth**, and also takes **key-based auth**. This adds a page to the voice-first
connections design. It does not replace it: "connect Notion" by voice keeps working, and the page and the voice
tools act on the same saved list. The connections design's anti-goal "connecting needs a config page" still holds,
because the page is an extra way in, not the only one.

### 6.1 What exists

- **Three sources** (configuration, "Connections"). `chatgpt` lists nothing in API-key mode
  (`features.apps = false`). `device` works in both modes. `portos` is the device-code link.
- **The device catalog** (`crates/echo-config/src/config_connections/connections_catalog.toml`) has one entry,
  `notion` (`https://mcp.notion.com/mcp`, DCR). A user may also name any MCP URL.
- **OAuth on the phone.** The bridge asks Codex for `mcpServer/oauth/login`, shows the authorization URL as a QR
  (`web/screen/src/connect.ts`), and serves the redirect on `https://<echo-wifi-ip>:8765/callback` while a login
  waits. Codex exchanges the code with PKCE and keeps the tokens in `<codex.home>/.credentials.json` (0600).
  Registration is DCR, or a fixed `oauth.client_id` from the catalog.
- **Settings pieces to reuse.** The tab rail and collapsed rows (`settings/layout`), the screen-pack carousel
  (`settings/packs.ts`, `mountCarousel`), the sign-in popup with its QR (`settings/accounts/signin-popup.ts`), the
  on-screen keyboard (`settings/keyboard.ts`) and the confirm dialog (`settings/layout/confirm.ts`).
- **Missing.** No page lists or manages connections. There is no key-based auth. The catalog holds one server and
  no pictures.

### 6.2 The page

A new **Connections** tab in the rail, after Voice & Assistant. The rail has room for seven 64 px tabs on the
960 × 600 screen.

```text
Settings                                                          ✕
 Accounts           Connected
 Voice & Assistant    [Notion  ●]  [Linear  ●]                       (cards with the service's picture)
[Connections]       Add a service                      ‹ 1 / 3 ›
 Display              [ Slack ] [ Gmail ] [ GitHub ] [ Asana ]       (carousel, 4 cards a page)
 Port OS              Sign in on your phone · Key
 Device             Add by address                                   (row: URL, sign-in or key)
 Instructions
```

- **Connected.** One card per saved connection: picture, name, and a status dot (connected, needs sign-in,
  error). A tap opens the card with **Sign in again**, **Ask before acting** / **Always allow** (the existing
  `approval`) and **Remove** (confirms; it deletes the tokens as `disconnect_service` does).
- **Add a service.** The catalog as a carousel: the screen-pack carousel's paging and swipe, four cards a page,
  each card a picture, a name and a short auth hint ("Phone", "Key" or "Set up once"). A tap starts that card's sign-in
  (6.3, 6.4). A card already connected is not shown here.
- **Add by address.** A row with an HTTPS URL field (on-screen keyboard), then a choice: **Sign in on your phone**
  (OAuth, DCR) or **Use a key**. Same rules as a voice-added URL: `https` only, no credentials in the URL.
- **Not in API-key mode.** The ChatGPT connectors section appears only with a ChatGPT sign-in, under its own
  heading. A recipient on an API key sees device connections only.

### 6.3 OAuth from the page

The page starts the same login the voice tool starts. The sign-in popup shows the authorization URL's QR, the
service's picture and the countdown. The phone signs in and returns to the Echo's HTTPS callback, and the popup
reports the outcome and closes. Rules already in force carry over: the phone must be on the Echo's Wi-Fi, one
certificate warning, one login at a time, and cancel through Codex's own listener.

The catalog decides how each service registers its client:

- `oauth = "dcr"`: the server registers clients dynamically. Nothing to ship, nothing to set up. Card hint:
  "Phone".
- `oauth = "own_app"`: the vendor accepts only a registered app with a **client secret** (Slack, Google, Asana,
  HubSpot, Box). A secret cannot ship in a public repository or on a device someone else holds, so the Echo cannot
  carry one shared app. Instead the card walks the user through **their own app**, once: a QR to the vendor's
  console and a short checklist, then the app's client id and secret go in through the key page (6.4), and the
  sign-in runs on the phone as for `dcr`. Their own app on their own Echo is theirs to protect. Card hint:
  "Set up once". Codex takes `oauth.client_secret` only inline in its config, so a small addition to the embedded
  patch adds `oauth.client_secret_env_var`, filled like a connection key; no secret is written to Codex's config.
- A vendor that requires workspace-admin approval or a paid plan says so on its card ("Needs your admin's
  approval"), so nobody is surprised half-way.

**Redirects are the weak point.** Today's redirect is `https://<echo-wifi-ip>:8765/callback`, an address that
changes with the network. Notion accepts it. A vendor that requires registered redirect URIs on a public domain,
or forbids IP addresses, refuses it. Google is expected to, from memory, so that needs checking. The MCP spec is
also moving from DCR to client metadata documents (CIMD, protocol 2026-07-28), which list fixed redirect URIs. One
fix covers both: a **fixed name for the Echo**, `https://<name>.local:8765/callback` over mDNS (phones resolve
`.local`), plus a client metadata document for the Echo's client hosted with the project's public pages. That is
its own design and probe (section 10). Until then, an `own_app` service whose console refuses the LAN address gets
the fallback: sign in on a PC with `echo-setup connection signin <name>`, using a loopback redirect, then send the
tokens to the Echo over adb.

Signing in on the Echo's own screen stays out: the screen app cannot reach the internet (the boot firewall lets
only gid 3990 out), and Google refuses sign-in inside an embedded WebView.

### 6.4 Key-based auth

For servers that take a static key (a personal access token, an API key, or a self-hosted server's bearer token).

- **Catalog entry.** `auth = "key"` with `header` (default `Authorization`, value `Bearer <key>`; some servers
  name their own header), `key_hint` (where to make one, as a short URL shown as a QR) and `key_shape` (a length
  and character check, so a typo is caught before the first call).
- **Typing the key.** Keys are long, so the default is the phone: the card shows a QR to a one-time page the bridge
  serves on the same HTTPS front (`https://<echo-wifi-ip>:8765/key/<one-time id>`), open only while the card
  waits, at most 5 minutes and one submit. The phone pastes the key and the page answers "Saved". The on-screen
  keyboard is the fallback. The key never appears on the Echo's screen after entry, only "Key set".
- **`echo-setup` for the operator.** `echo-setup connection add --name docs --url https://… --key-file docs.key`
  streams the key over adb stdin, as `--openai-api-key-file` does. `connection list` and `connection remove` round
  it out.
- **Storage.** `<private>/connections/<name>.key`, 0600, owned by the bridge user. Never in TOML, a trace, a log,
  a Settings response or the repository. Settings and `echo-setup status` show only "Key set". Replacing keeps one
  `.previous`, as the API key does.
- **Handing it to Codex.** Codex's streamable-HTTP config takes `bearer_token_env_var` and `env_http_headers`. The
  bridge names `ECHO_MCP_<NAME>_KEY` there and sets the variable during the re-exec it already does for
  `CODEX_HOME`, so no `set_var` runs in a threaded process. The re-exec's trigger, today a `CODEX_HOME` or
  `CODEX_CA_CERTIFICATE` that differs from the config, gains "a connection key that differs". A new or changed key
  therefore applies at the next settled boundary, as Save key does for the OpenAI key: the page says "Ready after
  the conversation ends". `http_headers` is not used, because `config/batchWrite` would write the key into Codex's
  config file on disk.

### 6.5 Pictures

- Each catalog entry names a picture shipped in the screen bundle (`web/screen/assets/connections/<name>.svg`),
  at most 8 KiB each. No picture is fetched at runtime: the screen app has no internet, and a remote image would
  tell the vendor who looks at the page.
- The pictures are the vendors' marks. The repository is public, so each one comes from the vendor's own brand
  page, unmodified, used only to name the integration, and its terms are recorded beside it in
  `web/screen/assets/connections/NOTICE.md`. A vendor whose terms forbid this gets a lettered tile (initial on the
  vendor's colour) instead. The owner approves the first set (section 10).
- A user-added server gets a lettered tile from its host name.

### 6.6 Contract and code

- **Screen contract** (coordinator's own PR): Settings V2 gains `connections`. A snapshot lists catalog entries
  (name, display name, picture id, auth kind, hint) and saved connections (name, status, approval, key set or
  not). Operations: `POST /settings/v2/connections` with `connect`, `disconnect`, `set_approval`; and
  `PUT /settings/v2/connections/<name>/key`. The key is never echoed back.
- **Bridge:** the same `bridge_connections` owner the voice tools use, so a page change and a voice change can
  never disagree. Status comes from Codex's `mcpServerStatus/list`.
- **Catalog:** `connections_catalog.toml` gains `auth` (`oauth` or `key`), `oauth` (`dcr` or `own_app`),
  `setup_hint`, `header`, `key_hint`, `key_shape`, `picture` and `notice`. Each new entry is checked by hand once
  against the live server: registration, redirect accepted, tools listed. No sign-in is kept.
- **Voice parity:** "what can you connect to?" reads the same catalog, so a carousel card and a spoken name are the
  same service.

### 6.7 The default set

Checked against each vendor's own documentation on 2026-12-23. Each entry is checked again by hand against the
live server in the catalog PR, and an entry that fails is dropped.

| Service | Server | Card | Sign-in | Picture | Notes |
| --- | --- | --- | --- | --- | --- |
| Notion | `https://mcp.notion.com/mcp` | Phone | OAuth, DCR (shipped today) | lettered until Notion grants use (its guide allows only Notion-supplied assets) | |
| Linear | `https://mcp.linear.app/mcp` | Phone, or Key | OAuth, DCR; or an API key as `Bearer` | mark, unaltered | read-only variant `/mcp/readonly` |
| Zapier | `https://mcp.zapier.com/api/v1/connect` | Phone, or Key | OAuth, DCR; or a connection token | mark, no endorsement implied | reaches thousands of apps through one connection, including Gmail and Slack actions |
| Stripe | `https://mcp.stripe.com` | Phone, or Key | OAuth (Codex's client is documented); or a restricted key | per Stripe's marks page | full secret keys refused from 2027-01-11 |
| monday.com | `https://mcp.monday.com/mcp` | Phone | OAuth, DCR | not checked: lettered | the account admin must approve the client |
| GitHub | `https://api.githubcopilot.com/mcp/` | Key | a personal access token as `Bearer` (no DCR) | mark, unaltered, smaller than ours | |
| Airtable | `https://mcp.airtable.com/mcp` | Key | a personal access token | per its trademark guide | OAuth registration unconfirmed |
| Cloudflare | `https://mcp.cloudflare.com/mcp` | Key | an API token | not checked: lettered | |
| Gmail, Google Calendar, Google Drive | `https://gmailmcp.googleapis.com/mcp/v1` (and `calendarmcp`, `drivemcp`) | Set up once | the user's own Google Cloud OAuth client (id and secret); no DCR | "for Gmail" naming with attribution | GA; redirect rules decide phone or PC sign-in (6.3) |
| Slack | `https://mcp.slack.com/mcp` | Set up once | the user's own Slack app, internal to their workspace (id and secret); no DCR | lettered: Slack needs a written licence | an app must be internal or listed on the Marketplace; admins may have to approve |
| Asana | `https://mcp.asana.com/v2/mcp` | Set up once | own MCP app (id and secret) | mark, unaltered | |

Left out for now: Microsoft 365 (preview, tenant and licence setup, logos need a licence), Figma (new clients
paused), ClickUp (vetted clients only), Dropbox (trusted clients only; whether embedded Codex counts is unknown),
Atlassian (an origin allowlist that admits loopback, not a LAN address), Canva, Spotify (no public docs),
HubSpot and Box (own app with admin console; later), Home Assistant (needs an internet-reachable instance),
Shopify (merchant only).

Zapier is the quick way to Gmail and Slack for a recipient who does not want to make a Google Cloud project or a
Slack app: one phone sign-in, then the actions they enable in Zapier.

### 6.8 How the voice reaches the tools

The Live session has no tools, and `client` delegation hands every action to the runner, which calls the
connection's tools. One tool path for all three protocols. The cost is about a second of hand-off on each tool use,
the same as GPT-Live today. Live's own `responses` delegation could call these servers from OpenAI's cloud
instead, but only for servers reachable from the internet, and it drops the runner (section 4).

Secrets, in one place: the OpenAI key in `live.credential_file`, OAuth tokens in `<codex.home>/.credentials.json`,
connection keys and own-app secrets in `<private>/connections/<name>.key` and `<name>.app`. All are 0600 and owned
by the bridge user. The new files join the last-good backups beside `mcp_credentials`.

## 7. Cost and safety

**Per-minute cost.** Active with video is $0.07/min, or $4.20 an hour, plus the runner's tokens at API rates. The
runner's Ultrafast tier costs about six times standard, so a gift should use `codex.delegate_speed = "standard"`.
Standby is $0.02/min. A call the bridge keeps open between wakes (`live.session_idle_seconds`, default 120) costs
standby time, and a stuck one costs $28.80 a day. For comparison, a Realtime v2 call bills tokens: audio is $32/$64
per 1M in/out and images $5 per 1M, about 970 image tokens per reply with 3 frames kept.

**Guard, in the bridge, for every protocol in API-key mode:**

- `[budget] call_max_minutes` (default 15). A call is closed with `session.close` and a spoken goodbye at the cap.
- `[budget] daily_minutes` (default 60) and `monthly_minutes` (default 900). A call past either is refused before
  creation, with a line on screen and a spoken message from a local clip. Settings shows minutes used, never money.
- Minutes come from the server's `session.usage.updated` where the protocol gives it, and from the call's wall
  clock otherwise, whichever is larger. Video minutes count at the video rate. The ledger lives in private state
  and survives restarts.
- Idle: `wake_policy: speech` with `idle_timeout_s = 30` puts a quiet Live session into standby. The bridge's
  existing listen window (`voice.session_listen_seconds`, 15) still ends a run. A call idle in standby for
  `live.session_idle_seconds` is closed.
- The key owner makes a **dedicated OpenAI project** for the Echo with its own monthly budget and a key limited to
  that project. If the key leaks, it can then spend only that project's budget. A rooted Echo in someone else's
  hands is not a trusted server. Anyone with root can read `live.credential_file`. So the gift should carry **the
  recipient's own key**, or a project key the owner is willing to lose.

## 8. Barge-in, ends and other behaviour on Live

- **Barge-in.** The Live API has no interrupt event, and the server simply stops sending reply audio. The bridge
  keeps its one-cut-per-user-turn rule: the first `session.input_transcript.delta` of a user turn, heard while reply
  audio is queued, drops the queue once. Backchannels in that turn pass. The pacer's queue stays short (jitter,
  plus 60 ms when the pitch effect is on), so a missed cut costs little. Risk: a cough mid-reply cuts. That is
  measured at T5.
- **Reply end.** There is no `output_audio_buffer.stopped`. A reply ends at the voice's output transcript done plus
  RTP silence on the downlink, bounded like `MAX_HOLD` in `call_realtime`.
- **End.** "End the call" is still delegated, and the runner's `end_session` applies. The patch sends `session.close`.
  `session.closed` with `expired`, `connection_lost` or `remote_hangup` ends the run as a call failure does today.
- **Faces.** As on GPT-Live: from her transcript (`faces_from_transcript`), plus `show_emotion` through the runner.
- **Context.** A wake's refresh goes as `session.thinking.append`. The prompt is fixed at creation, as on v2.
  Retained calls longer than the context window lose their visual context when the server summarises. That is
  acceptable, because the camera streams only while a run is open.

## 9. Implementation, in order

One open pull request at a time (owner, 2026-12-03). Sizes: S < 300 lines, M 300–800, L > 800, tests included.

| # | Pull request | Scope | Risk | Size |
| --- | --- | --- | --- | --- |
| 0 | *(no PR)* Coordinator probe at T5 with the operator's key, outside the repository | A throwaway client, built from `echo-live`'s direct client and `echo-media`, sends the published create body with Opus and an H.264 `sendonly` section from webrtc-rs (DTLS 1.2) to `/v1/live/sessions` with `gpt-live-1.2`. It records the answer's video m-line (codecs, profile, `a=fmtp`), whether PLI arrives, the event names and payload of `session.delegation.created`, and `session.usage.updated`. It also tries the pinned Codex's API-key `/v1/live` multipart route once. On the Echo it reads `media_codecs.xml` for an AVC encoder. No frame or key is kept | Medium: decides A vs B and MediaCodec vs openh264 | — |
| 1 | **Minute budget and idle cutoff** (`[budget]`, ledger, refusal clip, Settings readout) | `echo-config`, bridge call start and end, `bridge_settings`, screen Settings. Works for `realtime` and `live` in API-key mode now, and for `live_api` later. Tests with a paused clock and a fake usage stream | Low | M |
| 2 | **Connections contract** (coordinator's own PR, rules: contracts first) | Settings V2 `connections` snapshot and operations (6.6); no `live_api` yet | Low | S |
| 3 | **Key-based and own-app connections** | catalog `auth = "key"`, `header`, `key_shape`, `oauth = "own_app"`; `oauth.client_secret_env_var` added to the embedded patch; `<private>/connections/<name>.key`; env through the re-exec; the one-time key page on the 8765 front; `echo-setup connection add/list/remove`; backups; T3 with a fake MCP server that checks the header | Medium (secret handling) | M |
| 4 | **Connections tab in Settings** | Connected cards, the catalog carousel (reusing `mountCarousel`), add by address, sign-in popup for OAuth, key entry (QR to the phone page, keyboard fallback), Remove confirms; page tests with fake clocks and rendered frames; the look rubric | Medium | M–L |
| 5 | **Default catalog and pictures** | the entries of 6.7, each checked by hand against its live server; own-app checklists for Google, Slack and Asana; vendor marks with `NOTICE.md`, lettered tiles otherwise; voice "what can you connect to?" reads the same list | Medium (vendor terms and app reviews) | M |
| 6 | **Live screen-contract change** (coordinator's own PR) | Settings V2 `live.protocol` gains `live_api`, plus `live_model`, `live_voice` and `speech_eagerness`; the camera link gains the `h264` stream mode | Low | S |
| 7 | **Codex patch 0006: Platform Live dialect** | v3 under an API key, selected by a new start field: `POST /v1/live/sessions` JSON `{session, transport}`; 201 parse; sideband `…/sessions/{id}/attach` with `event_id` dedupe; parser for `session.*` and `response.event`; hand-off results as `session.commentary.append`/`thinking.append` with `delegation_id`; context as `thinking.append`; `session.close`; `model`, `voice`, `speech_eagerness`, `wake_policy`, `idle_timeout_s`; `handoffImagePath` for v3 too. Unit tests inside the patch (Codex's capturing transport) and `test_prepare_source.py` | High: undocumented corners, upstream drift | L |
| 8 | **Bridge `live_api` protocol** | `echo-codex` `RealtimeStart` fields; a `call_live` reader on `oai-events` (speech from transcript deltas, reply end, one-cut barge, usage into the budget); `echo-config` keys; T3 against a fake Live peer through the pinned media tests | Medium–high | L |
| 9 | **Screen app H.264 encoder** | MediaCodec AVC from the Camera2 session (input `Surface`), keyframe on request, `h264` mode on the camera link, stop on shutter or mute; Java unit tests with a fake encoder; `vision.video_fps`/`video_kbps` | High: LEGACY three-output session and encoder quirks on MT8163, memory at 1 GB | M–L |
| 10 | **Video uplink in `echo-media`** | Register H.264 (`42e01f`, mode 1), `sendonly` transceiver before the offer on `live_api` with vision on, sample track, PLI to keyframe, stop and `thinking.append` on camera off; T3 loopback where a webrtc-rs answerer receives the access units | Medium | M |
| 11 | **Settings, docs, ADR 0058, decisions row** | Voice model choice "GPT-Live 1.2 (API key)", voice list, configuration "Call protocol", architecture, ADR for the dialect patch | Low | M |
| 12 | *(no PR)* T5 on the Echo by the coordinator | Close the loop through the Ring: a spoken question, a hand-off to a bearer-token MCP tool, "what am I holding up", mute stops video, the budget refuses a call past the cap; trace and snapshot | — | — |

PRs 1–5 do not depend on GPT-Live 1.2 and can land first: they help the gift Echo on Realtime + vision. PRs 9
and 10 can be built against a fake peer while 7 and 8 are in review, but the one-open-PR rule keeps them in order.

## 10. Questions for the owner

1. **Encoder.** Hardware MediaCodec in the screen app, no new dependency (recommended). If the probe finds no usable
   encoder, may openh264 (BSD-2-Clause, about 1 MB, H.264 royalties ours when built from source) be added, or
   should video wait?
2. **Budget defaults.** 15 minutes per call, 60 a day, 900 a month: about $63 a month at worst with video, plus
   runner tokens. Keep, or change?
3. **Whose key.** A rooted Echo exposes its key to whoever holds it. Ship the gift with the recipient's own key
   (recommended), or a capped project key of yours?
4. **Default protocol in API-key mode** once this ships: `live_api` (GPT-Live 1.2 with video), or keep `realtime`?
5. **Gmail and Slack.** Neither offers sign-in without a registered app holding a secret, and a secret cannot ship
   on a gifted device. The proposal is that each recipient makes their own app once ("Set up once"), with Zapier
   as the no-setup way to reach both. The alternative is a Port OS-hosted broker holding one shared app. That
   reverses the 2026-12-02 rule that sign-in stays device side, with no cloud relay, and Google would review
   the Gmail scopes. Own app, or broker?
6. **Pictures.** Vendor marks only where the vendor's terms allow showing them to indicate an integration,
   unaltered (Linear, GitHub, Google "for Gmail", Asana, Stripe, Zapier, Airtable). Lettered tiles for Slack,
   Notion, Microsoft and any vendor not checked. Agree?
7. **A fixed name for the Echo** (`<name>.local` over mDNS) and a hosted client metadata document, so redirects stop
   depending on the Wi-Fi address and the Echo keeps working when servers drop DCR. Worth its own design now?
8. **Option C later?** A "remote tools only" mode where OpenAI calls the MCP servers directly (no runner), for a
   lighter Echo: worth a design, or not?
