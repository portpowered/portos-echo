---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 5
status: generative-ui and expression implemented; the other rows are follow-ups
---

# Every Echo capability as a Port OS endpoint command

Owner (2026-12-05): "we want all functionality to be directly testable via the websocket connection so that you
don't rely on the agent", and "the portos side should have interfaces that are implemented by the endpoint". Port OS
defines each interface; the Echo implements it on its existing worker websocket. A command runs the same bridge code
the voice agent's tool runs, so it leaves the same trace rows and the same page messages, and a render or a face can
be checked on the device without a voice turn.

## How a command reaches the Echo

A command is a gateway frame:
`{header: {namespace: "port1/systems/zero/capability-interfaces/<interface>", name, version: "1.0", id}, body,
context: {deviceId, sentAt}}`. The bridge answers it with one `report-state` message in the echo-show namespace whose
payload's `requestId` is the frame's `header.id`, carrying one reply claim or `error: {code}`. Reason codes have no
free text; the echo-show plugin writes the message. Every command is audited as `endpoint.command {name, code,
duration_ms}`.

The interface, message and claim names live in one module, `echo_contracts::endpoint::screen`, so a rename is one
edit. Interfaces with configuration are declared in a registration report the bridge sends after each full state
report, in its own report so that a refused registration never costs the state.

## Inventory

Each tool the voice agent triggers through the bridge, the Port OS interface that would carry it, and the Echo
implementation.

| Agent tool (bridge side) | Port OS interface (to define) | Body | Echo implementation | Status |
| --- | --- | --- | --- | --- |
| `screen_render` (create) | `generative-ui/show-surface` (canonical 1.0) | `{surfaceId, a2ui: [createSurface, ...]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_render` (update) | `generative-ui/update-surface` (canonical 1.0) | `{surfaceId, a2ui: [updateComponents or updateDataModel]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_close` | `generative-ui/close-surface` (canonical 1.0) | `{surfaceId}` | `A2ui::call_tool("screen_close")` | Implemented |
| (read back) | `generative-ui/get-surface` (canonical 1.0) | `{surfaceId?}` | the open surface in the A2UI store | Implemented |
| (catalog) | `generative-ui/get-components` (canonical 1.0) | `{}` | answered by Port OS from the registration | Port OS |
| `show_emotion` | `expression/show-expression` (provisional 1.0) | `{expression, durationMs?}` | `Faces::call` | Implemented |
| `screen_control` | `generative-ui/control-surface` or a media interface | `{action}`: next, previous, pause, play, scroll | `A2ui::call_tool("screen_control")` | Follow-up |
| `maps_route` | `generative-ui/show-surface` with a `Map`, or a `maps` interface | `{origin, destination, mode}` | `A2ui::call_tool("maps_route")` | Follow-up |
| `read_skill` | none: a runner prompt aid with no device effect | | | Not needed |
| `extend_session`, `end_session` | `assistant-session/end-session` (exists) | `{sessionId}` | the session owner | Exists for end; extend is a follow-up |
| `ask_muse` | a `muse` interface | `{request}` | the in-process Muse link | Follow-up |
| `list_connections`, `connect_service`, `connect_status`, `cancel_connect`, `disconnect_service`, `set_connection_approval` | a `connections` interface | the tools' own arguments | the call's connection session | Follow-up |
| Speaker volume and output mute | `speaker/set-volume`, `adjust-volume`, `set-mute` (exist) | `{volume}`, `{volumeDelta}`, `{mute}` | the voice session's speaker link | Exists |
| Snapshot of this Echo (Port OS MCP `get-snapshot`) | `snapshot/get-snapshot` (exists) | `{}` | the endpoint camera | Exists |
| Remote start | `assistant-session/start-session` (exists) | `{reason, initialText?, listen?}` | the voice session | Exists |
| Captions | a `captions` interface | `{enabled}` | the caption scope | Follow-up |
| Timers and alarms | none on the bridge: hassmic and the Port OS timer tools own them | | | Not on the bridge |

## generative-ui 1.0

Port OS's canonical interface (`api/ci/generative-ui/1.0`). The Echo checks the shape before the renderer: the
surface id matches `^[A-Za-z0-9][A-Za-z0-9._:-]*$` and is at most 128 characters; the serialized `a2ui` list is at
most 49152 bytes; each item is `{version: "1.0", <kind>: {...}}` with exactly one kind, and targets `surfaceId`. A
show starts with its one `createSurface` and may follow it with `updateComponents` and `updateDataModel`; an update
carries only those two. The renderer then checks the batch exactly as it checks `screen_render`.

`sequence` is kept by the bridge: a show sets it to 1 and each later accepted update or close of the same surface adds
one. A surface no command showed (a voice turn's) reads 0. `visible` is true while a surface is open; the Echo has no
way for a viewer to leave a surface without closing it.

Registration claim `generativeUi`: `catalogVersion` "1.0"; `catalogIds` the A2UI basic catalog and
`urn:portos:echo:a2ui:catalog:v1`; `maxPayloadBytes` 49152; `display` 1280x800 px, 960x600 dp, density 4/3, inset 0,
`viewingDistance` `ARM_LENGTH` (Port OS adds the value); `components` one descriptor per component, generated from
`echo_screen_contract::a2ui::component::NAMES` (`Map` only while a Maps key is set). Each descriptor's `properties`
pins `id` and `component` and admits the component's other fields; full per-property schemas need `JsonSchema`
derives on the screen contract's component types, a follow-up.

## expression 1.0 (provisional)

`show-expression {expression, durationMs?}` with `expression` one of HAPPY, SAD, ANGRY, SURPRISED, LAUGHING, LOVE,
CONFUSED, SLEEPY, WINK, THINKING. The duration is clamped to 500 to 8000 ms, 4000 by default, as `show_emotion`
clamps it. A face the active pack does not draw is refused `NOT_SUPPORTED`, and one a card or mute holds back is
refused `BUSY`; the trace keeps `emotion.skipped` with the reason as the voice tool does. Registration claim
`expression`: `{supportedExpressions: [...]}`.

## Replies

| Reply | Claim |
| --- | --- |
| A command carried out | `ack: {}` |
| `get-surface` | `getSurfaceResponse: {surfaceId or null, visible, sequence, components, dataModel?, display}` |
| A refusal | `error: {code}`: `INVALID_REQUEST`, `NOT_FOUND`, `NOT_SUPPORTED`, `BUSY`, `NOT_READY`, `UNSUPPORTED_COMMAND` |

## What Port OS needs

- The echo-show plugin's report accepts the `ack` and `getSurfaceResponse` reply claims and the `generativeUi` and
  `expression` registration claims; today it refuses unknown fields.
- `GenerativeUiDisplay.viewingDistance` gains `ARM_LENGTH`.
- The expression interface's schema, and its registration configuration `supportedExpressions`.
- Shared types in portos-types for both interfaces' bodies, the reply claims and the registration, so the Echo can
  drop its local copies in `echo_contracts::endpoint::screen`.
