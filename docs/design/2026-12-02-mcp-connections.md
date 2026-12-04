---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: approved by the owner (2026-12-02); plan in docs/superpowers/plans/2026-12-02-mcp-connections.md
---

# Connections: user MCP servers on the Echo, set up by voice

Owner (2026-12-02): enable custom MCPs on the Echo, "able to do things like look up files in notion and whatever".
The screen shows the OAuth/SSO sign-in, the bridge handles token refresh, and "the registered mcps would have to be
enumerated and listable by the agent". Setup is agentic: "the voice agent [should] be able to enumerate the MCPs it
can support and like render them and generate the QR in line on the primary page", so "the user can mostly just
talk without going to a config page". Connections are "config based as much as possible", starting from "a curated
list". The owner chose to finish sign-in on a phone through a QR code, and chose Codex's MCP client to run the
connections ("since that works easier"). Then: "we can't use a cloud relay, we have to work device side only".

The [implementation plan](../superpowers/plans/2026-12-02-mcp-connections.md) changes seven details of this
design: runner-only tools, a fixed firewall rule, `approve`/`read_only` with the spoken-yes mode deferred,
disconnect without a Codex logout, cancel through Codex's listener, a `connect_status` tool, and the session
waiting for the phone. Its section "Changes from the spec" is the authority until Task 10 folds them in here.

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

- Any cloud relay, Port OS included. The phone's browser returns to the Echo itself over the local network.
- Signing in on the Echo's own screen. Google refuses OAuth inside embedded WebViews, and the screen app cannot
  reach the internet (the boot firewall lets only gid 3990 out).
- Signing in on a PC through `echo-setup`.
- Stdio MCP servers (single-binary plan: a stdio server written for Node does not run on the Echo).
- Searching the public MCP Registry. A later step can add it; the curated catalog comes first.
- Moving Port OS onto Codex's MCP client.

Anti-goals (a failure even if it works):

- Tokens or refresh tokens leave the Echo, other than in the bridge's own last-good backups.
- Any party other than the phone, the Echo and the MCP server's own authorization server takes part in a sign-in.
- The callback port is reachable from the network when no sign-in is waiting.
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
- A callback URL that is not loopback is used as the `redirect_uri` as given. The local listener waits for the
  callback on the configured port, on the path of that URL, bound to all interfaces
  (`rmcp-client/src/perform_oauth_login.rs`, `resolve_redirect_uri`, `callback_bind_host`).
- Mix-up protection (`rmcp-client/src/oauth_callback.rs`): if the authorization server supports `iss` in the
  response, one shared callback URL is used; otherwise Codex appends a per-server id (a hash of the server URL) as
  the last path segment.
- Client registration (`rmcp-client/src/oauth_client_registration.rs`): `auto` prefers CIMD and falls back to DCR.
  Codex's CIMD is a ChatGPT-hosted document that requires a loopback callback, so it cannot be used with a phone.
  Connections use **DCR**, or a fixed `oauth.client_id` from the catalog when a server has no DCR.
- App server (`app-server/README.md`): `mcpServer/oauth/login` takes a configured server's `name` and returns
  `authorizationUrl`; `mcpServer/oauthLogin/completed` reports the result by `loginId`; `mcpServerStatus/list`
  reports each server's state and capabilities; `config/mcpServer/reload` reloads config. A fresh thread uses a
  saved grant.

## 4. The design

### 4.1 Sign-in on the phone, back to the Echo over Wi-Fi

No cloud relay: the phone's browser returns straight to the Echo on the local network.

