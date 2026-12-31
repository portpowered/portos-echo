---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 31
status: implemented on the Echo side; deploy waits on Port OS's pilot change and the owner's go-ahead
---

# The Echo as a generic Port OS Device route

Owner (2026-12-05): "we want all functionality to be directly testable via the websocket connection so that you
don't rely on the agent", and "the portos side should have interfaces that are implemented by the endpoint". Port OS
decided the Echo is a generic Port OS Device route (the `portos-device` plugin
`port1/systems/zero/plugins/ba3ab3a3-c7ea-4eaa-90a7-4ecd28fe856f`), not a bespoke echo-show plugin. The echo-show
plugin and its `report-state` envelope are retired. A command runs the same bridge code the voice agent's tool runs,
so it leaves the same trace rows and the same page messages, and a render or a face can be checked on the device
without a voice turn.

## Pairing

`pluginAuthenticationData` is `{deviceId, deviceName?, model?}`, `deviceId` being the per-install UUID the
registration record keeps. It carries no capabilities; the route declaration does.

## The route declaration

After pairing's token refresh and before the bridge reports ready, the bridge sends one `route-discovery-report` to
`POST /messages` with an `Idempotency-Key` (the gateway outbox's, kept across retries): `{header: {namespace:
"port1/systems/zero/capability-interfaces/route-discovery", name: "route-discovery-report", version: "1.0", id}, target:
{type: ROUTE, value: deviceId}, payload: {routes: [route]}}` with

```json
{"associatedPluginRouteId": "<deviceId>", "externalId": "<deviceId>", "pluginProfileId": "device",
 "name": {"type": "PLAIN", "value": "<device name>"}, "ontologicalTypes": ["VOICE_ASSISTANT"],
 "manufacturer": {"type": "PLAIN", "value": "Amazon"}, "model": {"type": "PLAIN", "value": "<model>"},
 "interfaces": [{"name", "version": "1.0", "configuration?"}]}
