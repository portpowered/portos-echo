---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: device-side part approved by the owner (2026-12-02); ChatGPT-connector source, Port OS QR, on-screen results and the look check proposed 2026-12-04 at the owner's request, pending the owner's review; plan in docs/superpowers/plans/2026-12-02-mcp-connections.md
---

# Connections: MCP servers on the Echo, set up by voice

Owner (2026-12-02): enable custom MCPs on the Echo, "able to do things like look up files in notion and whatever".
The screen shows the OAuth/SSO sign-in, the bridge handles token refresh, and "the registered mcps would have to be
enumerated and listable by the agent". Setup is agentic: "the voice agent [should] be able to enumerate the MCPs it
can support and like render them and generate the QR in line on the primary page", so "the user can mostly just
talk without going to a config page". Connections are "config based as much as possible", starting from "a curated
list". The owner chose to finish sign-in on a phone through a QR code, and chose Codex's MCP client to run the
connections ("since that works easier"). Then: "we can't use a cloud relay, we have to work device side only".

Owner (2026-12-04): customers should "enable MCPs more generically": ask the Echo to "register the portos-mcp and
have it pop up the corresponding qr code, and do similarly for notion and gmail and others". Asked whether
connectors registered in ChatGPT could work as well, the owner chose to revise this design to add them as a second
source ("Yes, revise design"). The owner also asked whether the screen can show what these services return ("if we
ask it to show emails or whatever, does the current device side a2ui functionality have sufficient coverage"), and
that "as part of the plan we validate that the outputs are aesthetically pleasing".

The [implementation plan](../superpowers/plans/2026-12-02-mcp-connections.md) changes seven details of the
device-side source: runner-only tools, a fixed firewall rule, `approve`/`read_only` with the spoken-yes mode
deferred, disconnect without a Codex logout, cancel through Codex's listener, a `connect_status` tool, and the
session waiting for the phone. Its section "Changes from the spec" is the authority until its last task folds them
in here.

A *connection* in this document is one service the user can reach through the Echo's agent. It comes from one of
three **sources** (section 4.1): a ChatGPT connector, a device-side MCP server, or Port OS.

## 1. Goals, non-goals, anti-goals

Goals:

- The user says "what can you connect to?", "connect Gmail", "connect Port OS", "what's connected?" and
  "disconnect Notion", and the agent does it. No Settings page or PC is needed.
- Every connect puts a QR code on the home page. The user scans it, finishes on the phone (SSO included), and the
  Echo says the connection is ready.
- Once connected, the delegated runner can use the service's tools ("find my Notion page about the trip", "read my
  latest emails").
- The runner can show what it found on the screen (an email list, one email, a page, a day's calendar), and those
  screens look good: they pass the look check of section 4.9.
- Tokens refresh without the user. A connection that needs signing in again is reported by voice and on the list,
  and "connect …" again fixes it.
- Connections are config: ChatGPT's connector directory, a curated device-side catalog that ships with the bridge,
  and servers the agent adds by URL.

Non-goals (for this design):

- Signing in on the Echo's own screen. Google refuses OAuth inside embedded WebViews, and the screen app cannot
  reach the internet (the boot firewall lets only gid 3990 out).
- Signing in on a PC through `echo-setup`.
- Stdio MCP servers (single-binary plan: a stdio server written for Node does not run on the Echo).
- Searching the public MCP Registry. A later step can add it.
- Linking or unlinking a ChatGPT connector from the Echo itself. ChatGPT offers no API for it; the phone does it.
- Moving Port OS onto Codex's MCP client.
- Rendering email HTML. Email bodies are shown as plain text.

Anti-goals (a failure even if it works):

- Device-side tokens or refresh tokens leave the Echo, other than in the bridge's own last-good backups.
- Any party other than the phone, the Echo, ChatGPT (for its own connectors) and an MCP server's own authorization
  server takes part in a sign-in. No relay of ours exists.
- The callback port is reachable from the network when no device-side sign-in is waiting.
- The agent reads a secret, token or URL with a secret in it aloud, or a secret lands in the repository, a trace
  or a log.
- An email body, a page body or another connected service's content lands in a trace, a log or the repository.
- A remote image inside an email loads on the Echo (tracking pixels).
- Connecting needs a config page or a PC.
- A screen of connection results that overflows, clips, overlaps the face or is unreadable across the room.

## 2. Approaches considered

| | Approach | Trade-off | Verdict |
| --- | --- | --- | --- |
| A | The bridge owns it all: a generic OAuth module beside `echo-mcp-auth`, a server registry, a multi-server `echo-mcp-client` | One policy, trace and allowlist path. But it is new OAuth code of ours, and `echo-mcp-client` needs `Mcp-Session-Id` support first | Fallback if B fails its gate |
| B | **Codex's MCP client runs each device-side server** (`mcp_servers` in the app server's config; `mcpServer/oauth/login`; Codex stores and refreshes tokens) | Reuses Codex's OAuth, DCR, refresh, sessions, tool search and approvals. Needs DCR or a public client id, an HTTPS callback on the Echo, and the phone on the Echo's Wi-Fi. Gmail is out of reach: Google has no DCR and Gmail scopes need Google's restricted-scope review | **Chosen by the owner** (2026-12-02); second source |
| C | The bridge signs in, then hands Codex a fixed bearer token | Simple, but Codex reads the token at start, so each refresh means restarting the app server | Not chosen |
| D | **ChatGPT connectors through Codex's built-in `codex_apps` server** (`features.apps`): the user links a connector in ChatGPT on the phone; the Echo's Codex, signed in to the same ChatGPT account, calls its tools | No callback, certificate, Wi-Fi rule or DCR. Gmail, Google Calendar, Drive, Notion and the rest of ChatGPT's directory work. Tokens live at OpenAI, not on the Echo; needs ChatGPT sign-in (not API-key mode); linking happens in ChatGPT | **First source** (owner, 2026-12-04: "Yes, revise design"), pending the owner's review |

D and B sit behind the same agent tools. D is tried first for any service in ChatGPT's directory; B covers services
ChatGPT does not offer and any MCP URL the user names. Port OS stays bridge-owned (section 4.1).

This supersedes, for connections only, the 2026-11-16 decision that Codex's config has no MCP servers, and the
B1-era launch override `features.apps = false`. Port OS keeps that rule: it stays a bridge-owned client through
`echo-mcp-client`, with its own grant, allowlist and confirmation policy.

## 3. What Codex already gives us

### 3.1 Device-side servers

Read from `openai/codex` at `rust-v0.173.0` (`codex-rs/`), read only:

- Per-server config (`config/src/mcp_types.rs`): `url`, `scopes`, `oauth_resource`, `enabled_tools`,
  `disabled_tools`, `default_tools_approval_mode` (`auto`, `prompt`, `writes`, `approve`), and an `oauth` table with
  `client_id`, `client_secret` and `callback_url`. Global keys: `mcp_oauth_callback_url`,
  `mcp_oauth_callback_port`, `mcp_oauth_credentials_store` (`config/src/config_toml.rs`).
- A callback URL that is not loopback is used as the `redirect_uri` as given. The local listener waits for the
  callback on the configured port, on the path of that URL, bound to all interfaces
  (`rmcp-client/src/perform_oauth_login.rs`, `resolve_redirect_uri`, `callback_bind_host`).
- Mix-up protection (`rmcp-client/src/oauth_callback.rs`): if the authorization server supports `iss` in the
  response, one shared callback URL is used; otherwise Codex appends a per-server id (a hash of the server URL) as
  the last path segment.
- Client registration (`rmcp-client/src/oauth_client_registration.rs`): `auto` prefers CIMD and falls back to DCR.
  Codex's CIMD is a ChatGPT-hosted document that requires a loopback callback, so it cannot be used with a phone.
  Device-side connections use **DCR**, or a fixed `oauth.client_id` from the catalog when a server has no DCR.
- App server (`app-server/README.md`): `mcpServer/oauth/login` takes a configured server's `name` and returns
  `authorizationUrl`; `mcpServer/oauthLogin/completed` reports the result by `loginId`; `mcpServerStatus/list`
  reports each server's state and capabilities; `config/mcpServer/reload` reloads config. A fresh thread uses a
  saved grant.
- The CLI's `codex mcp add | list | get | remove | login | logout` edits `config.toml` and runs the same OAuth with
  a loopback callback. The app server has no logout.

### 3.2 ChatGPT connectors (`codex_apps`)

Read from `rust-v0.174.0` (the release `codex.release` pins), read only:

- **The server.** With `features.apps` on (Stable, default on) and ChatGPT auth (`uses_codex_backend`), Codex adds
  an MCP server named `codex_apps` at `https://chatgpt.com/backend-api/ps/mcp`, authorized with the ChatGPT token
  and `chatgpt-account-id` (`core/src/mcp.rs`, `codex-mcp/src/mcp/mod.rs`). API-key auth never gets it. A thread
  started with session isolation or with MCP servers disabled does not get it either (`core/src/mcp.rs`), and
  `[orchestrator.mcp].enabled` (default true) gates it per turn.
- **Tool names.** Each linked connector is its own namespace, `mcp__codex_apps__<connector>` (the connector name
  lowercased, non-alphanumerics as `_`; a hash suffix on collision), for example `mcp__codex_apps__gmail`
  (`codex-mcp/src/codex_apps.rs`, `codex-mcp/src/tools.rs`).
- **Code mode.** `features.code_mode.direct_only_tool_namespaces` is an exact match with no wildcard
  (`core/src/tools/spec_plan.rs`). Each connector's namespace must be listed for its tools to be called directly.
  Listed namespaces lose deferred loading; `tool_search` lives in `functions`, which the Echo already lists.
- **App server.** `app/list {forceRefetch}` returns ChatGPT's directory as `AppInfo` with `installUrl` (a
  `https://chatgpt.com/apps/<slug>/<id>` link) and `isAccessible` (linked for this account). `app/read` returns
  metadata and tool summaries. `app/installed {threadId, forceRefresh}` lists linked apps with their `runtimeName`
  and refreshes a live thread's `codex_apps` tools. `app/list/updated` notifies changes. There is no method that
  links an app: only the URL, for a browser.
