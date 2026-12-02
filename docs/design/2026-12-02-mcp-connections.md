---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: proposed; waiting on the owner's review
---

# Connections: user MCP servers on the Echo, set up by voice

Owner (2026-12-02): enable custom MCPs on the Echo, "able to do things like look up files in notion and whatever".
The screen shows the OAuth/SSO sign-in, the bridge handles token refresh, and "the registered mcps would have to be
enumerated and listable by the agent". Setup is agentic: "the voice agent [should] be able to enumerate the MCPs it
can support and like render them and generate the QR in line on the primary page", so "the user can mostly just
talk without going to a config page". Connections are "config based as much as possible", starting from "a curated
list". The owner chose to finish sign-in on a phone through a QR code, and chose Codex's MCP client to run the
connections ("since that works easier").

A *connection* in this document is one remote MCP server the user has connected (Notion first). Port OS is not a
connection: it stays bridge-owned (below).

## 1. Goals, non-goals, anti-goals

Goals:

- The user says "what can you connect to?", "connect Notion", "what's connected?" and "disconnect Notion", and
  the agent does it. No Settings page or PC is needed.
- "Connect Notion" puts a QR code on the home page. The user scans it, signs in on the phone (SSO included), and
  the Echo says the connection is ready.
- Once connected, the delegated runner can use the server's tools ("find my Notion page about the trip").
- Tokens refresh without the user. A connection whose refresh fails is reported by voice and on the list, and
  "connect Notion" again fixes it.
- Connections are config: a curated catalog ships with the bridge, and the agent can add a server by URL.

Non-goals (for this design):

- Signing in on the Echo's own screen. Google refuses OAuth inside embedded WebViews, and the screen app cannot
  reach the internet (the boot firewall lets only gid 3990 out).
- Signing in on a PC through `echo-setup`.
- Stdio MCP servers (single-binary plan: a stdio server written for Node does not run on the Echo).
- Searching the public MCP Registry. A later step can add it; the curated catalog comes first.
- Moving Port OS onto Codex's MCP client.

Anti-goals (a failure even if it works):

- Tokens or refresh tokens leave the Echo, other than in the bridge's own last-good backups.
- Port OS can use what it relays. It must only ever see a one-time authorization code, which is useless without
  the PKCE verifier that stays on the Echo.
- A connected service can change or delete the user's data without a spoken yes.
- The agent reads a secret, token or URL with a secret in it aloud, or a secret lands in the repository, a trace
  or a log.
- Connecting needs a config page or a PC.

## 2. Approaches considered

| | Approach | Trade-off | Verdict |
| --- | --- | --- | --- |
| A | The bridge owns it all: a generic OAuth module beside `echo-mcp-auth`, a server registry, a multi-server `echo-mcp-client` | One policy, trace and allowlist path; both the voice model and the runner get the tools. But it is new OAuth code of ours, and `echo-mcp-client` needs `Mcp-Session-Id` support first | Not chosen |
| B | **Codex's MCP client runs each connection** (`mcp_servers` in the app server's config; `mcpServer/oauth/login`; Codex stores and refreshes tokens) | Reuses Codex's OAuth, DCR, refresh, sessions, tool search and approvals; matches single-binary plan section 4 (row "MCP client and server config"). Connection tools are only seen by the delegated runner, not the realtime voice model | **Chosen by the owner** |
| C | The bridge signs in, then hands Codex a fixed bearer token | Simple, but Codex reads the token at start, so each refresh means restarting the app server | Not chosen |

This supersedes, for connections only, the 2026-11-16 decision that Codex's config has no MCP servers. Port OS keeps
that rule: it stays a bridge-owned client through `echo-mcp-client`, with its own grant, allowlist and
confirmation policy.

## 3. What Codex already gives us

Read from `openai/codex` at `rust-v0.173.0` (`codex-rs/`), read only:

- Per-server config (`config/src/mcp_types.rs`): `url`, `scopes`, `oauth_resource`, `enabled_tools`,
  `disabled_tools`, `default_tools_approval_mode` (`auto`, `prompt`, `writes`, `approve`), and an `oauth` table with
  `client_id`, `client_secret` and `callback_url`. Global keys: `mcp_oauth_callback_url`,
  `mcp_oauth_callback_port`, `mcp_oauth_credentials_store` (`config/src/config_toml.rs`).
- A callback URL that is not loopback is used as the `redirect_uri` as given. The local listener still waits for the
  callback on the configured port, on the path of that URL (`rmcp-client/src/perform_oauth_login.rs`,
  `resolve_redirect_uri`, `callback_bind_host`).
- Mix-up protection (`rmcp-client/src/oauth_callback.rs`): if the authorization server supports `iss` in the
  response, one shared callback URL is used; otherwise Codex appends a per-server id (a hash of the server URL) as
  the last path segment.