```text
Echo (bridge + Codex)                                       Phone (same Wi-Fi)
  "connect Notion"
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
  The firewall admits 8765 from the local subnet only, and only for the login's lifetime.
- **The certificate (owner, 2026-12-02: the self-signed fallback "is fine").** The bridge makes one self-signed
  certificate for the Echo, keeps it with its private state and covers it in the last-good backups. The phone warns
  once per sign-in. The voice agent tells the user what to tap. The code in the redirect is useless without the
  PKCE verifier, which never leaves Codex, so a device on the
  network that answers in the Echo's place gains nothing. `rcgen` is already in the lockfile; making it a normal
  dependency of the bridge needs the coordinator's sign-off.
- **The Wi-Fi address changes.** The bridge reads its current Wi-Fi address before each login, rewrites
  `mcp_oauth_callback_url` and reloads (`config/mcpServer/reload`). The next login registers the client again
  with the new redirect (section 6). A saved grant keeps refreshing whatever the address, because refresh needs no redirect.
- **Phone and Echo must share a network.** When the phone cannot reach the Echo, the login times out, the screen
  says so, and the agent explains that the phone has to be on the Echo's Wi-Fi.
- **Mix-up protection** stays Codex's: Notion and Linear send `iss`, so one shared callback path is used; a server
  without `iss` gets Codex's per-server path segment, which the bridge forwards unchanged.

### 4.2 Agent tools

Bridge-owned tools, offered to the **realtime voice model** (so "connect Notion" shows the QR at once, without a
hand-off) and to the delegated runner:

| Tool | Does |
| --- | --- |
| `list_connections` | The curated catalog plus the user's added servers, each with its state: `available`, `connecting`, `connected`, `needs_sign_in`, `error`. State comes from `mcpServerStatus/list` |
| `connect_service {name}` or `{url, name}` | Writes the connection to config if it is new, reloads, opens the callback port, calls `mcpServer/oauth/login`, shows the QR. Scanning and signing in is the user's consent, so a `url` the catalog does not know needs no extra yes |
| `cancel_connect` | Cancels the pending login and clears the QR |
| `disconnect_service {name}` | Deletes the saved grant and removes the connection (catalog entries go back to `available`) |
| `set_connection_approval {name, mode}` | Writes the connection's `default_tools_approval_mode` (`approve`, `writes`, `prompt`) to the overlay and reloads |

The connected servers' own tools (Notion's search, fetch and so on) reach only the delegated runner, through Codex,
with Codex's tool search when the catalog is large.

### 4.3 The screen

A new home-page state beside the face, not in Settings:

```text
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
  `approve`). It starts with Notion (`https://mcp.notion.com/mcp`, DCR). Each later entry must be checked to support
  DCR, or must carry a public client id.
- **User connections** live in the home `settings.toml` overlay, which the agent and Settings can write: the
  catalog entries the user connected, and any added by URL. The overlay today can only change Port OS scopes and
  allowlist; it grows a `connections` list.
- The bridge renders connections into the app server's config: `mcp_servers.<name>`, plus the global
  `mcp_oauth_callback_url` (from the current Wi-Fi address, section 4.1), `mcp_oauth_callback_port` and
  `mcp_oauth_credentials_store = "file"` (no keyring on the Echo). Port OS is never rendered there.
