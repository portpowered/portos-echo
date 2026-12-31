---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: current; describes release v0.2.0 plus main
---

# Architecture and conversation lifecycle

## Purpose and placement

This page explains the running parts of Port OS Echo and follows a conversation across them. It describes release
[v0.2.0](https://github.com/portpowered/portos-echo/releases/tag/v0.2.0) and main, not the design drafts. Earlier
placements are summarized in [History](#history).

**Everything of ours runs on the Echo, in one `echo-bridge` binary.** The hassmic satellite (wake, microphone,
speaker, light band) and OpenAI's Codex app server are compiled into that binary as libraries; nothing of ours
starts a separate executable ([decisions](program/decisions.md)). A rooted install under `/data/local/echo` starts
the binary from an Android init hook at boot. The binary also installs the screen app, `org.portos.echoscreen`, as
the Echo's only home app.

The PC runs `echo-setup` (Windows x86_64 or Linux x86_64) only to install, update, roll back and uninstall a
release, and to run `doctor` and `status`. It is not in the conversation path.

OpenAI hosts the Live speech call and the delegated model. Port OS hosts home control, its authorization service
and the endpoint gateway through which Port OS reaches the Echo. The
[program plan, sections 1–3](program/plan.md#1-what-we-are-building) and
[section 6](program/plan.md#6-the-bridge-what-it-runs-and-where) give the reasoning.

## Components and connections

```mermaid
flowchart LR
    subgraph Echo[Echo - one echo-bridge binary under /data/local/echo]
        HW[Amazon audio front end and Pryon]
        subgraph Boot[boot roles, root]
            FW[firewall writer]
            SUP[supervisor - slots, tries, screen APK, Alexa takeover]
        end
        subgraph Dev[device role]
            H[hassmic satellite - Wyoming -D]
        end
        subgraph Core[core role, uid nobody]
            W[echo-wyoming client and echo-link adapter]
            V[voice owner, World and session controller]
            M[echo-media peer - webrtc-rs and Opus]
            C[bridge_codex and embedded Codex app server]
            P[Port OS grant owner, tool policy and endpoint]
            S[echo-screen-server and presentation]
            W <-->|in-process capture and acknowledged replies| V
            V <-->|in-process PCM frames| M
            V <-->|in-process call and turn events| C
            C <-->|in-process dynamic tool dispatch| P
            V -->|UiState| S
            S -->|UiAction| P
        end
        X[exec role, shell uid]
        UI[org.portos.echoscreen WebView - HOME]
        HW <-->|capture and playback| H
        SUP -->|starts and restarts| H
        SUP -->|starts and restarts| Core
        SUP -->|starts and restarts| X
        H <-->|Wyoming over a local Unix socket| W
        UI <-->|loopback HTTP, SSE ScreenFrame, POST UiAction| S
        C <-->|loopback WebSocket exec-server| X
    end
    subgraph PC[Operator PC]
        ES[echo-setup]
    end
    subgraph Cloud[Cloud services]
        L[OpenAI Realtime / Live call]
        R[Codex / Responses model service]
        AU[ChatGPT sign-in service]
        O[Port OS OAuth]
        MCP[Port OS MCP server]
        GW[Port OS endpoint gateway]
    end
    ES -->|adb: install, update, rollback, uninstall, doctor, status| SUP
    M <-->|WebRTC Opus SRTP and SCTP oai-events| L
    C <-->|HTTPS SDP call creation and WSS sideband| L
    C <-->|HTTPS Responses streaming| R
    C <-->|HTTPS account authorization and refresh| AU
    P <-->|HTTPS OAuth device grant and DPoP-bound refresh| O
    P <-->|HTTPS POST MCP JSON-RPC with Bearer| MCP
    P <-->|WSS commands, HTTPS route and state reports| GW
```

### echo-bridge

`echo-bridge` is our Rust executable ([crates/echo-bridge](../crates/echo-bridge/src/lib.rs),
[ADR 0024](adr/0024-echo-bridge.md)). [main.rs](../crates/echo-bridge/src/main.rs) selects a role or an operator
command from its first argument:

| Role or command | What it does |
| --- | --- |
| `boot firewall`, `boot run` | The root [boot roles](#boot-and-install-layout) started by the init hook |
| `device` | The hassmic satellite: wake, capture, playback, light band, Wi-Fi requests |
| (no role) | The core: the conversation, the screen server, Port OS and tools |
| `exec` | Codex's exec-server for its shell and file tools ([ADR 0049](adr/0049-b2-exec-role.md)) |
| `install` | The on-device install, update, rollback and uninstall transaction run by `echo-setup` |
| `state`, `clock`, `codex`, `wifi`, `import-muse`, `notices` | Operator commands: last-known-good snapshots, clock, tool declarations, USB Wi-Fi setup, Muse pairing, licenses |

The `boot`, `install` and `exec` roles and the embedded screen APK live in the
[echo-bridge-install](../crates/echo-bridge-install/src/lib.rs) library crate, linked into the same binary
([ADR 0056](adr/0056-echo-bridge-library-crates.md)). The bridge's bottom layer, its error type, the clock the
models are told, the health listener, owner-only state files, the kill marker, Wi-Fi setup and local media,
lives in the [echo-bridge-core](../crates/echo-bridge-core/src/lib.rs) library crate. The session World, the
trace, the screen model (presentation, captions, reply pacing and lip sync) and the face catalog live in the
[echo-bridge-world](../crates/echo-bridge-world/src/lib.rs) library crate. The last-good boot state, the
device-side connections, the Port OS grant and the Muse link live in the
[echo-bridge-state](../crates/echo-bridge-state/src/lib.rs) library crate. The screen's settings host, the operator
commands' parsing and the Codex host configuration, the command-line input, the runner skills and the prompts live
in the [echo-bridge-host](../crates/echo-bridge-host/src/lib.rs) library crate; the binary runs the operator
commands ([operator.rs](../crates/echo-bridge/src/bridge_runtime/operator.rs)). The session admission and parking
hub, the wakes and timers, the camera and its frame bus, the bridge's speaker, the prompt tools and the Codex Cloud
tools live in the [echo-bridge-wake](../crates/echo-bridge-wake/src/lib.rs) library crate.
The Port OS endpoint and the settings service that drives it, A2UI and the camera view live in the
[echo-bridge-endpoint](../crates/echo-bridge-endpoint/src/lib.rs) library crate. The call engine, its
signaling, media call and tool session, lives in the [echo-bridge-codex](../crates/echo-bridge-codex/src/lib.rs)
library crate. The voice session (the run loop, its controller and capture source, listening, the earcon,
the session's tools and policy, the voice view, the screen handle and the health endpoint) lives in the
[echo-bridge-voice-session](../crates/echo-bridge-voice-session/src/lib.rs) library crate, and the voice owner
(admission, configuration, entry, host, runtime, kill and recovery) and the SNTP clock live in the
[echo-bridge-voice](../crates/echo-bridge-voice/src/lib.rs) library crate that drives it.

The core's libraries run inside one process, not as one service per crate.
[bridge_runtime.rs](../crates/echo-bridge/src/bridge_runtime.rs) selects the configured Codex voice owner.
[voice_runtime.rs](../crates/echo-bridge-voice/src/bridge_voice/voice_runtime.rs) owns trace, screen and health
listeners for the whole process lifetime and supervises one voice generation after another
([voice_recovery.rs](../crates/echo-bridge-voice/src/bridge_voice/recovery/voice_recovery.rs)): a generation is one
embedded Codex app server with its sign-in, tools and calls, and a failed one is replaced after a bounded backoff
(sequence (i)). [retained_link.rs](../crates/echo-bridge-voice-session/src/bridge_voice/recovery/retained_link.rs)
keeps the device connection across generations.
[voice_host.rs](../crates/echo-bridge-voice/src/bridge_voice/voice_host.rs) authenticates the generation before
enabling Wyoming capture. The Port OS grant owner opens next; MCP catalog discovery happens on the first admitted
call.

[voice_admission.rs](../crates/echo-bridge-voice/src/bridge_voice/voice_admission.rs) waits for wakes and checks mute,
kill and budget admission. A first wake creates a media peer and a call;
[voice_session.rs](../crates/echo-bridge-voice-session/src/bridge_voice/voice_session.rs) retains that call between
runs until idle expiry. Run, turn, pacing, delegation, Port OS and timer state live in a synchronous World stepped
by the session controller ([ADR 0036](adr/0036-a1-world.md), [0037](adr/0037-a2-live-call.md),
[0047](adr/0047-b1-world-delegation.md), [0050](adr/0050-b2-world-portos-timers.md)); the `echo-sub-*` crates are
its subsystems. [bridge_codex](../crates/echo-bridge-codex/src/bridge_codex/bridge_codex.rs) owns signaling and
correlates tools; [bridge_mcp](../crates/echo-bridge-state/src/bridge_mcp/bridge_mcp.rs) owns the Port OS grant. The
tool policy checks an exact allowlist, reserves durable effect keys and handles approval. View state is projected
through one presentation owner; mute takes precedence over other activity.

The core owns bounded audio queues, call and run lifetimes, media readiness, health, traces, the screen and the
kill switch. It holds the Port OS grant and an exclusive lease on the private Codex home, and executes admitted
dynamic tools within the configured tool-count, deadline and daily caps. It does not detect "Computer", implement
Amazon's echo cancellation or parse the Live sideband's native delegation frames.

### Boot and install layout

The rooted install ([ADR 0041](adr/0041-a2-rooted-install.md)) owns the whole Echo setup under `/data/local/echo`:

- `bin/` (root-owned): `current` and `previous` release slots, `boot`, the CA bundle and the boot journal in
  `bin/.boot`. Each release is one `echo-bridge` file with the screen APK embedded. `bin/boot` is a hard link to the
  release that already ran: a first install links it to `current`, and every update or rollback re-links it to the
  retained or restored release. A bad update is therefore never the supervisor that judges it.
- `private/` (owned by nobody, 0700, files 0600): `bridge.toml`, `bridge.trace`, the Codex home, the Port OS
  grant, the screen pairing token, `run/` stop markers and the [last-known-good](#last-known-good-boot-state)
  copies.
- `home/` (0710): prompts, settings overlay, owner skills, screen packs and the exec role's `workspace/`.
- `device-state/` (uid 1000, 0700): the hassmic satellite's `HASSMIC_STATE`, copied once from the fork's state.

The installer writes one init file, `/system/etc/init/portos-echo.rc`, applies a small SELinux policy and disables
the fork's own hook when it takes over a fork-managed Echo. The init file declares two root services, both
`exec /data/local/echo/bin/boot`:

1. **`boot firewall`**, started `on boot`. One writer applies the fixed IPv4 and IPv6 filter and checks it every
   5 s, repairing drift. Wi-Fi egress is open; inbound Wi-Fi accepts only replies, DHCP and the connection
   callback port 8765, and multicast DNS (UDP 5353) only while the bridge holds that port; loopback TCP to adb
   (5555 and 5037) is dropped for every uid but root
   ([ADR 0039](adr/0039-a2-boot-supervision.md), [firewall](../crates/echo-boot/src/firewall/mod.rs)).
2. **`boot run`**, started on `sys.boot_completed`. The supervisor
   ([echo-boot](../crates/echo-boot/src/lib.rs) policy, [boot](../crates/echo-bridge-install/src/boot/mod.rs) effects):
   - picks the slot: it records an attempt before each `current` start; the core must print `bridge.ready`, or
     `bridge.awaiting_signin` while it waits for ChatGPT sign-in on the screen, and stay up 60 s to clear failed
     tries. After three failed tries it validates and runs `previous` instead. With no `previous` slot, as after
     a first install, it keeps `current` on trial at two failed tries and starts it again. A release that met the
     60 s rule once is proven (`bin/.boot/proven.sha256`): its starts open no attempt, so an unplug or a killed
     core never demotes it (2026-12-23). Promotion stays an installer action.
   - disables Alexa's packages and the fork's home app, saving their states for uninstall, and installs the
     embedded, release-signed screen APK with `pm install -r` when its SHA-256 differs from the installed one. It
     then launches `org.portos.echoscreen`, the only HOME. A persistent `amazon.speech.sim` stays enabled
     (2026-12-19, [ADR 0039](adr/0039-a2-boot-supervision.md)); HOME resolves to the screen's unguarded `.Home`
     alias ([ADR 0023](adr/0023-echo-screen.md)). After the screen it closes every other Amazon app except
     persistent ones, the WebView, library providers, framework and vendor apps, the download provider, the
     DAVS service a kept persistent SpeechUi needs, and Amazon Device Messaging and the remote settings that
     Sidewalk and Android's Settings need (`echo_boot::apps`, 2026-12-19, 2026-12-22 and 2026-12-23), journaled
     with the rest.
   - starts the **device** role: `device -P wyoming -D -E` as uid 1000 in the `hassmic` SELinux domain, serving
     Wyoming on `/data/misc/portos-echo-device/wyoming.sock` (`system:3990`, 0750 directory, 0660 socket).
   - waits for Wi-Fi and resolvers (at most 10 s on first start), then runs clock sync as root and every 6 h;
     a failed sync is retried after 30 s, doubling to every 30 minutes until one succeeds.
   - starts the **core** in its own session as nobody (uid 9999, gid 3990, groups 3990, 3003 `inet`, 1004
     `input`) with `private/bridge.toml`, `private/bridge.trace` and `home/`. It holds the core's stdin open;
     closing it is the clean stop.
   - starts the **exec** role after the core when `[codex.exec]` is set, as Android's shell uid 2000 confined to
     `home/workspace`.

Stable children restart after 3 s; quick exits double the delay up to 300 s. The marker `private/run/stop` parks
every role, and the supervisor acknowledges with `private/run/finished`; `echo-setup` uses it around updates and
account setup. Releases sign the screen APK with one persistent key, and `update` and `rollback` refuse a release
whose screen signer differs from the installed one. Uninstall restores Alexa's packages and settings and removes
the hook.

### echo-setup

[echo-setup](../crates/echo-setup/src/lib.rs) ([ADR 0030](adr/0030-echo-setup.md)) is the native host installer,
the only package that also runs on Windows. It finds one rooted Echo over adb, verifies the release archive against
its manifest and `SHA256SUMS`, pushes the bridge into a protected stage and runs the staged binary's
`install` as root. After the reboot it relays the ChatGPT and Port OS device codes, confirms a fresh wake and prints
the doctor summary. `update`, `rollback`, `uninstall` (with optional `--purge`), `status` and `doctor` reuse the
same on-device transaction and boot journal. It never runs during a conversation. The guide's
[release assets and maintenance](guide.md#release-assets-and-maintenance) section is the operator's guide, and
the [out-of-box experience design](design/2026-12-06-oobe.md) walks through a first install step by step.

### hassmic satellite

hassmic is the Echo's local voice front end: wake detection, microphone capture, speaker playback, mute, keys and
the light band. Its C source is vendored from the `portpowered/echo-dot-assist` fork at the commit in
[hassmic.pin](../hassmic.pin) and compiled into `echo-bridge` by
[echo-device-sys](../crates/echo-device-sys/src/lib.rs); [echo-device](../crates/echo-device/src/lib.rs) runs it as
the device role ([ADR 0034](adr/0034-vendored-device-satellite.md)). Amazon's mixer and Pryon libraries and models
are firmware binaries.

Its `main.c` runs the wake/listening/thinking/speaking state machine. Pryon loads the firmware's `computer-en-US`
model. Once the core registers with `run-satellite`, a local wake starts `run-pipeline` and 16 kHz signed 16-bit
mono `audio-chunk` capture. Reply input uses `audio-start`, chunks, then `audio-stop`; `played` acknowledges
completion. `-D` keeps capture streaming while replying and leaves speaking-time wakes to the core. hassmic serves
Wyoming and reports `hassmic-mute`. It does not authenticate to OpenAI, run Codex turns or call Port OS. The same
role answers Wi-Fi status, scan and join requests on a sibling socket ([ADR 0040](adr/0040-a2-wifi-device-socket.md)).

The host build used by tests (`hassmic-host`) is a file-audio backend, not an Echo emulator with Pryon or the
Amazon front end.

### Embedded Codex

OpenAI's Codex app server runs inside the core as a library ([echo-codex-embed](../crates/echo-codex-embed/src/lib.rs),
[ADR 0043](adr/0043-embedded-codex.md)). It owns ChatGPT sign-in storage and refresh, authenticated Live call
creation, the call's sideband and delegated agent turns. [codex.release](../codex.release) pins the release, its
tag commit and published digests (owner, 2026-12-04); a scheduled job proposes each newer stable release as a pull
request. Where this page says "the pin", read "the release `codex.release` names". `codex.launch` and
`codex.binary` are accepted for old configurations and ignored.

The bridge keeps the app server's protocol as its boundary. [echo-codex](../crates/echo-codex/src/lib.rs) re-exports
portos-rs's
[portos-codex](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-codex/src/lib.rs)
and
[portos-jsonrpc](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-jsonrpc/src/lib.rs),
which exchange the same typed JSON-RPC with the in-process server as with the former child.
[Its supervisor](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-codex/src/supervisor/mod.rs)
owns one generation at a time with an exclusive lease on the private `CODEX_HOME`. `initialize` enables the
experimental API; account commands use `account/read`
and `account/login/start`. A voice call starts an ephemeral `thread/start` with the bridge's `dynamicTools`, then
`thread/realtime/start` with a WebRTC SDP offer and `version: v3`. Codex creates the call over HTTPS, returns
`thread/realtime/sdp` and owns the sideband. Live's native `delegation.created` becomes a Codex turn: Codex calls the
model service, sends `item/tool/call` requests to the bridge and writes `delegation.context.append` back to Live.
The bridge sees turn and transcript notifications, not those native frames
([ADR 0026](adr/0026-codex-client.md)). When a generation fails, the voice owner starts a fresh one after a backoff
(sequence (i)); it does not replay the failed turn.

Each generation drains Codex's events into a bounded queue; overflow retires the generation. Codex resolves its
MCP OAuth token store from the `CODEX_HOME` environment variable, so the bridge re-executes itself once at startup
with `CODEX_HOME` set to `codex.home` and `CODEX_CA_CERTIFICATE` set to its CA bundle
([configuration](configuration.md#codex-home-and-codex_home)). ChatGPT mode uses `codex.home`; API-key mode uses a
sibling with an `-api-key` suffix, and switching modes keeps the ChatGPT sign-in.

**Tools.** Threads expose the bridge's dynamic tools, provider web search selected by `[codex] web_search`
(`live`, `cached` or `disabled`), and the user's [connections](#connections), which the bridge writes into the app
server's `mcp_servers` and `apps` configuration. With `[codex.exec]` set, which the Echo's example and updates do by
default, Codex's shell, unified exec and `view_image` tools run through the exec role as the shell uid, confined to
`home/workspace` ([ADR 0049](adr/0049-b2-exec-role.md)); `approvalPolicy` stays `never`. Code mode's `exec` and
`wait` wrappers are omitted because the Echo has no code-mode host, so direct-only namespaces carry `web`,
`functions` and each connection's `mcp__<name>`. The default delegated model is `gpt-6.2-sol` at the ultrafast tier
(owner, 2026-12-05); the embedded source leaves `literature_search_query` out of its direct `web.run`, which that
model's backend would otherwise refuse. `echo-bridge codex tools --json` prints the declarations a thread receives.
With `codex.cloud_tasks` on in ChatGPT mode, four bridge tools start, list and read Codex Cloud tasks in the
account's environments, dispatch only ([ADR 0052](adr/0052-codex-cloud-tasks-client.md)).
[Configuration](configuration.md#voice-agent-access-and-what-it-may-do) lists the keys and rollback rules.

### Screen app and page

`org.portos.echoscreen` ([apps/echo-screen](../apps/echo-screen/src/org/portos/echoscreen/MainActivity.java),
[ADR 0023](adr/0023-echo-screen.md)) is a Java Android WebView app and the Echo's HOME activity. It loads the core's
page from the loopback screen server, retains the last valid URL, uses immersive display and retries load failures
with capped backoff. It also hosts the native camera exchange for [snapshots](configuration.md#camera-snapshots).
The boot role installs it from the copy embedded in the bridge.

[page.ts](../web/screen/src/page.ts) receives `ScreenFrame`s over SSE and posts correlated `UiAction` JSON for
touch. The active [screen pack](screen-packs.md) draws the character, its emote clips and
[lip sync](screen-packs.md#lip-sync); the page also renders link and approval prompts, Settings, QR codes for
[connections](#connections), captions and agent-driven [A2UI](adr/0044-a2ui-screen-content.md) surfaces. An
`Emotion` never renders as text: the pack's emote clip plays it, or the face stays as it was. The page holds no
provider or home credential and decides nothing about authorization.

### Screen server

[echo-screen-server](../crates/echo-screen-server/src/lib.rs) ([ADR 0016](adr/0016-screen-server.md)) serves the
page and carries checked state and actions inside the core, on `127.0.0.1:16900` on the Echo.
[screen_core](../crates/echo-screen-server/src/screen_core.rs) keeps one current sequenced state;
[screen_http](../crates/echo-screen-server/src/screen_http.rs) handles assets, SSE and action POSTs. Pairing-token
admission, bounded connections and queues and publication acknowledgments protect the boundary. Reconnection sends
the current snapshot. Acknowledgment commits a snapshot; it does not prove the Echo rendered it. The server
executes no tool; the bridge's action owner applies consent and presentation policy.

### OpenAI Realtime / Live call

The cloud conversation service hears streamed audio and produces speech and transcripts; a retained call can span
several wakes. Embedded Codex creates the call with an HTTPS SDP exchange and attaches its WSS sideband. The
bridge's [media peer](../crates/echo-media/src/media_peer.rs) sends and receives Opus over WebRTC SRTP after
ICE/DTLS, with an ordered `oai-events` SCTP channel. The pin chooses the Live model; the bridge does not configure
it. Codex forwards transcript notifications and handles native delegation. Local PCM conversion, playout pacing and
the `played` receipt are outside the cloud call. Live never sees the Port OS grant.

### Codex / Responses model service

The cloud model for delegated turns, distinct from the Live speech model. Codex sends Responses requests and
consumes streamed output. A dynamic-tool request goes to the bridge, and its correlated result continues the turn;
[codex_dispatch](../crates/echo-delegation/src/codex_dispatch.rs) validates matching thread, turn and tool IDs.
`codex.delegate_model` selects the model ([configuration](configuration.md#configuration-reference)).

**Prompts.** Two files in the agent home are the base prompts: `<home>/prompts/runner.md` is the thread's base
instructions and `<home>/prompts/voice.md` is the Live prompt. A call-start UTC date and time snapshot is added to
both. A new call and its thread reload both files; a retained call keeps its text, and when a run ends with a
prompt file holding valid text its call did not admit, the call ends so the next wake admits the new prompts. A
missing file uses the built-in default (`prompt.defaulted`); an invalid file fails startup, and an invalid edit on
reload is refused (`prompt.reload_refused`) and keeps the previous text. `prompt.applied` records an 8-hex SHA-256
prefix of each admitted text, never the text. Copy [examples/prompts](../examples/prompts) to start.

On a call that advertises the bridge's session tools, the bridge adds fixed guidance that an edit cannot remove:
the voice delegates waiting and ending ("hold on", "end the call") with the user's exact words before speaking,
and the runner answers with `extend_session` or `end_session`. An applied `end_session` ends the run at once: it
drops the awaited delegation, cuts an unspoken reply (an audible farewell plays out) and interrupts the running
turn. Only the automatic ends (no answer, idle) wait for a running turn, up to `voice.session_max_seconds`. When the
bridge serves the screen, the runner also gets `show_emotion`, which projects one of nine faces when the active pack
has an emote clip for it, and otherwise reports `no_art` ([faces](configuration.md#faces)).

### ChatGPT sign-in

[signin_codex.rs](../crates/echo-signin/src/signin_codex.rs) requests `account/login/start` with
`chatgptDeviceCode`, presents the returned URL and code on the screen and to `echo-setup`, and waits for the
matching `account/login/completed`. Normal startup reads the existing account and never starts interactive login
silently. Codex stores and refreshes its `auth.json` in the private Codex home. API-key mode supplies the
nominated key through the same account RPC. This grant is independent of Port OS.

### Port OS MCP and OAuth

[echo-mcp-auth](../crates/echo-mcp-auth/src/lib.rs) discovers authorization metadata, links with a device code,
retains a private rotating grant and signs DPoP proofs for grant operations.
[echo-mcp-client](../crates/echo-mcp-client/src/lib.rs) initializes MCP, lists tools and issues stateless POST-only
`tools/call` with Bearer access; MCP requests carry no DPoP proof. Discovery does not grant permission: catalog
mapping plus exact allowlist, durable effect reservation and budget checks precede execution. Unauthorized calls
latch relink rather than retry effects. The generic approval path currently special-cases
`test.requires_approval`; not every Port OS call asks for confirmation.

Port OS owns authorization enforcement, its device catalog and control effects. The bridge owns its grant, local
allowlist, consent policy and result correlation. Port OS is never written to Codex's `mcp_servers`, so neither
the cloud model nor Codex holds the grant; "connect Port OS" starts this owner's own link
([connections](#connections)).

### Port OS endpoint

Port OS also reaches the Echo as a device. Under the same link, the bridge registers a named endpoint with its own
OAuth client and a DPoP-bound refresh token, and keeps one authenticated WSS connection to the Port OS endpoint
gateway ([ADR 0032](adr/0032-portos-endpoint-websocket.md),
[bridge_endpoint](../crates/echo-bridge-endpoint/src/bridge_endpoint/mod.rs)).
The endpoint bearer is separate from the MCP grant and never enters MCP requests.

The Echo is a generic endpoint: its route's profile is `device` and its type `VOICE_ASSISTANT`. After pairing, the
bridge sends one `route-discovery-report` declaring its interfaces at version 1.0, and sends it again only when it
changes:

| Interface | Messages |
| --- | --- |
| `assistant-session` | `start-session` starts a session or delivers text into the live one; `end-session`; `session-ended` reports |
| `reminders-provider` | List, create, update and delete durable timers and schedules in the `echo` list |
| `facial-expression` | Faces the active screen pack draws (with a screen) |
| `generative-ui` | Show, update and read A2UI surfaces without a voice turn (with a screen) |
| `snapshot` | One JPEG while the camera shutter is open (`SHUTTERED` otherwise), and while unmuted on a model whose mute cuts the camera (`CAMERA_MUTED` otherwise) |
| `speaker` | `set-volume`, `adjust-volume`, `set-mute`: the satellite applies them and reports volume and mute back |
| `connectivity` | Declared, with no messages |

Each command is answered with its interface's response carrying the frame's correlation token; state goes out as
uncorrelated attribute reports. A remote start and a wake share one voice slot. The bespoke echo-show Port OS
plugin is retired; an Echo paired for it is migrated on start. Details are in
[configuration](configuration.md#port-os-endpoint) and the
[endpoint commands design](design/2026-12-05-endpoint-commands.md).

### Wake inbox and cron

The bridge's wake inbox admits Port OS text starts and timer, schedule, loop and watch wakes. The existing
Port OS authorization for the linked route governs remote starts. `assistant-session/start-session` accepts
`initialText` and optional `context` (a JSON object up to 8192 bytes). An admitted idle start returns `STARTED`.
A live call accepts text with `DELIVERED` on the same session id and presents it at a safe turn boundary,
clear of user speech and reply playback. `whenActive: REFUSE` or a live start without text returns `BUSY`.

The live inbox holds eight entries. A new tick can replace the same loop's pending tick, so a slow turn
doesn't build a backlog. Session end drops pending session-only wakes. `portos-cron` computes deadlines.
The `echo-svc-cron` file store commits durable timers and schedules to `<private>/cron/wakes.json` using a
synced temp file and atomic rename, with mode 0600. World and the `portos-timers` reducer coordinate
due-event delivery. A durable wake missed at restart fires once inside the configured grace window
(default 300 seconds). An older wake is recorded as `wake.missed`.

The session owns its loops and watches. An armed loop holds the call open until stopped or capped. A call
with only watches armed can close on idle and park the session. Its watches run locally and a watch wake
can open a new call in the same session. Parked detection sends no microphone audio or camera frames upstream.
Ending the session, including at the park cap, cancels its remaining loops and watches and keeps durable
entries armed. The [wake configuration and tools](configuration.md#wakes-and-scheduling) link to the opt-in
example and the endpoint inventory.

### Shared audio, camera and media

The speaker mixer owns Wyoming playback. It renders 20 ms frames of 24 kHz mono PCM and ducks clips under the
reply by 12 dB, with 50 ms attack and 300 ms release before gain recovers. Lip analysis reads the reply before
mixing. Clip input is WAV or MP3 through `symphonia`, limited to 10 MiB and ten minutes of decoded audio.
The mic tap fans out resampled 16 kHz, 20 ms frames to bounded, lossy subscribers and makes no disk recording.

The frame bus owns the repeating camera stream. The first subscriber starts it and the last releases it.
JPEG subscribers share the fastest requested cadence, capped at 5 fps. Armed motion detection samples the bus
at 2 fps. A shutter change or unknown observation ends subscriptions. While parked, local detection requires an
armed presence watch, a known-open shutter and `wakes.park_presence_camera`.

The core owns `<home>/media/photos/` and `<home>/media/images/`, with owner-only JPEG or PNG files, 24-hour
retention and a 64 MiB total cap that evicts the oldest files first. The screen server projects them read-only
through the paired `/media/photos/<name>` and `/media/images/<name>` routes. Its `/camera/latest.jpg` reads a
current, shutter-admitted frame less than two seconds old from the bus. Without valid pairing these routes
return HTTP 401. With pairing, missing media, out-of-root paths and unavailable camera frames return HTTP 404.
The [photo workflow](configuration.md#show-edit-or-upload-a-photo) describes how the delegate uses the files.
The paired `POST /_screen/camera-check/v1` runs the camera self-check behind `echo-setup doctor`: one still under
the snapshot's rules and two frames from the bus. It answers sizes, timings and the camera the app opened, never
pixels. On the Echo Show 5 the mute button also cuts the camera, so while muted every camera path refuses at once,
the check answers `muted`, and doctor warns ([devices](devices.md#what-the-code-does-for-each-model)).

### Connections

The services the delegated runner reaches besides the bridge's own tools: Gmail, Notion, Port OS and others,
connected by voice with a QR code on the home screen and the last step on a phone. The
[connections design](design/2026-12-02-mcp-connections.md) is the source; configuration is in
[configuration](configuration.md#connections).

[`bridge_connections`](../crates/echo-bridge-state/src/bridge_connections/mod.rs) owns them. Six runner dynamic tools
(`list_connections`, `connect_service`, `connect_status`, `cancel_connect`, `disconnect_service`,
`set_connection_approval`; [tools.rs](../crates/echo-bridge-state/src/bridge_connections/tools.rs)) reach a per-call
`Connections` owner ([owner.rs](../crates/echo-bridge-state/src/bridge_connections/owner.rs)) through the call's tool
session. The owner keeps the saved list in the home overlay's `[[connections]]`, renders it into Codex's
configuration (`config/batchWrite`, then `config/mcpServer/reload`), and holds at most one connect waiting for the
phone. Each tool routes by source:

| Source | Code | Connect | Tokens |
| --- | --- | --- | --- |
| `ChatGpt` | [chatgpt.rs](../crates/echo-bridge-state/src/bridge_connections/chatgpt.rs) | With ChatGPT sign-in only (`features.apps`). `app/list {forceRefetch}` finds the connector; the screen's QR is its `installUrl`; the phone links it in ChatGPT, signed in to the Echo's account; the owner checks `app/list` every 5 s until `isAccessible`, saves `apps.<id>` and refreshes the call with `app/installed {threadId, forceRefresh}`. Disconnect only sets `enabled = false` on the Echo | OpenAI |
| `Device` | [login.rs](../crates/echo-bridge-state/src/bridge_connections/login.rs), [callback_front.rs](../crates/echo-bridge-state/src/bridge_connections/callback_front.rs) | Writes `mcp_servers.<name>` with `mcp_oauth_callback_url = https://<wifi-ipv4>:8765/callback`, or the fixed name `portos-echo.local` for some services ([fixed_name](../crates/echo-bridge-state/src/bridge_connections/fixed_name/mod.rs)), opens the TLS front on 8765, calls `mcpServer/oauth/login` and shows the `authorizationUrl` as a QR. The phone returns to the front, which forwards `GET /callback` unchanged to Codex's listener on `127.0.0.1:8766`; `mcpServer/oauthLogin/completed` closes the front. Cancel and timeout send `error=access_denied` with the login's `state` to that listener | `<codex.home>/.credentials.json`, removed per server by [credentials.rs](../crates/echo-bridge-state/src/bridge_state/credentials.rs) on disconnect |
| `PortOs` | [login.rs](../crates/echo-bridge-state/src/bridge_connections/login.rs) | Starts the [Port OS grant owner](#port-os-mcp-and-oauth)'s device-code link, as Settings does; `link_code` shows a QR beside the code. Already linked: says so and does nothing | Port OS grant store |

A spoken name resolves to Port OS, then a saved device entry or a URL (device), then ChatGPT's directory with
ChatGPT sign-in, then the device catalog. Success is spoken through `thread/realtime/appendText` ("Notion is
connected."), and the automatic idle end waits while a connect is pending. At each call's start
[call_host/connections.rs](../crates/echo-bridge-codex/src/bridge_codex/call_host/connections.rs) renders the list before
`thread/start` and declares every catalog and saved device name's `mcp__<name>`, and the curated, saved and
installed connectors' `mcp__codex_apps__<runtimeName>`, as direct-only namespaces. A connect during the call needs
only a reload or a refresh; a ChatGPT connector outside the declared set gets its tools from the next call.

The bridge owns the list, the source choice, the screen state, the callback front and its self-signed pair
(`<private>/connect-tls/`), and token removal on disconnect. Codex owns OAuth, DCR, token refresh and the MCP
sessions; ChatGPT owns its connectors' links and tokens. Tool text and trace rows carry names and states, never an
install link, an authorization URL, its `state`, a code or a token. A connection's tool calls and `screen_render`
leave content-free `delegation.tool` rows whatever `trace.payloads` says
([delegation_payload.rs](../crates/echo-bridge-world/src/bridge_trace/delegation_payload.rs)), and `screen_render`
refuses an image URL that came back in a connection result this runner turn. The phone reaches the Echo only on
port 8765, and by name on UDP 5353, while a device sign-in waits; the bridge listens on neither otherwise.

### Optional Muse link

An alternative delegated-task backend, selected explicitly.
[bridge_muse](../crates/echo-bridge-state/src/bridge_muse/bridge_muse.rs) owns one in-process
[Muse link](../crates/echo-svc-muse/src/lib.rs) per runtime generation
([ADR 0048](adr/0048-muse-link-in-process.md)). `[muse] state_dir` turns it on; the link holds the imported
pairing, registers `echo.report.result` with the Muse agent, sends each task as a correlated chat and keeps a
durable task store with absolute deadlines. `ask_muse` is offered only while paired. Late or duplicate reports
cannot grant consent. It is not part of the default sequences below.

## Test-only lab and simulation

```mermaid
flowchart LR
    LAB[echo-lab scenario runner]
    SIM[sim driver and Python fixture owners]
    B[Prebuilt echo-bridge with embedded Codex]
    H[Pinned hassmic-host - file audio backend]
    F[Local V3 Live and Responses fakes]
    P[echo-spoof-mcp and OAuth fixture]
    LAB -->|scenario actions and measured reports| SIM
    SIM -->|spawn and control pipes| B
    B <-->|loopback HTTP, WebSocket and WebRTC| F
    B <-->|loopback MCP and OAuth HTTP| P
    B <-->|Wyoming TCP on Linux| H
    SIM -->|FIFO PCM and host wake/restart controls| H
```

These are T3 local substitutes, not cloud or acoustic proof. `echo-lab` is our Rust CLI; sim also uses Python
owners. It is being split into library crates linked into the one `echo-lab` binary
([ADR 0057](adr/0057-echo-lab-library-crates.md)); the OAuth fixture, the Port OS authorization fake, is the
[echo-lab-mcp](../crates/echo-lab-mcp/src/lib.rs) library crate, and the shared run layer (step vocabulary, run
options, report, child control and oracles) is [echo-lab-core](../crates/echo-lab-core/src/lib.rs). The sim's
building blocks (step parsing and the default sim driver, child processes, trace selectors, the M1 production world,
the shared Codex fixture and the Wyoming wire relay) are [echo-lab-sim-kit](../crates/echo-lab-sim-kit/src/lib.rs).
The device layer (the configured device journey, the Ring bench driver, `probe` and `calibrate`) is
[echo-lab-device](../crates/echo-lab-device/src/lib.rs), and the M2 Live connect and M3 full-duplex milestones are
[echo-lab-call](../crates/echo-lab-call/src/lib.rs).
`hassmic-host` is the pinned fork's C file-audio build, reached as a Linux child process. Scripts consume prebuilt
artifacts; no Echo, Ring or real account is part of these tests.

## Key concepts

These concepts connect the components above to the sequences below. Each code link names the implementation
boundary; a local test does not prove a physical or cloud outcome.

### Wyoming

Wyoming is the Home Assistant voice satellite protocol: newline-terminated JSON headers, optional separate JSON data
and length-delimited binary payloads such as microphone PCM.

The core sends `run-satellite` to register for wakes and `describe` to request `info`. hassmic sends
`run-pipeline` after a confirmed wake, then microphone `audio-chunk` events; there is no microphone
`audio-start`, and each chunk carries its format. Reply playback travels the other way as `audio-start`,
`audio-chunk`, `audio-stop`; hassmic returns `played`. Our fork adds controls: `hassmic-flush` under `-D` discards
queued and in-player reply PCM and acknowledges with one `played` while capture continues; `hassmic-end` ends
capture and aborts an active reply; display-only `hassmic-thinking` marks a delegated turn running in silence;
`hassmic-mute` reports effective mute; `hassmic-continue` remains a compatibility hint. The core sends end after the
normal reply's `played`, so one run carries one reply. Optional `run-satellite.data.hassmic_failsafe_seconds`
configures a connection-local safety watchdog (default 30 s); the bridge omits it.

On the Echo the core reaches the device role over `/data/misc/portos-echo-device/wyoming.sock`; the core's gid
3990 grants access. The configured address `127.0.0.1:16700` makes the core try that socket on every connect, with
a TCP fallback to the same loopback address only for a missing socket or a refused connection. Explicit TCP
addresses and Linux test hosts keep using TCP ([ADR 0034](adr/0034-vendored-device-satellite.md)). The bridge's
link sits behind [echo-link](../crates/echo-link/src/lib.rs) ([ADR 0025](adr/0025-echo-link.md)) so a generic
transport can replace Wyoming.

**Code:** [wire framing](../crates/echo-wyoming/src/wyoming_wire.rs),
[event routing](../crates/echo-wyoming/src/wyoming_route.rs),
[playback controls](../crates/echo-wyoming/src/wyoming_session.rs).

### Wake word

Pryon runs on the Echo with the firmware's "Computer" model; nothing else performs wake inference. After
registration, hassmic turns a confirmed wake into `run-pipeline` with `wake_word_name=computer-en-US`, followed by
capture including its lead-in. The core admits that run through mute, kill and budget gates and, with
`wake_earcon = true`, plays a short earcon through a speaker owner independent of reply audio
([earcon.rs](../crates/echo-bridge-voice-session/src/bridge_voice/earcon/earcon.rs)). Under `-D`, a speaking-time
wake does not itself start a second run. The idle speaker also plays a 1.88 s D-major fanfare after the account
check admits a completed ChatGPT sign-in or a fresh Port OS pairing exchange commits. Mute, a live conversation, and a
restored link keep the speaker quiet. Local detection keeps idle room audio on the device.

**Code:** hassmic's `src/hassmic/main.c` and `wake_pryon.c`, [routing](../crates/echo-wyoming/src/wyoming_route.rs),
[admission](../crates/echo-bridge-voice/src/bridge_voice/voice_admission.rs).

**Limits:** false wakes can admit unintended speech; missed wakes never reach the core. The recorded
[Computer-model trials](program/baselines.md#the-device) are not a household miss-rate guarantee, and host tests
inject wakes.

### AEC and duplex capture

Acoustic echo cancellation (AEC) removes speaker sound from captured room audio. hassmic reads the Amazon audio
front end's processed capture (`micAsr`, post-AEC and beamforming), preserving the firmware's reference path.
Duplex means capture and playback overlap: `-D` keeps microphone chunks flowing during a reply so user speech can
reach Live, and is **not** the echo canceller. Without effective AEC the assistant can hear its own reply as new
speech. Residual echo and real-room barge-in rejection are not quantified in this repository; file-audio
`hassmic-host` tests have no Amazon front end.

### Audio formats and resampling

PCM is a stream of sample values; Opus compresses them for transport. Resampling changes the sample rate while
preserving pitch and duration. "PCM24" here means 24 kHz, still signed 16-bit samples.

| Boundary | Format and conversion |
| --- | --- |
| hassmic microphone → capture adapter | 16 kHz signed 16-bit little-endian mono; chunks become 320-sample, 20 ms frames |
| echo-media → Live | Persistent Rubato resampling to 48 kHz; mono Opus encoding of 960 samples per 20 ms packet; RTP capability `opus/48000/2` |
| Live → echo-media | Opus decode at 48 kHz, then Rubato to 16 kHz mono frames |
| Reply adapter → hassmic | echo-audio resamples 16 kHz to 24 kHz signed 16-bit mono; 480 samples or 960 bytes per 20 ms chunk |

The reply pacer uses a monotonic audio clock and `audio.reply_lead_ms` to limit how far sent PCM leads playout.
Draining local queues or finishing a transcript does not prove the speaker finished: the core still awaits
`played`. A dry device first gets a cushion of audio at once, so arrival jitter does not underrun the player. The
cushion is 100 ms on a smooth call (300 ms for a call's first reply) and follows measured arrival lateness up to
320 ms. A reply that stalls mid-speech fades out before the device runs dry and fades in when it resumes; delay
above the target is given back by leaving silent frames out of pauses. Each reply's `reply.quality` trace record
carries arrival gaps, modelled device depth, underruns, discards, RTP loss, the target, restarts, fades and frames
left out.

The same hand-off feeds [lip sync](screen-packs.md#lip-sync): when a paired page asks for it, each frame handed to
the Echo is measured for mouth openness and vowel and sent to the screen, stamped with the time it will be heard
(`screen.mouth_delay_ms` after its place in the Echo's queue). Sending never waits; `reply.quality` `lips` reports
what was sent, dropped or late.

**Code:** [call_audio.rs](../crates/echo-bridge-codex/src/bridge_codex/call_audio.rs) with
[echo-audio](../crates/echo-audio/src/audio_pcm.rs); [media_audio.rs](../crates/echo-media/src/media_audio.rs) for
Rubato and Opus; [ClockPacer](../crates/echo-sub-pacer/src/reply_playout.rs) and the
[jitter estimate](../crates/echo-sub-pacer/src/reply_jitter.rs). Queues are bounded and count discarded frames; a
playout clock estimates sent audio time and is not a speaker sensor.

### Streaming connectivity

A conversation uses several simultaneous links with separate owners; an SDP response alone does not mean working
audio.

| Link | Transport and contents | If it drops |
| --- | --- | --- |
| device role ↔ core | Wyoming over the local Unix socket: wake/run controls, PCM, mute and playback receipts | Adapter invalidates the run and reconnects with backoff; the voice owner ends that run, keeps or redials the connection and serves the next wake. The supervisor restarts a role that exits |
| core ↔ embedded Codex | In-process typed JSON-RPC: account, thread, call and tool messages | Pending RPC or call fails; the owner cleans up media, retires the generation and starts a fresh one after a backoff; no automatic replay |
| core ↔ OpenAI media | WebRTC: Opus RTP protected by SRTP, plus ordered SCTP `oai-events` | Transport or data-channel loss fails the media peer and that call; the next wake makes a new call |
| Codex ↔ Live | HTTPS SDP call creation and WSS sideband: transcripts, native delegation and call control | The core ends the call on projected error or closure and recovers with a fresh generation, without replaying the turn |
| Codex ↔ model service | HTTPS Responses streaming: delegated reasoning, tool requests and results | The delegated turn cannot complete; response and task deadlines bound waiting |
| Codex ↔ ChatGPT issuer | HTTPS device-code authorization and refresh | Sign-in or admission fails or requires relink; no silent interactive login |
| core ↔ Port OS issuer | HTTPS OAuth: discovery, device authorization, token and refresh | Grant operation fails or latches relink; no unauthorized effect is retried |
| core ↔ Port OS MCP | HTTPS POST JSON-RPC: initialize, `tools/list`, `tools/call`, Bearer grant | Tool error returns to the model; authorization failure requires linking |
| core ↔ Port OS gateway | WSS endpoint commands; HTTPS route and state reports | The endpoint reconnects; voice is unaffected |
| core ↔ screen app | Loopback HTTP assets, SSE `ScreenFrame`, POST `UiAction` | Page shows lost connection and reconnects; a lost action does not imply approval or stop audio |

**Code:** [voice_host.rs](../crates/echo-bridge-voice/src/bridge_voice/voice_host.rs) owns device and generation
lifetime, [call_media.rs](../crates/echo-bridge-codex/src/bridge_codex/call_media.rs) joins control and media readiness,
and the [screen server](../crates/echo-screen-server/src/lib.rs) owns presentation transport.

### WebRTC

WebRTC negotiates a live peer connection. SDP describes the offered media and answer; ICE selects a working network
path, DTLS establishes keys, SRTP protects audio and SCTP carries the data channel. echo-media creates the Opus
track and ordered `oai-events` channel, gathers an SDP offer and hands it to `thread/realtime/start`. It applies the
returned answer and waits for both transport and channel readiness. Native delegation and transcripts use Codex's
sideband; the data channel is not a second delegation dispatcher. Codex's ChatGPT call route requires a WebRTC
peer; its all-JSON WebSocket audio path is refused.

**Code:** [media_peer.rs](../crates/echo-media/src/media_peer.rs) configures webrtc-rs,
[media_signal.rs](../crates/echo-media/src/media_signal.rs) admits addresses and SDP and observes readiness;
[ADR 0027](adr/0027-echo-media.md) records the adaptation from Codex's voice-host. Production advertises usable
non-loopback interfaces; loopback is opt-in for local tests. A successful local pair proves neither NAT traversal
nor provider access.

### Calls, runs, turns and multi-turn

| Term | Meaning in this implementation |
| --- | --- |
| Call | Retained Live session with one Codex thread and control owner and one WebRTC media peer |
| Run | One device wake's microphone and reply-playback lifecycle, ending after capture EOF and acknowledged playback |
| Turn | A delegated Codex unit of work identified by `turn/started` and `turn/completed`; can make several tool calls |
| Utterance | A speech segment tracked through transcript deltas; assistant segments can be filler or the answer |

The first admitted wake creates the call. A successful reply returns the page to `Ready` and starts
`session_idle_seconds`. A wake before expiry starts fresh run bookkeeping on the same call, thread and peer, without
new SDP. Idle audio is discarded. At expiry the core stops realtime control and closes media; a later wake creates a
new call. Each ordinary new question still needs "Computer". Expiry wins over a wake at equality, and muted wakes do
not renew it.

**Code:** [voice_session.rs](../crates/echo-bridge-voice-session/src/bridge_voice/voice_session.rs) (retained calls
and idle close), [bridge_voice.rs](../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs) (a run) and
[voice_source.rs](../crates/echo-bridge-voice-session/src/bridge_voice/voice_source.rs) (filler and answer utterances).

### Barge-in

Barge-in means a person can interrupt a spoken reply, stop obsolete playback promptly and continue with new speech.

The Live session alone judges a barge-in (owner, 2026-11-19): the bridge runs no speech detector of its own and
never gates or alters the microphone audio it forwards. The session transcribes whatever the microphone hears during
a reply and decides itself whether to stop; the pinned V3 session has no request that cancels a response. A sign of
user speech from the session, in practice the first fragment of the user's transcript, arms a barge-in for 2 s.
While it is pending the core holds the reply: it writes nothing more to the device, which plays out the lead it
already has (`audio.reply_lead_ms`, 200 ms by default), and the model's audio waits in the reply queue. The barge-in
fires once the model has sent no audible audio for 500 ms, or at once when the model ends its turn. Firing retires
the reply, drops the held audio and flushes the device with `hassmic-flush`. The cut reply settles
(`reply.played` with `outcome` `cut`), call audio is discarded until the model's next utterance, and the run listens
for that answer. A model still talking after 2 s was not interrupted: the held audio plays, late but whole. The
times are constants in portos-rs's
[session barge reducer](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-session/src/reducer/barge.rs).

The transcript of the turn a reply answers arms nothing: each reply owns the first user turn transcribed since the
reply before it, and only a later turn is the user talking over it. A reply nobody asked for, such as a delegated
answer, takes the first user turn spoken over it as its question. While a delegated turn runs, user speech and a
wake neither cancel it nor cut the speaker; barge-in applies again once the turn completes. `reply.quality` `cuts`
reports `silent_ms`, `cut_ms` and the session's transcript per cut, which shows whether it heard the user or the
Echo's own speaker. The bridge measures the microphone under each reply
([reply_ear.rs](../crates/echo-sub-pacer/src/reply_ear.rs)) but the measurement decides nothing. The pinned
session's turn detection and noise reduction cannot be set by a client.

**Code:** [call_events.rs](../crates/echo-bridge-codex/src/bridge_codex/call_events.rs) projects notifications,
[the voice loop](../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs) owns cancellation and the
[Wyoming session](../crates/echo-wyoming/src/wyoming_session.rs) implements the acknowledged cut.

### Delegation

Live is the realtime speech model; a delegated Codex model performs longer reasoning and tool work. Live sends
native `delegation.created` on the sideband. Codex runs a turn with the bridge's `dynamicTools`, requests effects
from the core and returns text via native `delegation.context.append`. The core sees `turn/started`, tool RPCs and
`turn/completed`. Live can speak filler while work runs; the core holds the reply open across that filler. Budget
and deadline enforcement use `turn/interrupt` for the matching turn. While the turn runs in silence the screen
shows `Thinking` and hassmic gets `hassmic-thinking`; speaking wins while audio plays. A response timeout can
abandon a late answer and finish the filler. Codex can route model work before admission observes `turn/started`;
daily caps cannot undo that work.

**Code:** [call_tools.rs](../crates/echo-bridge-codex/src/bridge_codex/call_tools.rs) (dispatch and interrupts),
[codex_dispatch.rs](../crates/echo-delegation/src/codex_dispatch.rs) (correlation) and
[voice_source.rs](../crates/echo-bridge-voice-session/src/bridge_voice/voice_source.rs) (filler versus answer).

#### Delegation trace

Delegation diagnostics use the private bridge trace. The native observer
([native_delegation.rs](../crates/echo-bridge-world/src/bridge_trace/native_delegation.rs)) records each observed
handoff as `delegation.created`, each observed tool completion as `delegation.tool` (search, dynamic tools, MCP,
commands, functions, `apply_patch`, `view_image` and subagent operations, each with a `kind`), and one
`delegation.resolved` per delegation with outcome `completed`, `failed`, `timed_out` or `cancelled`. Turn completion,
failure or interruption closes matching delegations once; duplicate handoffs and terminal notifications add
nothing. The Muse link writes the same rows for its tasks; it cannot observe the remote agent's tool calls.

Codex exposes no native send receipt, so `handback` stays `unobserved` even after a completed turn; `submitted` or
`failed` describe only the local append, never remote acknowledgement. With `[trace] payloads` true (the default),
rows carry the observed task, request, response and answer objects. Credentials, authorization values and account
and installation identifiers are redacted recursively, and each object is capped at 65536 compact JSON bytes
(`{"truncated":true,"original_bytes":N}` beyond that). Connection tools and `screen_render` stay content-free
regardless. A row's lifetime guarantee covers managed exits and successful trace writes, not abrupt termination.

### MCP invocation

Model Context Protocol (MCP) exposes named tools and structured results. A dynamic tool is the Codex thread's
model-facing definition of one admitted tool; it grants no permission by itself.

Before the first call's `thread/start`, the core initializes MCP with the configured Port OS server, discovers
`tools/list`, caches the specifications and maps allowed entries into `dynamicTools` beside its own session tools.
A model call becomes `item/tool/call` with thread, turn and call correlation. The core checks identity, deadline,
daily and tool caps and the exact allowlist, reserves the durable effect key, and requests approval where policy
requires it. It then sends HTTPS `tools/call` with the Port OS Bearer token. The correlated result returns as
`contentItems` and `success`, continues the Codex turn, then reaches Live as context for speech. Denial produces an
unsuccessful result with no effect, and a reserved key is not replayed after denial. Tool errors return to the
model; a spoken fallback depends on the model.

**Code:** [voice_tools.rs](../crates/echo-bridge-voice-session/src/bridge_voice/controls/voice_tools.rs) (cached
discovery and session tools),
[tool_policy.rs](../crates/echo-bridge-voice-session/src/bridge_voice/controls/tool_policy.rs) (effects and
approval), [call_tools.rs](../crates/echo-bridge-codex/src/bridge_codex/call_tools.rs) (dispatch) and
[echo-mcp-client](../crates/echo-mcp-client/src/lib.rs) (HTTP MCP).

### Authentication

Two independent grants establish OpenAI access and Port OS home access; signing in to one does not link the other.
Explicit ChatGPT device-code sign-in uses `account/login/start` with `chatgptDeviceCode`, then waits for
`account/login/completed`; Codex stores its account in the private `CODEX_HOME`, and an exclusive home lease
prevents simultaneous ownership. Port OS device authorization creates a separately stored grant with a DPoP key and
rotating refresh token. Normal startup reads existing state. **Sign in to ChatGPT** on the paired screen requests
sign-in and shows the active device-code challenge with a QR of its URL; matching completion is followed by an
account read and voice admission in the same process, and the ready signal clears the relink latch.

**Code:** [signin_codex.rs](../crates/echo-signin/src/signin_codex.rs),
[the Codex supervisor](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-codex/src/supervisor/mod.rs)
and [echo-mcp-auth](../crates/echo-mcp-auth/src/lib.rs).

#### Operator sign-in recovery

On installations with the Port OS operator listener configured, use its existing IPv4 loopback address and screen
pairing bearer. The listener rejects requests carrying an `Origin` header. To start a ChatGPT sign-in while
`relink_required` is set, run the following with the configured port and `[screen] pairing_token_file` path:

```sh
printf 'Authorization: Bearer %s\n' "$(cat "$pairing_file")" |
  curl --silent --show-error --header @- --header 'Content-Type: application/json' \
    --data '{"operation":"openai_signin_start"}' "http://127.0.0.1:$operator_port/operator/mcp"
```

A start returns HTTP 202 with `{"outcome":"accepted"}`. Repeat the request with `openai_signin_status` for HTTP 200
and the current state. While `pending`, the response includes the same `verification_uri`, `user_code` and
`expires_at_unix` as the paired screen. Share the URL and code privately with the owner before expiry. OpenAI
responses use `Cache-Control: no-store`. The other status values are `relink_required`, `starting`, `checking`,
`ready` and `unavailable`. A start outside ChatGPT recovery or while its account slot is occupied returns HTTP 409.

The paired screen can cancel or renew the current attempt while muted. Completion, cancellation and expiry remove
the challenge from both surfaces. Health retains the recovery flag until voice admission. Trace events
`auth.signin_started`, `auth.signin_completed`, `auth.signin_expired` and `auth.signin_failed` carry fixed
categories where applicable. Challenge values are limited to the authorized presentation surfaces.

A Settings sign-out (OpenAI Remove, confirmed as "Sign this Echo out of ChatGPT?") records
`auth.signout_requested` when the request is accepted, then `auth.signed_out` or `auth.signout_failed` once Codex
`account/logout` has run. Each carries a fixed `reason`: the trigger `settings`, or for a failure `deadline`,
`authorization`, `cancelled` or `unavailable`. The logout revokes the tokens and deletes `auth.json`, and the
bridge then drops the last-good copy, so only a new sign-in restores voice.

#### Last-known-good boot state

The owner asked on 2026-11-23 that the bridge keep copies of its state and credentials and boot from them
([decisions](program/decisions.md)). [bridge_state](../crates/echo-bridge-state/src/bridge_state/mod.rs) owns it. This
covers configuration and credentials; a bad release is covered separately by the boot role's
[slots](#boot-and-install-layout).

- **Start-up.** Before it parses `--config`, the core takes the run lock `private/bridge.run.lock` for the life of
  the process. A `bridge.toml` that fails to load is replaced by `private/last-good/current/bridge.toml` when that
  copy validates; a settings overlay that fails `check_overlay` is replaced by its copy the same way. The broken
  file stays beside it as `<name>.rejected-<stamp>`, stderr and the paired screen show
  `<file>: started from the last-known-good copy`, and the trace records `state.restored{item}`. A copy that does
  not validate changes nothing and records `state.restore_failed{item,reason}`. Codex's environment is prepared
  before the repair, so its one re-exec cannot drop the repair's warning.
- **Saving.** After each `bridge.ready`, the core compares the live boot state with `last-good/current` by SHA-256
  and writes a new set only when an item changed. It also copies `auth.json` again after an admitted account read,
  since Codex rewrites it on a token refresh. The config and overlay must validate, and the ChatGPT file must match
  ChatGPT mode. A set is written to a temporary directory and renamed into place; the replaced set becomes a dated
  generation, and two generations are kept. The Port OS grant owner writes only its own item after a durable
  pairing or refresh commit. The trace records `state.saved{trigger,items}` or `state.save_failed`.
- **Admission.** When the account read fails with authorization in ChatGPT mode and the last-good `auth.json`
  differs from the live file, the core writes the copy, restarts the Codex generation and reads the account once
  more. An admitted retry records `state.restored{item}`. On failure the live file gets its own bytes back, the
  trace records `state.restore_failed{item,reason}` and the relink flow follows. A missing ChatGPT `auth.json` is a
  sign-out and is not restored; an API-key file is never restored as ChatGPT auth, and an Unlink or sign-out
  removes the item from every last-good set.

At Port OS startup, a missing or damaged live grant can use a known-current copy for the same configuration. The
offline restore command can stage that copy, and startup checks its exact bytes against the private guard. The
core persists the attempt before sending a single issuer refresh. When the issuer accepts it, the grant owner
commits the rotated credential and the core records `state.restored{item}`. Only the issuer's refusal
(`invalid_grant`) discards the candidate and removes it from every set. Any other failure records
`state.restore_deferred{item,reason}`, and the next start asks again. A refresh that met no refusal and left
its write-ahead record makes the next start confirm the copy committed at that generation. Otherwise the
operator must link again. Off-device backup and the Codex
SQLite databases are outside these state sets.

### Clock

The bridge does not rely on Android's network time. The boot supervisor, as root with gid 3990, runs
`echo-bridge clock sync` after network admission and every 6 h while connected; only a successful adjustment
writes the RTC. Each sync has 40 s, enough for a cold exec on an Echo Show 5 at boot load; a failed or timed-out
one is retried after 30 s, then 1, 2, 4, 8 and 16 minutes, then every 30 minutes, and only a success waits 6 h.
The core also measures its offset by SNTP against `[clock] servers` at startup and every `clock.interval_seconds`.
One answer per synchronized server counts; the answers within 1 s of their median must be
a majority and at least two. While the system clock is more than 2 s off, the call-start time both models are told
and the UTC day of the daily cap use the measured time. Each measurement is traced as `clock.offset` without names
or addresses. `clock check` only measures. Code:
[measurement](../crates/echo-bridge-voice/src/bridge_time/bridge_time.rs),
[measured time](../crates/echo-bridge-core/src/bridge_time.rs).

### Screen and mouth state

The core publishes `UiState` through SSE `ScreenFrame`s; the page renders `Ready`, `Listening`, `Connected`,
`Thinking`, `Speaking`, errors, mute, link, approval, sign-in and connect presentations. Touch sends HTTP
`UiAction`s. Mute can mask other presentations; emotion expiry restores activity. `Speaking` follows forwarded
reply PCM: a quiet stretch shorter than 300 ms inside a reply stays `Speaking`, and the end of a reply leaves it at
once. Mouth movement comes from the lip-sync frames described under
[audio formats](#audio-formats-and-resampling). A screen disconnect does not prove audio stopped.

**Code:** [voice_view.rs](../crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs),
[screen contract](../crates/echo-screen-contract/src/lib.rs), [server](../crates/echo-screen-server/src/lib.rs) and
[page.ts](../web/screen/src/page.ts).

### Mute and kill switch

Mute suppresses microphone forwarding; the bridge kill switch cancels conversation execution and is distinct from
the Echo's hardware privacy latch. `hassmic-mute` reports effective device mute. The adapter terminates capture at
the mute boundary and counts discarded chunks; the voice owner also gates forwarding and presents `Muted`. Kill
blocks new admission and cancels active work, settling playback and stopping realtime and media during cleanup.
Neither revokes already completed remote effects.

**Code:** [Wyoming routing](../crates/echo-wyoming/src/wyoming_route.rs),
[voice admission](../crates/echo-bridge-voice/src/bridge_voice/voice_admission.rs) and
[controls](../crates/echo-bridge-voice/src/bridge_voice/controls/voice_config.rs).

### Latency budget

Latency includes wake admission, cold call setup, first answer audio, delegated work and final speaker drain; each
interval has its own start and end events, and a timeout bounds waiting rather than measuring it. Retained calls
avoid repeat SDP and ICE setup, bounded queues and reply lead limit buffering, and direct prompt answers avoid
delegation. Measured values are in [baselines](program/baselines.md); this page states none.

### Security and trust boundaries

- **Process identities.** The boot roles run as root; the device role as uid 1000 in the `hassmic` domain; the core
  as nobody with `private/` (0700) and the home (0710); Codex's shell and file tools as the shell uid in
  `home/workspace`, unable to read `private/` or reach adbd.
- **Credentials.** The core alone holds the Port OS grant and executes MCP with it, enforcing allowlist, caps and
  effect correlation. The endpoint bearer is separate from the MCP grant. Codex holds the ChatGPT account in the
  private Codex home. The screen receives states and prompts, never provider credentials.
- **Cloud.** OpenAI receives admitted audio, conversation context and tool results; local execution does not make
  those contents local-only.
- **Local transports.** Wyoming has no encryption or authentication and is confined to a local socket. The screen
  server is loopback HTTP with pairing-token admission. Port OS MCP uses Bearer access without resource-server DPoP
  proofs. The firewall admits inbound Wi-Fi connections only on port 8765, where the connection callback front
  listens while a device sign-in waits. It also admits multicast DNS on UDP 5353 while a sign-in that uses the name
  `portos-echo.local` waits. For that time Android's own `mdnsd`, which is in the same group, hears those packets too.
- **Copies.** Last-known-good copies and operator snapshots hold the same credentials as the live files, inside
  `private/` with the same owner and modes. The bridge never prints, traces or sends them.

**Code:** [tool policy](../crates/echo-bridge-voice-session/src/bridge_voice/controls/tool_policy.rs),
[exec role](../crates/echo-bridge-install/src/exec_role/mod.rs), [boot launcher](../crates/echo-bridge-install/src/boot/launcher.rs)
and the [plan's trust boundary](program/plan.md#2-architecture).

## Crate map

Every directory in `crates/`, one row each. All are libraries linked into `echo-bridge` unless the row says
otherwise; `xtask` is outside `crates/`.

| Crate | Role and source | ADR | Runs in |
| --- | --- | --- | --- |
| echo-agent-api | [Task, backend and tool traits](../crates/echo-agent-api/src/lib.rs) | [0007](adr/0007-echo-agent-api.md) | core |
| echo-audio | [PCM conversion, Opus, queues](../crates/echo-audio/src/lib.rs) | [0008](adr/0008-echo-audio.md) | core |
| echo-boot | [Slot selection, stop handshake, restart timing, firewall and Alexa policy](../crates/echo-boot/src/lib.rs) | [0039](adr/0039-a2-boot-supervision.md) | boot roles |
| echo-bridge | [The executable: roles, orchestration, install](../crates/echo-bridge/src/lib.rs) | [0024](adr/0024-echo-bridge.md) | Echo (binary) |
| echo-bridge-codex | [The call engine: signaling, the media call, realtime and text calls and the tool session](../crates/echo-bridge-codex/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-core | [The bridge's error type, clock, health listener, private files, kill marker, Wi-Fi setup and media](../crates/echo-bridge-core/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core, device role |
| echo-bridge-endpoint | [The Port OS endpoint and its settings service, A2UI and the camera view](../crates/echo-bridge-endpoint/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-host | [The settings host, the operator commands and Codex host configuration, the command-line input, runner skills and prompts](../crates/echo-bridge-host/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core, operator commands |
| echo-bridge-state | [The last-good boot state, connections, the Port OS grant and the Muse link](../crates/echo-bridge-state/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-install | [The boot, install and exec roles and the embedded screen APK](../crates/echo-bridge-install/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | boot, install and exec roles |
| echo-bridge-voice | [The voice owner: admission, configuration, entry, host, runtime, kill, recovery and the SNTP clock](../crates/echo-bridge-voice/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-voice-session | [The voice session: the run loop, controller and capture source, listening, the earcon, session tools and policy, the voice view, the screen handle and the health endpoint](../crates/echo-bridge-voice-session/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-wake | [Session admission and parking, wakes and timers, the camera and frame bus, the speaker, prompt tools and Codex Cloud tools](../crates/echo-bridge-wake/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-bridge-world | [The session World, the trace, the screen model and the face catalog](../crates/echo-bridge-world/src/lib.rs) | [0056](adr/0056-echo-bridge-library-crates.md) | core |
| echo-camera | [Camera shutter observation](../crates/echo-camera/src/lib.rs) | [0033](adr/0033-native-camera-shutter.md) | core |
| echo-codex | [Codex app-server JSON-RPC client and generation supervisor](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-codex/src/lib.rs), from portos-rs; [re-exports and Echo's exec environment id](../crates/echo-codex/src/lib.rs) | [0026](adr/0026-codex-client.md) | core |
| echo-codex-embed | [In-process Codex app server, exec-server and declarations](../crates/echo-codex-embed/src/lib.rs) | [0043](adr/0043-embedded-codex.md) | core, exec role |
| echo-config | [Synchronous validated TOML](../crates/echo-config/src/lib.rs) | [0005](adr/0005-echo-config.md) | core, offline checks |
| echo-contracts | [IDs, secret wrapper, wire and endpoint vocabulary](../crates/echo-contracts/src/lib.rs) | [0006](adr/0006-echo-contracts.md) | shared |
| echo-core-api | [World, clock, RNG and subsystem boundaries](../crates/echo-core-api/src/lib.rs) | [0036](adr/0036-a1-world.md) | shared |
| echo-delegation | [Codex dynamic-tool dispatcher](../crates/echo-delegation/src/lib.rs) | [0017](adr/0017-echo-delegation.md) | core |
| echo-device | [Wyoming satellite process and device role](../crates/echo-device/src/lib.rs) | [0034](adr/0034-vendored-device-satellite.md) | device role |
| echo-device-sys | [Vendored hassmic C build and protocol callbacks](../crates/echo-device-sys/src/lib.rs) | [0034](adr/0034-vendored-device-satellite.md) | device role |
| echo-lab | [Scenario, probe and calibration CLI and fakes](../crates/echo-lab/src/main.rs) | [0003](adr/0003-echo-lab-schema-validation.md), [0057](adr/0057-echo-lab-library-crates.md) | workstation and CI (binary) |
| echo-lab-core | [Lab run layer: steps, driver trait, options, report, child control, oracles, scenario schema](../crates/echo-lab-core/src/lib.rs) | [0003](adr/0003-echo-lab-schema-validation.md), [0057](adr/0057-echo-lab-library-crates.md) | workstation and CI (linked into echo-lab) |
| echo-lab-call | [Lab call milestones: M2 Live connect credential cases, M3 full-duplex journey, controlled Live peer and wire ledger](../crates/echo-lab-call/src/lib.rs) | [0057](adr/0057-echo-lab-library-crates.md) | workstation and CI (linked into echo-lab) |
| echo-lab-device | [Lab device layer: configured device journey, wake clip playback, on-device bridge, Ring bench driver, probe, calibration](../crates/echo-lab-device/src/lib.rs) | [0057](adr/0057-echo-lab-library-crates.md) | workstation and operator bench (linked into echo-lab) |
| echo-lab-sim-kit | [Lab sim building blocks: step parsing, default sim driver, processes, selectors, M1 world, Codex fixture, wire relay](../crates/echo-lab-sim-kit/src/lib.rs) | [0057](adr/0057-echo-lab-library-crates.md) | workstation and CI (linked into echo-lab) |
| echo-lab-mcp | [Strict Port OS authorization fake for M5 and the bridge's grant tests](../crates/echo-lab-mcp/src/lib.rs) | [0057](adr/0057-echo-lab-library-crates.md) | tests and CI |
| echo-link | [Protocol-neutral capture and playback traits](../crates/echo-link/src/lib.rs) | [0025](adr/0025-echo-link.md) | core |
| echo-live | [Encoded-Opus peer and provisional call API](../crates/echo-live/src/lib.rs) | [0011](adr/0011-live-call.md) | lab simulator and test fakes only |
| echo-mcp-auth | [Port OS device grant and rotating store](../crates/echo-mcp-auth/src/lib.rs) | [0010](adr/0010-mcp-auth.md) | core |
| echo-mcp-client | [Stateless MCP tool host](../crates/echo-mcp-client/src/lib.rs) | [0014](adr/0014-mcp-http.md) | core |
| echo-media | [Frame-based WebRTC and Opus peer](../crates/echo-media/src/lib.rs) | [0027](adr/0027-echo-media.md) | core |
| echo-ruby | [Caption readings from built-in dictionaries](../crates/echo-ruby/src/lib.rs) | [0045](adr/0045-echo-ruby-readings.md) | core |
| echo-screen-contract | [UiState, ScreenFrame and UiAction](../crates/echo-screen-contract/src/lib.rs) | [0004](adr/0004-screen-contract.md) | core; schema used by the page |
| echo-screen-server | [Loopback HTTP, SSE and actions](../crates/echo-screen-server/src/lib.rs) | [0016](adr/0016-screen-server.md) | core |
| echo-setup | [Native host installer](../crates/echo-setup/src/lib.rs) | [0030](adr/0030-echo-setup.md) | PC, Windows or Linux (binary) |
| echo-signin | [Account commands, Codex account adapter, API-key rule](../crates/echo-signin/src/lib.rs) | [0018](adr/0018-signin.md) | core |
| echo-spoof-mcp | [Deterministic MCP library and executable](../crates/echo-spoof-mcp/src/lib.rs) | [0014](adr/0014-mcp-http.md) | tests and CI (binary) |
| echo-sub-call | [Call phase, receive generation and uplink backlog](../crates/echo-sub-call/src/lib.rs) | [0037](adr/0037-a2-live-call.md) | core World |
| echo-sub-delegation | [The admitted delegated turn and its pending request](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-session/src/delegation.rs), from portos-rs; [World adapter](../crates/echo-sub-delegation/src/lib.rs) | [0047](adr/0047-b1-world-delegation.md) | core World |
| echo-sub-device | [Device reducer and World invariants](../crates/echo-sub-device/src/lib.rs) | [0036](adr/0036-a1-world.md) | core World |
| echo-sub-pacer | [Reply ring, paced playout and mouth timing](../crates/echo-sub-pacer/src/lib.rs) | [0036](adr/0036-a1-world.md) | core World |
| echo-sub-portos | [Port OS grant owners' access fence](../crates/echo-sub-portos/src/lib.rs) | [0050](adr/0050-b2-world-portos-timers.md) | core World |
| echo-sub-session | [Run lifetime, turn and cut policy, deadlines, session-tool grants](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-session/src/reducer.rs), from portos-rs; [World adapter](../crates/echo-sub-session/src/lib.rs) | [0036](adr/0036-a1-world.md) | core World |
| echo-sub-timers | [The core tick's own record](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-timers/src/lib.rs), from portos-rs; [World adapter](../crates/echo-sub-timers/src/lib.rs) | [0050](adr/0050-b2-world-portos-timers.md) | core World |
| echo-sub-tools | [Daily delegated-turn budget and in-flight tool effects](../crates/echo-sub-tools/src/lib.rs) | [0047](adr/0047-b1-world-delegation.md) | core World |
| echo-sub-trace | [Bounded trace queue and deadline](../crates/echo-sub-trace/src/lib.rs) | [0036](adr/0036-a1-world.md) | core World |
| echo-svc-muse | [Direct Muse gadget protocol](../crates/echo-svc-muse/src/lib.rs) | [0048](adr/0048-muse-link-in-process.md) | core, optional |
| echo-svc-trace | [Trace JSONL writer and file lifecycle](../crates/echo-svc-trace/src/lib.rs) | [0036](adr/0036-a1-world.md) | core |
| echo-wyoming | [Bounded duplex Wyoming client and link adapter](../crates/echo-wyoming/src/lib.rs) | [0012](adr/0012-echo-wyoming.md) | core |

## Conversation sequences

Arrows labelled RPC, state or trace use code spellings; other arrows describe operations. Every participant but
the cloud ones runs on the Echo. Screen states are Rust names (`Listening`, `Speaking`); their JSON tags are
lowercase.

### (a) Boot and readiness

```mermaid
sequenceDiagram
    participant I as Android init
    participant F as boot firewall
    participant R as boot run supervisor
    participant H as device role - hassmic
    participant B as core - echo-bridge
    participant X as embedded Codex
    participant S as screen app and server
    I->>F: on boot, start portos_echo_fw
    F->>F: apply the filter, then check it every 5 s
    I->>R: on sys.boot_completed, start portos_echo
    R->>R: reconcile journal, choose current or previous slot
    R->>R: Alexa takeover, install embedded screen APK if changed
    R->>S: launch org.portos.echoscreen as HOME
    R->>H: start device -P wyoming -D -E on the local socket
    R->>R: wait for Wi-Fi and resolvers, at most 10 s, then clock sync
    R->>B: start core as nobody in its own session, stdin held open
    B->>B: run lock, last-known-good repair, load and validate config
    B->>S: bind screen and health, screen.listening
    B->>X: start generation, initialize experimentalApi=true
    B->>X: account/read
    alt account unavailable
        B->>S: Error relink=true, auth.relink_required
        B-->>R: bridge.awaiting_signin line on stdout (with a settings home)
        Note over B,X: echo-setup or the screen starts account/login/start
    else account admitted
        B->>H: connect socket, run-satellite, describe
        H-->>B: info
        B->>B: open Port OS grant owner, endpoint and operator listener if configured
        B->>S: Ready
        B-->>R: bridge.ready line on stdout
        Note over B,X: tools/list is deferred until first call admission
    end
    R->>R: 60 s uptime clears failed tries
    opt exec role configured
        R->>R: start exec role as the shell uid
    end
```

The screen binds before account admission, so an auth failure keeps the relink presentation available without
connecting Wyoming. A failed account read retries once with the last-good `auth.json`
([last-known-good boot state](#last-known-good-boot-state)). A core that never reaches `bridge.ready` and 60 s of
uptime spends a try; the third failed try makes the supervisor run the previous slot, or retry `current` when
there is none. A core that waits for
ChatGPT sign-in prints `bridge.awaiting_signin` instead, which counts as healthy for supervision only: it takes
no last-good copy, and `bridge.ready` still follows the sign-in.

### (b) Wake word and activation

```mermaid
sequenceDiagram
    actor U as User
    participant H as hassmic and Pryon - device role
    participant B as Wyoming adapter and voice owner - core
    participant S as Screen
    U->>H: Computer plus question
    H->>H: local Pryon detection
    H->>B: run-pipeline wake_word_name=computer-en-US
    H->>B: audio-chunk rate=16000 width=2 channels=1
    B->>B: bounded run queue, mute/kill/daily admission
    alt admitted
        B->>B: wyoming.run_started, run.started
        B->>H: wake earcon if configured
        B->>S: Listening
    else killed or refused
        B->>H: error for refused run when applicable
        B->>S: error or mute presentation
    end
```

Capture includes hassmic's lead-in; no microphone `audio-start` is inserted. `hassmic-mute` updates the core's
privacy gate. Local wake needs no cloud round trip.

### (c) Call setup

```mermaid
sequenceDiagram
    participant B as Voice and bridge_codex - core
    participant M as echo-media - core
    participant X as embedded Codex
    participant L as Live - cloud
    participant S as Screen
    B->>M: Peer.create, local track and oai-events channel
    B->>B: first-call tools catalog, UTC call-start context
    B->>M: offer - local SDP and ICE gathering
    M-->>B: SDP offer
    B->>X: thread/start ephemeral=true and dynamicTools
    X-->>B: thread id
    B->>X: thread/realtime/start transport=webrtc version=v3
    X->>L: HTTPS create call with SDP - cloud round trip
    L-->>X: SDP answer
    X->>L: attach WSS sideband - cloud connection
    X-->>B: thread/realtime/sdp
    B->>M: apply answer
    M->>L: ICE / DTLS / SRTP and SCTP negotiation
    M-->>B: PeerState.Connected after transport AND channel readiness
    B->>S: Connected
    B->>M: captured PCM frames
    M->>L: Opus microphone RTP
```

Call creation and media connectivity are different barriers: `Connected` is published only after both signaling and
media readiness. Sideband attachment is Codex's and can overlap answer and media processing.

### (d) One question and answer

```mermaid
sequenceDiagram
    participant H as hassmic - device role
    participant B as Voice and pacer - core
    participant M as echo-media - core
    participant L as Live - cloud
    participant X as embedded Codex
    participant S as Screen
    H->>B: audio-chunk - utterance PCM16
    B->>M: 320-sample mono PCM16 frames
    M->>L: resample to 48 kHz, encode Opus, SRTP
    L-->>M: reply Opus SRTP
    M-->>B: decode and resample to PCM16 frames
    B->>H: audio-start rate=24000 width=2 channels=1
    B->>H: paced audio-chunk PCM24
    B->>S: Speaking after first forwarded reply frame, lip-sync frames
    X-->>B: thread/realtime/transcript/done role=assistant
    B->>B: drain accepted media, flush resampler and paced reply
    B->>H: audio-stop
    H-->>B: played
    B->>B: reply.played
    B->>S: Ready
    B->>B: bridge.run_completed
```

The pacer limits send lead with `audio.reply_lead_ms`; transcript completion is not speaker completion. Success
also requires microphone EOF and the playback operation's `Played` result.

### (e) Multi-turn

```mermaid
sequenceDiagram
    actor U as User
    participant H as hassmic - device role
    participant B as Conversation owner - core
    participant X as embedded Codex
    participant L as Live - cloud
    participant S as Screen
    H-->>B: played for first reply
    B->>S: Ready
    B->>B: bridge.run_completed, start session_idle_seconds timer
    Note over B,L: Same thread, media peer and Live call stay open, idle audio is discarded
    U->>H: Computer plus second question before expiry
    H->>B: new run-pipeline and audio-chunk
    B->>B: fresh run bookkeeping, run.started
    B->>S: Listening
    B->>L: mic on existing WebRTC call
    X-->>B: transcript notifications on existing thread
    L-->>B: reply on existing WebRTC call
    B->>H: audio-start, paced audio-chunk, audio-stop
    H-->>B: played
    B->>S: Ready
```

Ordinary reply completion ends the hassmic run, so the next question needs another wake. No second `thread/start`,
SDP negotiation or `Connected` occurs during reuse, and the call-start UTC snapshot stays unchanged.

### (f) Barge-in

```mermaid
sequenceDiagram
    actor U as User
    participant H as hassmic - device role
    participant B as Session controller - core
    participant X as embedded Codex
    participant L as Live - cloud
    U->>H: speak during reply
    H->>B: audio-chunk continues under -D
    B->>L: microphone audio continues on WebRTC
    L->>X: user transcript on the sideband
    X-->>B: transcript notification
    B->>B: arm barge-in for 2 s, stop writing reply audio
    Note over B,H: The Echo plays out the lead it holds, about 200 ms
    alt model quiet for 500 ms or its turn ends
        B->>H: hassmic-flush
        H-->>B: played
        B->>B: reply.played outcome=cut, discard call audio until the next utterance
        L-->>B: answer to the new speech in the same run
    else model still talking after 2 s
        B->>H: held reply audio plays, late but whole
    end
```

The rules for which transcript may arm a cut, and why a delegated turn holds the run, are under
[Barge-in](#barge-in).

### (g) Tools and delegated turns

```mermaid
sequenceDiagram
    participant L as Live - cloud
    participant X as embedded Codex
    participant R as Codex model - cloud
    participant B as Bridge dispatcher and policy - core
    participant P as Port OS MCP - cloud
    participant S as Screen
    L->>X: delegation.created - native sideband
    X-->>B: turn/started
    X->>R: Responses delegated turn with dynamicTools
    Note over L,B: Live may speak filler, the core holds the reply open across filler completion
    R-->>X: function call using mapped tool name
    X->>B: item/tool/call with threadId, turnId, callId
    B->>B: validate identity, deadline, daily/tool cap and exact allowlist
    alt authorized MCP call
        B->>B: reserve durable effect key
        opt test.requires_approval only
            B->>S: Approval, wait for correlated approve or deny
        end
        B->>P: tools/call with Bearer - HTTPS round trip
        P-->>B: tool result or tool error
        B-->>X: matching RPC result contentItems and success
    else bridge session tool such as show_emotion or end_session
        B->>S: Emotion or session change
        B-->>X: matching RPC result
    else refused, stale, over budget or failed
        B-->>X: unsuccessful tool result, no unauthorized effect
        opt terminal budget/deadline
            B->>X: turn/interrupt for matching turn
        end
    end
    X->>R: correlated tool output, continue delegated turn
    R-->>X: terminal text
    X-->>B: turn/completed
    X->>L: delegation.context.append - native sideband
    L-->>B: spoken answer through existing media peer
```

Codex's own tools (web search, connections, and shell and file tools through the exec role) run inside the same
turn without an `item/tool/call` to the core; the trace still records them as `delegation.tool`. The effect key is
reserved **before** approval, so a denial cannot replay it. Filler is model audio, not a bridge recording.

### (h) Idle close and teardown

```mermaid
sequenceDiagram
    participant H as hassmic - device role
    participant B as Voice owner - core
    participant X as embedded Codex
    participant M as Media peer - core
    participant S as Screen
    H-->>B: played
    B->>S: Ready after completed run
    B->>B: idle deadline expires with no admitted wake
    par control cleanup
        B->>X: thread/realtime/stop
        X-->>B: result and thread/realtime/closed
    and media cleanup
        B->>M: close, discard queues and join workers
    end
    B->>B: live.closed reason=idle
    B->>S: Ready, bridge.ready
    Note over B,H: Wyoming and the authenticated generation remain for a future call
    opt process shutdown or terminal failure
        B->>X: close active call if any
        B->>M: await media cleanup
        B->>B: close tool and grant owners
        B->>H: close Wyoming client and await workers
        B->>X: shut the generation down, release the home lease
        B->>S: close health, action task, streams and screen listener
    end
```

An idle call close is not process shutdown. The `live.closed` trace is a core projection after cleanup, not a cloud
notification.

### (i) Failure and recovery

```mermaid
sequenceDiagram
    participant H as hassmic or test host
    participant W as Wyoming supervisor
    participant B as Configured voice owner
    participant X as embedded Codex
    participant S as Screen and health
    Note over B,X: generation 1 is ready, its call idle or in a run
    X--xB: media or signalling failure, call closed, or generation failure
    B->>B: stop call and media, close tools, retire the generation
    opt a run was open
        B->>H: end that run with the existing error
    end
    B->>H: probe the kept connection
    B->>S: Error or relink state, health live=error, bridge.recovering
    B->>B: wait 1 s, doubling to 60 s per consecutive failure
    H-->>B: a wake ends the wait at once
    B->>X: start a fresh generation, sign in, open tools
    B->>S: Ready, bridge.ready
    H->>B: wake
    B->>X: new call on demand
    Note over B,S: a generation that serves a run or stays ready 60 s resets the delay
    H--xW: host loss or socket failure
    W->>W: invalidate run and playback, capped exponential backoff, reconnect
    W-->>B: run or probe error
    B->>B: same recovery, a second device failure in a row redials the connection
```

After the first `bridge.ready`, no failure ends the configured voice owner
([voice_recovery.rs](../crates/echo-bridge-voice/src/bridge_voice/recovery/voice_recovery.rs)). The core exits in three
cases only, and the boot supervisor restarts it:

- **A clean stop:** end of input on stdin, as when the supervisor parks. Exit 0.
- **The kill path:** the kill switch ending an active run, or the control side closing without a clean stop. Exit 1.
- **An unusable start, before the first ready:** an invalid configuration, Codex home, CA file or import; or a
  sign-in or Port OS grant that needs the operator. A missing sign-in still holds the relink screen until the stop.

Everything else is one failed generation: Live media or signalling failing or closing, a Codex generation failing,
an MCP or Port OS error, a screen publication failing, the Wyoming link dropping, a mute or missing playback
receipt cutting a run short, a wake refused by the daily budget. The owner ends the generation, ends an open device
run with the existing error (`unavailable` or `relink_required`), records `bridge.recovering` with `reason`,
`attempt` and `delay_ms`, shows Error (or the relink overlay) and `live: "error"` on health, waits, and starts the
next generation. The delay is 1, 2, 4, 8, 16, 32 and then 60 s, and returns to 1 s once a generation has served a
run or stayed ready for 60 s; a failure that never clears retries once a minute. A wake never waits on a pending
retry: the device connection is kept, so a wake ends the delay and is served by the generation it starts. No failed
turn is replayed, and there is no local spoken recovery fallback.

The retained simulator owner ([bridge_runtime.rs](../crates/echo-bridge/src/bridge_runtime.rs)), used by the lab's
synthetic Live scenarios, keeps its one-shot protocol: it reports `bridge.error` and exits. It does not run on the
Echo.

## Where to look in the code

| Sequence | Main files |
| --- | --- |
| (a) Boot | [boot roles](../crates/echo-bridge-install/src/boot/mod.rs), [boot policy](../crates/echo-boot/src/lib.rs), [CLI](../crates/echo-bridge/src/main.rs), [voice lifetime](../crates/echo-bridge-voice/src/bridge_voice/voice_runtime.rs), [device admission](../crates/echo-bridge-voice/src/bridge_voice/voice_host.rs), [supervisor](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-codex/src/supervisor/mod.rs), [accounts](../crates/echo-signin/src/signin_codex.rs) |
| (b) Wake | [Wyoming routing](../crates/echo-wyoming/src/wyoming_route.rs), [admission](../crates/echo-bridge-voice/src/bridge_voice/voice_admission.rs), [earcon](../crates/echo-bridge-voice-session/src/bridge_voice/earcon/earcon.rs), [view](../crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs) |
| (c) Setup | [call RPC](../crates/echo-bridge-codex/src/bridge_codex/bridge_codex.rs), [joint media owner](../crates/echo-bridge-codex/src/bridge_codex/call_media.rs), [peer](../crates/echo-media/src/media_peer.rs), [signaling](../crates/echo-media/src/media_signal.rs) |
| (d) Reply | [voice loop](../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs), [source/filler state](../crates/echo-bridge-voice-session/src/bridge_voice/voice_source.rs), [audio conversion](../crates/echo-bridge-codex/src/bridge_codex/call_audio.rs), [Wyoming playback](../crates/echo-wyoming/src/wyoming_session.rs), [page](../web/screen/src/page.ts) |
| (e) Reuse | [session idle/run loop](../crates/echo-bridge-voice-session/src/bridge_voice/voice_session.rs), [view](../crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs), [call-start context](../crates/echo-bridge-voice/src/bridge_voice/controls/voice_config.rs) |
| (f) Barge-in | [barge reducer](https://github.com/portpowered/portos-rs/blob/a40ee856a10308d0a84f9361c45303108fdb15c6/crates/portos-session/src/reducer/barge.rs), [notification projection](../crates/echo-bridge-codex/src/bridge_codex/call_events.rs), [voice loop](../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs), [cut control](../crates/echo-wyoming/src/wyoming_session.rs) |
| (g) Tools | [call tools](../crates/echo-bridge-codex/src/bridge_codex/call_tools.rs), [catalog/lifetime](../crates/echo-bridge-voice-session/src/bridge_voice/controls/voice_tools.rs), [policy](../crates/echo-bridge-voice-session/src/bridge_voice/controls/tool_policy.rs), [dispatcher](../crates/echo-delegation/src/codex_dispatch.rs) |
| (h) Close | [session](../crates/echo-bridge-voice-session/src/bridge_voice/voice_session.rs), [call stop](../crates/echo-bridge-codex/src/bridge_codex/bridge_codex.rs), [media close](../crates/echo-bridge-codex/src/bridge_codex/call_media.rs), [device cleanup](../crates/echo-bridge-voice/src/bridge_voice/voice_host.rs) |
| (i) Recover | [voice recovery](../crates/echo-bridge-voice/src/bridge_voice/recovery/voice_recovery.rs), [reconnect](../crates/echo-wyoming/src/wyoming_session/wyoming_reconnect.rs), [idle probe owner](../crates/echo-bridge-voice/src/bridge_voice/voice_admission.rs), [failure view](../crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs) |

## History

Earlier placements, kept short so this page describes only what runs today.

- **Bridge on the PC (to W4).** `echo-bridge` and a pinned `codex app-server` child (newline JSON-RPC over stdio)
  ran on the operator's Linux PC; the Echo ran the fork's `hassmic` service in Wyoming mode with `-D` and the screen
  app reached the bridge's page through forwarding ([plan section 12](program/plan.md#12-phase-order-after-m0)).
- **Bridge on the Echo beside the fork (W4, format 1 releases).** The bridge, its Codex child
  ([ARM build, ADR 0028](adr/0028-codex-armv7.md)) and private stores moved onto the Echo under
  `/data/local/echo-bridge`, as nobody with groups 3990, `inet` and `input`, in its own session with stdin held by a
  FIFO. `scripts/echo-install.sh` wrote `private/launch.sh`; after a reboot the fork's satellite service
  (`scripts/device/bridge.sh`) started and restarted it. That launch contract still applies to format 1 releases
  installed through the fork; the guide's [fork route](guide.md#1-root-your-echo-and-install-hassmic) covers
  them.
- **One binary (A1–A2, B1–B2, single-binary plan).** The hassmic satellite was vendored into the binary as the
  device role ([ADR 0034](adr/0034-vendored-device-satellite.md)); boot supervision, the firewall and the rooted
  install replaced the fork's scripts and hook ([ADR 0039](adr/0039-a2-boot-supervision.md),
  [ADR 0041](adr/0041-a2-rooted-install.md)); Codex moved in-process
  ([ADR 0043](adr/0043-embedded-codex.md)), and the `codex-app-server` asset left the release; Codex's shell and file
  tools gained the exec role ([ADR 0049](adr/0049-b2-exec-role.md)). The
  [single-binary plan](design/2026-11-22-single-binary-plan.md) records the design.
- **Muse host.** The Muse link ran as a separate Linux daemon before it moved into the bridge
  ([ADR 0048](adr/0048-muse-link-in-process.md)).
- **echo-show plugin.** Port OS first reached the Echo through a bespoke echo-show plugin; the generic
  `VOICE_ASSISTANT` endpoint replaced it ([ADR 0032](adr/0032-portos-endpoint-websocket.md),
  [endpoint commands design](design/2026-12-05-endpoint-commands.md)).