- Client registration (`rmcp-client/src/oauth_client_registration.rs`): `auto` prefers CIMD and falls back to DCR.
  Codex's CIMD is a ChatGPT-hosted document that requires a loopback callback, so it cannot be used with the relay.
  Connections use **DCR**, or a fixed `oauth.client_id` from the catalog when a server has no DCR.
- App server (`app-server/README.md`): `mcpServer/oauth/login` takes a configured server's `name` and returns
  `authorizationUrl`; `mcpServer/oauthLogin/completed` reports the result by `loginId`; `mcpServerStatus/list`
  reports each server's state and capabilities; `config/mcpServer/reload` reloads config. A fresh thread uses a
  saved grant.

## 4. The design

### 4.1 Sign-in through a Port OS relay

```
Echo (bridge + Codex)               Port OS                  Phone
  "connect Notion"
  mcpServer/oauth/login ──► authorizationUrl (state=S)
  register S ─────────────► (endpoint WebSocket)
  QR(authorizationUrl) on screen ─────────────────────────► scan, sign in (SSO)
                                                    ◄─────── 302 to https://<portos>/echo/mcp/callback/<id>?code&state=S&iss
                            match S → this Echo; "You can go back to your Echo"
  ◄──────────────────────── relay {path, query} over the endpoint WebSocket
  GET http://127.0.0.1:<callback_port><path>?<query>  → Codex's listener exchanges the code (PKCE)
  mcpServer/oauthLogin/completed → screen "Notion connected", agent says so
```

- `mcp_oauth_callback_url` is a fixed Port OS URL, the same for every Echo. DCR registers it as the redirect URI.
- Before showing the QR, the bridge reads `state` from the authorization URL and registers it with Port OS over the
  endpoint WebSocket ([ADR 0032](../adr/0032-portos-endpoint-websocket.md)) it already holds. Port OS routes a
  callback by `state` to that Echo only, once, within the login timeout, then forgets it.
- The bridge forwards the relayed path and query unchanged to Codex's local listener. Codex validates `state`,
  `iss` and the callback id, then exchanges the code. The relay never sees the PKCE verifier or any token.
- Port OS work (portos-backend, plan section 9): the callback route, the per-`state` routing, the "go back to your
  Echo" page, and a relay message on the endpoint WebSocket.
