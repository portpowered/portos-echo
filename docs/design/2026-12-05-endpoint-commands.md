---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 5
status: generative-ui and facial-expression implemented; declaring them waits on Port OS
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
payload's `requestId` is the frame's `header.id`, carrying exactly one reply claim or `error: {code, field?}`. Reason
codes have no free text; the echo-show plugin writes the message. Every command is audited as `endpoint.command {name,
code, duration_ms}`. The reply encoding is in one place (`ScreenCommands::reply`), so it can move to each interface's
own `-response` bodies if Port OS goes there.

The interface, message and claim names live in `echo_contracts::endpoint::screen`, so a rename is one edit.

## Declaring capabilities

The owner (2026-12-05): the declared capabilities belong to the endpoint's initial route report, not to a state
report, and the Echo should be a generic Port OS websocket endpoint rather than a bespoke echo-show plugin. Port OS is
designing that generic contract (route report, discovery, dispatch and replies). Until it lands the bridge builds the
declaration and sends it nowhere; no state report carries it.

The builder is `bridge_endpoint::commands::capabilities`: one `{interface, version: "1.0", configuration?}` per
interface (`echo_contracts::endpoint::capability`), `interface` being the canonical namespace. `snapshot`, `speaker`
and `assistant-session` have no configuration; `generative-ui` and `facial-expression` carry theirs. Port OS's bounds
are checked by `within_bounds` and unit-tested against the builder: catalog version 1.0; 1 to 8 catalog ids;
`maxPayloadBytes` 1 to 65536; a display with positive sizes, density at least 0.1 and an inset under half its width;
1 to 32 components with distinct names of at most 64 characters, non-empty `rendering` notes and object schemas;
distinct supported expressions; each interface once; at most 60000 bytes for the whole list.

The catalogs list 21 components (18 basic plus `Gallery`, `Map` and `WebVideo`), 20 while no Maps key is set, so all
fit under 32 and none is dropped.

## Inventory

Each tool the voice agent triggers through the bridge, the Port OS interface that would carry it, and the Echo
implementation.

| Agent tool (bridge side) | Port OS interface (to define) | Body | Echo implementation | Status |
| --- | --- | --- | --- | --- |
| `screen_render` (create) | `generative-ui/show-surface` (canonical 1.0) | `{surfaceId, a2ui: [createSurface, ...]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_render` (update) | `generative-ui/update-surface` (canonical 1.0) | `{surfaceId, a2ui: [updateComponents or updateDataModel]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_close` | `generative-ui/close-surface` (canonical 1.0) | `{surfaceId}` | `A2ui::call_tool("screen_close")` | Implemented |
| (read back) | `generative-ui/get-surface` (canonical 1.0) | `{surfaceId?}` | the open surface in the A2UI store | Implemented |
| (catalog) | `generative-ui/get-components` (canonical 1.0) | `{}` | answered by Port OS from the declaration | Port OS |
| `show_emotion` | `facial-expression/show-expression` (1.0) | `{expression, durationMs?}` | `Faces::call`; `NEUTRAL` clears | Implemented |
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

Configuration: `catalogVersion` "1.0"; `catalogIds` the A2UI basic catalog and
`urn:portos:echo:a2ui:catalog:v1`; `maxPayloadBytes` 49152; `display` 1280x800 px, 960x600 dp, density 4/3, inset 0,
`viewingDistance` `ARM_LENGTH` (Port OS adds the value); `components` one descriptor per component, generated from
`echo_screen_contract::a2ui::component::NAMES` (`Map` only while a Maps key is set). Each descriptor's `properties`
pins `id` and `component` and admits the component's other fields; full per-property schemas need `JsonSchema`
derives on the screen contract's component types, a follow-up.

## facial-expression 1.0

`show-expression {expression, durationMs?}` with `expression` one of HAPPY, SAD, ANGRY, SURPRISED, LAUGHING, LOVE,
CONFUSED, SLEEPY, WINK, THINKING or NEUTRAL. The duration is clamped to 500 to 8000 ms, 4000 by default, as
`show_emotion` clamps it. NEUTRAL ends the current face early and returns to the live assistant state (`Faces::clear`,
trace `emotion.cleared`). A face the active pack does not draw is refused `NOT_SUPPORTED`, and one a card or mute holds
back is refused `BUSY`; the trace keeps `emotion.skipped` with the reason as the voice tool does. When a face a command
showed reaches its end, the bridge sends a plain state report `expression: {value: "NEUTRAL"}` with no `requestId`; a
face NEUTRAL ended reports nothing more. Configuration: `{supportedExpressions: [...]}`, all eleven, NEUTRAL last.

## Replies

| Reply | Claim |
| --- | --- |
| `show-surface`, `update-surface`, `close-surface`, `get-surface` | `surface: {surfaceId or null, visible, sequence, components, dataModel?, display}` |
| `show-expression` | `expression: {value}` with `sampledAtMs` |
| A face timing out (no `requestId`) | `expression: {value: "NEUTRAL"}` |
| A refusal | `error: {code, field?}`: `INVALID_REQUEST`, `NOT_FOUND`, `NOT_SUPPORTED`, `BUSY`, `NOT_READY`; `UNSUPPORTED_COMMAND` for other commands |

A surface reply is the surface the command left. A close answers the closed id, `visible` false, its last sequence and
no components; a later `get-surface` reads null and 0. `field` is a JSON Pointer (RFC 6901) into the command body, at
most 256 characters, filled in where the check knows the path: `/surfaceId`, `/a2ui`, `/a2ui/<i>`,
`/a2ui/<i>/<kind>`, `/a2ui/<i>/<kind>/surfaceId`, `/a2ui/<i>/<kind>/components/<j>` (a component the renderer refused),
an unknown body key, or `/expression` and `/durationMs`.

## What Port OS needs

- The generic route declaration that carries the capability list, and generic dispatch and replies, replacing the
  echo-show plugin's report claims.
- `GenerativeUiDisplay.viewingDistance` gains `ARM_LENGTH`.
- Shared types in portos-types for both interfaces' bodies, the reply claims, the error `field` and the capability
  list, so the Echo can drop its local copies in `echo_contracts::endpoint`.
- Full per-property component schemas need `JsonSchema` derives on the screen contract's component types (an Echo
  follow-up).
