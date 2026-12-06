---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 5
status: accepted
---

# A2UI 1.0 for agent-driven screen content

## Context

The owner asked for an image viewer, a map, a video viewer and "standard A2UI" on the Echo's screen
(`decisions.md`, 2026-12-02). Until now the screen draws only the closed `UiState` set of
[ADR 0004](0004-screen-contract.md), and the agent's one path to the screen is `ui.show_emotion`. The
[A2UI screen design](../design/2026-12-02-a2ui-screen.md) compares a `UiState` variant per card, agent-authored
HTML, and A2UI, and picks A2UI.

## Decision

The screen speaks [A2UI](https://a2ui.org) version 1.0, unchanged, next to the existing frames. `UiState` does
not change.

- **Wire.** The bridge sends each agent-to-renderer message (`createSurface`, `updateComponents`,
  `updateDataModel`, `deleteSurface`, `callRendererFunction`) as one named `a2ui` SSE event on `/events`, only to
  streams that opt in with `a2ui=1`. The page posts each renderer-to-agent message (`action`,
  `rendererFunctionResponse`, `error`) to `/a2ui/actions`. `callAgentFunction` and `agentFunctionResponse` are
  refused: the bridge runs no agent function.
- **Catalogs.** The page registers two catalogs and no other. A2UI's basic catalog
  (`https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json`), all 18 components, with every function
  except `openUrl`, which is not registered because the screen's top frame never navigates. Ours,
  `urn:portos:echo:a2ui:catalog:v1` (an identifier, never fetched), adds `Gallery`, `Map` and `WebVideo` and the
  renderer functions `gallery.next`, `gallery.previous`, `media.pause` and `media.play`.
- **Types.** `echo_screen_contract::a2ui` types every envelope and every component of both catalogs, field for
  field, and refuses unknown fields, unknown message kinds, unknown component names (naming the component's id)
  and any version but `"1.0"`. This departs from the rest of the crate, which ignores unknown object fields,
  because the agent writes these messages and its mistakes should come back to it.
- **Send-time checks.** `a2ui::validate::check` runs before the bridge sends a message. A component must belong
  to the catalog it names (or the surface's default); every `@call` must name a registered function; picture,
  video and audio URLs written as literals are `https`; component ids are unique within a message; a `Map` is
  refused when no Maps key is configured. A refusal names the component id or function and never a value, so it
  can go back to the model and into a trace.
- **Page reports.** The page reports what it did with A2UI `action` messages whose names start with `echo.`:
  `echo.rendered`, `echo.close`, `echo.media` (`playing`, `paused`, `resumed`, `ended`) and `echo.gallery`
  (`index`). The bridge handles them and never passes them to a model; an agent-authored action may not use the
  prefix. The page's own error codes are `EMBED_REFUSED` and `RENDER_FAILED`. Amended 2026-12-05 (owner): a
  `createSurface` may ask where it sits with `metadata.extensions.echo_placement` (`side`, `full` or `auto`,
  checked at send time), and the page answers with `echo.placed` (`side`, `full`, `overflow` or `no_slot`, with what it
  measured for the trace).
- **Schemas.** The published A2UI 1.0 JSON schemas are the wire's schema. The crate does not generate its own
  schema snapshots for these types; the page validates with `@a2ui/web_core`, which carries the same schemas.

The page's runtime dependencies (`@a2ui/web_core`, `@a2ui/lit`, Lit) and the Google Maps loader are recorded
with the page change that adds them.

## Consequences

- A new card is a catalog entry, not a `UiState` variant; the catalog is still closed and validated on both ends.
- A2UI's version moves on its own schedule. A version other than 1.0 is a new contract change.
- The contract keeps no network or runtime dependency (`rules.md`, layering): the module uses only `serde` and
  `serde_json`.

## Page dependencies (amendment, 2026-12-03)

The page renderer adds three runtime dependencies to `web/screen`, bundled into `screen.js` at build time:
`@a2ui/web_core` (the message processor, validation and the basic catalog's elements) and `@a2ui/lit` (the
`a2ui-surface` element), both Apache-2.0, and `lit` (BSD-3-Clause). They bring the rest of the Lit family
(`lit-html`, `lit-element`, `@lit/reactive-element`, `@lit/context`, `@lit-labs/signals`,
`@lit-labs/ssr-dom-shim`; BSD-3-Clause), `signal-polyfill` (Apache-2.0), `signal-utils`, `@preact/signals-core`,
`zod`, `validate-color` and `@types/trusted-types` (MIT) and `zod-to-json-schema` (ISC). All are permissive. Owner
(2026-11-21): no version pins; `package.json` names lower bounds and `package-lock.json` records the
versions built. The Google Maps loader is recorded with the `Map` component (design step 6).