- **The relay needs the Port OS endpoint installation enabled (coordinator's call),** not just the MCP link, because
  the endpoint WebSocket is the only channel Port OS has into the Echo (ADR 0032, plan section 9 W6). When it is
  off, `connect_service` refuses and the agent says why. No polling channel is added.
- **The callback host follows the linked Port OS issuer (coordinator's call).** The bridge derives
  `mcp_oauth_callback_url` from the configured Port OS host, so pilot and production each get their own DCR
  registration. Relinking to another host marks every connection `needs_sign_in`.
- **The Echo side ships first against a fake relay (coordinator's call).** The portos-backend work runs as a
  parallel lane in that repository. T5 waits for it.

### 4.2 Agent tools

Bridge-owned tools, offered to the **realtime voice model** (so "connect Notion" shows the QR at once, without a
hand-off) and to the delegated runner:

| Tool | Does |
| --- | --- |
| `list_connections` | The curated catalog plus the user's added servers, each with its state: `available`, `connecting`, `connected`, `needs_sign_in`, `error`. State comes from `mcpServerStatus/list` |
| `connect_service {name}` or `{url, name}` | Writes the connection to config if it is new, reloads, calls `mcpServer/oauth/login`, registers `state`, shows the QR. A `url` the catalog does not know needs a spoken yes first |
| `cancel_connect` | Cancels the pending login and clears the QR |
| `disconnect_service {name}` | Deletes the saved grant and removes the connection (catalog entries go back to `available`) |

The connected servers' own tools (Notion's search, fetch and so on) reach only the delegated runner, through Codex,
with Codex's tool search when the catalog is large.

### 4.3 The screen

A new home-page state beside the face, not in Settings:

```
┌───────────────────────────────┐
│   ◉  ◉        ┌──────────┐    │
│               │ ▓▓ QR ▓▓ │    │
│  Connect      │ ▓▓▓▓▓▓▓▓ │    │
│  Notion       └──────────┘    │
│  Scan with your phone  4:52   │
└───────────────────────────────┘
```

- It shows the service name, the QR code, and a countdown to the login timeout. It clears on success, cancel,
  timeout or a new connect. Success shows "Notion connected" briefly.
- The QR encodes the authorization URL as is (it is long but well within QR capacity). It is never spoken.
- This is an additive screen-contract state (`echo-screen-contract`), with the matching snapshots, like the
  sign-in states from PR #371.

### 4.4 Config

- **Catalog** (shipped, read only): one entry per known service: `name`, display name, spoken aliases, MCP `url`,
  optional `oauth.client_id`, `scopes`, `enabled_tools` (default: all), `default_tools_approval_mode` (default
  `writes`). It starts with Notion (`https://mcp.notion.com/mcp`, DCR). Each later entry must be checked to support
  DCR, or must carry a public client id.
- **User connections** live in the home `settings.toml` overlay, which the agent and Settings can write: the
  catalog entries the user connected, and any added by URL. The overlay today can only change Port OS scopes and
  allowlist; it grows a `connections` list.
- The bridge renders connections into the app server's config: `mcp_servers.<name>`, plus the global
  `mcp_oauth_callback_url`, a fixed `mcp_oauth_callback_port` and `mcp_oauth_credentials_store = "file"` (no
  keyring on the Echo). Port OS is never rendered there.
- `[codex]` keeps everything else as it is.

### 4.5 Safety

- Writes: `default_tools_approval_mode = "writes"` makes Codex ask before any tool that is not read only (subject
  to the gate in section 5). The bridge answers Codex's approval request through its confirmation path. Today that
  path is a screen Approve/Deny tap (`bridge_runtime/bridge_screen/approval.rs`), whose rule is that consent comes
  from a presented request, never from model arguments. **Owner (2026-12-02): a spoken yes.** To keep that rule,
  the bridge, not the model, owns the yes:
  - The bridge opens a pending approval with an id. The voice model says what will change ("Delete the page 'Trip
    notes' in Notion?"), and the screen shows the same words.
  - Only the user's next speech turn, which must start after the request was presented, can answer it. The bridge
    reads that turn's input transcript and accepts a plain yes. Anything else, silence, a timeout, or the end of the
    call refuses. A yes the model claims in tool arguments is never enough.
  - The same rule covers connecting a server added by URL.
  - The exact yes phrases and the timeout are left to the builder. The trace records every answer.
- Tokens: Codex's credential file is added to the bridge's last-good backup set (decision 2026-11-23) with the same
  0600 and atomic-copy rules. It is never traced, logged or spoken.
- Egress: the app server runs with gid 3990, so it can reach any MCP host. No firewall change.
- A server added by URL is told apart from the catalog in `list_connections`, and connecting it needs a spoken yes.
- Who may use a connection: **owner (2026-12-02): anyone at the Echo.** Connection tools and results get no extra
  gating by speaker. Runs started remotely through the Port OS endpoint get the same tools. Writes still need the
  spoken yes above.

### 4.6 When things change

- After a connect, the tools appear in the next delegated thread. If a runner thread is already open in this call,
  the bridge starts a fresh one for the next task.
- Codex refreshes tokens. A refresh that fails shows as `needs_sign_in`; the runner's failed call tells the user
  "Notion needs signing in again" and offers to connect.

## 5. Proof

- **Gate first (coordinator's call).** Two facts decide whether approach B works at all, and neither is proven yet.
  1. Delegated threads may run only in code mode, with direct calls limited to `direct_only_tool_namespaces`
     (today `web` and `functions`; plan 3.3). `exec` cannot run on the Echo.
  2. Delegated threads set `approvalPolicy: "never"` (`crates/echo-codex/src/lib.rs`), which may stop Codex from
     asking the bridge before write tools.

  A spike runs the spoof MCP through `mcp_servers` in the Echo's app-server build. It proves three things: a
  connection's tools are called directly (adding their namespace to `direct_only_tool_namespaces` if needed),
  `tools/call` happens exactly once, and a write tool reaches the bridge as an approval request while shell, exec
  and patch stay inert. If direct calls fail, the design falls back to approach A for tool calls and keeps the
  catalog, the screen and the relay. If approvals cannot be raised without loosening the thread policy, catalog
  entries allow read-only tools only (`enabled_tools`) until that is solved.
- T3, no real service: the spoof MCP grows an OAuth authorization server (RFC 9728 and 8414 metadata, DCR, PKCE,
  `iss`). A fake relay stands in for Port OS. Scenario: `list_connections` → `connect_service` → the screen state
  carries the QR → the fake relay posts the callback → `completed` → a fresh runner thread calls a spoof tool once →
  a write tool asks for and gets a spoken yes → a forced expiry shows `needs_sign_in`.
- T5 on the Echo (coordinator): "connect Notion", scan with a phone, sign in, "find my page about X", close the loop
  through the Ring camera.

## 6. Left to the builder

- Exact screen-contract field names and the page layout, within section 4.3.
- The catalog's file format and location, and the `settings.toml` overlay shape.
- How the bridge answers Codex's MCP approval request on the wire (`mcpServer/elicitation/request` or the tool
  approval request), using the existing confirmation path.
- The login timeout (Codex's default unless it is under about 3 minutes).
- The Port OS relay message shape, agreed with portos-backend.