- `[connections]` in `bridge.toml` holds the two ports (default 8765 for the phone, 8766 for Codex's listener) and
  the login timeout.
- `[codex]` keeps everything else as it is.

### 4.5 Safety

- Writes: **owner (2026-12-02): always approve.** "It can ask but i won't want it to generally ... we prefer to
  always approve and if not, then the agent can modify the config or whatever that sets the approval mode." Every
  connection defaults to `default_tools_approval_mode = "approve"`, so Codex calls write tools without asking and
  delegated threads keep `approvalPolicy: "never"`. The user can say "ask me before Notion changes anything", and the
  agent sets that connection to `writes` (or `prompt`) with `set_connection_approval`.
- When a connection is set to ask, the bridge answers Codex's approval request with a spoken yes (owner,
  2026-12-02). The existing confirmation path is a screen Approve/Deny tap (`bridge_runtime/bridge_screen/approval.rs`),
  whose rule is that consent comes from a presented request, never from model arguments. To keep that rule, the
  bridge, not the model, owns the yes:
  - The bridge opens a pending approval with an id. The voice model says what will change ("Delete the page 'Trip
    notes' in Notion?"), and the screen shows the same words.
  - Only the user's next speech turn, which must start after the request was presented, can answer it. The bridge
    reads that turn's input transcript and accepts a plain yes. Anything else, silence, a timeout, or the end of the
    call refuses. A yes the model claims in tool arguments is never enough.
  - The exact yes phrases and the timeout are left to the builder. The trace records every answer.
- Tokens: Codex's credential file is added to the bridge's last-good backup set (decision 2026-11-23) with the same
  0600 and atomic-copy rules. It is never traced, logged or spoken.
- Egress: the app server runs with gid 3990, so it can reach any MCP host. No egress change.
- Ingress: the firewall's only new rule admits the phone-facing port from the local subnet while a login waits
  (section 4.1). Codex's listener port is never admitted.
- A server added by URL is told apart from the catalog in `list_connections`.
- Who may use a connection: **owner (2026-12-02): anyone at the Echo.** Connection tools and results get no extra
  gating by speaker. Runs started remotely through the Port OS endpoint get the same tools.

### 4.6 When things change

- After a connect, the tools appear in the next delegated thread. If a runner thread is already open in this call,
  the bridge starts a fresh one for the next task.
- Codex refreshes tokens. A refresh that fails shows as `needs_sign_in`; the runner's failed call tells the user
  "Notion needs signing in again" and offers to connect.

## 5. Proof

- **Direct calls are required (owner, 2026-12-02: "the tool can be called by the agent directly").** Delegated
  threads may run only in code mode, with direct calls limited to `direct_only_tool_namespaces` (today `web` and
  `functions`; plan 3.3), and `exec` cannot run on the Echo. The bridge adds the connections' namespace to
  `direct_only_tool_namespaces`. The first lane proves it with the spoof MCP in `mcp_servers` in the Echo's
  app-server build: the tool is called directly, `tools/call` happens exactly once, nothing asks for approval under
  `approve`, and shell, exec and patch stay inert. If Codex cannot call them directly, the design falls back to
  approach A (owner, 2026-12-02: "if not possible we may delegate back to using our own custom auth system"): the
  bridge runs sign-in, tokens and tool calls itself, and keeps the catalog, the agent tools, the screen and the Wi-Fi
  callback of section 4.1 unchanged.
- T3, no real service: the spoof MCP grows an OAuth authorization server (RFC 9728 and 8414 metadata, DCR, PKCE,
  `iss`) that refuses non-loopback plain-HTTP redirects, as Notion does. A test client plays the phone: it follows
  the QR's URL and the redirect to the bridge's HTTPS front, accepting its certificate. Scenario:
  `list_connections` → `connect_service` → the screen state carries the QR → the redirect reaches Codex through the
  front → `completed` → the port is closed again → a fresh runner thread calls a spoof read and a spoof write tool
  once each without asking →
  `set_connection_approval` to `writes` → the write asks and gets a spoken yes → a forced expiry shows `needs_sign_in`.
- T5 on the Echo (coordinator): with the phone on the Echo's Wi-Fi, "connect Notion", scan, accept the warning,
  sign in, "find my page about X", close the loop through the Ring camera.

## 6. Left to the builder

- Exact screen-contract field names and the page layout, within section 4.3.
- The catalog's file format and location, and the `settings.toml` overlay shape.
- How the bridge answers Codex's MCP approval request on the wire (`mcpServer/elicitation/request` or the tool
  approval request), using the existing confirmation path.
- The login timeout (Codex's default unless it is under about 3 minutes).
- Whether Codex reuses a stored client registration after the redirect changes; if it does, the bridge clears it so
  the next login registers again.
- Certificate lifetime and subject (the Echo's addresses change, so the phone warns whatever the subject says).
