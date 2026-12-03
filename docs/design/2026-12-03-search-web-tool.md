---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 3
status: proposed; owner chose the direct endpoint on 2026-12-03; waits for B1
---

# A bridge-owned web search tool

The delegated runner should be able to search on `gpt-6.2-sol`, so that it can use the Ultrafast tier. Today
neither works on the Echo. This note proposes a search tool owned by the bridge. It calls OpenAI's search
endpoint directly instead of through Codex's reserved `web.run`.

## 1. What the trace shows

Measured on the Echo on 2026-12-03 from the last 37 voice runs (update 3, Codex 0.173.0). The table has
timings only.

| Stage | Median | Range |
|---|---|---|
| Delegated turn, `delegation.created` to `delegation.resolved` | 9.5 s | 2.1–16.1 s |
| Model step before the first tool call | 3.4 s | 1.5–5.7 s |
| Model step between tool calls | 3.2 s | 1.7–5.2 s |
| Model step after the last tool call | 3.2 s | 1.6–6.9 s |
| Port OS `control` / `endpoint_query` tool time | 0.05–0.5 s | — |

The model steps cost the time, not the tools. The runner is `gpt-6.1-sol` at `low` effort.

**Ultrafast is never served.** All 8 `call.service_tier_downgraded` rows read `ultrafast → default`. The
account's model catalog (`models_cache.json` in the Codex home) lists `ultrafast` only for `gpt-6.2-sol`.
Every other gpt-6 model lists only `priority`. Codex drops a tier the catalog does not list to `default`
without an error (`core/src/session/model_catalog_settings.rs`). `docs/configuration.md` still says
`gpt-6.1-sol` and `gpt-6-astra` take Ultrafast; that is now wrong.

**`gpt-6.2-*` cannot search through Codex on the Echo.** The 2026-11-21 decision has the details. Every catalog
model is code-mode-only, and the Echo runs without the V8 code-mode host. So `web` is declared as a direct
namespace. `gpt-6.2-sol` refuses a direct `web.run` with HTTP 400 ("web.run is reserved ... must match the
configured schema"). B1 does not change this: the single-binary plan leaves code mode out (section 3.2).

## 2. How `web.run` works

`web.run` is a client tool. Codex declares it and runs it in the app server (`codex-rs/ext/web-search`). Its
executor posts to the provider's `alpha/search` endpoint through `codex_api::SearchClient`, with the account's
credentials. The request carries:

- the session id;
- the model;
- the recent conversation as `input`;
- `commands`: search, open, find, and others.

The search itself runs at OpenAI. The 400 comes from the model API's reservation of the name `web.run`, not
from the search endpoint.

## 3. Proposal

Declare a bridge tool, `functions.search_web`, to the runner thread as a dynamic tool. It must not use the
reserved name. When the model calls it, the bridge calls `alpha/search` itself and returns the formatted
results.

- **Executor.** It lives in the embedded-Codex crate (`echo-codex-embed`). It uses the public
  `codex_api::SearchClient`, `SearchRequest` and `SearchCommands` from the linked Codex release, so the bridge
  does not copy the protocol.
- **Credentials.** The executor uses the in-process app server's auth manager and provider. It never reads
  `auth.json` itself and never runs a second token refresher; two refreshers rotating one refresh token would
  sign the Echo out. This is why the tool waits for B1. There is no pre-B1 variant.
- **Schema.** A subset of `SearchCommands` that a voice turn needs: `search_query`, `open` and `find`. Later
  slices may add `weather`, `finance` and `sports`, which the endpoint also serves.
- **Request.**
  - `id` is the runner thread id.
  - `model` is the delegate model.
  - `input` is the call's query text, not the conversation history. This sends less than `web.run` does.
    Send the history only if a T5 shows the endpoint needs it.
- **Output.** Titles, URLs and snippets, capped at a fixed size, in the shape Codex's own formatter gives the
  model. A failed call returns a short error to the model, and the turn continues.
- **Trace.** Add `delegation.tool` rows with name, duration, status and result count only, and never query or
  result text. This is the same rule as the other tools.
- **When it is declared.** Only when search is enabled and the delegate model refuses a direct `web.run`
  (`gpt-6.2-*`). For those models `web` is left out of the direct namespaces. `gpt-6.1-sol` keeps Codex's
  `web.run`, so search behaves the same as today if the endpoint refuses our calls. Using one path for every
  model is a later change, after T5. Neither step changes a contract or a setting.
- **Then the default moves.** After T5 passes, the default delegate becomes `gpt-6.2-sol` with
  `delegate_speed = "ultrafast"` (coordinator's pick, owner-delegated). The configuration doc's Ultrafast model
  list is corrected in the same change.

## 4. Risks

- `alpha/search` is undocumented, and OpenAI can change or restrict it. **Fallback:** a nested runner thread
  on `gpt-6.1-sol` with direct `web` answers the query. It costs one more model step on search turns only.
- The endpoint may refuse calls that do not look like Codex's own tool. The first T5 call settles this before
  anything else is built on it.
- Ultrafast costs about six times the standard rate. The owner already chose Ultrafast as the runner speed.

## 5. Acceptance

- **T3.** A fake search endpoint proves all of the following:
  - the tool is declared only for `gpt-6.2-*` with search on, and `web` is then absent from the direct
    namespaces;
  - the request carries the thread id, the model and only the query text;
  - output is capped, and a refused or failed search returns an error to the model without failing the turn;
  - trace rows hold no query or result text;
  - the executor uses the app server's auth manager; no second refresher exists.
- **T5 on the Echo**, after B1, with `gpt-6.2-sol` and `ultrafast`:
  - a delegated web-search answer plays;
  - one `search_web` call completes;
  - no `call.service_tier_downgraded` row is written;
  - the median model step, measured the same way as section 1, is reported against the 3.2 s baseline.

## 6. Order

1. B1 lands: Codex in-process, PR #450 and the slices after it, one PR at a time.
2. A one-call T5 probe of `alpha/search` through the in-process auth.
3. The tool, behind the `gpt-6.2-*` condition, with its T3 tests.
4. The T5 above, then the default delegate change.