- **Freshness.** The directory and accessible-app caches live 3600 s. `forceRefetch` bypasses both; `codex_apps`
  ignores `tools/list_changed`.
- **Approvals.** `[apps._default]` and `[apps.<id>]` take `enabled`, `default_tools_approval_mode`,
  `destructive_enabled`, `open_world_enabled` and per-tool overrides (`config/src/types.rs`). The default mode
  `auto` asks for any tool not marked read-only; under the thread's `approvalPolicy: "never"` such a call is
  **refused** ("requires approval, but approval policy is never"). Mode `approve` calls it without asking.
- **Custom connectors.** Workspace apps come from a second directory call for workspace accounts. Any tool the
  hosted server returns is exposed, but `app/list` drops accessible apps missing from the directory, so a custom
  (developer-mode) connector may be callable yet unlisted. Unproven; the gate spike checks it.
- **Independence.** `features.plugins`, `remote_plugin`, `skill_search`, `cloud.skills`, `remote_control` and
  analytics are not needed for apps and stay off.

## 4. The design

### 4.1 Three sources, one list

| Source | Services | How the QR works | Who holds tokens | Disconnect |
| --- | --- | --- | --- | --- |
| `chatgpt` | ChatGPT's connector directory (Gmail, Google Calendar, Google Drive, Notion, …) | QR of the app's `installUrl`; the phone links it in ChatGPT; the Echo polls `app/list {forceRefetch}` until `isAccessible` | OpenAI | `[apps.<id>] enabled = false` on the Echo; the agent says unlinking for good is done in ChatGPT's settings |
| `device` | The shipped device-side catalog (Notion first) and MCP URLs the user names | QR of Codex's `authorizationUrl`; the phone returns to the Echo's HTTPS callback (section 4.2) | The Echo (`codex-home/.credentials.json`) | Remove from config and delete its tokens |
| `portos` | Port OS | QR of the Port OS device-code verification URL (the complete URL when the issuer gives one, else the URL with the code shown beside it) | The Echo (Port OS grant store) | The existing Port OS unlink |

