---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: active; accepted bridge configuration reference
---

# Echo configuration

Use the [quickstart](quickstart.md) for installation and the first sign-in.
This reference describes accepted TOML from `echo-config` and the current Codex voice backend.
No key chooses the Codex release: the repository's `codex.release` pins it for every build and test, and a
scheduled pull request moves the pin when upstream publishes a newer stable release
([plan section 3.3](program/plan.md#33-the-codex-app-server)).
Parsing accepts some legacy fields that this backend does not use; those are identified below.
Paths are literal: no tilde or environment expansion and no automatic credential discovery.

## Files, ownership and precedence

A release (format 2) install uses the root `/data/local/echo`; a fork-managed install uses `/data/local/echo-bridge`.
Root owns `bin/` (0755); its executables are 0755 and
`bin/cacert.pem` is 0644. The bridge runs as `nobody` (9999:9999), groups `3990,inet,input`.
Other processes using `nobody` share the bridge's filesystem privileges;
this is not a dedicated per-agent sandbox. The screen app receives public state and pairing access, not raw tokens.

| File or directory under the install root | Purpose and access |
| --- | --- |
| `private/bridge.toml` | Base config selected by `--config`; installer writes 0600 inside `private/` (0700), owned by the bridge user. No automatic search path. |
| `home/` | Non-secret agent home (0700), distinct from Codex home. The installer seeds `prompts/voice.md` and `prompts/runner.md` (0600) only if absent. |
| `home/settings.toml` | Sparse screen-owned overlay, private atomic writes (0600); never rewrites base. Optional when `[home]` exists. |
| `private/codex-home/` | `codex.home`, created/required 0700. App server stores ChatGPT sign-in in `auth.json` (file credential store, private 0600) and, in both live modes, connection (MCP OAuth) tokens in `.credentials.json` (0600); the bridge sets `CODEX_HOME` to this directory ([Codex home](#codex-home-and-codex_home)). Home lease allows one supervisor. |
| `private/live.json` | Nominated legacy Live credential path; current ChatGPT backend uses Codex home instead. In `api_key` mode the nominated file supplies the key; provision it privately, 0600. |
| `private/portos/grant.json` | Port OS grant/DPoP state (0600 in 0700 state directory); grant owner rotates and persists it. Not ChatGPT credentials. |
| `private/screen-pairing.txt` | Screen/control pairing credential, private 0600. Never embed it in a public guide or share a paired URL. |
| `private/audit/` | Audit directory 0700 with private 0600 records and `bridge-kill` state. Keep operational data private. |
| `private/bridge.trace`, `private/bridge.log` | Installer launcher trace and process output; private diagnostics, not microphone recordings. |
| `private/last-good/` | Last-known-good copies of the boot state (0700, files 0600) the bridge writes after each ready; `current/` plus two dated generations. See [last-known-good state](#last-known-good-state-and-snapshots). |
| `private/snapshots/` | Operator snapshots from `echo-bridge state snapshot`, same modes and layout. |
| `private/bridge.run.lock` | Held by a running bridge; `state restore` refuses while it is held. |
| `home/notes/` | Household notes from before B6; kept in place and copied once into `home/workspace/notes/`, where Codex's file tools edit them. Keep credentials out. |
| `home/skills/` | Optional owner skills exposed to the delegated runner through its `read_skill` tool. |

For a manual host placement, nominate equivalent paths outside the repository and preserve the same private modes.
A release install maps the installer-owned `/data/local/echo-bridge` paths in your config to `/data/local/echo`.
The fork-managed installer does not rewrite the old binary/CA paths in the Echo example; use the corrected `bin/`
paths in the quickstart. It rejects unsafe paths and migrates retained private state to the fixed non-root owner.

The base must validate first. If `[home]` is configured, `BridgeConfig::load_effective` then reads that home's
optional `settings.toml` (maximum 65,536 bytes). The overlay can set these leaves:

- Voice and OpenAI use `voice.session_listen_enabled`, `voice.session_listen_seconds`,
  `codex.web_search`, `codex.delegate_model`, `codex.delegate_effort` and `codex.delegate_speed`
  (a stored legacy `codex.delegate_fast` still loads; the next save writes `delegate_speed`).
  A `codex.voice` an earlier release saved still loads and is ignored with one settings warning; the bridge
  then removes it from the file at boot (see [call voice](#call-voice)).
  An empty delegated model or effort selects the pinned app server's default.
- Voice model Settings stores `live.protocol`, `live.live_voice`, `live.speech_eagerness`,
  `live.realtime_model`, `live.realtime_voice`, `live.realtime_effort` and `vision.stream`
  ([call protocol](#call-protocol)). No other `[live]` or `[vision]` key is accepted.
- Agent settings include `agent.daily_request_cap`
  and the `prompts` group in `home.agent_tools`. `notes` is still accepted but selects nothing since the notes
  tools retired (B6). An empty group list disables the prompt tools.
- Port OS permissions use `mcp.scopes` and the `allow_tools` list under `[[mcp.server]]`, bound to the configured
  Port OS server by its `name`. An empty tool list disables all Port OS tools.
- Port OS endpoint Settings stores `portos_endpoint.enabled` and `portos_endpoint.device_name`.
- Muse Settings stores nothing; it shows the link, tests it and unpairs it.
- The root `screen_pack` selects installed screen packs.
- Captions Settings stores `screen.captions` and `screen.caption_readings`; Clock Settings stores `screen.clock`.
  No other `[screen]` key is accepted.

Missing leaves retain base values. The Port OS server identity and URL are read-only in the panel.
Open the Settings gear. Accounts shows OpenAI (GPT Live) and Port OS. To link either account, open the displayed
verification URL on a phone or PC and enter the code before it expires. Confirm Unlink to remove the selected
account's stored sign-in. OpenAI account changes wait for the current conversation to settle, then update the
running bridge. If the bridge uses an API key, manage that credential in the host configuration.
The **ChatGPT** section starts with **Voice**: **Voice model** chooses **GPT-Live** (ChatGPT sign-in),
**GPT-Live 1.2** (OpenAI API key) or **Realtime** (either), and **Voice** lists the voices that model speaks in. For
GPT-Live they are your ChatGPT account's voices (see [call voice](#call-voice)); for Realtime they are the Realtime
API's voices (alloy, ash, ballad, cedar, coral, echo, marin, sage, shimmer, verse, plus a saved voice the list lacks);
for GPT-Live 1.2 they are the Live API's voices. Switching the model swaps the list and keeps each model's pick.
**Realtime model** shows only for Realtime, and **Camera vision** for Realtime and GPT-Live 1.2. Saving a new voice
model or one of its values waits for the current conversation to settle, restarts the bridge and reports when the
saved values are active. Until then calls keep the settings the bridge started with.
Port OS permissions shows the requested scopes next to the current grant. After saving scopes, wait for Settings
to report that the saved values are active before linking again. Presentation lists the installed screen packs
and puts the default eyes first. Omitting `screen_pack` uses the newest installed `default`, then legacy `template`,
then the built-in look.
Unknown keys, bad types, unreadable/oversized files or invalid effective values reject the **whole overlay**;
the validated base remains active. The startup warning appears on the paired screen and on stderr
(`private/bridge.log` with the installer launcher). `private/bridge.trace` records `settings.ignored`.
An overlay that is rejected at startup is replaced by its last-known-good copy when one exists and validates.
An invalid base is a startup error unless its last-known-good copy validates; then the bridge starts from the copy.
The operator account/link commands load base directly; the voice runtime loads the effective configuration.

Settings edits persist first, then request replacement at an idle boundary between calls.
Withdrawing Port OS scopes or tools also denies affected calls in the running bridge as soon as the save succeeds.
Adding permissions takes effect after restart and still requires the applicable grant scopes.
Settings edits let active conversations finish. Presentation saves use the same atomic writer and update the
screen without restarting the bridge. See [screen packs](screen-packs.md).
Pending/applied and failed-restart state are shown on screen. After replacement failure,
the old active configuration remains usable; a later explicit stop/start loads the saved overlay.
Other base edits need restart. To remove an override, stop and edit/remove the corresponding overlay entry;
changing the base alone does not win over a saved screen value.

### Port OS endpoint

The endpoint is named **Echo Show** by default. With `enabled` unset it follows the Port OS link: a
linked Echo registers as a Port OS device (owner, 2026-12-19), including a link made on the Echo
screen while the bridge runs, and an unlinked one stays off. `enabled = false`, in the base file or
saved from Settings, keeps it off; `enabled = true` turns it on and shows **Link** until the Echo is
linked. Settings show the effective value. From paired Settings, open **Port OS**, edit **Name in
Port OS** or **Connect this Echo to Port OS**, and save; a saved value replaces following the link. Names must
contain 1 to 64 Unicode characters, including at least one non-whitespace character and no control
characters. The bridge saves these preferences without restarting a conversation.
Use the existing **Port OS** link to approve the Echo once. Both MCP and the endpoint use
that sign-in: it names both audiences (the API base and its `/mcp` resource), and the bridge
refreshes a separate access token for each. The bridge's own client registers and requests the
configured `mcp.scopes` plus `message:send`, `endpoint:write` and `endpoint:read`. A grant from
before this sign-in, or a client registered without those scopes, shows **Link** until it is
linked again; the bridge then registers a new client.

```toml
[portos_endpoint]
# enabled = false  # unset: on while linked to Port OS
remote_mic = false
device_name = "Echo Show"
gateway_url = "wss://gateway.example.invalid/devices/{authLinkId}"
api_base = "https://api.example.invalid"
```

Set network destinations in the base file only to override the defaults. The API base defaults
to the configured Port OS grant's HTTPS resource origin, `https://api.portoperatingsystem.com`.
For that API the WSS template defaults to
`wss://devices.portoperatingsystem.com/devices/{authLinkId}`; any other API base needs
`gateway_url`, which ends in `/devices/{authLinkId}`. Omit inline credentials, queries, fragments
and other substitutions from both. Commands and reports address the Echo by its `deviceId`; the
bridge reads its route back for display and logs only. The read-back uses the same REST
API-resource token that posts `/messages`. Every page is `GET /routes?owner=~caller&maxResults=100`,
and the bridge follows each page's `paginationContext.nextToken`, sent back unchanged as the
`nextToken` query parameter. Port OS answers 400 for a continuation token that was modified, has
expired or was rebound. On that 400 the read-back starts again from page 1, at most once per
read-back. A 400 for page 1 is a rejection. A route matches only when its `associatedPluginRouteId`
is the `deviceId` sent at pairing and its `associatedAuthLinkId` is the current pairing's
`authLinkId`. A route that an earlier pairing left for the same `deviceId` therefore never matches.
The bridge sends a text `ping` on the gateway every 45 seconds. Close 4000 reconnects at once, 4503
backs off with the same token, 4401 retries with a refreshed token up to three times, 4403 stops
after one refreshed retry, and 4409 stops. A stopped link shows the endpoint unavailable, and pairing
starts it again on the exchange backoff (1 s doubling to 60 s). Snapshot replies are always inline base64 JPEG stamped
with the capture time.

Remote and wake sessions share one voice slot. A text start can speak a reply without opening
device capture. It answers with the session id and `THINKING` once its text is appended to the
opened call, and returns `NOT_READY` if that takes 8 s, inside the gateway's 10 s reply window.
Set `remote_mic = true` only for a Wyoming peer that acknowledges the correlated
capture request. A mic-only start then waits up to two seconds for the peer and returns `NOT_READY`
if it does not answer; without `remote_mic` it returns `NOT_SUPPORTED`. A text start that
requests follow-up tries capture after its first reply has played. An explicit remote end cancels
delegated work and closes playback and capture.

`remote_mic` gates only a Port OS caller's own `listen: true` start. The listen window after each
tick of a loop armed in this session does not need it: the user armed that loop, or the timer it
rings for, by voice on this Echo, so the bridge opens device capture through the in-tree hassmic
`hassmic-start-run` request and traces `mic.opened` with `by: loop`. A wake word spoken during a
Live run with a loop armed opens capture the same way.

The bridge reports full state on every gateway connection, after it finds its route, and at least
every ten minutes while connected. It posts no state report while the gateway is disconnected:
Port OS marks the device `DISCONNECTED` 30 s after its socket is gone and `CONNECTED` when it
returns, and a `4000` (CYCLE) close reconnects at once. A state report that Port OS answers `NOT_FOUND`, before the
route exists, is sent again once the route is found. Each route read-back is traced as
`endpoint.route_attempt` with `outcome` (`none`, `found` or `error`), the failure `reason` and
`http_status`, and counts of `pages`, `results` and `routed` records (those that carry an
`associatedPluginRouteId`), and `restarts` (0 or 1). It never records ids.

Port OS speaker commands request absolute volume, a relative change from the last reported volume,
or output mute. They are synchronous: the bridge acks every one, even when the caller does not wait,
with one attribute report whose `correlationToken` is the frame's id. After sending the change
it waits up to 3 s from receipt for the speaker state the device reports, and the ack carries that
state as the `volume` and `muted` attributes with their sample time. Otherwise the ack is an
`error-dispatch` with the reason code: `INVALID_REQUEST` for a bad body; `NOT_SUPPORTED` when the device reports no
speaker state (a hassmic older than the fork's speaker-state change, portpowered/echo-dot-assist#13,
applies neither and reports neither), and for a relative change with no reported base volume;
`NOT_READY` when no voice session holds a speaker link, the
link is busy, or the device reports state but did not reflect the change in time. With no caller
waiting (fire-and-forget, or past Port OS's 60 s) Port OS still applies the state and answers
404; that ack is done and never sent again. Each ack is traced as `endpoint.speaker_ack` with its
delivery `outcome` (`answered`, `not_waiting` or `expired`), its `code` (`OK` or the refusal) and
`http_status` (404 for `not_waiting`). A command that reaches no device is also traced as
`endpoint.speaker_dropped` with a fixed `reason` (`volume_unknown`, `no_speaker_link` or `busy`).
The audit row's code is the ack's. Speaker state reports without a correlation token stay plain state.
Volume and output mute are unknown until the device reports them. Microphone privacy continues to
control the assistant's muted state independently.

Over Wyoming the bridge sends `hassmic-set-volume` `{"volume": 0..100}` and
`hassmic-set-output-mute` `{"mute": bool}`. A hassmic with the speaker-state change reports
`hassmic-speaker` `{"volume": 0..100, "muted": bool}` on connecting, on every volume or output-mute
change whatever caused it (buttons, Settings, Sendspin, the bridge), and once in answer to each
set, even one that changed nothing; that report is the ack's `speaker`. `muted` is output mute:
while it is on the Echo plays silence and keeps its volume. It is not the microphone mute
(`hassmic-mute`). The bridge ignores a malformed report and forgets the state when the connection
changes, until the new connection reports. hassmic does not save output mute: a hassmic restart
unmutes the speaker.

Snapshot requests use the camera source's own shutter state. A closed shutter refuses capture,
including if it closes during capture. A supported source returns one in-memory JPEG with its
dimensions and sample time. The entire encoded reply is capped at 8 MiB. Without a camera source
the bridge returns `NOT_SUPPORTED`. While the screen app has not attached its camera stream, it
returns `CAMERA_BUSY`. The settings trace records each stream change as `endpoint.camera` with
`session` (`attached` or `detached`) and the fixed reason of the latest refused attach in
`refused` (`forbidden`, `unauthorized` or `conflict`).

The Echo is a generic Port OS Device route (design `docs/design/2026-12-05-endpoint-commands.md`).
After pairing, the bridge declares the route once: a `route-discovery-report` on `POST /messages`
with an `Idempotency-Key`. The route's id and `externalId` are the pairing deviceId, its profile is
the generic `device`, its type `VOICE_ASSISTANT`, and it names its interfaces by canonical id at
version 1.0 (`speaker`, `snapshot`, `assistant-session`, `generative-ui` and `facial-expression`
with a screen, `reminders-provider` and `connectivity`). Only `generative-ui` (the screen, at arm's length) and
`facial-expression` (the faces the active screen pack draws) carry a configuration. It sends the
declaration again only when it changes, and keeps the hash of the accepted one in
`portos-endpoint/route.json` next to `registration.json`. Each command is answered with its
interface's declared response (or `control-routes-provider/error-dispatch`) carrying
`context.correlationToken`, the frame's id. State goes out as uncorrelated attribute reports, and a
session's end as `assistant-session/session-ended`.

An Echo paired for the retired echo-show plugin is migrated on start: the bridge copies
`portos-endpoint/registration.json` to `registration.echo-show.json` (never deleted), clears the
installation but keeps its deviceId, and shows **Link** until the owner approves a fresh sign-in.
The same sign-in cannot pair the new route. To roll back, reinstall the previous bundle and
restore the state snapshot taken before the install.

The screen's surfaces and faces can be driven over the gateway without a voice turn. A headless
bridge refuses these commands `NOT_READY`:

- `generative-ui/show-surface` `{surfaceId, a2ui}` replaces the open surface. `a2ui` starts with its
  one `createSurface`, then `updateComponents` and `updateDataModel` items, all for `surfaceId`.
- `generative-ui/update-surface` `{surfaceId, a2ui}` carries only `updateComponents` and
  `updateDataModel`.
- `generative-ui/close-surface` `{surfaceId}` deletes the surface; the face returns.
- `generative-ui/get-surface` `{surfaceId?}` reads the open surface back.
- `generative-ui/get-components` `{}` answers every component descriptor of the catalogs; the
  declaration lists only their names.
- `facial-expression/show-expression` `{expression, durationMs?}` shows a face (`HAPPY`, `SAD`,
  `ANGRY`, `SURPRISED`, `LAUGHING`, `LOVE`, `CONFUSED`, `SLEEPY`, `WINK`, `THINKING`) for 500 to
  8000 ms, 4000 by default. `NEUTRAL` ends the face early and returns to the live assistant state.

The four surface commands answer `get-surface-response` `{surfaceId, visible, sequence, components,
dataModel?, display}`: the surface the command left (a close answers the closed id with `visible`
false and no components; with nothing open `surfaceId` is null and `sequence` 0). `show-expression`
answers a correlated attribute report `expression` `{"value": ...}`. When a face a command showed
times out, the bridge sends an uncorrelated attribute report `expression` `{"value": "NEUTRAL"}`.
Refusals carry the bridge's reason `code`, mapped to a dispatch `type` and `family` by one table:
`INVALID_REQUEST` (its `message` is the refused field's JSON Pointer, such as
`/a2ui/1/updateComponents/components/2`, and what is wrong there, where the check knows them),
`NOT_FOUND` for a surface that is not open, `NOT_SUPPORTED` for a face the active pack does not draw,
`BUSY` while a card or mute holds the face, and `NOT_READY` without a screen.

Surface commands run `screen_render` and `screen_close`, and a face runs `show_emotion`, so their
trace rows (`a2ui.tool`, `a2ui.surface`, `a2ui.sent`, `emotion.shown`, `emotion.skipped`,
`emotion.cleared`) and what the page shows match a voice turn's. Every command is audited as
`endpoint.command` with its name and code, and each declaration as `endpoint.declared` with its
`outcome` (`accepted`, `unchanged`, `refused`, `unsaved`, `unrouted` or `expired`). When Port OS refuses
it, the row adds `http_status` and `refusal`: the error `code` and, for up to 4 refused items, each one's
`code`, short `interface` name and violation `message`. Quoted text and words holding digits are removed from
each message, and each message is cut at 160 characters, so no ids are recorded.

To downgrade, remove this section from the base file and Settings overlay.

### Muse

The bridge is the Muse gadget ([ADR 0048](adr/0048-muse-link-in-process.md)). Set `[muse] state_dir` to a
private directory, pair once with the upstream Muse gadget service on any Linux machine, then stop the bridge and
import that service's `pairing.json`:

```sh
echo-bridge import-muse --config <bridge.toml> --path <pairing.json>
```

The import writes `<state_dir>/pairing.json` with owner-only permissions. Delete the source copy and stop the
upstream service afterwards; one pairing must not run in two places. Restart the bridge; `ask_muse` is offered
once the link starts. The SDK token stays with the upstream pairing and never reaches the bridge.

In Settings, the Muse section shows whether Muse is paired and connected. Test connection waits for the link
to settle and submits no task. Unpair Muse withdraws `ask_muse` at once and removes the pairing; pair and import
again to restore it. Settings accepts no URL, CA or credential. A Settings overlay `[muse]` section from an
earlier release is ignored.

Prompts are separate UTF-8 files, not TOML keys: `prompts/voice.md` guides the conversation and
`prompts/runner.md` guides delegated turns. Reloads apply at new call/thread boundaries, not mid-turn.
Missing files use built-ins; invalid edits keep the prior accepted text. The reserved `settings.toml`
is never a prompt. The removed `codex.instructions` and `codex.live_instructions` keys are rejected with
migration diagnostics naming these prompt files.

An invalid prompt on initial startup has no previously accepted text to retain and fails admission;
correct it before starting. The retain-previous behavior applies to reloads of a running owner.

### Owner skills

Copy the [sample skill](../examples/skills/brief/SKILL.md) to `skills/brief/SKILL.md` under the directory
configured in `[home].dir`. Set `skills = ["brief"]` in the base `[codex]` table and restart.
Use a UTF-8 Markdown file with `---` delimiters around the front matter and one line each for `name`
and `description`. The name must exactly match its folder and its entry in the selection.
Use distinct folder names without path separators or `..`. Use ordinary directories and files.
The private Codex home is unsupported for owner skills.

The delegated runner sees the enabled names and descriptions and can call `read_skill` for their Markdown
bodies. The body starts after the closing delimiter's line ending and retains its original whitespace.
The bridge reads the enabled files at startup, so restart after changing either a file or the selection.
Omit `skills` or set `skills = []` to disable the catalog and tool. An unknown selected name reports its
indexed key, such as `codex.skills[0]: unknown skill`, and exits with status 2. Remove the key before rolling
back to an older bridge binary.

The encoded catalog may use up to half of the Codex RPC frame (512 KiB). The rest is available for the
runner prompt, settings, and tool declarations. An oversized selection reports `codex.skills` at startup.

### Faces

When the bridge serves the screen (`[screen]` is configured), the delegated runner is offered
`show_emotion` and the emote library tools `list_emotes`, `get_emote`, `save_emote` and `remove_emote`
([emotes the agent writes](emotes.md)). They have no settings; the library lives under `<home>/emotes`.
`show_emotion` takes a required `name`: one of the built-ins `happy`, `sad`, `angry`, `surprised`,
`laughing`, `love`, `confused`, `sleepy`, `wink` or `thinking`, a saved emote, or an emote clip of the active
pack. It also takes an optional
`duration_ms`, which defaults to 4000 and is clamped to 500–8000. The active pack's emote of that name
plays to its peak and holds it for the whole duration, then plays back to rest. Speaking, thinking and
the other states the call moves through wait under the face, and the latest one shows when it ends. Mute,
OpenAI recovery, a card, an error, an approval, a setup screen or a fresh wake ends the face at once. There
are no text faces. A VRM pack plays every built-in and saved emote; a clip pack plays only its own clips.
When the active pack cannot draw the name, or no page has loaded a pack yet, the screen keeps the pack's
normal face. The result is then
`{"skipped": name, "reason": "no_art"}`. While the screen is muted or a card is up, it is the same with
`"reason": "screen_busy"`. A skip is not an error, so the call goes on.

A name known nowhere (`unknown_emotion`) or a malformed call returns an error result; the runner reads the
names with `list_emotes`. The call goes on. Each shown
face writes one `emotion.shown` trace row carrying `name`, the `duration_ms` it shows for, and the
`requested_ms` the call asked for (null when it named none and got the default). Each skipped face writes one
`emotion.skipped` row carrying only `name` and `reason`. What the page then puts on screen is in the
`screen.stage` rows (see [screen packs](screen-packs.md#stage-reports)). The Live voice has no function tools at the
pinned app server, so it asks the runner for a face by handing off. Both prompts get short guidance from
the bridge, not from the prompt files: use faces sparingly, only when the tone calls for one, and never in
place of speaking. The voice keeps how long the user asked for in its hand-off, and the runner passes it as
`duration_ms`. Saving, removing and refusing an emote write `emote.saved`, `emote.removed` and
`emote.refused` rows, and a library file skipped at startup writes `emote.load_skipped` (see
[emotes](emotes.md#the-agents-tools)). A headless bridge offers no faces.

While the runner works on a handed-off request, the screen shows the active pack's `thinking` state
(owner, 2026-12-04). It is the existing Thinking presentation, not a separate face. The page draws it only
once the work has lasted 400 ms, so quick work never flickers it. The pack's `enter` clip eases into it,
its loop holds while the work runs, and its `exit` clip eases back out when the reply starts or the run
ends. A pack without a `thinking` state keeps its idle face. While a picture, video, map or other agent
surface is open, the screen stays as it is. A `show_emotion` face shown during the work wins, and Thinking
comes back when it ends. Each start and end writes one `emotion.auto` trace row carrying only
`"name": "thinking"` and `on` (`true` or `false`).

## Voice agent access and what it may do

The `chatgpt` voice path and the delegated Codex runner use the **same app-server ChatGPT sign-in**, kept in
the configured Codex home. Stop the running bridge, run `echo-bridge signin --config PATH` as its user, approve
the URL/device code and wait for `signed in`; then start the bridge. The command also presents the public code
on the screen and has a five-minute deadline. Denial/expiry requires a fresh attempt. A successful sign-in is
account authentication, not a guarantee that a Live call or delegated model is entitled.

An account must have enabled access to both the pinned Codex runner and the Live preview used by the app server.
The repository has no established subscription-tier guarantee for Live. Third-party use of the preview endpoints,
terms and account entitlement remain open under [plan section 4.5](program/plan.md#45-risks-the-operator-accepts-with-the-chatgpt-mode).
Do not assume that a particular paid plan, API subscription or a working Codex login guarantees Live eligibility.
The pinned server owns its realtime model; `codex.delegate_model` chooses the runner model, not the voice model.
Unset, the runner uses `gpt-6.2-sol` (owner, 2026-12-05). Search works with it because the embedded Codex source
leaves `literature_search_query` out of a direct `web.run` declaration; the backend refuses that field there.

`codex.delegate_speed` chooses the runner's service tier: `ultrafast` (default), `fast` or `standard`.
An explicit value in `bridge.toml` or a saved Settings value always wins over the default.
In paired Settings, open OpenAI, choose **Delegated speed**, and choose **Save settings**. Wait for
Settings to report that the saved values are active. The next runner thread starts with the saved tier.
The bridge sends it as `thread/start` `serviceTier`: a present null for standard (which also clears a tier the
Codex home would otherwise inherit), `"priority"` for fast and `"ultrafast"` for ultrafast.
The Live voice uses its own start parameters.

- **Fast** requests priority processing. The pin's bundled catalog advertises priority for `gpt-6-astra`,
  `gpt-6.1-sol`, `gpt-6-sol`, `gpt-6-luna`, `gpt-5.6-sol`, `gpt-5.6-terra`, `gpt-5.6-luna` and `gpt-5.5`.
- **Ultrafast** needs a runner model whose catalog lists the tier. The catalog lists it for `gpt-6.2-sol`
  only, the default runner model. It also needs the app server's `ultrafast_mode` feature, which is on by
  default. A model response reports `service_tier` as `default` even then, so it cannot confirm the tier.
  It costs about six times the standard API price;
  ChatGPT plans meter it at higher multipliers. The bridge does not refuse other models.

The provider controls eligibility, cost and speed. When the model or account cannot use the requested tier, the
app server serves the thread at standard without an error. The bridge then records a
`call.service_tier_downgraded` trace event with the requested and effective tiers, and the call continues.

For standard processing, choose **Standard** and save, or set `delegate_speed = "standard"` under `[codex]` in
TOML. A saved value overrides the base value. To return to the base preference, stop the bridge, remove just
`delegate_speed` (or a legacy `delegate_fast`) from the home's `settings.toml`, and start the bridge again.

The older boolean `delegate_fast` still loads in both files: `true` means `fast` and `false` means `standard`.
A file that sets both keys to different tiers is refused with
`codex.delegate_speed: conflicts with codex.delegate_fast; remove delegate_fast`. Settings saves only
`delegate_speed`, so a stored `delegate_fast` is replaced on the next save. A bridge older than this key
refuses `delegate_speed`: before downgrading, remove it from both TOML files, or replace it with
`delegate_fast` when the tier is `standard` or `fast`.

In the current backend, desktop `import-codex` is refused. `signin --browser` is an alternate app-server flow
for a browser-capable host. `api_key` is an alternate credential mode: the bridge reads the nominated
`live.credential_file` as a key and passes it to `account/login/start`. ChatGPT `signin` is unavailable in that
mode. Never put a key or token in TOML, prompt text or command-line arguments.

With an OpenAI API key, voice and delegated runner usage is billed to that key at API token rates, not to a ChatGPT
plan. The voice runs on OpenAI's public Live API unless `live.protocol` says otherwise
([call protocol](#call-protocol)). The Ultrafast speed tier (`codex.delegate_speed`, the default) needs the runner
model `gpt-6.2-sol` and is billed at API rates, about six times the standard rate.

To install in this mode, set `[live] mode = "api_key"` and keep `live.credential_file` a plain file directly in
`/data/local/echo-bridge/private/` (the example's `live.json` works). Then pass the key's local file to the installer:
`echo-setup install --config bridge.toml --openai-api-key-file openai-key.txt`. To switch an installed Echo from ChatGPT
sign-in, add `--force` so the new config replaces the installed one; `update --config bridge.toml --force
--openai-api-key-file openai-key.txt` does the same with a new release. On Windows, the
[quickstart](quickstart.md#install-a-release-with-echo-setup) does this for you:
`quickstart.ps1 -Config bridge.toml -OpenAIApiKeyFile openai-key.txt` passes `--config bridge.toml --force` to
`install` or `update`, whichever the Echo needs. Without a config, the key goes to the installed
config, which must already use `api_key` (`api_key_mode_required` otherwise). The installer refuses the option with a
config whose mode is `chatgpt`. It drops one trailing newline and refuses a blank key, a key with leading or trailing
spaces, and any character outside visible ASCII. It streams the key to the Echo over adb stdin, never on a command line,
and writes it as `live.credential_file` owned by the bridge user with mode 0600. It then skips ChatGPT sign-in, checks
that `echo-bridge status` reports `mode: api-key` and continues with Port OS: its sign-in step reads only
"Complete Port OS linking when required." `echo-setup status --json` and `doctor`
report `auth_mode` (`api_key`, `chatgpt` or `unavailable`), never the key.

With `echo-setup install --install-path a2`, the retained config and credentials live under `/data/local/echo/private/`.
The installer translates the release example's built-in legacy paths to that root. Keep any custom key file directly in
A2's private directory. A2 downloads and verifies a separate Magisk policy asset on explicit selection, including when
`--from-dir` supplies the verified product bundle. An update preserves the installed config, private data and home.
`update --config FILE --force` replaces the base config and switches `[live] mode` to the one in FILE; switching to
`chatgpt` then shows ChatGPT sign-in. `update --config FILE` without `--force` changes nothing and exits 1 with
`update_config_requires_force`. Likewise, `install --config FILE` without `--force` on an Echo that already has a config
continues only when FILE has the installed bytes (CRLF read as LF); a different file changes nothing and exits 1 with
`install_config_requires_force`. Without a readable installed config, FILE seeds it as before. Setup asks for the wake
only after the bridge reports voice ready (`bridge.ready`). If that does not happen before the deadline
(`--timeout-seconds`, default 300, shared by the whole command), setup exits 3 with `setup_voice_unready` and no wake
line. After the wake line, `setup_wake_unheard` (exit 3) means the Echo is installed and running but no wake was heard
before the deadline; say **Computer** to check voice, or run install again to wait for it. `setup_timeout` there means
a wake was heard but no played reply arrived in time. A first-takeover rollback puts mutable
data back on the fork path only if the retained fork data still matches the recorded preimage. The on-device satellite's
state (volumes, wake word, screen home) lives in `/data/local/echo/device-state/`, owned by the device role; its first
start copies it from the fork's `/data/local/hassmic/state` and leaves the original. Uninstall keeps the A2 private,
home and device-state directories by default. Its `--purge` option removes only the A2 copy after reboot and restoration
verification.

To replace the key later, open **Settings > Accounts > OpenAI (GPT Live)** on the Echo screen. In `api_key` mode it
shows whether a key is set, and a **Save key** field in place of Link and Remove. The bridge applies the same rule
as the installer, keeps the replaced key beside the new one as `<live.credential_file>.previous` (mode 0600), and
restarts at the next settled boundary so the app server logs in with the new key. Neither the screen nor any
response, log or trace shows the key. OpenAI first checks a key when it is used, so a
wrong key may still show as set; it surfaces as a failed voice call or delegated turn (and as "not accepted" when
the app server refuses the login). To go back, copy the `.previous` file over the key with the
bridge stopped. The bridge does not start without a well-formed key file, so Settings can replace a key but not
recover a missing one: run the installer with `--openai-api-key-file` instead.

Keep `live.credential_file` in a private location outside both app-server homes. ChatGPT keeps its
sign-in in `<codex.home>/auth.json`. For example, with `codex.home = "/srv/echo/private/codex-home"`,
API-key mode uses `/srv/echo/private/codex-home-api-key`. Each home keeps its own model cache, logs
database and working directory. Connection tokens are the exception: both modes keep them in
`<codex.home>/.credentials.json` (see [Codex home](#codex-home-and-codex_home)).

### Codex home and `CODEX_HOME`

Embedded Codex reads two things from the process environment rather than from the home it is configured
with: its MCP OAuth token store, `$CODEX_HOME/.credentials.json`, with that store's lock files, and the
`CODEX_CA_CERTIFICATE` trust bundle. Without `CODEX_HOME` Codex falls back to `~/.codex`, which on the Echo is
not the bridge's private home and on a PC is the operator's own Codex home. The contract:

- `CODEX_HOME` is exactly `codex.home`, in both live modes. API-key mode runs the app server in the
  `-api-key` sibling (that suffix is the bridge's, not Codex's), but its connection tokens stay in
  `codex.home`, so switching modes keeps connections.
- The bridge sets it itself. Before the voice runtime, the last-known-good boot repair and the operator's
  `status` and ChatGPT `signin` start Codex, a process whose `CODEX_HOME` or `CODEX_CA_CERTIFICATE` differs
  from the config re-executes its own image once with both set (same PID, arguments and stdin; no child
  process). A value already in the environment is replaced. Launchers do not need to set it.
- Connect, disconnect (`disconnect_service` removes the server's entries), sign-in cleanup and the
  last-known-good `mcp_credentials` item all use `<codex.home>/.credentials.json`.
- A `codex.home` whose parent directory does not exist is left unset; the supervisor refuses such a home
  anyway (`codex.home: private ownership unavailable`).
- Upgrading on the Echo: builds before this contract let Codex write tokens to the bridge user's
  `~/.codex/.credentials.json`. At startup, if that file exists and `codex.home` exists without one, the
  bridge moves it in (0600) once and prints `connection tokens moved into codex.home`. On a PC nothing is
  moved: `~/.codex` there belongs to the operator's own Codex, so sign in to the connection again instead.

To switch modes, stop the bridge, change `live.mode`, and start it again. On ChatGPT startup the bridge
removes the app-server copy of the API key from the sibling's `auth.json`, if present. The nominated key
file stays available for a later API-key start. Both modes refuse startup if `live.credential_file` refers
to the sibling's `auth.json`, directly or through a filesystem alias. Move the nominated key to its own
private file and update the setting before retrying. An unsafe or busy sibling, an auth file that cannot
be safely removed, or a credential path collision reports `codex.home: private ownership unavailable`.
If the filesystem cannot represent the derived sibling name, ChatGPT can still use its existing home.
Choose a shorter home name before using API-key mode.

Existing ChatGPT sign-ins work in place. If an older API-key trial already replaced the ChatGPT auth file,
stop the bridge, select `chatgpt`, and run `echo-bridge signin --config PATH` to restore the sign-in. Before
rolling back to an older bridge, select `chatgpt` to avoid that older binary writing API auth to the shared home.

There is no bridge `signout` verb. To remove local ChatGPT access, stop the bridge, remove only
`<codex.home>/auth.json` using the operator's private file management, then repeat sign-in if needed.
Do not edit the credential while the app server owns the home. Removing a file or purging the installation
does not revoke already issued provider credentials: revoke the associated authorization/session in the provider's
account controls separately. Port OS `unlink --config PATH` is a different operation, sent to the running grant
owner to revoke its grant; it does not remove the ChatGPT login.

The voice model answers conversation, explanations and general knowledge directly. It delegates when a request
needs an effect or unavailable live/personal data. The runner gets bridge-declared tools, with native shell,
unified execution and independent Codex MCP discovery disabled; the user's [connections](#connections) are the
only MCP servers in Codex's config. Provider-backed read-only web search is the other exception:
`codex.web_search` defaults to `live`, accepts `cached` or `disabled`, and adds no local authority.
Conventional models use hosted search; native Responses Lite models use the pin's provider-backed `web.run`,
which runs behind `exec` and so is unavailable on the Echo until `codex-code-mode-host` is built for it.
Cached sets `external_web_access` false for both forms; disabled omits search.
A read-only runner sandbox does not prevent effects through explicitly granted MCP tools. Prompt instructions
guide behavior; allowlists and caps enforce the available effect surface.

For each MCP server, `allow_tools` names exact permitted tools; an empty list exposes none. Discovered tools
are filtered before exposure. The bridge executes effects, not the remote voice service. Local home tool groups
are controlled separately by `home.agent_tools`; prompts access does not grant arbitrary host filesystem
or shell access. Disable groups you do not need.

The screen supports approve/deny for supported tool approval requests; denial/cancellation does not authorize
an effect. This is separate from the Port OS **phone** device-grant consent. Port OS MCP currently has no
per-tool elicitation requirement; supported approval UI (including spoof-MCP tests) does not mean every
Port OS `control` call prompts. Grant only the necessary scopes and tool names, not a broad permission list
on the assumption that a screen prompt will catch every action.

`agent.daily_request_cap` limits delegated requests by UTC day. New requests above that cap are refused and the
allowance resets at UTC midnight. The bridge stops waiting on a stalled delegation at the configured session
maximum. The daily request cap applies to delegated requests.
There is no quiet-hours schedule: the owner removed the rule on 2026-12-06, and the bridge has no such key.
Use stop/mute for operator control and preserve the hardware mute latch's authority.

Start with narrow read scopes, a small explicit `allow_tools`, local home groups disabled unless needed,
the default caps, loopback listeners and private credentials. The example includes `control`; remove it for
a read-only installation.

When you link Port OS with `mcp.client_id` omitted, the bridge registers its own public client. The approval page
uses the configured `mcp.client_name`, which defaults to `Port OS Echo`. Set `mcp.client_id` to use an existing
registered public client.

Settings > Accounts > Port OS advises relinking when the current grant uses the built-in CLI client. If an older
installation set `mcp.client_id` to that client, remove the line and restart the bridge before relinking. The
existing grant keeps its original client until you approve a replacement link or remove the link.

### Connections

Connections are the services the runner reaches through Codex's MCP client, set up by voice ("connect Notion",
"connect Gmail", "connect Port OS") with a QR code on the home screen and the last step on a phone. See the
[connections design](design/2026-12-02-mcp-connections.md) and [architecture](architecture.md#connections). Three
sources sit behind the same six runner tools:

- `chatgpt`: the connectors linked to the Echo's ChatGPT account. They need ChatGPT sign-in: `features.apps` is
  on only with `live.mode = "chatgpt"`, so in API-key mode this source lists nothing. The phone that scans the QR
  must use the same ChatGPT account as the Echo. Linking happens in ChatGPT; the Echo keeps only its own settings.
- `device`: the shipped catalog and MCP URLs the user names, signed in on the phone through the Echo's HTTPS
  callback on port 8765. The phone must be on the Echo's Wi-Fi and accepts one certificate warning.
- `portos`: the existing Port OS device-code link. Nothing about it is written to Codex's config.

From a PC, `echo-setup connection` lists, adds, signs in and removes `device` connections over USB
([quickstart](quickstart.md#connections-from-a-pc)).

Base `bridge.toml` keeps the optional `[connections]` table (`codex_callback_port`, `login_timeout_secs`). The
home `settings.toml` overlay keeps the saved list as `[[connections]]` entries; the tools write it, and a change
takes effect at the next call or, through a tool, at once, with no restart:

```toml
[[connections]]
name = "notion"              # a catalog name: no url

[[connections]]
name = "docs"                # a user connection
url = "https://mcp.example.test/mcp"
approval = "read_only"

[[connections]]
source = "chatgpt"
name = "connector_example"   # the ChatGPT app id
display_name = "Gmail"       # the connector's runtimeName
enabled = false              # off on the Echo; still linked in ChatGPT
approval = "approve"
```

A ChatGPT entry carries `name` (the app id), `display_name`, `enabled` and `approval`, and must have no `url`.
A device entry may carry `source = "device"`; any saved device entry pins its service to the Echo's own sign-in,
even one ChatGPT's directory also offers.

The bridge writes Codex's config itself; never edit these keys by hand. At each call's start, and after each tool
that changes the list, it sends one `config/batchWrite` and then `config/mcpServer/reload`:

| Codex key | Written as |
| --- | --- |
| `mcp_servers.<name>` | Each saved device entry: `url`, `default_tools_approval_mode` (`approve`, or `writes` for `read_only`), and `scopes`, `enabled_tools` and `oauth.client_id` when the catalog has them. Replaced whole; empty when none is saved |
| `mcp_oauth_credentials_store` | `"file"`: tokens in `<codex.home>/.credentials.json` ([Codex home](#codex-home-and-codex_home)) |
| `mcp_oauth_callback_port` | `connections.codex_callback_port` (default `8766`), Codex's own loopback listener |
| `mcp_oauth_callback_url` | Where the phone comes back, only while a device sign-in waits: see below. Cleared after it |
| `mcp_oauth_client_metadata_url` | The Echo's client document, only while a sign-in that uses the fixed name waits, and never for the user's own app. Cleared after it |
| `apps.<id>` | ChatGPT mode only: each saved ChatGPT entry's `enabled` and `default_tools_approval_mode`. Replaced whole |

The phone comes back to one of these addresses:

| Service | Callback | Client |
| --- | --- | --- |
| Linear, Zapier, Stripe, monday.com | `https://portos-echo.local:8765/callback` | The document at `https://auth.portoperatingsystem.com/oauth/clients/echo/client.json`, for a server that takes one; else the server registers the Echo |
| Slack, Asana | `https://portos-echo.local:8765/callback/<id>` | The user's own app. The page that asks for its id and secret shows this address, and so does `echo-setup connection`; the app must list it exactly |
| Notion, and servers added by address | `https://<echo-wifi-ipv4>:8765/callback` | The server registers the Echo |
| Google | Codex's own `http://127.0.0.1` address | The user's own app |

`<id>` is Codex's id for the server, made from the server's address, so it never changes. Codex also adds it to the
callbacks without one, unless the server names itself in its reply.

The Echo answers `portos-echo.local` with its Wi-Fi address over multicast DNS (UDP 5353), only while such a
sign-in waits. The boot firewall opens that port within 5 s of the wait's start and closes it within 5 s of its end
([ADR 0039](adr/0039-a2-boot-supervision.md#sign-in-name-port-amendment-2026-12-24)). When the document does not
answer within 3 s, or the port cannot be used, the sign-in of Linear, Zapier, Stripe or monday.com uses the IP
address and registers the Echo instead. Slack or Asana is then refused, since the user's app lists only the name.
The `connection.connect` trace row says which way was used: `redirect` is `name`, `address` or `loopback`, and
`fallback` is `document` or `name`, whichever was missing.

The embedded launch adds, in ChatGPT mode only, `features.apps = true` and
`apps._default.default_tools_approval_mode = "approve"`, so every linked connector's tools run without asking.
API-key mode keeps `features.apps = false`. Plugins, skill search and remote control stay off in both modes.

Each delegated thread declares its connection namespaces direct in
`features.code_mode.direct_only_tool_namespaces`, after `web` and `functions`: `mcp__<name>` for every catalog and
saved device name, and `mcp__codex_apps__<runtimeName>` for the curated connectors (Gmail, Google Calendar, Google
Drive, Notion), the saved enabled ones and those `app/installed` reports. The match is exact, so a connector
linked mid-call outside that set gets its tools only from the next call. With ChatGPT sign-in the call's start
writes one `call.apps_declared` trace row: `apps` lists the declared connector namespaces once each, names only and
spelled as the runner's tool rows spell them (`gmail`, `microsoft_outlook_email`), at most 64, and `count` the total.

A service the user names picks the connector. The bridge's own session guidance, which joins any admitted prompt
file, tells the voice to delegate a sentence naming an app or service in the user's exact words ("Check my Outlook"
stays Outlook, not "email"), and the runner to use only that service's tools and to say it is not connected, rather
than answer from another service, when none of its tools is available.

Disconnecting a device connection removes its entry and its tokens. Disconnecting a ChatGPT connector only turns it
off on the Echo (`enabled = false`); it stays linked in ChatGPT until it is removed in ChatGPT's settings. The
approval modes are `approve` (default) and `read_only`; an "ask me first" mode is not built.

## Configuration reference

Each row is a canonical accepted full path used by the docs gate, derived from production `Fields` decoders,
including nested/array and settings-overlay readers. Do not replace rows with prose or fenced examples.
Unknown keys are rejected. All table containers below use TOML tables; `mcp.server[]` denotes an array of tables.
Defaults are decoder defaults, **not** necessarily the installed example values.

In the last column, **restart / no** means restart after a base edit and no screen editor.
**boundary / yes** means the screen can save an overlay and apply it at the safe boundary described above;
a manual base edit still needs reload/restart. **restart / yes** means the screen can save an overlay that applies
when the bridge restarts at the next idle boundary. **at once / yes** means the screen can save an overlay that
applies at once, with no restart. Prompt editing is independent of these rows.

| Key | Meaning, default or required status, allowed values | Apply / screen |
| --- | --- | --- |
| `wake_earcon` | Wake sound; boolean, default true. The sign-in and pairing chime is independent of this switch. | restart / no |
| `home` | Optional agent-home table; absent disables home-backed settings/tools/prompts. | restart / no |
| `home.dir` | Required when home present; nonempty absolute directory path. | restart / no |
| `home.agent_tools` | Default true (prompts); false or [] disables, or array containing unique `notes` and/or `prompts`. `notes` selects nothing since B6. | boundary / yes |
| `echo` | Required Wyoming table. | restart / no |
| `echo.host` | Required string host; use literal loopback on device. No additional hostname validation in decoder. | restart / no |
| `echo.wyoming_port` | Port integer 1–65535, default 16700. | restart / no |
| `live` | Required credential/Live policy table. | see individual keys |
| `live.mode` | `chatgpt` (default) or `api_key`. `api_key` skips ChatGPT sign-in; usage is billed to the key at API rates. | restart / no |
| `live.credential_file` | Required literal path; current ChatGPT backend instead uses Codex home; API-key backend reads this file (one line, 0600). `install --openai-api-key-file` and Settings **Save key** write it. | restart / no |
| `live.voice` | Optional; read by nothing since the legacy direct Live owner was deleted (A5). Shape: `default` or lowercase ASCII letters, at most 32. The Codex call ignores it: beside `codex.home`, any value but `default` loads with one deprecation. See [call voice](#call-voice). | restart / no |
| `live.session_idle_seconds` | Unsigned 64-bit seconds, default 120; Live-call reuse idle timeout, not post-reply listening. | restart / no |
| `live.protocol` | `live` (default with `live.mode = "chatgpt"`): GPT-Live (Codex realtime v3) in the account's voice. `live_api` (default with `live.mode = "api_key"`, and only allowed there): GPT-Live on OpenAI's public Live API with `live_voice` and `speech_eagerness`. `realtime`: the Realtime API (v2) with `realtime_model`, `realtime_voice` and `realtime_effort`, which streaming vision needs. Settings (ChatGPT > Voice) can set it. See [call protocol](#call-protocol). | restart / yes |
| `live.live_model` | Default `gpt-live-1.2`; read only with `protocol = "live_api"`, GPT-Live on the public Live API, which needs `live.mode = "api_key"`. Lowercase ASCII letters, digits, `-`, `.` and `_`, at most 64. | restart / no |
| `live.live_voice` | Default `marin`; the `live_api` voice, at most 32 of the same characters. Settings can set it. | restart / yes |
| `live.speech_eagerness` | `low`, `medium` (default) or `high`: how soon the `live_api` voice answers. Settings can set it. | restart / yes |
| `live.realtime_model` | Default `gpt-realtime-2.1`; read only with `protocol = "realtime"`. Lowercase ASCII letters, digits, `-`, `.` and `_`, at most 64. Settings can set it. | restart / yes |
| `live.realtime_voice` | Default `marin`; read only with `protocol = "realtime"`. Lowercase ASCII letters, at most 32; the app server refuses the call's start unless it names a Realtime API voice (`alloy`, `ash`, `cedar`, `marin`, `verse` and the others). Settings can set it. | restart / yes |
| `live.realtime_effort` | Default `minimal`; read only with `protocol = "realtime"`. The Realtime model's reasoning effort: `minimal`, `low`, `medium`, `high` or `xhigh`; lower answers sooner. Sent as `reasoningEffort` on the v2 start, which patch 0005 applies as `session.reasoning.effort`. Settings can set it. | restart / yes |
| `live.realtime_vad` | Default `server_vad`; read only with `protocol = "realtime"`. How the Realtime server finds the user's turns: `server_vad` (a voice activity detector at `realtime_vad_threshold`) or `semantic_vad` (a model at `realtime_vad_eagerness`). Its speech start is what cuts a reply. Sent in `audioInput`, which patch 0005 merges into `session.audio.input`. | restart / no |
| `live.realtime_vad_threshold` | Default `0.5`, from 0 to 1 in hundredths; `server_vad` only. Higher needs louder speech. | restart / no |
| `live.realtime_vad_eagerness` | Default `auto`; `semantic_vad` only: `low`, `medium`, `high` or `auto`. | restart / no |
| `live.realtime_noise_reduction` | Default `near_field`; `far_field` or `off` (none sent). The server's filter on the input before it detects speech. | restart / no |
| `voice` | Optional run-listening table, defaults below. | restart / no |
| `voice.session_listen_enabled` | Boolean, default true; keep listening after reply. | boundary / yes |
| `voice.session_listen_seconds` | Integer 3–300, default 15; listening window. Must not exceed session_max_seconds. | boundary / yes |
| `voice.session_max_seconds` | Integer 3–2147483647, default 600; run ceiling for delegated waiting and agent-granted listening extensions, at least listen seconds. Active speech and playback finish under their existing rules. | restart / no |
| `voice.speech_start_expiry_seconds` | Integer 3–300, default 20; how long a user speech start with no transcript text counts as speech. The pinned V3 session sends no speech-stopped, so without text the latch expires and the no-answer, idle and listen deadlines apply again. A speech start after a reply that expires this way took no turn: the run listens one `voice.session_listen_seconds` from the expiry, then ends. Speech also holds the `voice.session_max_seconds` cap by this long at most. | restart / no |
| `voice.local_barge_cut` | Boolean, default true. True: a sign of the user talking over a reply holds the reply and, once the model yields, cuts it and drops the audio queued for the Echo, once per user turn; the rest of that turn's speech cuts nothing, so the model's backchannels play. False: the bridge never holds or cuts on user speech; the Live model's own yield is the only barge-in, and the Echo plays out the audio already queued (about 0.4–0.6 s). Trace: `barge.cut`, `barge.suppressed_in_turn`, `barge.rearmed`, and `barge.model_only` when false. | restart / no |
| `audio` | Optional audio policy table. | restart / no |
| `audio.reply_lead_ms` | Positive u16 multiple of 20 milliseconds, default 200; maximum send lead. | restart / no |
| `audio.call_reply_volume` | Optional integer 0 to 100, unset by default (the volume is left alone). The Echo's speaker volume, on the endpoint's `set-volume` scale, from the start of a call to its end; the volume from before comes back unless it was moved during the call. Setting it shows the volume on the light ring. See [quiet speech and barge-in](#quiet-speech-and-barge-in). Trace: `call.audio_set`, `call.audio_restored`. | restart / no |
| `audio.call_asp_volume_index` | Optional integer 1 to 100, unset by default (none sent; the device keeps its own, 80). libasp's speaker volume index on the call-mode capture from the start of a call to its end, then the device's own again. It scales everything the Echo plays while the capture is open. Trace as `audio.call_reply_volume`. | restart / no |
| `audio.voice_pitch_semitones` | Integer 0 to 12, default 0 (off). Raises the pitch of the reply's voice by this many semitones before the Echo plays it: a pitch-synchronous (TD-PSOLA) shift with a formant lift and a presence lift, made in the bridge 20 ms frame by 20 ms frame. On, it holds the reply back a fixed 60 ms; the mouth on the screen stays in step with the sound. 0 sends the reply as it came, unchanged to the byte. See [reply voice effect](#reply-voice-effect). | restart / no |
| `audio.voice_formant_percent` | Integer 0 to 40, default 1.8 × `voice_pitch_semitones`, rounded (22 at 12). How far the effect raises the voice's formants, as a percentage: the higher, the smaller the speaker sounds. Read only while `voice_pitch_semitones` is above 0. | restart / no |
| `audio.voice_presence_db` | Integer 0 to 20, default 17. The effect's lift at 3.5 kHz, in dB, for a bright, forward voice. Read only while `voice_pitch_semitones` is above 0. | restart / no |
| `clock` | Optional network-time table. The bridge measures its clock against SNTP servers and tells the model the measured time while the system clock is more than 2 s off; see [architecture](architecture.md#clock). | restart / no |
| `clock.servers` | Array of at most 8 `host` or `host:port` names (port 123 when omitted). Default: `0.pool.ntp.org` to `3.pool.ntp.org`. `[]` turns measurement off. | restart / no |
| `clock.interval_seconds` | Integer 60–86400, default 3600; time between measurements after the one at startup. | restart / no |
| `wakes` | Optional table for wake scheduler limits. | restart / no |
| `wakes.max_durable` | Integer 1–128, default 32. Maximum number of durable wakes. | restart / no |
| `wakes.max_session` | Integer 1–32, default 8. Maximum number of session wakes. | restart / no |
| `wakes.min_period_seconds` | Integer 1–20, default 5. Minimum interval for periodic wakes. | restart / no |
| `wakes.loop_max_minutes` | Integer 1–120, default 30. Maximum loop duration in minutes. | restart / no |
| `wakes.park_max_minutes` | Integer 1–480, default 120. Maximum time a session with only watches armed can remain parked. | restart / no |
| `wakes.park_presence_camera` | Boolean, default true. An armed presence watch may hold local detection while parked with a known-open shutter. Parked sessions send no camera frames. | restart / no |
| `wakes.motion_threshold` | Finite number from 0.0 to 255.0, default 6.0. A JPEG sample counts as motion when its mean luma change is above this threshold. | restart / no |
| `wakes.missed_grace_seconds` | Integer 1–1200, default 300. Recover a durable wake when it is less than this many seconds overdue at startup. | restart / no |
| `agent` | Required delegated-task policy table. | restart / no |
| `agent.backend` | Removed. Delete this key and configure the optional `[muse]` table to enable Muse. | rejected |
| `agent.daily_request_cap` | Unsigned 64-bit integer, default 500; UTC-day delegated-request cap. Overlay must also fit signed TOML integer. | boundary / yes |
| `agent.model` | Optional nonblank runner-model alias, lowest precedence. | restart / no |
| `muse` | Optional in-process Muse link for the Codex voice tool `ask_muse`. The bridge advertises the tool while the imported pairing is in use. Tasks use the remaining Wyoming run time. | restart / no |
| `muse.state_dir` | Required absolute path of the private directory holding `pairing.json` and `tasks.json`. Without it Muse stays off with a warning. | restart / no |
| `muse.ca_file` | Optional nonblank PEM roots for the Muse API and VM. Default: `codex.ca_file`, then the system roots. | restart / no |
| `muse.url`, `muse.credential_file` | Retired with the separate Muse daemon; loaded with a warning and ignored. | ignored |
| `mcp` | Required server/grant table. | restart / no |
| `mcp.state_dir` | Optional nonempty path; runtime Port OS requires private state outside a repository, no parent traversal. | restart / no |
| `mcp.client_id` | Optional override for an already registered public client. Omit it to register this Echo when you link Port OS. Accepts nonblank text without control characters. | restart / no |
| `mcp.client_name` | Display name for automatic registration. Defaults to `Port OS Echo`. Accepts nonblank text without control characters. | restart / no |
| `mcp.scopes` | Defaults to all seven supported Port OS scopes; nonempty array of nonempty names without whitespace/control characters. Grant consent can further constrain access. | withdraw immediately, other changes at boundary / yes |
| `mcp.operator_listen` | Socket address on literal IPv4 loopback, default 127.0.0.1:16902; local grant-owner commands. | restart / no |
| `mcp.server` | Optional array of tables, default empty. | restart / no |
| `mcp.server[]` | One server table per element; runtime Port OS grant wiring selects the first server when it uses portos_device_code. | restart / no |
| `mcp.server[].name` | Required string, unique across configured servers. | restart / no |
| `mcp.server[].url` | Required HTTP(S) URL without inline credentials, whitespace or backslash; valid host/optional u16 port. | restart / no |
| `mcp.server[].auth` | Required: `none`, `portos_device_code`, or `bearer_file`. | restart / no |
| `mcp.server[].bearer_file` | Optional literal file path; required with bearer_file auth. Store credential privately. | restart / no |
| `mcp.server[].allow_tools` | Array of exact tool-name strings, defaults to all eleven Port OS tools for device-code auth and empty for other auth modes. An explicit empty array disables all tools. | withdraw immediately, other changes at boundary / yes |
| `portos_endpoint` | Optional Port OS endpoint table. | see individual keys |
| `portos_endpoint.enabled` | Boolean, default unset. Unset, the endpoint is on while the Port OS grant is linked; `false` keeps it off and `true` keeps it on. | save / yes |
| `portos_endpoint.remote_mic` | Boolean, default false. Enable only when the Wyoming peer supports the correlated remote capture handshake. | restart / no |
| `portos_endpoint.device_name` | Defaults to `Echo Show`. A nonblank name of 1 to 64 Unicode characters without controls. | save / yes |
| `portos_endpoint.gateway_url` | Optional WSS template ending in `/devices/{authLinkId}`. Defaults to the Port OS device gateway when the API base is the Port OS API. | restart / no |
| `portos_endpoint.api_base` | Optional HTTPS API base. Defaults to the configured Port OS grant's HTTPS resource origin. | restart / no |
| `camera` | Optional camera table for snapshots from the native Echo screen app. | see individual keys |
| `camera.enabled` | Boolean, default true on Android and false on Linux. Linux always reports the production camera as unavailable. | restart / no |
| `camera.id` | Exact Android Camera2 ID, default `"0"`. Use a nonblank string without control characters. | restart / no |
| `vision` | Optional table for the realtime call's camera view; see [camera vision stream](#camera-vision-stream). | see individual keys |
| `vision.stream` | Boolean, default false. Sends the camera to the call: sampled frames to a `realtime` call, live video to a `live_api` one. A GPT-Live (`live`) call ignores it. Settings **Camera vision** can set it. | restart / yes |
| `vision.fps` | Frames per second sent during a run, a float from 1/60 to 10, default 1.0. The retired `fps_speaking` and `fps_idle` load with a warning and are ignored. | restart / no |
| `vision.keep_frames` | Frames kept in the conversation, integer 1–10, default 3; older frames are deleted. | restart / no |
| `vision.video_fps` | The most frames a second a `live_api` call's camera video carries, integer 1–30, default 30. | restart / no |
| `vision.video_kbps` | That video's constant bitrate in kilobits a second, integer 100–4000, default 1000. | restart / no |
| `vision.max_frame_bytes` | Largest JPEG in bytes, integer 4096–262144, default 61440; the call's data-channel limit can lower it. | restart / no |
| `connections` | Optional table for connection sign-ins (user MCP servers; see the [connections design](design/2026-12-02-mcp-connections.md)). Unknown keys are rejected. In `settings.toml` the same name is the `[[connections]]` list below, not this table. | restart / no |
| `connections.codex_callback_port` | Integer 1024 to 65535, default `8766`: the loopback port of the app server's own OAuth listener. Never `8765`, the phone-facing callback port. | restart / no |
| `connections.login_timeout_secs` | Integer 30 to 600, default `300`: how long a connection sign-in waits for the phone. | restart / no |
| `connections[]` (`settings.toml` only) | The saved connections, in order. Each entry has `name` (`^[a-z][a-z0-9_]{0,31}$`, unique, never `portos` or the Port OS server's name), an optional `url` (HTTPS without credentials or fragment, at most 512 bytes; omitted for a catalog name such as `notion`, required otherwise) and an optional `approval` (`approve`, the default, or `read_only`). An entry with `source = "device"` pins its service to the Echo's own sign-in. An entry with `source = "chatgpt"` holds the Echo's settings for one ChatGPT connector (ChatGPT sign-in only): `name` is the connector's app id (letters, digits, `_` or `-`, at most 128 bytes), `display_name` its name (1 to 64 characters), optional `enabled` (`false` turns it off on the Echo only) and optional `approval`; it takes no `url`. A change needs no restart; each call reads the list again. | next call / no |
| `screen` | Required screen transport table. | restart / no |
| `screen.listen` | Socket address; decoder defaults to all IPv4 interfaces on port 16900. Runtime device config must use 127.0.0.1:16900. | restart / no |
| `screen.pairing_token_file` | Required literal private token-file path. | restart / no |
| `screen.packs` | Optional pinned screen archive list, default `[]`; each entry has exactly HTTPS `url` and 64-hex `sha256`. Requires home when nonempty; background installation uses only `codex.ca_file` roots. See the [installation guide](create-screen-pack.md#3-install-the-pack). | restart / no |
| `screen.mouth_delay_ms` | Integer 0 to 1000, default `40`: milliseconds from a reply frame's place in the Echo's queue until the page should start drawing it (the Echo's output latency, measured at about 85 ms, less the page's drawing time of about 35 ms, with the picture left about 15 ms early). Lip-sync samples are stamped this far after the hand-off. Raise it when the mouth leads the voice, lower it when the mouth trails. See [screen packs](screen-packs.md). | restart / no |
| `screen.captions` | Boolean, default `true`: show the agent's speech in a strip at the bottom of the screen, timed to the audio like lip sync. `false` sends no caption events. Caption text never reaches the trace. See [captions](design/2026-12-02-agent-captions.md). | restart / yes |
| `screen.caption_readings` | `"auto"` (default) or `"off"`: whether Chinese, Japanese and Korean captions carry ruby readings (pinyin, hiragana, Revised Romanization). | restart / yes |
| `screen.clock` | Boolean, default `true`: show the clock and the date, on every screen pack and on the page without one. `false` shows neither, in any state (handy for recordings); the screen server marks every frame with `hide_clock` and republishes the current one at once. | at once / yes |
| `screen.caption_linger_ms` | Integer 0 to 60000, default `2500`: how long the last caption stays after the call ends. Within a call the last caption stays through the user's turn and a barge-in cut until the next reply's first caption replaces it; mute or a screen that covers the face clears it at once. | restart / no |
| `screen.faces_from_transcript` | Boolean, default `true`: on the GPT-Live voices (`live` and `live_api`), show a fitting face when her words cue one ("haha", "great", "hmm", "wow", "sorry"), when those words are heard, for 2 s and at most one every 2 s. A face asked for with `show_emotion` wins. Never on the `realtime` protocol, whose voice shows faces itself. The trace holds only the face and the cue's category. See [emotes](emotes.md#faces-from-her-words). | restart / no |
| `screen.surface_idle_seconds` | Integer 1 to 4294967295, default `300`: an agent screen surface (A2UI) that nobody touched for this many seconds is closed and the face returns. A tap, a gallery move or a page action counts as a touch. | restart / no |
| `maps` | Optional table: Google Maps for the screen's `Map` component and the runner's `maps_route` tool (design 2026-12-02-a2ui-screen.md, 4.2 and 4.4). Absent or without a key, neither is offered, the screen skill does not mention maps and a `Map` render is refused. | restart / no |
| `maps.google_api_key` | Optional string of letters, digits, `-` and `_`, at most 128: a Google Maps Platform key with the Maps JavaScript API and the Routes API enabled. Keep it in `private/bridge.toml` only. The bridge sends it to the Routes API in the `X-Goog-Api-Key` header, never in a URL, and to the paired screen page only through the token-checked `/a2ui/settings` endpoint, which loads the Maps JavaScript API with it. It is never traced, logged or shown in a diagnostic. Restrict the key to those two APIs; a referrer restriction does not work because the screen page sends no referrer. Empty means no key. | restart / no |
| `maps.home` | Optional string, at most 200 bytes without control characters: where `maps_route` starts when the user names no origin, as `"lat,lng"` (for example `"52.52,13.40"`) or an address. Never traced. | restart / no |
| `maps.routes_url` | Optional origin, default `"https://routes.googleapis.com"`: the Routes API origin `maps_route` calls. `https:` anywhere, `http:` only on a loopback address, which is for tests with a fake Routes server. | restart / no |
| `screen_pack` | Sparse settings.toml root only: omitted prefers newest installed default, then legacy template, empty string disables packs, exact local name or name@version selects installed data. Never triggers a voice restart. | selection save / no |
| `audit` | Required audit table. | restart / no |
| `audit.log_dir` | Required literal directory path; runtime creates private audit files. | restart / no |
| `trace` | Optional private trace table. Omission or an empty table uses defaults. | restart / no |
| `trace.payloads` | Boolean, default `true`; `false` disables task/request/response/answer capture while retaining lifecycle metadata. Credentials and account/installation identifiers are redacted; captured objects are capped at 64 KiB. Invalid types and unknown trace keys fail offline with sanitized diagnostics. | restart / no |
| `trace.max_file_mib` | Positive integer per file, default 16 MiB. Its byte equivalent must fit in an unsigned 64-bit integer. The bridge keeps up to two rotated files. | restart / no |
| `chatgpt_auth` | Deprecated and ignored: a loader warns `chatgpt_auth: deprecated and ignored` and discards the table. The embedded Codex owner signs in with its own endpoints. Secret-named keys inside it are still rejected. | restart / no |
| `codex` | Optional app-server table in decoder; current voice runtime requires home. | restart / no |
| `codex.home` | Default unset; absolute private directory, required at runtime, mode exactly 0700. API-key mode uses a sibling named with the `-api-key` suffix. The bridge sets `CODEX_HOME` to this directory in both modes, so connection tokens live here ([Codex home](#codex-home-and-codex_home)). | restart / no |
| `codex.ca_file` | Default unset. An absolute PEM path adds trust roots for bridge Port OS OAuth/MCP. The bridge applies it as `CODEX_CA_CERTIFICATE` before embedded Codex starts. An unset path leaves the launch environment's trust configuration in effect. | restart / no |
| `codex.web_search` | `live` default (also with table/key omitted), `cached` or `disabled`. Provider-backed search only (hosted or native `web.run`); all other tool restrictions stay intact. Invalid type/value: `codex.web_search: invalid type or value`, exit 2 before runtime effects. Set disabled and restart to turn off; remove key before restoring an older binary. | boundary / yes |
| `codex.voice` | Deprecated and ignored, any value or type: loads with one deprecation. See [call voice](#call-voice). | restart / no |
| `codex.model` | Optional nonblank legacy runner-model alias; overrides agent.model. | restart / no |
| `codex.delegate_model` | Optional nonblank runner model; overrides both older model keys. Unset everywhere, the bridge selects `gpt-6.2-sol` (owner, 2026-12-05). An empty screen override selects that default even when a legacy model key is set. Search works with gpt-6.2-* because the embedded Codex source leaves `literature_search_query` out of the direct `web.run` (third_party/codex/patches/0004). | boundary / yes |
| `codex.delegate_effort` | Optional nonempty string sent to runner; decoder imposes no enum, pinned app server validates supported effort. | boundary / yes |
| `codex.delegate_speed` | `ultrafast` default, `fast` (priority) or `standard`. Ultrafast is listed for `gpt-6.2-sol` only and costs more; an unsupported tier is served as standard and traced as `call.service_tier_downgraded`. Invalid type/value: `codex.delegate_speed: invalid type or value`. | boundary / yes |
| `codex.delegate_fast` | Legacy boolean read when `delegate_speed` is absent: true is `fast`, false is `standard`. Both set to different tiers: `codex.delegate_speed: conflicts with codex.delegate_fast; remove delegate_fast`. Settings no longer writes it. | boundary / yes |
| `codex.time_zone` | Default unset; IANA-name syntax (nonempty slash components using ASCII letters/digits/underscore/plus/minus). Not a lookup validating that zone exists. | restart / no |
| `codex.cloud_tasks` | Default false. True offers the runner the four Codex Cloud tools (start, list and read tasks in the account's Codex Cloud environments; no stop or apply) in ChatGPT mode only; API-key mode never offers them ([cloud workers](design/2026-12-02-cloud-workers.md)). | restart / no |
| `codex.skills` | Default []; ordered list of distinct owner skill names under `home.dir/skills`. Nonempty requires the configured Codex client runner and agent home. | restart / no |
| `codex.exec` | Unset: Codex's shell, file and image (`view_image`) tools stay off. Set, the delegated thread runs them in the `echo-bridge exec` role ([ADR 0049](adr/0049-b2-exec-role.md)), as the `shell` uid inside the workspace, under the external sandbox policy with network on. Requires `codex.home` and `[home]`. The Echo example sets it, and `echo-bridge install` and updates append it to an installed config that has no `[codex.exec]`, leaving every other line as it was. A handback to the legacy layout drops it. | restart / no |
| `codex.exec.enabled` | Default true. `false` turns the tools off and keeps them off across updates; the other keys may then be omitted. Otherwise all three keys below are required. | restart / no |
| `codex.exec.listen` | Loopback address with a nonzero port the exec role serves and the core connects to. | restart / no |
| `codex.exec.token_file` | Absolute path of the 64-hex capability token the core presents. On the Echo exactly `<root>/private/exec-token.txt`; boot creates it (0600) when missing. The exec role sees only its SHA-256. | restart / no |
| `codex.exec.workspace` | Absolute working directory for the tools. On the Echo exactly `<root>/home/workspace`; boot creates it 0700 for the exec uid and sets the home to 0710. An update's handback leaves it behind. | restart / no |

Codex runs inside the bridge. For one release, existing string values for `codex.launch` and
`codex.binary` still load and each present key emits one deprecation warning. Remove those keys
when updating the config.

The bridge starts embedded Codex with a fixed set of off switches that `bridge.toml` cannot change: plugins,
apps, remote models, model discovery, analytics, feedback, the update check and the tools the Echo does not
use yet ([codex_routes.rs](../crates/echo-bridge-host/src/bridge_operator/codex_routes.rs) `restrictions`); the
exec role lifts the shell pair. Codex
`rust-v0.174.0` added automatic model discovery for API-key providers on an `https` base URL: it requests
`{base_url}/models` before the first turn. The bridge sets `features.api_key_model_discovery = false`, so
Codex uses its bundled model list and sends no such request, as on 0.173.

`echo-bridge codex tools --json` prints the model-facing tool declarations
for the default Echo policy as a JSON array: the Echo example's settings, with the exec role's environment
registered but never connected. The command takes no configuration input and runs no turn.

Set `codex.time_zone` to the operator's IANA time zone for time answers.
Run `adb shell getprop persist.sys.timezone` to see the device zone.

A `[chatgpt_auth]` table is no longer decoded: the config loads with one warning and the table is ignored.
The old sign-in crates are deleted; only the table's old field names remain in
[chatgpt_auth.rs](../crates/echo-config/src/chatgpt_auth.rs), so a secret-shaped key under it is still refused.

### Call voice

The call speaks with the voice saved in the signed-in ChatGPT account (owner decisions, 2026-12-04). The bridge
sends no `voice` in `thread/realtime/start`; Codex `rust-v0.174.0` and later ignore a per-call voice. Change the
voice in Settings or in ChatGPT; the next call uses it. In API-key mode the app server chooses the voice.

Settings shows the account's voice as **Voice** in the ChatGPT section while GPT-Live is the voice model
(as **ChatGPT voice** on a bridge without the `live` section), with one line under it: "GPT-Live speaks in your
ChatGPT voice. Changing it here changes it in ChatGPT everywhere." The bridge reads the voice and its choices with the app
server's `account/voiceSettings/read` when Settings opens (at most once every 30 seconds) and writes a pick with
`account/voiceSettings/write` only when a Settings save carries a different voice. It never writes the voice at
boot, from `bridge.toml` or `settings.toml`, on migration or on reconnect. Reads and writes wait for the
conversation to end: a pick made during a call is refused with
`codex.voice: the voice can change between conversations; try again`, and a pick also ends a follow-up window
that is still open.

Existing configurations still boot. Each line below goes to stderr once at startup and appears in Settings
warnings:

- `codex.voice` in `bridge.toml`, of any value or type: `codex.voice: ignored; the ChatGPT account's voice applies`.
- `live.voice` other than `default` beside `codex.home`:
  `live.voice: ignored; the ChatGPT account's voice applies`.
- `codex.voice` in `settings.toml`: `settings.toml: ignored codex.voice; the ChatGPT account's voice applies`.
  The loader never writes. At that boot the Settings host removes `codex.voice` from `settings.toml` with the
  same atomic, owner-only replacement as a Settings save, keeps every other setting (formatting and comments
  are not kept) and drops a `[codex]` table it leaves empty. The next boot neither warns nor writes. A
  `settings.toml` the loader refuses, or a symlink, is left as it is. Removing the stored value never writes
  the account's voice. `live.voice` in `bridge.toml` is not touched; the legacy direct Live path still reads it.

The Settings wire carries the account's voice in `codex.voice` and its choices in `allowed_voices`; the
current voice is always among them. While the voice cannot be read (signed out, API-key mode, or the app server
refused) the bridge reports `default` and `["default"]`, and the screen shows the row as unavailable. A save of
`default` is a no-op. A save of another voice is refused, and nothing else in that save is applied, when:

- the voice cannot be read: `codex.voice: the ChatGPT account's voice is unavailable; sign in to ChatGPT and
  open Settings again`;
- it is not one of the account's voices: `codex.voice: not one of the ChatGPT account's voices`;
- a conversation holds the app server: `codex.voice: the voice can change between conversations; try again`;
- ChatGPT refuses it or does not answer within 4 seconds: `codex.voice: ChatGPT did not accept the voice
  change`.

Without a voice owner (the Settings host alone, as in tests) only `default` is accepted, with
`codex.voice: the ChatGPT account's voice applies; only default is accepted`.

In `private/bridge.trace`, `call.realtime_start_sent` records `voice_source` as `"account"`: the request that
left the bridge named no voice. `voice_settings.read` records `outcome` (`ok` with the `listed` count, or
`failed` with a `reason` of `refused`, `timeout`, `unavailable` or `malformed`); `voice_settings.write` records
`outcome`, the chosen `voice` name and, when it failed, the `reason`. Neither records an account id or token.
`settings.voice_removed` records, once and with no value, that boot removed a stored `codex.voice` from
`settings.toml`.

### Call protocol

`[live] protocol` picks how a call reaches the voice model. Without the key it follows `live.mode`: `live` with
ChatGPT sign-in, `live_api` with an API key. A value in `bridge.toml` or one saved in Settings always wins. An
Echo on an API key with no `live.protocol` therefore moves to the Live API with this release; write
`protocol = "live"` to keep the earlier route.

#### Live API

`[live] protocol = "live_api"` runs the call on OpenAI's public Live API, with its own model, `live_voice` and
`speech_eagerness`. It needs `live.mode = "api_key"`. The call goes through the embedded app server and the
bridge's own WebRTC peer, as on GPT-Live. Differences:

- The voice is `live_voice`, not the account's; `call.realtime_start_sent` records `voice_source` as `"config"`
  and `protocol` as `"live_api"`.
- A hand-off to the agent carries no words of the voice's own: the agent works from the conversation. The
  voice's instructions say so, and leave out the examples of worded hand-offs.
- The API sends transcript pieces and no sign that a turn is over. The bridge ends the user's turn 1 s after
  their last word, and the reply 800 ms after its last word and last audible sound.
- When the session ends on OpenAI's side the call ends as a failed call does. `call.live_closed` records the
  `reason`, and `call.live_error` the `code` and `type` of an error the API sent, never its text.
- When OpenAI refuses the key for quota or billing, the screen says so in its own message.
- With camera vision on, the camera's live video goes into the call itself; see
  [camera vision stream](#camera-vision-stream).

#### Realtime API

`[live] protocol = "realtime"` runs the call on the Realtime API (Codex realtime v2) instead of GPT-Live (v3),
with `realtime_model` (default `gpt-realtime-2.1`), `realtime_voice` (default `marin`) and `realtime_effort`
(default `minimal`, the quickest to answer). The call still goes through the embedded app server and the bridge's
own WebRTC peer. Patch 0005 makes the pinned app server create a v2 WebRTC call on the Platform route
(`/v1/realtime/calls` with the API's multipart body, then the `/v1/realtime?call_id=` sideband) with the
session's sign-in, in both `live.mode`s. Delegation, tool calls, barge-in, `end_session` and close work as on
GPT-Live. Differences:

- The voice is `realtime_voice`, not the account's; `call.realtime_start_sent` records `voice_source` as
  `"config"` and `protocol` as `"realtime"`.
- The model reasons at `realtime_effort` before it speaks; GPT-Live has no such setting.
- A v2 call takes no initial items. The Live prompt is the session's instructions, and a Port OS text start's
  text is appended as the user's item (`call.text_sent` `via` `append_text`); the pin requests no reply to it.
- Server voice activity detection interrupts the reply on its own, and its speech start also reaches the
  bridge's one-cut-per-turn rule. `realtime_vad`, `realtime_vad_threshold`, `realtime_vad_eagerness` and
  `realtime_noise_reduction` set it; the defaults are the values Codex sent before they were settable
  (`server_vad` at 0.5, 500 ms of silence, `near_field`). `call.realtime_start_sent` records them as `turn`.
- Image items another client adds to the conversation (streaming vision) are not relayed by the app server.

#### Changing it

Change the keys in `bridge.toml` and restart the bridge, or choose the voice model in Settings (ChatGPT > Voice):
it saves `live.protocol`, `live.live_voice`, `live.speech_eagerness`, `live.realtime_model`,
`live.realtime_voice`, `live.realtime_effort` (Thinking effort) and
`vision.stream` in `settings.toml`, and the bridge restarts the voice once the conversation settles. A saved
value wins over the base file.

### Reply voice effect

`[audio] voice_pitch_semitones` turns on a voice effect for the reply audio the pacer sends the Echo in a call.
12 is a full octave, a high, bright, Miku-like register; 10 is a little
lower and reads as more natural. Off (0, the default) the pacer sends the reply byte for byte as before.

The effect runs in the bridge's pacer on each 20 ms frame (480 samples at 24 kHz) before it goes to the Echo. It
finds the voice's pitch (YIN), marks each pitch period, and lays two-period grains back down closer together
(TD-PSOLA). Each grain is squeezed by the formant lift first, then a presence equaliser runs on the result: a
150 Hz high-pass, `voice_presence_db` at 3.5 kHz, +3 dB at 7 kHz and -4 dB at 300 Hz. Unvoiced sounds pass
with the formant lift only. It costs about 70 µs a frame in a release build on a desktop PC.

It holds the audio back a fixed 60 ms (3 frames). The reply's first 60 ms out are silent and the end of a reply
plays 60 ms later; a cut drops what it holds. The mouth on the screen and the listen-while-speaking ear follow
the effected sound: the mouth's shapes come from the reply as it was before the effect, delayed the same 60 ms.

### Quiet speech and barge-in

Known issue, open (`docs/program/decisions.md`). On the Echo a user who speaks quietly over a reply often does not
interrupt it. The Echo's call-mode capture (source 7) runs libasp's echo canceller and suppressor, and they remove
near-end speech that is not well above the reply's echo before hassmic, the bridge or the Realtime server sees it.
Measured at reply volume 15 of 30 (`docs/program/baselines.md`, 2026-12-09): speech at -26 and -33 dBFS interrupted
every time, at -39 dBFS 3 of 5 and at -45 dBFS 2 of 7. No Realtime turn setting did better. At 10 of 30 both quiet
levels interrupted every time.

No fix is chosen. The settings to try, all in `bridge.toml`, then restart the bridge:

1. A quieter reply while a call is open: `[audio] call_reply_volume`, for example 40. The measured fix.
2. A lower ASP volume index with the volume raised to match: `[audio] call_asp_volume_index` below 80 and
   `call_reply_volume` higher. Untested; the index may set the amplifier as well as the canceller's reference.
3. The AEC3 fallback on source 6 (VOICE_RECOGNITION) with WebRTC's echo canceller in the bridge. Not in the code:
   the bridge has no AEC3 path, so there is no setting for it.

The Realtime keys (`live.realtime_vad`, `live.realtime_vad_threshold`, `live.realtime_vad_eagerness`,
`live.realtime_noise_reduction`) stay at the values Codex sent; they change what the server does with the audio it
gets, not what the canceller lets through. `call.realtime_start_sent` records them as `turn`, and `call.audio_set`
records what a call set on the Echo. The Port OS endpoint has no settings command: these keys are set only in
`bridge.toml`. Its speaker `set-volume` moves the volume itself, and a call puts back the volume from before it
unless that was moved during the call.

## Wakes and scheduling

To customize wake limits, copy or uncomment the entire `[wakes]` block in the
[bridge example](../examples/bridge.example.toml) once in `bridge.toml`, then restart the bridge. The
[configuration reference](#configuration-reference) lists the defaults for an omitted table or key.
An invalid value is rejected at load time with the key in the diagnostic, such as `wakes.max_session` for `0`
or `33`. Remove the table before downgrading to a bridge that predates `[wakes]`.

| Task | Tools and scope |
| --- | --- |
| Set a one-shot timer | Voice or delegate calls `set_timer` with `label` and either `in_seconds` or RFC 3339 `at`. It returns `id`, `label`, `due` and `in`. A timer survives restart. |
| Set a recurring schedule | The delegate uses `set_schedule` with a five-field `cron`, `label` and `prompt`. Supply an IANA zone in `tz` to override the default. `until` and `max_fires` can bound the schedule. It survives restart. |
| Inspect or cancel | Voice or delegate calls `list_wakes` for the armed ids, or `cancel_wake` with an id. Port OS callers manage durable entries through [`reminders-provider`](design/2026-12-05-endpoint-commands.md#inventory). |
| Repeat within the session | The delegate uses `start_loop` with `label`, `every_seconds` and `prompt`. The loop holds the call open until stopped or capped. Voice or delegate uses `stop_loop` with an id, or omits it to stop all loops in the session. |
| Wait for a condition | The delegate uses `watch` with `label`, `on`, `prompt` and `timeout_seconds` (10–7200). It fires once on a match or with `timedOut: true` on expiry. The delegate can edit armed wake text and parameters with `update_wake`. |

When `tz` is omitted, `set_schedule` uses `time_zone` from `[codex]` if the zone resolves. If the setting is
absent or cannot be resolved, it uses the bridge host's system time zone. For example, with
`codex.time_zone = "America/New_York"` and a bridge host on UTC, `cron = "0 9 * * *"` with no `tz` fires at
09:00 New York time. An unrecognized explicit `tz` is refused as `bad_zone`.

`watch.on` and `start_loop.until` accept a `file` change (`created`, `modified` or `removed`) under
`<home>/workspace` or `<home>/media`, a terminal `cloud_task` when Codex Cloud is available, or `presence` with
`state: arrived` or `state: left` when camera detection is configured. A relative file path is workspace-relative.
Paths outside the watch roots are refused as `outside_roots`. Motion is a proxy for presence. It can respond to
objects as well as people. `present`, `looking` and the `portos` source are refused as `unavailable`.

An idle call with only watches armed can close and park the session. A watch wake can reopen the call in that
same session. Parking sends no microphone audio or camera frames upstream. Use **Cancel** on the Waiting tile
to cancel the parked wait. The park cap defaults to 120 minutes from call closure. Ending the session cancels
its loops and watches and leaves durable wakes armed. See
[wake delivery and scheduling](architecture.md#wake-inbox-and-cron) for the lifecycle.

An authorized Port OS `assistant-session/start-session` call with `initialText` can start an idle session
(`STARTED`) or deliver text at the next safe turn boundary in the live session (`DELIVERED`). Optional `context`
is a JSON object of at most 8192 bytes in compact form. The live call returns `BUSY` if `whenActive` is
`REFUSE` or `initialText` is absent. Port OS authorization on the linked route governs who can send it.

## Private trace files

Read private trace history oldest first as `bridge.trace.2`, `bridge.trace.1`, then `bridge.trace`, skipping
missing archives. An explicit trace filename uses the same suffixes. The bridge creates new trace files with
mode 0600. Retained files keep their existing modes through startup and rotation. Startup retires files over
the configured cap and removes incomplete final rows. A live reader must reopen the active filename when
its inode changes to see rows after rotation.

Before downgrading to a binary that predates trace rotation, remove `trace.max_file_mib` from each base
configuration the old binary might load, including any saved copy selected for rollback. If the binary
predates the trace table itself, remove the whole table.

## Camera snapshots

To select a specific Android Camera2 device, use the following base configuration.

```toml
[camera]
enabled = true
id = "rear camera"
```

To disable snapshots, set `enabled = false` in `[camera]` and restart the bridge.
The screen page stays available. Remove `[camera]` before reverting to a binary
that predates this option.

Upgrade the screen APK with the same signing key to preserve its data. Setup
grants CAMERA before launch. Reprovision the screen once through the authorized
installer's existing `--url` flow with the paired numeric loopback URL to enable
the native exchange. The display can continue using its saved URL until then.

The bridge admits a single on-demand JPEG only with a fresh open shutter
observation. A closed shutter returns `SHUTTERED`. A missing or unreliable
switch returns `CAMERA_ERROR`. Microphone mute allows capture on the Echo Show 8;
on the Echo Show 5 the mute button also cuts the camera, so a muted Echo Show 5
returns `CAMERA_MUTED` at once ([devices](devices.md)). The exchange
holds the image in memory. The capture expires after three seconds on the
Echo Show 8 and six on the Echo Show 5, whose legacy camera is slower, and on
any board with no fact; the app itself gets at most three of them. The reply's
upload then has until 8 s after the command: the gateway's 10 s reply window
less 2 s kept for a `TIMEOUT` reply (2026-12-23). An upload that expires or is
refused answers `TIMEOUT` at once; a 404 means no caller waits, and nothing
follows. Each upload is traced as `endpoint.snapshot_reply` with its `outcome`
(`answered`, `unrouted`, `refused`, `expired` or `fenced`), `http_status` (404
for `unrouted`, the status for `refused`), `upload_ms`, `budget_ms` and
`body_bytes`; never the image.

### Show, edit or upload a photo

With `[home].dir` configured, an admitted snapshot can also save a JPEG under `<home>/media/photos/`.
The delegate's local snapshot result includes `path` and `url` when saved. Use the `/media/photos/<name>`
`url` in an A2UI `Image` with `screen_render`. Use `path` when explicitly uploading the file. For an edit,
call Codex `image_gen` just after the snapshot with `num_last_images_to_include: 1` and omit
`referenced_image_paths`. The bridge publishes the saved result under `<home>/media/images/`. Display it with
`screen_render` using `/media/images/<name>`. See the
[endpoint inventory](design/2026-12-05-endpoint-commands.md#inventory).

The screen reads media through its existing pairing. Missing or invalid pairing returns HTTP 401. A paired
read gets HTTP 404 for missing or invalid media paths, or from `/camera/latest.jpg` when the shutter is closed
or unknown or the frame is at least two seconds old. Reading that route never starts a camera capture.

The delegate can use `upload_file` with an allowed local `path` and a presigned HTTPS `upload_url` that accepts
a multipart POST. `headers` and `field` are optional and the field defaults to `file`. The tool accepts regular
files with one hard link under `<home>/media` or `<home>/workspace`. Files in `<home>/media/photos/` or
`<home>/media/images/` must also resolve through the bridge's published media store. The tool refuses paths
outside the two roots and symlinks.

For clips, `play_audio` takes one `path` under `<home>/media` or `<home>/workspace`, or an HTTPS `url`. It
supports WAV and MP3, with `volume` from 0 to 1 and optional `loop`. Pass the returned `clip_id` to `stop_audio`,
or omit the id to stop all clips. See the [media architecture](architecture.md#shared-audio-camera-and-media)
for the limits.

### Camera vision stream

With `stream = true`, a realtime voice call sees the camera continuously. The bridge asks the screen app for a
repeating capture while a run of the call is open and sends the newest frame as a user `input_image` item,
`fps` frames per second whatever the user's speech. The only wait is from the end of the user's speech until the
reply to it starts (at most one second), so that reply's newest input is the user's question. A frame identical to
the last one sent is skipped. If the stream ends during a run (the app's camera session detached, the shutter, a
camera error), the bridge starts it again after 250 ms, doubling up to 2 s, until the run ends. Only the newest
`keep_frames` stay in the conversation; the bridge deletes older items, because the model bills every image still
in the conversation again on each reply. Settings (ChatGPT > Voice) turns
`stream` on or off with **Camera vision**, which **Realtime** and **GPT-Live 1.2** have; the rates and limits stay in
the base file.

```toml
[vision]
stream = true
fps = 1.0
keep_frames = 3
max_frame_bytes = 61440
```

Each frame must fit one data-channel message, so the JPEG budget is the smaller of `max_frame_bytes` and about
three quarters of the peer's `max-message-size` (48 KiB at the default 64 KiB). The app steps JPEG quality and
size down to fit a full 4:3 view. The stream follows the snapshot rules: a closed or unreadable shutter stops it
with no frame, and each frame carries the app's pairing proof. Traces hold sequence numbers, sizes and
dimensions only, never pixels. While a stream is running, an agent snapshot of this device is answered with the
stream's newest frame when it is under 2 s old and the shutter is open (`endpoint.snapshot_streamed`); otherwise a
still snapshot pauses the stream for the capture and resumes it.

#### Live video on a Live API call

A `live_api` call on a model that takes video (`gpt-live-1.2`) offers a video track in its first offer when `stream`
is on. The camera starts only after OpenAI's answer accepts the track, and only while a run is open. The screen app
encodes H.264 at up to `video_fps` frames a second and `video_kbps`; the bridge passes the units on unchanged. `fps`,
`keep_frames` and the image items above are not used on these calls. One JPEG a second still becomes the newest
picture that each hand-off carries.

- A closed shutter, a mute that cuts the camera or the end of a run stops the video at once: units still queued are
  dropped, and nothing is sent until the camera is back. It then starts with a whole picture (a keyframe). The voice
  is told once when the camera goes off and once when it is on again.
- When the track falls behind, the rate steps down from 30 to 15 to 5 frames a second. It goes up one step after
  each 30 s without an overflow, never above `video_fps`.
- If OpenAI rejects the track, or the screen app or the board cannot give video, the call goes on with voice only and
  does not try again. `vision.video_unavailable` records the `reason`, and the voice is told to hand off when asked to
  look.
- The trace rows are `vision.video_started`, `vision.video_rate`, `vision.video_stopped`, `vision.camera_away` and
  `vision.video_unavailable`. They hold counts, sizes, times and reasons, never a picture.

## Last-known-good state and snapshots

After each ready, the bridge copies its boot state into `private/last-good/current/`: `bridge.toml`,
`launch.sh`, the screen pairing file, `codex-home/auth.json` and `installation_id`, the connection tokens in
`codex-home/.credentials.json` (the `CODEX_HOME` file, in both live modes), the `live.credential_file`
(API-key mode only), and `home/settings.toml` and `home/prompts/`. It writes only when
something changed, atomically, keeps the two previous sets as dated generations, and copies `auth.json` again
after an account read in which the app server refreshed it. It copies the Port OS grant after approved pairing
and each successful rotation. A broken `bridge.toml` or overlay and a refused ChatGPT sign-in can recover from
last-good at startup. A missing or damaged Port OS grant is eligible only when the recovery guard confirms the
copy, and recovery succeeds after the issuer accepts it. A null grant requires a fresh link. Unlink and sign-out
remove the account's copies. The copies stay on the device. See the
[architecture](architecture.md#last-known-good-boot-state) for recovery details.

When the bridge recovers a config or settings file at startup, the paired screen shows a recovery notice.
Select **Dismiss** to return to Ready and clear the notice for the rest of that bridge process.

Before a device experiment, take a snapshot from the install root. Run as the bridge user or as root; as root,
written files are given to the owner of `private/`. The tag is 1 to 64 letters, digits, `.`, `_` or `-`.

```sh
bin/echo-bridge state snapshot --config private/bridge.toml --tag before-trial
bin/echo-bridge state list --config private/bridge.toml
```

`list` prints one line per set with its time and item names, never contents. To go back, stop the bridge with
the installer, restore a snapshot or the last-good set, and start it again:

```sh
bin/echo-bridge state restore --config private/bridge.toml --tag before-trial
bin/echo-bridge state restore --config private/bridge.toml --last-good
```

Restore writes eligible items to the paths the set's `bridge.toml` names, with mode 0600 (0700 for `launch.sh`),
and prints `restored:` and the items. A Port OS copy older than the live generation prints
`portos_grant: skipped (older than live)`. A live record without a grant prints
`portos_grant: skipped (relink required)` and is left to the next start. An explicit unlink or an issuer
refusal removes the copy from every set, so the summary leaves it out.
An unverifiable copy prints `portos_grant: skipped (freshness unverified)`. A Port OS item in the `restored:`
summary has been staged for issuer validation on the next start. If the bridge shows Link required, use
**Settings > Accounts > Port OS** to link again. Only the issuer's refusal of a refresh requires that. When
a refresh is cut off or answered with anything else, the next start confirms the copy committed at that
generation with one refresh. Restore ignores files outside the state set, such as a copied binary.
It refuses with `state: a bridge holds the run lock` while a bridge runs, and never writes an API-key file as
ChatGPT `auth.json`. Snapshots are not pruned; delete old ones by hand. The commands do not roll back binaries,
copy anything off the device or include the Codex SQLite databases.

## Checking changes

Run `make lint-docs` on a provisioned Linux host. Its coverage reader extracts full accepted paths from
production decoder modules, not the stale secret-diagnostic inventory. Missing canonical rows fail with
`docs/configuration.md: undocumented config keys: <sorted full paths>`.
Unsupported decoder syntax or missing source fails closed, requiring a checker update rather than silently
certifying partial coverage. The dedicated `scripts/test_lint_docs.py` self-tests exercise omission/restoration,
new accepted keys and unsupported input without building or running Echo.
