---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: approved by the owner (device-side part 2026-12-02; ChatGPT-connector source, Port OS QR, on-screen results and the look check 2026-12-04); built by plan Tasks 1-15 and amended to match the code (2026-12-04); plan in docs/superpowers/plans/2026-12-02-mcp-connections.md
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

The [implementation plan](../superpowers/plans/2026-12-02-mcp-connections.md) built this design in Tasks 1-15.
Its nine "Changes from the spec" are folded in below (Task 10, 2026-12-04), and the sections now describe the
merged code:

1. The six connection tools are runner tools only (4.4).
2. The boot firewall gains one fixed rule for the phone port (4.2).
3. The approval modes are `approve` and `read_only`; the spoken-yes mode is deferred (4.7).
4. Disconnect removes tokens without a Codex logout (4.1).
5. Cancel goes through Codex's own listener (4.2).
6. A sixth tool, `connect_status`, and a spoken "connected" without a new user turn (4.4).
7. The session waits for the phone (4.2).
8. ChatGPT connectors are the first source, with fixed launch keys (4.3).
9. Connector content is never traced (4.6).

Section 7 lists what is still open.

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
- Anything listens on the callback port when no device-side sign-in is waiting. The firewall admits the port
  always (plan change 2); only the bridge's front, open while a login waits, answers on it.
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
| D | **ChatGPT connectors through Codex's built-in `codex_apps` server** (`features.apps`): the user links a connector in ChatGPT on the phone; the Echo's Codex, signed in to the same ChatGPT account, calls its tools | No callback, certificate, Wi-Fi rule or DCR. Gmail, Google Calendar, Drive, Notion and the rest of ChatGPT's directory work. Tokens live at OpenAI, not on the Echo; needs ChatGPT sign-in (not API-key mode); linking happens in ChatGPT | **First source** (owner, 2026-12-04: "Yes, revise design"; approved: "i think its fine") |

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
  (developer-mode) connector may be callable yet unlisted. The gate spike (plan Task 1) confirmed it from source:
  Codex keeps accessible connectors missing from the directory, and exposes their tools.
- **Independence.** `features.plugins`, `remote_plugin`, `skill_search`, `cloud.skills`, `remote_control` and
  analytics are not needed for apps and stay off.

## 4. The design

### 4.1 Three sources, one list

| Source | Services | How the QR works | Who holds tokens | Disconnect |
| --- | --- | --- | --- | --- |
| `chatgpt` | ChatGPT's connector directory (Gmail, Google Calendar, Google Drive, Notion, …) | QR of the app's `installUrl`; the phone links it in ChatGPT; the Echo polls `app/list {forceRefetch}` until `isAccessible` | OpenAI | `[apps.<id>] enabled = false` on the Echo; the agent says unlinking for good is done in ChatGPT's settings |
| `device` | The shipped device-side catalog (Notion first) and MCP URLs the user names | QR of Codex's `authorizationUrl`; the phone returns to the Echo's HTTPS callback (section 4.2) | The Echo (`<codex.home>/.credentials.json`) | Remove from config, reload, then delete its tokens (below) |
| `portos` | Port OS | QR of the Port OS device-code verification URL: `verification_uri_complete` when the issuer sends one, else the plain `verification_uri` with the code shown beside it (today always the latter, below) | The Echo (Port OS grant store) | The existing Port OS unlink |

- **Choosing a source.** `connect_service {name}` resolves the name in this order (`Connections::source`):
  1. Port OS (`portos`, "Port OS", or the configured Port OS server's name).
  2. The device, for a `url` or for a name the overlay already saves as a device entry (any `[[connections]]`
     entry without `source = "chatgpt"`; that saved entry is the pin).
  3. ChatGPT's directory (name, then the name's slug, then the app id), when the Echo is signed in with ChatGPT.
     A name ChatGPT does not have falls back to the device catalog.
  4. The device catalog (name, display name and aliases).

  A service in both ChatGPT and the device catalog therefore uses ChatGPT unless the overlay already saves it as a
  device entry. There is no spoken "on the Echo" choice yet (section 7). `connect_service {url}` is always
  `device`.