- **Choosing a source.** `connect_service {name}` resolves the name against, in order: Port OS (`portos`, "Port
  OS"), ChatGPT's directory (display name, then slug), the device-side catalog (name and aliases). A service in
  both ChatGPT and the device catalog uses ChatGPT, unless the user asks for "on the Echo" or the overlay pins
  `source = "device"` for it. `connect_service {url}` is always `device`.
- **Port OS stays bridge-owned.** "Connect Port OS" starts the same device-code relink the paired screen's Relink
  starts today, through the existing account owner. The change is on the screen: `link_code` gains a QR
  (section 4.5). The voice model gets no new Port OS power: when Port OS is already linked, the tool says so and does
  nothing.
- **ChatGPT needs ChatGPT sign-in.** In API-key mode the `chatgpt` source lists nothing, and the agent says
  ChatGPT connectors need the Echo signed in with ChatGPT.

### 4.2 Device-side sign-in: the phone back to the Echo over Wi-Fi

No relay: the phone's browser returns straight to the Echo on the local network.

```text
Echo (bridge + Codex)                                       Phone (same Wi-Fi)
  "connect Notion" (device source)
  bridge opens TCP 8765 to the LAN (firewall), HTTPS
  mcpServer/oauth/login ──► authorizationUrl
  QR(authorizationUrl) on screen ──────────────────────────► scan, sign in (SSO)
                         ◄──── 302 to https://<echo-wifi-ip>:8765/callback?code&state&iss
                               one certificate warning: "Advanced → Proceed"
  bridge TLS on 8765 ──► GET http://127.0.0.1:8766/callback?code&state&iss  (Codex's listener, unchanged query)
  Codex checks state and iss, exchanges the code with the PKCE verifier
  mcpServer/oauthLogin/completed → page "You can go back to your Echo";
                                   screen "Notion connected"; firewall closes 8765
```

- **Why HTTPS on the Echo.** Notion's registration refuses a plain-HTTP address that is not on the device itself
  ("Redirect URI must use HTTPS unless it is a loopback HTTP URI"), but accepts `https://<lan-ip>:<port>/callback`.
  Its authorize step then continues to the normal Notion login (coordinator probe, 2026-12-02, one test client
  registered, no sign-in). This follows the MCP rule that a redirect is loopback or HTTPS, so other servers are
  expected to behave the same; each catalog entry is checked when it is added.
- **Codex as it is.** `mcp_oauth_callback_url = "https://<echo-wifi-ip>:8765/callback"` is sent as the redirect.
  `mcp_oauth_callback_port = 8766` is where Codex's own plain-HTTP listener waits. For a callback URL that is not
  loopback Codex binds all interfaces (`callback_bind_host`; its config comment still says loopback), so the
  firewall keeps 8766 closed to the network: only the bridge reaches it, over loopback.
- **The bridge's TLS front.** The bridge serves HTTPS on 8765 only while a login is waiting. It forwards the path
  and query unchanged to Codex's listener and returns Codex's answer as a short "You can go back to your Echo" page.
- **The certificate (owner, 2026-12-02: the self-signed fallback "is fine").** The bridge makes one self-signed
  certificate for the Echo, keeps it with its private state and covers it in the last-good backups. The phone warns
  once per sign-in. The voice agent tells the user what to tap. The code in the redirect is useless without the
  PKCE verifier, which never leaves Codex, so a device on the network that answers in the Echo's place gains
  nothing.
- **The Wi-Fi address changes.** The bridge reads its current Wi-Fi address before each login, rewrites
  `mcp_oauth_callback_url` and reloads (`config/mcpServer/reload`). The next login registers the client again
  with the new redirect. A saved grant keeps refreshing whatever the address, because refresh needs no redirect.
- **Phone and Echo must share a network.** When the phone cannot reach the Echo, the login times out, the screen
  says so, and the agent explains that the phone has to be on the Echo's Wi-Fi.
- **Mix-up protection** stays Codex's: Notion and Linear send `iss`, so one shared callback path is used; a server
  without `iss` gets Codex's per-server path segment, which the bridge forwards unchanged.

### 4.3 ChatGPT-connector linking

```text
Echo (bridge + Codex)                                       Phone
  "connect Gmail"
  app/list {forceRefetch} ──► Gmail: isAccessible=false, installUrl
  QR(installUrl) on screen ────────────────────────────────► scan, ChatGPT opens (app or web), link Gmail
  every 5 s: app/list {forceRefetch} … Gmail isAccessible=true
  app/installed {threadId, forceRefresh} → runtimeName; namespace mcp__codex_apps__gmail joins the direct list
  screen "Gmail connected"; voice "Gmail is connected"
```

- **Launch.** The bridge launches Codex with `features.apps = true` (ChatGPT mode only) and keeps `features.plugins`,
  `tool_suggest` and the other plugin features off. It writes `[apps._default] default_tools_approval_mode =
  "approve"`, so linked connectors follow the owner's always-approve rule (section 4.7). Delegated threads must not
  run isolated or with MCP servers disabled.
- **No new ports, no firewall change, no certificate.** The phone talks only to ChatGPT. The Echo talks only to
  `chatgpt.com`, which it already reaches.
- **Waiting.** The poll uses `forceRefetch` because the cache lives an hour. It runs every 5 s while the QR shows,
  up to the same login timeout as the device source, and stops on success, cancel, timeout or a new connect.
- **Phone side.** The phone must be signed in to the same ChatGPT account as the Echo. If the agent sees the poll
  time out, it says so ("make sure your phone's ChatGPT is the same account as the Echo's").
- **Direct namespaces.** Each thread lists `mcp__codex_apps__<runtimeName>` for every linked and enabled connector,
  read from `app/installed` before `thread/start`. A connect in the middle of a call refreshes the live thread with
  `app/installed {threadId, forceRefresh}`; if the gate spike shows that a namespace added after `thread/start`
  is not direct, the bridge starts a fresh runner thread at the next turn boundary instead.
- **Disconnect.** The Echo cannot unlink a ChatGPT connector. `disconnect_service` writes `[apps.<id>] enabled =
  false`, so the Echo stops using it, and the agent says the link stays in ChatGPT until the user removes it there.
  "Connect Gmail" again sets it back to enabled.

### 4.4 Agent tools

Bridge-owned runner tools (the realtime voice model has no tools of its own; it hands work to the runner):

| Tool | Does |
| --- | --- |
| `list_connections` | Every connection with its `source` and state: `available`, `connecting`, `connected`, `needs_sign_in`, `disabled`, `error`. ChatGPT entries come from `app/list` (directory plus `isAccessible`/`isEnabled`), device entries from `mcpServerStatus/list`, Port OS from the account owner. The ChatGPT directory is long: the result lists connected and recently used entries in full and answers "what can you connect to?" with a count and the curated names first |
| `connect_service {name}` or `{name, url}` | Resolves the source (4.1), starts its flow, shows the QR. Scanning and finishing on the phone is the user's consent, so a `url` the catalog does not know needs no extra yes |
| `connect_status` | The pending connect's state |
| `cancel_connect` | Cancels the pending connect and clears the QR |
| `disconnect_service {name}` | Per source, as in 4.1 |
| `set_connection_approval {name, mode}` | `approve` or `read_only`, written to `mcp_servers.<name>` (device) or `[apps.<id>]` (ChatGPT) as Codex `approve` or `writes`, then reload |

The services' own tools (Gmail's search and read, Notion's search and fetch and so on) reach only the delegated
runner, through Codex.

### 4.5 The screen while connecting

A new home-page state beside the face, not in Settings:

```text
┌───────────────────────────────┐
│   ◉  ◉        ┌──────────┐    │
│               │ ▓▓ QR ▓▓ │    │
│  Connect      │ ▓▓▓▓▓▓▓▓ │    │
│  Gmail        └──────────┘    │
│  Scan with your phone  4:52   │
└───────────────────────────────┘
```

- It shows the service name, the QR code, one line on where the phone goes ("Opens ChatGPT", "Sign in to Notion")
  and a countdown to the timeout. It clears on success, cancel, timeout or a new connect. Success shows "Gmail
  connected" briefly.
- The QR encodes the URL as is. It is never spoken and never shown as text.
- The same QR component serves Port OS: the existing `link_code` state draws the QR beside the code it already
  shows, and gains an optional `verification_uri_complete`.
- This is an additive screen-contract state (`echo-screen-contract`), with the matching render snapshots, like the
  sign-in states from PR #371.

### 4.6 Showing what a service returns

The runner already has `screen_render`, `screen_close` and `screen_control` (A2UI 1.0, the
[A2UI design](2026-12-02-a2ui-screen.md)), in the same thread as the connection tools, so "show my latest emails"
works end to end today: runner, connector tool, `screen_render`, the page, and a tap back to the runner. What it
draws is not ready for this content yet:

| Content | Today | Needed |
| --- | --- | --- |
| Email list (sender, subject, time, snippet, unread) | Fits with List, Card, Row and Text; touch-only scrolling; no bold, so unread is an icon | A recipe in the `echo-screen` skill; a `strong` text style for unread |
| One email | Text is inert, so HTML never runs; but the agent must strip HTML itself, a long body scrolls by touch only, and the 300 s idle close fires while the user reads | A bridge-side HTML-to-text step for connector results the runner renders; scrolling counts as touch; voice paging (`screen_control` `scroll_down`/`scroll_up`) |
| Notion page | Paragraphs and bullets fit; no headings; markdown off | Heading text variants (`h1`–`h3`) or the A2UI markdown renderer, chosen in the plan |
| Day calendar | A List of Rows (time, title) fits; overlaps are drawn by hand | A recipe; no grid component in v1 |

Two safety gaps come first, before any connector content is rendered:

- **Traces.** `trace.payloads` defaults to on, and `delegation.tool` rows then record every `mcpToolCall` and
  `dynamicToolCall` argument and result up to 64 KiB, with only credentials redacted. Connection tool results and
  `screen_render` arguments carrying connector content are recorded as structure only (tool, status, byte count),
  whatever `trace.payloads` says.
- **Remote images.** A literal image URL must be `https`, but a URL bound to the data model is not checked, and
  nothing proxies images. Bound URLs get the same check. An `Image` whose URL came from a connector result (an
  email's inline images, a tracking pixel) is not rendered; the bridge rejects a `screen_render` that does so. Notion
  page images and Drive thumbnails the user asks for are allowed only as literal `https` URLs the runner chose.

### 4.7 Config and approvals

- **Device-side catalog** (shipped, read only): one entry per known service: `name`, display name, spoken aliases,
  MCP `url`, optional `oauth.client_id`, `scopes`, `enabled_tools` (default: all), approval (default `approve`). It
  starts with Notion (`https://mcp.notion.com/mcp`, DCR). Each later entry must be checked to support DCR, or must
  carry a public client id.
- **ChatGPT directory**: not shipped; read live through `app/list`. A short curated list of display names (Gmail,
  Google Calendar, Google Drive, Notion, …) only orders the spoken answer.
- **User connections** live in the home `settings.toml` overlay: `[[connections]]` entries with `name`, optional
  `url` (device), optional `source` pin, and optional approval. ChatGPT connectors need no overlay entry to work;
  one is written only for a `disabled` flag or an approval change.
- The bridge renders device-side entries into the app server's config as `mcp_servers.<name>` plus the global
  callback keys and `mcp_oauth_credentials_store = "file"`, and ChatGPT entries as `[apps.<id>]`. Port OS is
  never rendered there.
- **Writes: owner (2026-12-02): always approve.** Every connection defaults to `approve` (Codex `approve`;
  `[apps._default]` for ChatGPT), so write tools run without asking and delegated threads keep
  `approvalPolicy: "never"`. "Ask me before Gmail changes anything" sets that connection to `read_only` (Codex
  `writes`), under which Codex refuses its write tools. The spoken-yes "ask" mode is deferred (plan, change 3).
- Who may use a connection: **owner (2026-12-02): anyone at the Echo.** Runs started remotely through the Port OS
  endpoint get the same tools.

### 4.8 Safety

- Device-side tokens: Codex's credential file is added to the bridge's last-good backup set (decision 2026-11-23)
  with the same 0600 and atomic-copy rules. It is never traced, logged or spoken.
- ChatGPT tokens: none on the Echo beyond the ChatGPT sign-in it already has. The agent tells the user, the first
  time they connect through ChatGPT, that the link is kept in their ChatGPT account.
- Egress: no change. Ingress: the device source's one firewall rule (plan, change 2); the ChatGPT source opens
  nothing.
- A server added by URL is told apart from the catalog in `list_connections`.
- Connector content: never traced (4.6), never spoken beyond what the user asked for, never written to disk by the
  bridge. Codex threads stay `ephemeral: true`.

### 4.9 The look check

Every new screen this design adds must look good, not only work. That covers the connect QR, connect done or
failed, the Port OS QR, the email list, one email, a Notion page and a day's calendar.

- **Fixtures.** Synthetic content only (the repository is public): zero, one and fifty items; very long subjects,
  senders and titles; CJK and right-to-left text; missing avatars and images; a long email body; a page with three
  heading levels and nested bullets; a day with overlapping events.
- **Automatic checks** in the render-snapshot harness (`web/screen/tests/render-snapshots/`, headless Chromium at
  960×600):
  - nothing overlaps the face badge, the clock or the captions strip;
  - no text is clipped mid-glyph or overflows its box (long lines end in an ellipsis);
  - body text is at least 20 px and labels at least 16 px;
  - text contrast is at least 4.5:1 against its background, in the active pack's palette;
  - the panel has no horizontal scroll;
  - a QR has a quiet zone of at least 4 modules and modules of at least 4 px, and decodes back to its URL.
- **The rubric.** Each state's contact sheet is reviewed against: one clear focal point; a type scale of at most
  three sizes; spacing on the page's grid; alignment of repeated rows; truncation that keeps the useful part (sender
  and subject before snippet); colors from the active pack; nothing that looks like a desktop web page squeezed
  onto a small screen. The coordinator reviews every new or changed reference sheet against the rubric in its pull
  request, and the owner sees each new state's sheet before its reference is committed.
- **Recipes.** The `echo-screen` skill gains one worked A2UI recipe per content type (email list, one email, page,
  agenda). The fixtures render those recipes, so what the runner is taught is what the check proves.
- **On the Echo.** The device check (section 5) judges the real screen against the same rubric through the Ring
  camera snapshot, which is never saved or committed, and scans each QR with a phone held at arm's length.

### 4.10 When things change

- After a connect, the tools appear in the runner's thread (4.3) or the next delegated thread.
- Codex refreshes device-side tokens; ChatGPT keeps its connectors' tokens. A device-side refresh that fails shows
  as `needs_sign_in`; a ChatGPT connector that fails its tool call tells the user to relink it in ChatGPT. In both
  cases the runner offers to connect again.

## 5. Proof

- **The gate spike.** Direct calls are required (owner, 2026-12-02: "the tool can be called by the agent
  directly"). Delegated threads run in code mode with direct calls limited to `direct_only_tool_namespaces`, and
  `exec` cannot run on the Echo. The spike proves, in the pinned app server:
  - a device-side spoof MCP in `mcp_servers` is called directly, once, without asking under `approve`; shell,
    exec and patch stay inert;
  - a `codex_apps` stand-in (the spoof served at a `chatgpt_base_url` override with ChatGPT-mode fake auth) is
    called directly when `mcp__codex_apps__<name>` is listed, and refused without asking under `writes`;
  - whether a namespace added after `thread/start` (by reload or `app/installed {forceRefresh}`) becomes direct in
    the live thread.

  If device-side servers cannot be called directly, that source falls back to approach A (owner, 2026-12-02: "if
  not possible we may delegate back to using our own custom auth system"). If `codex_apps` cannot, the ChatGPT
  source is dropped and the device source carries every connection it can.
- **T3, no real service.** Two journeys with the spoof:
  - Device: `list_connections` → `connect_service` → the screen state carries the QR → the redirect reaches Codex
    through the TLS front → `completed` → the port is closed again → a fresh runner thread calls a spoof read and
    write tool once each without asking → `set_connection_approval` to `read_only` → the write is refused → a
    forced expiry shows `needs_sign_in`.
  - ChatGPT stand-in: `connect_service {name:"gmail"}` → the QR carries the stand-in `installUrl` → the stand-in
    flips `isAccessible` → the poll sees it → the namespace is direct → a read tool is called once → the runner
    renders a fixture email list with `screen_render` → the trace holds no fixture content.
- **The look check** of section 4.9, in CI with the render-snapshot suite.
- **T5 on the Echo (coordinator).** With the phone on the Echo's Wi-Fi and signed in to the Echo's ChatGPT account:
  "connect Gmail", scan, link in ChatGPT, "show my latest emails", "open the first one", read the screen through
  the Ring camera against the rubric. Then "connect Notion" (device source; accept the certificate warning, sign
  in), "show my page about X". Then "connect Port OS" while unlinked: the QR opens the approval page. Close the
  loop through the Ring camera.

## 6. Left to the builder

- Exact screen-contract field names and the page layout, within sections 4.5 and 4.9.
- The device catalog's file format and location, and the `settings.toml` overlay shape.
- The login timeout (Codex's default unless it is under about 3 minutes) and the ChatGPT poll interval.
- Whether Codex reuses a stored client registration after the redirect changes; if it does, the bridge clears it so
  the next login registers again.
- Certificate lifetime and subject (the Echo's addresses change, so the phone warns whatever the subject says).
- Heading variants or the markdown renderer (4.6), whichever passes the look check with the smaller change.
- How `list_connections` trims ChatGPT's directory for speech.