```

A websocket plugin endpoint has no default capabilities: it declares the interfaces it supports, and Port OS sends a
command or admits an event only for an interface the route lists. The Echo is a `VOICE_ASSISTANT`; the display is a
capability (`generative-ui`, `facial-expression`), not a type. The route names the generic `device` profile
(`wire::PLUGIN_PROFILE_ID`, the one constant), which Port OS defines in portos-monolith PR 2860: an upper bound that
allows every interface and type the Port OS Device plugin knows and implies no interface. Each interface leaves out
`messages` and `attributes`, so the route answers the interface's full set.

Interfaces, in order: `speaker`, `snapshot`, `assistant-session`, `generative-ui`, `facial-expression` (the last two
only with a screen), `connectivity`. `name` is the canonical id, `port1/systems/zero/capability-interfaces/<name>`,
version "1.0"; an interface the Echo does not implement is left out. Only `generative-ui` and `facial-expression` carry
a configuration. Built by `bridge_endpoint::commands::capabilities` and
`echo_contracts::endpoint::wire::declaration`; sent by `bridge_endpoint::transport::declaration`.

Bounds, checked before sending (`wire::declaration_within_bounds`, unit-tested against the builder): the route id
matches `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`; each interface once; the generative-ui configuration within Port
OS's bounds (catalog version 1.0, 1 to 8 catalog ids, `maxPayloadBytes` at least 1, a display with positive sizes,
distinct `supportedComponents` names); distinct supported expressions; at most 64 KiB for the whole message. A
declaration out of bounds is not sent and is traced `endpoint.declared {outcome: refused}`.

Re-declaring: the bridge hashes the auth link id and the encoded declaration (SHA-256) and keeps the hash of the
accepted one in `portos-endpoint/route.json`, next to the registration record. On each gateway connect it rebuilds
the declaration and sends it only when the hash differs (a new pairing, a rename, a Maps key appearing or going). The
trace row is `endpoint.declared {outcome, interfaces}`, `outcome` one of `accepted`, `unchanged`, `refused`,
`unsaved` (accepted but the hash write failed; it is sent again next connect), `unrouted` (404) or `expired`. The
declaration never rides in an attribute report.

## How a command reaches the Echo

A command is the unchanged gateway frame:
`{header: {namespace: "port1/systems/zero/capability-interfaces/<interface>", name, version: "1.0", id}, body,
context: {deviceId, sentAt}}`. The bridge keeps its internal `Report` model; `wire::message(route, &report)` turns
each report into one wire message, so the encoding is in one place. Every command is audited as `endpoint.command
{name, code, duration_ms}`. The interface, message and attribute names live in `echo_contracts::endpoint`, so a
rename is one edit.

## Replies, state and events

A reply goes to `/messages` with `context.correlationToken` set to the command's `header.id`:

| Command | Reply message | Payload |
| --- | --- | --- |
| `speaker/set-volume`, `adjust-volume`, `set-mute` | `control-routes-provider/attribute-report` | the resulting `volume` and `muted` |
| `snapshot/get-snapshot` | `snapshot/get-snapshot-response` | `{image: {mimeType: "image/jpeg", width, height, data}, timeOfSample}` |
| `assistant-session/start-session` | `assistant-session/start-session-response` | `{sessionId, state, delivery}`, with `STARTED` for an admitted start and `DELIVERED` for delivery into a live session |
| `assistant-session/end-session` | `assistant-session/end-session-response` | the end reply |
| `generative-ui/show-surface`, `update-surface`, `close-surface`, `get-surface` | `generative-ui/get-surface-response` | the surface the command left |
| `generative-ui/get-components` | `generative-ui/get-components-response` | answered by the Echo from its catalog |
| `facial-expression/show-expression` | `control-routes-provider/attribute-report` | `expression` |
| any refusal | `control-routes-provider/error-dispatch` | `{error: {type, family, code, message}}` |

State and events carry no correlation token: an `attribute-report` of `volume`, `muted`, `assistant-session` `state`,
`session-id` and `origin`, and `expression` (a face a command showed reaching its end reports `NEUTRAL`), and the
`assistant-session/session-ended` event, which Port OS admits only because the route lists `assistant-session`. An
attribute is `{namespace, name, value: {"value": ...}, timeOfSample}`. No report lists `unavailableAttributes` (Port OS
takes them only on a correlated read): an attribute the Echo cannot observe is left out, so `session-id` and `origin`
go only while a session is active, and `state` stays the truth. Reachability is not reported: Port OS derives it from
the device gateway connection.

### Error table

The reason code stays the bridge's own; one table (`wire::ERRORS`) maps it to the dispatch `type`, `family` and a
fixed `message`. An unknown code maps to `PROVIDER_INTERNAL_ERROR` / `PROVIDER_BAD_RESPONSE`. Port OS's host decodes
the body as exactly `{"error": PluginDispatchError}` (`details` is the only optional key), rejects unknown fields,
and refuses an error without a non-empty `code` and `message` or with an inconsistent `type`/`family` pair. A
provider type takes its provider family: `PROVIDER_SERVICE_UNAVAILABLE` pairs with `PROVIDER_UNAVAILABLE`.

| Code | type | family |
| --- | --- | --- |
| `BUSY`, `CAMERA_BUSY` | `ENDPOINT_BUSY` | `ENDPOINT_STATE_CONFLICT` |
| `MUTED`, `DISABLED`, `SHUTTERED`, `CAMERA_MUTED` | `NOT_SUPPORTED_IN_CURRENT_MODE` | `ENDPOINT_STATE_CONFLICT` |
| `NOT_READY` | `PROVIDER_SERVICE_UNAVAILABLE` | `PROVIDER_UNAVAILABLE` |
| `INVALID_REQUEST` | `INVALID_VALUE` | `REQUEST_INVALID` |
| `NOT_FOUND` | `ENDPOINT_UNREACHABLE` | `ENDPOINT_NOT_FOUND` |
| `NOT_SUPPORTED`, `UNSUPPORTED_COMMAND` | `INVALID_DIRECTIVE` | `REQUEST_INVALID` |
| `TIMEOUT` | `PROVIDER_TIMEOUT` | `PROVIDER_TIMEOUT` |
| `CAMERA_ERROR` | `PROVIDER_INTERNAL_ERROR` | `PROVIDER_BAD_RESPONSE` |

For an `INVALID_REQUEST`, `message` holds what the check knows of two parts, with a colon and a space between them:

- the refused field's JSON Pointer (RFC 6901, at most 256 characters), for example
  `/a2ui/1/updateComponents/components/2`, an unknown body key or `/expression`;
- what is wrong there (at most 512 characters). It names keys, component ids and names, and expected types.

When a start is refused because another session holds the Echo, `message` is `sessionId=<id> origin=<origin>`. In
every other case it is the code's fixed text from `wire::ERRORS`. It never holds the content a body shows.

A surface reply is `{surfaceId or null, visible, sequence, components, dataModel?, display}`, the surface the command
left. A close answers the closed id, `visible` false, its last sequence and no components; a later `get-surface` reads
null and 0.

## Inventory

Each tool the voice agent triggers through the bridge, the Port OS interface that would carry it, and the Echo
implementation.

| Agent tool (bridge side) | Port OS interface (to define) | Body | Echo implementation | Status |
| --- | --- | --- | --- | --- |
| `screen_render` (create) | `generative-ui/show-surface` (canonical 1.0) | `{surfaceId, a2ui: [createSurface, ...]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_render` (update) | `generative-ui/update-surface` (canonical 1.0) | `{surfaceId, a2ui: [updateComponents or updateDataModel]}` | `A2ui::call_tool("screen_render")` | Implemented |
| `screen_close` | `generative-ui/close-surface` (canonical 1.0) | `{surfaceId}` | `A2ui::call_tool("screen_close")` | Implemented |
| (read back) | `generative-ui/get-surface` (canonical 1.0) | `{surfaceId?}` | the open surface in the A2UI store | Implemented |
| (catalog) | `generative-ui/get-components` (canonical 1.0) | `{}` | the catalogs' descriptors | Implemented |
| `show_emotion` | `facial-expression/show-expression` (1.0) | `{expression, durationMs?}` | `Faces::call`; `NEUTRAL` clears | Implemented |
| `screen_control` | `generative-ui/control-surface` or a media interface | `{action}`: next, previous, pause, play, scroll | `A2ui::call_tool("screen_control")` | Follow-up |
| `maps_route` | `generative-ui/show-surface` with a `Map`, or a `maps` interface | `{origin, destination, mode}` | `A2ui::call_tool("maps_route")` | Follow-up |
| `read_skill` | none: a runner prompt aid with no device effect | | | Not needed |
| `extend_session`, `end_session` | `assistant-session/end-session` (exists) | `{sessionId}` | the session owner | Exists for end; extend is a follow-up |
| `ask_muse` | a `muse` interface | `{request}` | the in-process Muse link | Follow-up |
| `list_connections`, `connect_service`, `connect_status`, `cancel_connect`, `disconnect_service`, `set_connection_approval` | a `connections` interface | the tools' own arguments | the call's connection session | Follow-up |
| Speaker volume and output mute | `speaker/set-volume`, `adjust-volume`, `set-mute` (exist) | `{volume}`, `{volumeDelta}`, `{mute}` | the voice session's speaker link | Exists |
| Snapshot of this Echo (Port OS MCP `get-snapshot`) | `snapshot/get-snapshot` (1.0) | `{}` | Endpoint camera returns a JPEG. The delegate's local snapshot result adds `path` and `url` when saved in `<home>/media/photos/`. | Implemented |
| Show, edit or upload a saved photo | `generative-ui/show-surface` for display | A2UI `Image` uses `/media/photos/<name>` or `/media/images/<name>`. `image_gen` edits the latest thread image and `upload_file` sends an allowed local file. | Paired, read-only screen routes and delegate tools | Implemented |
| Remote start | `assistant-session/start-session` (1.0) | `{reason, initialText?, listen?, context?, whenActive?}` | Wake inbox starts the call or delivers text to the live one | Implemented |
| Captions | a `captions` interface | `{enabled}` | the caption scope | Follow-up |
| Durable timers and schedules | `reminders-provider` (1.0) | `list-reminders`, `create-reminder`, `update-reminder`, `delete-reminder` | The bridge projects durable `portos-cron` entries into list `echo`. Create arms a one-shot timer. The delegate can also arm schedules with `set_schedule`. | Implemented |
| Session loops and watches | Local `start_loop`, `stop_loop` and `watch` tools | Loop cadence or watch condition and timeout | The session owns them. `list_wakes` and `cancel_wake` cover both lifetimes. Ending the session clears loops and watches. | Implemented |

`context` is an optional JSON object limited to 8192 bytes in compact JSON. `whenActive` accepts `DELIVER`
(the default) or `REFUSE`. `STARTED` denotes an admitted start and `DELIVERED` denotes text accepted for the
live session at its next safe turn boundary. A live request with `REFUSE` or without text returns `BUSY`.
Port OS authorization governs control on the linked route.

Reminders expose the durable wake's label as `title`, prompt as `notes` and next fire as `dueDate`. Update and
delete require the latest `revision`. A stale revision returns `STALE_REVISION`. Update can change `notes` or
the next `dueDate`. A due date at or before the bridge clock makes the entry due now. Rescheduling one
occurrence of a schedule preserves its cron cadence. See [wake configuration](../configuration.md#wakes-and-scheduling)
and the [paired photo workflow](../configuration.md#show-edit-or-upload-a-photo).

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
`viewingDistance` `ARM_LENGTH`, not `TEN_FOOT`: the Echo Show is a counter-top screen of about 8 inches, read
from a step or two away while cooking or passing, never from a sofa across a room, so it needs the close-up layout's
denser text rather than a TV's large, sparse screens; `supportedComponents` the component names, generated from
`echo_screen_contract::a2ui::component::NAMES` (`Map` only while a Maps key is set): 21, or 20 without a key. The
declaration lists names only. The full descriptors come back only from `get-components` (body `{}`), which the Echo
answers itself: `{catalogVersion, catalogIds, maxPayloadBytes, display, components: [descriptor]}`. Each
descriptor's `properties` pins `id` and `component` and admits the component's other fields; full per-property
schemas need `JsonSchema` derives on the screen contract's component types, a follow-up.

## facial-expression 1.0

`show-expression {"expression": "HAPPY", "durationMs": 500..8000}` (`durationMs` optional) with `expression` one
of HAPPY, SAD, ANGRY, SURPRISED, LAUGHING, LOVE,
CONFUSED, SLEEPY, WINK, THINKING or NEUTRAL. The duration is clamped to 500 to 8000 ms, 4000 by default, as
`show_emotion` clamps it. NEUTRAL ends the current face early and returns to the live assistant state (`Faces::clear`,
trace `emotion.cleared`). A face the active pack does not draw is refused `NOT_SUPPORTED`, and one a card or mute holds
back is refused `BUSY`; the trace keeps `emotion.skipped` with the reason as the voice tool does. When a face a command
showed reaches its end, the bridge sends an uncorrelated attribute report `expression` `{"value": "NEUTRAL"}`; a face
NEUTRAL ended reports nothing more. A command answers with the correlated attribute report `expression`
`{"value": "HAPPY"}`. Configuration: `{supportedExpressions: [...]}`, only the faces the active pack draws, NEUTRAL
last; Port OS refuses an undeclared face with 422, so a pack change that adds or drops a face re-sends the declaration.

## Migration from echo-show

The bridge detects an echo-show pairing by a `route.json` without `pluginId`. It never deletes the old record. The
steps:

1. Back up: the bridge copies `portos-endpoint/registration.json` to `registration.echo-show.json` once, records the
   sign-in it was paired under in `route.json`, and clears the installation, keeping the deviceId (a renewal would
   carry the old auth link, so the old link cannot be reused).
2. Start sign-in: the endpoint shows **Link** (`endpoint.sign_in_required`) until a different sign-in commits; an
   install under the already-bound sign-in would be refused 409.
3. The owner approves the fresh device-code sign-in in Port OS. Never us.
4. Exchange: the bridge pairs for the Port OS Device plugin with `{deviceId, deviceName, model}` and records
   `pluginId` in `route.json`.
5. Refresh: the bridge refreshes the endpoint access token.
6. Reconnect: the bridge opens the gateway websocket for the new auth link.
7. Declare: the bridge sends the route declaration and keeps the accepted hash.
8. Verify the round trips: speaker, snapshot, start and end session, a surface, get-components and a face, each
   answered with its declared response and correlation token; then the state reports.
9. Delete the echo-show link in Port OS, only with the owner's OK.

Rollback: reinstall the previous bundle and restore the state snapshot taken before the install (it holds
`registration.json` as echo-show paired it; `registration.echo-show.json` is the same record).

Nothing deploys until Port OS has its change on pilot and the owner says go.

## Deviations and caveats

- `manufacturer` and `model` are `{type: PLAIN, value}` as `name` is. `macAddresses` is omitted: it is not in the
  route schema and the bridge does not know the Echo's MAC.
- portos-device's `Outbox::deliver` reports any 2xx or 4xx answer as `Answered`, so a declaration Port OS refuses with
  a 4xx is still recorded as accepted and not sent again until the declaration changes. Port OS's `deliver` would need
  to tell them apart.
- The declaration is checked on each gateway connect, not when a Maps key changes while connected.

## What Port OS and portos-rs need

- The pinned portos-rs mock (`portos-auth` and `portos-device` feature `mock`) still hard-codes echo-show: its exchange
  accepts only the echo-show plugin id (any other answers 400), its report decoder takes only the echo-show
  `report-state` envelope, and it correlates replies and faults on `payload.requestId`. The bridge's endpoint T3
  suites pair through it, so they fail until portos-rs ships a generic mock: an exchange that accepts the Port OS
  Device plugin id; a decoder for `attribute-report`, `error-dispatch`, the declared responses, `session-ended` and
  `route-discovery-report`; correlation, open requests and `message_faults` keyed by `context.correlationToken`; and a
  pin bump here. The T3 helpers that still read `payload.requestId` and `report-state` (`setup_tests`,
  `voice_tests`, `snapshot/journey`, `snapshot/witness`, `snapshot/http_peer`'s timeout probe, the speaker
  witnesses) move with that bump. portos-rs's production code has no echo-show specifics.
- `GenerativeUiDisplay.viewingDistance` gains `ARM_LENGTH`.
- Shared types in portos-types for both interfaces' bodies, the declaration and the error dispatch, so the Echo can
  drop its local copies in `echo_contracts::endpoint`.
- Full per-property component schemas need `JsonSchema` derives on the screen contract's component types (an Echo
  follow-up).