- **Device disconnect without a Codex logout** (plan change 4). The app server has no MCP logout (only the CLI's
  `codex mcp logout` deletes tokens). `disconnect_service` removes the overlay entry, writes the config without the
  server, reloads, and then removes that server's entries from `<codex.home>/.credentials.json` itself
  (`credentials::remove_server_tokens`: an atomic 0600 rewrite that leaves other servers' entries byte-identical).
- **Port OS stays bridge-owned.** "Connect Port OS" starts the same device-code link the paired screen's Settings
  starts, through the existing grant owner (`Grant::start_screen_operation(Operation::Link)`). The change is on the
  screen: `link_code` gains a QR (section 4.5). The voice model gets no new Port OS power: when Port OS is already
  linked, the tool says so and does nothing. `list_connections` has no Port OS row.
- **The Port OS QR falls back to the plain URI today.** The QR encodes `verification_uri_complete` when it is
  present, and otherwise `verification_uri`. The `portos-auth` crate, re-exported from portos-rs at the revision
  the workspace `Cargo.toml` pins, gives the bridge no complete URI, so the bridge always sends `None` and the
  phone still has to type the code. Closing that gap needs a portos-rs change and a rev bump (section 7).
- **ChatGPT needs ChatGPT sign-in.** `features.apps` is on only in ChatGPT mode (`live.mode = "chatgpt"`). In
  API-key mode the `chatgpt` source lists nothing, and `connect_service` says ChatGPT connectors need the Echo
  signed in with ChatGPT. The phone must use the same ChatGPT account as the Echo.

### 4.2 Device-side sign-in: the phone back to the Echo over Wi-Fi

No relay: the phone's browser returns straight to the Echo on the local network.

```text
Echo (bridge + Codex)                                       Phone (same Wi-Fi)
  "connect Notion" (device source)
  config/batchWrite (callback URL) + config/mcpServer/reload
  bridge opens its HTTPS front on 8765 (the firewall admits 8765 always)
  mcpServer/oauth/login ──► authorizationUrl
  QR(authorizationUrl) on screen ──────────────────────────► scan, sign in (SSO)
                         ◄──── 302 to https://<echo-wifi-ip>:8765/callback?code&state&iss
                               one certificate warning: "Advanced → Proceed"
  bridge TLS on 8765 ──► GET http://127.0.0.1:8766/callback?code&state&iss  (Codex's listener, unchanged query)
  Codex checks state and iss, exchanges the code with the PKCE verifier
  mcpServer/oauthLogin/completed → page "You can go back to your Echo";
                                   screen "Notion connected"; the front closes 8765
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
- **A fixed firewall rule** (plan change 2). The boot firewall is a fixed rule set the root role enforces, so it
  has one more rule: `-A INPUT -i wlan0 -p tcp -m tcp --dport 8765 -j ACCEPT` (IPv4 only, not limited to the
  subnet). The port is closed in practice because nothing listens on it unless a login waits. The port is the
  constant `echo_boot::firewall::CONNECT_CALLBACK_PORT`, not a `[connections]` key, because the root role cannot
  read `bridge.toml`; echo-config mirrors it as `PHONE_PORT` and a bridge test pins the two equal. There is no rule
  for 8766.
- **The bridge's TLS front** (`bridge_connections::callback_front`). The bridge serves HTTPS on 8765 only while a
  login is waiting. It forwards only `GET /callback` and `GET /callback/<segment>`, path and query unchanged, to
  Codex's listener on `127.0.0.1:<codex_callback_port>`; everything else gets 404. A request head over 8 KiB is
  refused, and each login forwards at most 8 requests. Codex's answer becomes a short page: "Signed in. You can go
  back to your Echo." or "Sign-in did not finish. Ask your Echo to connect again."; no Codex body text is copied.
  After the login settles the front is closed and a late scan gets connection refused.
- **Cancel through Codex's own listener** (plan change 5). The app server has no login-cancel method. At a cancel,
  a timeout, a second connect or an explicit end, the bridge sends
  `GET /callback?error=access_denied&state=<state>` to Codex's listener on loopback; `state` is read from the
  authorization URL, which is never traced, logged or spoken.
- **The session waits for the phone** (plan change 7). While a sign-in or a ChatGPT link waits, the automatic idle
  end of the voice session is held until it settles or times out. An explicit end still ends at once and cancels
  it (owner rule, 2026-11-21).
- **Announced without a new turn** (plan change 6). On success the bridge sends `thread/realtime/appendText`
  with "Notion is connected.", so the Echo says it without the user speaking first.
- **The certificate (owner, 2026-12-02: the self-signed fallback "is fine").** The bridge makes one self-signed
  certificate for the Echo, keeps it with its private state and covers it in the last-good backups. The phone warns
  once per sign-in. The voice agent tells the user what to tap. The code in the redirect is useless without the
  PKCE verifier, which never leaves Codex, so a device on the network that answers in the Echo's place gains
  nothing.
- **The Wi-Fi address changes.** The bridge reads its current Wi-Fi address before each login, rewrites
  `mcp_oauth_callback_url` and reloads (`config/mcpServer/reload`); with no usable Wi-Fi address it refuses before
  any login, opens no port and shows no QR. Every login registers the client again with the new redirect: Codex
  takes a client id only from a configured `oauth` table (gate spike), and the bridge also clears the server's
  stored entries before each connect. A saved grant keeps refreshing whatever the address, because refresh needs no
  redirect.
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

- **Launch** (plan change 8). In ChatGPT mode the embedded launch overrides `features.apps = true` and adds
  `apps._default.default_tools_approval_mode = "approve"` (`codex_routes::apps`), so linked connectors follow the
  owner's always-approve rule (section 4.7). In API-key mode `features.apps` stays `false`. `features.plugins`,
  `features.recommended_plugins`, `features.skill_search`, `cloud.skills.enabled` and `features.remote_control`
  stay off in both modes.
  Delegated threads must not run isolated or with MCP servers disabled.
- **No new ports, no firewall change, no certificate.** The phone talks only to ChatGPT. The Echo talks only to
  `chatgpt.com`, which it already reaches.
- **Waiting.** The poll uses `forceRefetch` because the cache lives an hour. It runs every 5 s while the QR shows,
  up to the same login timeout as the device source, and stops on success, cancel, timeout or a new connect.
- **Phone side.** The phone must be signed in to the same ChatGPT account as the Echo. If the agent sees the poll
  time out, it says so ("make sure your phone's ChatGPT is the same account as the Echo's").
- **Direct namespaces.** The namespace match is exact and has no wildcard, so each call's thread declares
  `mcp__codex_apps__<runtimeName>` (sanitized as Codex does: `Google Drive` gives
  `mcp__codex_apps__google_drive`) before `thread/start` for every *declared* connector: the curated four (Gmail,
  Google Calendar, Google Drive, Notion; `CURATED_APPS`), every connector the overlay saves as enabled, and every
  enabled connector `app/installed` reports, less those turned off on the Echo. A connect in the middle of a call
  refreshes the live thread with `app/installed {threadId, forceRefresh: true}`; the gate spike showed that a
  refresh adds a declared namespace's tools to the live thread.
- **Limitation: a connector outside the declared set waits for the next call.** A connector linked mid-call whose
  namespace was not declared at `thread/start` (not curated, saved or installed then) gets its tools only from the
  next call, when the thread declares it.
- **Disconnect.** The Echo cannot unlink a ChatGPT connector. `disconnect_service` writes `[apps.<id>] enabled =
  false` (the overlay entry's `enabled = false`), so the Echo stops using it, and the agent says it stays linked to
  the ChatGPT account until the user removes it in ChatGPT's settings. "Connect Gmail" again sets it back to
  enabled ("Gmail is on again.").

### 4.4 Agent tools

Six bridge-owned runner tools (plan change 1; `bridge_connections::tools`). The realtime voice model has no tools
of its own, so "connect Notion" costs one hand-off to the runner before the QR shows. Each schema has
`additionalProperties: false`, and the runner catalog reserves the six names, so a Port OS tool cannot take one.

| Tool | Does |
| --- | --- |
| `list_connections` | Every connection with its `source` (`catalog`, `user` or `chatgpt`) and state: `available`, `connecting`, `connected`, `off` (a ChatGPT connector turned off on the Echo), `needs_sign_in`, `error`. ChatGPT rows come from `app/list` (`isAccessible`, `isEnabled`) and the overlay, device rows from `mcpServerStatus/list`. There is no Port OS row. The ChatGPT directory is long, so it lists connected, off and connecting connectors and the curated ones in full, and the rest as one count ("ChatGPT has N more connectors.") |
| `connect_service {name}` or `{name, url}` | Resolves the source (4.1), starts its flow, shows the QR. Scanning and finishing on the phone is the user's consent, so a `url` the catalog does not know needs no extra yes |
| `connect_status` | Whether a sign-in or link is waiting for the phone, and about how many minutes it has left (plan change 6) |
| `cancel_connect` | Cancels the pending connect and clears the QR |
| `disconnect_service {name}` | Per source, as in 4.1 and 4.3 |
| `set_connection_approval {name, mode}` | `approve` or `read_only`, written to the overlay and rendered to `mcp_servers.<name>` (device) or `apps.<id>` (ChatGPT) as Codex `approve` or `writes`, then reload. A service not yet connected is refused |

Tool results are short text for the runner to speak from. They carry names and states, never an install link, an
authorization URL or its `state`. Runs started through the Port OS endpoint use the same runner host, so they get
the same six tools.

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
  shows, and gains an optional `verification_uri_complete` (4.1 says why it is unset today).
- This is an additive screen-contract change (`echo-screen-contract`), with the matching render snapshots, like the
  sign-in states from PR #371. As built: `UiState::Connect {attempt_id, service, authorization_url,
  expires_at_unix, muted}` (wire `connect`), `UiState::ConnectDone {service, connected, muted}` (wire
  `connect_done`: "Notion connected" or "Notion did not connect") and `UiAction::CancelConnect {attempt_id}` (wire
  `cancel_connect`; a stale attempt id is ignored). The page draws an SVG QR with `qrcode-generator`
  ([ADR 0051](../adr/0051-screen-qr-generator.md)), error correction `L`.

### 4.6 Showing what a service returns

The runner already has `screen_render`, `screen_close` and `screen_control` (A2UI 1.0, the
[A2UI design](2026-12-02-a2ui-screen.md)), in the same thread as the connection tools, so "show my latest emails"
works end to end: runner, connector tool, `screen_render`, the page, and a tap back to the runner. When this design
was written, what it drew was not ready for this content. Plan Tasks 14 and 15 closed each gap:

| Content | Before | Built |
| --- | --- | --- |
| Email list (sender, subject, time, snippet, unread) | Fits with List, Card, Row and Text; touch-only scrolling; no bold, so unread is an icon | A recipe in the `echo-screen` skill; the `strong` text variant marks unread |
| One email | Text is inert, so HTML never runs; but the agent must strip HTML itself, a long body scrolls by touch only, and the 300 s idle close fires while the user reads | `bridge_connections::plain_text` turns HTML into plain text (scripts, styles and images dropped, links as text; not yet applied to connector results, section 7); a scroll counts as a touch; voice paging with `screen_control` `scroll_down`/`scroll_up` |
| Notion page | Paragraphs and bullets fit; no headings; markdown off | Text variants `h1`, `h2` and `h3`. The markdown renderer is not in the lockfile, so headings are variants |
| Day calendar | A List of Rows (time, title) fits; overlaps are drawn by hand | A recipe; no grid component in v1 |

Two safety gaps came first, before any connector content was rendered (plan change 9, Task 13):

- **Traces.** `trace.payloads` defaults to on, and `delegation.tool` rows then record every `mcpToolCall` and
  `dynamicToolCall` argument and result up to 64 KiB, with only credentials redacted. A connection's tool call
  (`is_connection_namespace`: every `mcp__codex_apps__*` namespace and each configured device connection's
  `mcp__<name>`, never Port OS) and every `screen_render` leave a `content_free` row instead: tool, namespace,
  status, argument and result byte counts, duration. This holds whatever `trace.payloads` says.
- **Remote images.** A literal image URL must be `https`, and a URL bound to the data model now gets the same
  check. Nothing proxies images. `screen_render` keeps, for the current runner turn only, hashes of the URLs seen
  in connection results, and refuses an `Image` or `Gallery` URL among them, literal or bound, with "images from
  connected services are not shown". Notion page images and Drive thumbnails the user asks for are allowed only as
  `https` URLs the runner chose itself.

### 4.7 Config and approvals

- **Device-side catalog** (shipped, read only): one entry per known service: `name`, display name, spoken aliases,
  MCP `url`, optional `oauth.client_id`, `scopes`, `enabled_tools` (default: all), approval (default `approve`). It
  starts with Notion (`https://mcp.notion.com/mcp`, DCR, display name `Notion`). Each later entry must be checked
  to support DCR, or must carry a public client id. As built it is TOML embedded in echo-config
  (`config_connections/connections_catalog.toml`, `connection_catalog()`).
- **ChatGPT directory**: not shipped; read live through `app/list`. The curated names (Gmail, Google Calendar,
  Google Drive, Notion) are listed even before they are linked, and their namespaces are always declared (4.3).
- **User connections** live in the home `settings.toml` overlay as `[[connections]]` entries
  ([configuration](../configuration.md#configuration-reference)). A device entry has `name`, an optional `url`
  (omitted for a catalog name), an optional `source = "device"` and an optional `approval`. A ChatGPT entry has
  `source = "chatgpt"`, `name` = the app id, `display_name` (the connector's name as its tools carry it, Codex's
  `runtimeName`), `enabled` and `approval`, and never a `url`. ChatGPT connectors need no entry to work; the bridge
  writes one when a connector is linked or turned back on through the Echo, turned off, or given an approval.
  A change to the list needs no bridge restart: each call renders it again, and a tool that changes it renders
  and reloads at once.
- The bridge renders device entries into the app server's config with one `config/batchWrite` as
  `mcp_servers.<name>` (`url`, `default_tools_approval_mode`, and `scopes`, `enabled_tools` and `oauth.client_id`
  when the catalog has them), plus `mcp_oauth_credentials_store = "file"`, `mcp_oauth_callback_port` and, only
  while a device sign-in waits, `mcp_oauth_callback_url`. In ChatGPT mode it writes ChatGPT entries as
  `apps.<id>` (`enabled`, `default_tools_approval_mode`). Both tables are replaced whole, then
  `config/mcpServer/reload`. Port OS is never rendered there.
- **Writes: owner (2026-12-02): always approve.** Every connection defaults to `approve` (Codex `approve`;
  `[apps._default]` for ChatGPT), so write tools run without asking and delegated threads keep
  `approvalPolicy: "never"`. "Ask me before Gmail changes anything" sets that connection to `read_only` (Codex
  `writes`), under which Codex refuses its write tools without asking (the gate spike proved both modes). The
  spoken-yes "ask" mode is deferred (plan change 3): it needs Codex approval requests answered from the next speech
  turn's transcript, and the owner does not want asking by default. It is an open item in
  [decisions](../program/decisions.md#open).
- Who may use a connection: **owner (2026-12-02): anyone at the Echo.** Runs started remotely through the Port OS
  endpoint get the same tools.

### 4.8 Safety

- Device-side tokens: Codex's credential file (`<codex.home>/.credentials.json`, where the bridge pins
  `CODEX_HOME`) and the callback front's TLS pair (`<private>/connect-tls/`, self-signed CN `Echo`, 3650 days) are
  in the bridge's last-good backup set (decision 2026-11-23) as the `mcp_credentials` and `connect_tls` items,
  with the same 0600/0700 and atomic-copy rules. They are never traced, logged or spoken.
- ChatGPT tokens: none on the Echo beyond the ChatGPT sign-in it already has. The link prompt asks for a phone
  signed in to the same ChatGPT account, and the disconnect answer says the link stays in that account.
- Egress: no change. Ingress: the device source's one firewall rule (plan change 2); the ChatGPT source opens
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
- **As built** (plan Task 15): `checkLook` in `web/screen/tests/render-snapshots/look.mjs` runs the checks above,
  `connections.test.mjs` renders the synthetic fixtures in `fixtures/connections/` through the recipes in two
  packs, and the rubric is [look-rubric.md](look-rubric.md).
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

  Result (plan Task 1, `connection_direct.rs`): both sources are called directly under `approve` and refused
  without asking under `writes`. A reload adds a device server's tools to a live thread, and
  `app/installed {threadId, forceRefresh: true}` adds a declared connector's. The namespaces are `mcp__spoof`
  and `mcp__codex_apps__spoof_mail`. The release's `functions.apply_patch` comes from the model catalog on every
  thread and stays inert under the read-only sandbox.
- **T3, no real service.** Two journeys with the spoof. The device journey is built
  (`t3_pinned_connections_journey`, plan Task 9); the ChatGPT stand-in leg is not (section 7):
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

What the builder chose:

- Exact screen-contract field names and the page layout, within sections 4.5 and 4.9: `connect`,
  `connect_done` and `cancel_connect` (4.5).
- The device catalog's file format and location, and the `settings.toml` overlay shape: embedded TOML in
  echo-config, and `[[connections]]` (4.7).
- The login timeout and the ChatGPT poll interval: `[connections] login_timeout_secs`, default 300 s (30 to 600),
  for both sources; the ChatGPT link is checked every 5 s.
- Whether Codex reuses a stored client registration after the redirect changes: it does not (gate spike), and
  the bridge clears the server's stored entries before each connect anyway.
- Certificate lifetime and subject: CN `Echo`, 3650 days (the Echo's addresses change, so the phone warns whatever
  the subject says).
- Heading variants or the markdown renderer (4.6): variants `h1` to `h3` and `strong`.
- How `list_connections` trims ChatGPT's directory for speech: connected, off, connecting and curated entries in
  full, the rest as a count (4.4).

## 7. Still open

- **The ChatGPT stand-in leg of the T3 journey** (plan Task 11 Step 3) is not built. The spoof has no ChatGPT
  stand-in (`/backend-api/connectors/directory/list`, `/backend-api/ps/apps/batch`), so the ChatGPT source is
  proven by the bridge's unit tests with a fake app server, the gate spike and T5, not by a pinned journey.
- **The Port OS QR still needs the typed code** (4.1). portos-rs has to carry `verification_uri_complete` through
  `portos-auth`, and the workspace has to move its portos-rs rev.
- **The spoken-yes "ask" approval mode** is deferred (4.7; [decisions](../program/decisions.md#open)).
- **A device-side connect of a service ChatGPT also offers**, while the Echo is signed in with ChatGPT, has no
  spoken path: it needs a saved device entry in the overlay first (4.1).
- **`plain_text` is not yet applied** to connector results the runner renders; the module is built and tested
  but unused, so the one-email recipe still relies on the runner passing plain text (4.6).
