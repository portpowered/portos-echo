# Connections (user MCP servers) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or
> superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> In this repository the coordinator runs each task as a factory lane (`docs/program/coordinator.md`); the task text
> is the lane payload.

**Goal:** The voice agent lists, connects, disconnects and tunes remote MCP servers ("connect Notion") with a QR
code on the home screen, sign-in on a phone, and Codex's MCP client running the connection.

**Architecture:** The bridge keeps the list of connections (shipped catalog plus the `settings.toml` overlay),
writes them into the Codex app server's user config with `config/batchWrite`, and drives
`mcpServer/oauth/login`. The phone's browser returns to `https://<echo-wifi-ip>:8765/callback`, where a bridge
TLS front forwards the request unchanged to Codex's plain listener on `127.0.0.1:8766`. The connection tools are
runner tools (the realtime voice model has no tools of its own; it hands work to the runner).

**Tech Stack:** Rust (echo-config, echo-codex, echo-boot, echo-bridge, echo-screen-contract, echo-spoof-mcp),
rustls + tokio-rustls + rcgen (already in `Cargo.lock`), TypeScript screen page with `qrcode-generator` (new, ADR).

**Spec:** [docs/design/2026-12-02-mcp-connections.md](../../design/2026-12-02-mcp-connections.md). Read it first.
Where this plan and the spec differ, the plan says so under "Changes from the spec" and the spec is updated in
Task 10.

## Changes from the spec (coordinator's calls, 2026-12-02)

1. **Runner tools only.** The realtime voice model has no tools of its own, so the six connection tools are
   runner dynamic tools. "Connect Notion" costs one hand-off before the QR shows.
2. **Static firewall rule.** The boot firewall is a fixed rule set the root role enforces, so it gains one fixed
   rule: `-A INPUT -i wlan0 -p tcp -m tcp --dport 8765 -j ACCEPT` (IPv4). The port is closed in practice because the
   bridge listens on it only while a login waits. It is not limited to the subnet. Port 8765 is a constant, not a
   `[connections]` key, because the root role cannot read `bridge.toml`.
3. **Approval modes `approve` and `read_only`.** `approve` (default) maps to Codex `approve`. `read_only` maps to
   Codex `writes`. Under the thread's `approvalPolicy: "never"`, Codex refuses write tools without asking
   (Task 1 proves this). The spoken-yes "ask" mode (spec 4.5) is **deferred** to a follow-up. It needs Codex
   approval requests answered from the next speech turn's transcript, and the owner does not want asking by
   default.
4. **Disconnect without a Codex logout.** The app server has no MCP logout (checked at `rust-v0.173.0`; only the CLI
   `codex mcp logout` calls `delete_oauth_tokens`). `disconnect_service` removes the server from config, reloads,
   and then removes that server's entries from `codex-home/.credentials.json` itself.
5. **Cancel through Codex's own listener.** There is no login-cancel method either. The bridge cancels by sending
   `GET /callback?error=access_denied&state=<state>` to Codex's listener on loopback. The `state` value is read
   from the authorization URL.
6. **A sixth tool, `connect_status`,** lets the runner check a pending login. Completion is also told to the voice
   with `thread/realtime/appendText`, so the Echo says "Notion is connected" without a new user turn.
7. **The session waits for the phone.** While a login waits, the automatic idle end of the voice session is held
   until the login settles or times out. An explicit end still ends at once and cancels the login (owner rule,
   2026-11-21).

## Global Constraints

- Linux is the only supported platform. Workers run tiers T0–T4 only: never the Echo, the Ring, Notion or any real
  account.
- This repository is public. It holds no secrets, client ids from real registrations, tokens, serial numbers,
  account ids or personal details. The coordinator's 2026-12-02 Notion probe client id is never written anywhere.
- No cloud relay and no new hosts: the only parties in a sign-in are the phone, the Echo and the server's own
  authorization server.
- Phone-facing port: `8765` (constant `CONNECT_CALLBACK_PORT`). Codex listener port: `8766` (`[connections]
  codex_callback_port`). Login timeout: `300` s (`[connections] login_timeout_secs`, allowed 30–600).
- Callback URL: `https://<echo-wifi-ipv4>:8765/callback`. Codex keys: `mcp_oauth_callback_url`,
  `mcp_oauth_callback_port = 8766`, `mcp_oauth_credentials_store = "file"`.
- Catalog v1: one entry, `notion`, display name `Notion`, url `https://mcp.notion.com/mcp`, DCR (no client id),
  approval `approve`.
- Port OS is never written to `mcp_servers`. It stays bridge-owned through `echo-mcp-client`.
- Delegated threads keep `approvalPolicy: "never"`, sandbox `read-only`, and shell, exec, patch and multi-agent off.
- Tokens, the authorization URL (it carries `state`), the code and the certificate key are never traced, logged,
  spoken or returned in a tool result.
- New dependencies: `rcgen`, `tokio-rustls` (both already in `Cargo.lock`) for `echo-bridge`, and
  `qrcode-generator` for `web/screen`. The coordinator signs these off in this plan; Task 6 records the npm one
  in ADR 0043. Keep lockfiles and follow the existing version style (owner, 2026-11-21: no pins beyond that).
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **No usable Wi-Fi address** (Wi-Fi down, or only loopback) when "connect Notion" is asked: no QR, no port
   opened, and a spoken reason. Pinned in Task 7 (`connect_without_wifi_address_refuses_before_login`).
2. **A late or stray phone request:** the phone scans after a timeout or cancel, or a scanner hits other paths.
   After settle the front is closed (connection refused). Only `GET /callback[/<segment>]` is forwarded, everything
   else gets 404, and each login is capped at 8 requests. Pinned in Task 5 and Task 7.
3. **A second connect while one waits:** the first login is cancelled and its QR replaced, never two listeners.
   Pinned in Task 7 (`second_connect_cancels_the_first`).
4. **Bad names and URLs from the model:** `portos`, the Port OS server's name, duplicates, upper case, `http://`
   to a non-loopback host, userinfo, fragments, more than 512 bytes. All are refused with a spoken-safe reason,
   and nothing is written. Pinned in Task 2.
5. **Bridge restart and restore:** saved connections are rendered again at the next call, tokens survive, a
   last-good restore brings back `.credentials.json` and the TLS pair, and a connections-only overlay change never
   asks for a bridge restart. Pinned in Tasks 2, 3 and 8.

---

### Task 1: Gate spike: Codex calls a connection's tool directly

Proves spec section 5 before anything else is built. **If test 1 fails, stop and report:** the design falls back to
approach A. Test 2 is informative: its answer decides how Task 7 handles a connect in the middle of a session.

**Files:**
- Create: `crates/echo-bridge/tests/pinned_media/voice/connection_direct.rs` (wire it into the `voice` module)
- Modify: `crates/echo-spoof-mcp/src/spoof_wire.rs` (add MCP `annotations`: `test.echo` `readOnlyHint: true`;
  `test.requires_approval` `readOnlyHint: false, destructiveHint: true`)

**Interfaces:**
- Consumes: the pinned app-server harness in `crates/echo-bridge/tests/pinned_media/voice/runner_skills.rs`
  (fake Responses/Live/Wyoming), `echo_spoof_mcp::Spoof` (`url()`, `snapshot()`).
- Produces: a written answer in the lane report, covering the exact namespace string Codex uses for a server
  named `spoof`, whether a reload adds tools to a live thread, the key shape of `.credentials.json` entries, and
  whether Codex reuses a stored DCR client after the redirect changes (read from `rmcp-client` at the release
  under test). Tasks 3 and 7 use these.

- [ ] **Step 1: Write `t3_pinned_connection_tool_is_called_directly`.** The app server is launched with
  the spoof in `mcp_servers.spoof` (`url`, `default_tools_approval_mode = "approve"`). The thread starts with
  `features.code_mode.direct_only_tool_namespaces = ["web","functions","mcp__spoof"]` and no `mcp_servers` key in
  the thread config. The fake Responses script calls the spoof's `test.echo` and then `test.requires_approval`
  directly. Assert:
  - The first Responses request lists both spoof tools as direct tools.
  - The spoof `snapshot()` shows exactly one `tools/call` for each.
  - No server request other than `item/tool/call` reached the client.
  - No Responses request lists `shell`, `exec`, `exec_command` or `apply_patch`.
- [ ] **Step 2: Add a `read_only` case to the same test.** With `default_tools_approval_mode = "writes"`, the call
  to `test.requires_approval` makes no `tools/call` at the spoof. Codex sends the client no approval request, and
  the model gets a refusal item.
- [ ] **Step 3: Write `t3_pinned_reload_adds_connection_to_live_thread`.** Start the thread with the namespace
  already declared and `mcp_servers` empty. Then `config/batchWrite` the spoof in, call `config/mcpServer/reload`,
  and run a second turn that calls `test.echo`. Record pass or fail; do not fail the lane on it.
- [ ] **Step 4: Run it on pe-ci.** `cargo test -p echo-bridge --test bridge_codex_media connection_direct --
  --nocapture`. Expected: test 1 passes; test 2 result recorded.
- [ ] **Step 5: Commit** `test(connections): prove direct MCP tool calls through the pinned app server`.

### Task 2: Connection config: catalog, overlay list, `[connections]`

**Files:**
- Create: `crates/echo-config/src/config_connections.rs`, `crates/echo-config/src/connections_catalog.toml`
- Modify: `crates/echo-config/src/lib.rs` (`BridgeConfig.connections`), `crates/echo-config/src/config_settings.rs`
  (overlay `connections`), `crates/echo-bridge/src/bridge_settings/bridge_settings.rs` (restart check)
- Test: unit tests beside each file; `crates/echo-config/src/config_rule_tests.rs` for the name/URL rules

**Interfaces:**
- Produces (all `pub` in `echo_config`):
  - `struct ConnectionsConfig { codex_callback_port: u16 /* 8766 */, login_timeout_secs: u64 /* 300 */ }`, as
    `BridgeConfig.connections`, decoded from an optional `[connections]` table (`deny_unknown_fields`).
  - `enum ApprovalMode { Approve, ReadOnly }`, serialized `"approve"`/`"read_only"`, with
    `fn codex_mode(self) -> &'static str` returning `"approve"`/`"writes"`.
  - `enum ConnectionSource { Catalog, User }`.
  - `struct CatalogEntry { name, display_name, aliases: Vec<String>, url, client_id: Option<String>,
    scopes: Vec<String>, enabled_tools: Option<Vec<String>>, approval: ApprovalMode }` and
    `fn connection_catalog() -> &'static [CatalogEntry]`, parsed once from the embedded TOML.
  - `struct SettingsConnection { name: String, url: Option<String>, approval: Option<ApprovalMode> }`. A `url` of
    `None` means "from the catalog".
  - `SettingsOverlay::connections(&self) -> &[SettingsConnection]`,
    `SettingsOverlay::with_connections(self, Vec<SettingsConnection>) -> Self`, and
    `SettingsOverlay::without_connections(&self) -> Self`.
  - `struct Connection { name, display_name, url, client_id: Option<String>, scopes: Vec<String>,
    enabled_tools: Option<Vec<String>>, approval: ApprovalMode, source: ConnectionSource }` and
    `fn resolve_connections(overlay: &SettingsOverlay, portos_name: Option<&str>) -> Result<Vec<Connection>, ConfigError>`.
  - `fn validate_connection_name(name: &str, portos_name: Option<&str>) -> Result<(), ConfigError>` and
    `fn validate_connection_url(url: &str) -> Result<(), ConfigError>`.

- [ ] **Step 1: Write the failing tests:**
  - `connections_section_defaults_and_bounds`: absent → `8766`/`300`; `login_timeout_secs = 29` and `601` rejected;
    `codex_callback_port = 8765` rejected (a private `PHONE_PORT: u16 = 8765` in echo-config, since echo-config
    and echo-boot do not depend on each other; Task 7 adds a bridge test that it equals `CONNECT_CALLBACK_PORT`);
    port below 1024 rejected; unknown key rejected.
  - `catalog_has_notion_with_dcr`: one entry, `name == "notion"`, `url == "https://mcp.notion.com/mcp"`,
    `client_id == None`, `approval == ApprovalMode::Approve`.
  - `overlay_round_trips_connections`: `[[connections]]` with `name = "notion"` and a user `name = "docs"`,
    `url = "https://mcp.example.test/mcp"`, `approval = "read_only"` decodes, merges and re-encodes unchanged.
  - `connection_names_and_urls_are_checked`: names must match `^[a-z][a-z0-9_]{0,31}$`. `portos`, the given Port
    OS name and duplicates are refused. URLs must be `https` with a host, no userinfo, no fragment and at most
    512 bytes. `http://127.0.0.1:…` is allowed only in `cfg(test)` builds or for loopback hosts (T3 spoof).
    `http://mcp.example.test` is refused.
  - `resolve_merges_catalog_and_user`: a catalog name without `url` takes the catalog entry and the overlay's
    approval, if any. A user entry gets `ConnectionSource::User` and `display_name = name`. A catalog name with a
    `url` is refused.
  - `connections_change_needs_no_restart` (in `bridge_settings`): saving an overlay that differs only in
    `connections` reports no restart.
- [ ] **Step 2: Run them; expect compile failures.** `cargo test -p echo-config connections` and
  `cargo test -p echo-bridge connections_change_needs_no_restart`.
- [ ] **Step 3: Implement.** The overlay's private-field rule stays: `connections` is one more allowlisted key.
  The restart check compares `without_connections()` on both sides.
- [ ] **Step 4: Run the tests and expect them to pass**, plus `cargo test -p echo-config` (the whole crate).
- [ ] **Step 5: Commit** `feat(config): connection catalog, overlay list and [connections]`.

### Task 3: Render connections into the app server's config

**Files:**
- Create: `crates/echo-codex/src/codex_connections.rs`
- Modify: `crates/echo-codex/src/lib.rs` (`ThreadSettings`), `crates/echo-bridge/src/bridge_operator/codex_routes.rs`
  (drop the `mcp_servers` launch override), the call-start path in `crates/echo-bridge/src/bridge_codex/call_host.rs`
  (write config before `thread/start`), and every test that asserts `"mcp_servers": {}` (listed by
  `grep -rn '"mcp_servers"' crates`)

**Interfaces:**
- Consumes: Task 2 `Connection`, `ApprovalMode::codex_mode`.
- Produces:
  - `echo_codex::codex_connections::McpServerEntry { name: String, url: String, client_id: Option<String>,
    scopes: Vec<String>, enabled_tools: Option<Vec<String>>, approval_mode: &'static str }`. echo-codex keeps
    no echo-config dependency; the bridge maps `Connection` to this.
  - `fn batch_write_params(servers: &[McpServerEntry], callback_url: Option<&str>, callback_port: u16) -> serde_json::Value`
    returns `config/batchWrite` params. They replace `mcp_servers` whole and set `mcp_oauth_callback_port` and
    `mcp_oauth_credentials_store = "file"`. When `callback_url` is `Some`, they also set `mcp_oauth_callback_url`.
    Field spelling follows the app server's generated schema at the release under test.
  - `fn connection_namespace(name: &str) -> String`, which gives the namespace Task 1 recorded (expected
    `mcp__<name>`).
  - `ThreadSettings::with_connections(self, names: &[String]) -> Self`. It appends `connection_namespace(name)`
    for each name to `features.code_mode.direct_only_tool_namespaces`, after `web`/`functions`. It composes with
    `with_web_search` in either order.
  - In the bridge: `pub(crate) async fn write_connections(io, servers, callback_url: Option<&str>, port: u16) -> Result<(), Error>`
    sends `config/batchWrite` and then `config/mcpServer/reload`.

- [ ] **Step 1: Write the failing tests:**
  - `batch_write_replaces_servers_and_sets_file_store`: one Notion entry gives `mcp_servers.notion.url`,
    `default_tools_approval_mode == "approve"`, no `oauth` table when `client_id` is `None`,
    `mcp_oauth_credentials_store == "file"` and `mcp_oauth_callback_port == 8766`. No callback URL key is
    present when `None`.
  - `batch_write_empty_list_clears_servers`: `mcp_servers == {}`.
  - `thread_settings_have_no_mcp_servers_pin`: `ThreadSettings::new(vec![])` config has no `mcp_servers` key.
    Update the two existing tests in `echo-codex/src/lib.rs` to match.
  - `connections_extend_direct_namespaces`: `with_connections(&["notion"])` after `with_web_search("disabled")`
    gives `["functions","mcp__notion"]`. Before it, the result is the same.
  - `launch_overrides_leave_mcp_servers_to_config` (codex_routes): no `mcp_servers` override;
    `cli_auth_credentials_store` is still `"file"`.
- [ ] **Step 2: Run them; expect failures.** Run `cargo test -p echo-codex` and
  `cargo test -p echo-bridge codex_routes`.
- [ ] **Step 3: Implement.** Each call writes the resolved connections before `thread/start`, with no callback
  URL. Task 7 adds it at connect time. The thread declares namespaces for every catalog name and every
  configured connection, so a connect made during the session needs only a reload (if Task 1 step 3 passed).
- [ ] **Step 4: Run the tests and expect them to pass.** Then run the pinned suites that asserted the old pin:
  `cargo test -p echo-bridge --test bridge_codex_media` on pe-ci.
- [ ] **Step 5: Commit** `feat(codex): write connections into app-server config`.

### Task 4: Boot firewall admits the phone-facing port

**Files:**
- Modify: `crates/echo-boot/src/firewall.rs` (IPv4 rule list), its tests in the same file

**Interfaces:**
- Produces: `pub const CONNECT_CALLBACK_PORT: u16 = 8765;` in `echo_boot::firewall`, which `echo-bridge` uses.

- [ ] **Step 1: Write `firewall_admits_connect_callback_on_wlan0_only`.** The IPv4 expected set contains
  `-A INPUT -i wlan0 -p tcp -m tcp --dport 8765 -j ACCEPT` once, after the ESTABLISHED rules. The IPv6 set does
  not. There is still no rule for 8766, and the `INPUT` policy is still DROP.
- [ ] **Step 2: Run and expect it to fail.** `cargo test -p echo-boot firewall`.
- [ ] **Step 3: Add the rule and the constant.** The watcher's "matches" check must accept the new set and
  repair a table that lacks the rule.
- [ ] **Step 4: Run and expect it to pass.** `cargo test -p echo-boot`.
- [ ] **Step 5: Commit** `feat(boot): admit the connection callback port on wlan0`.

### Task 5: The bridge's TLS callback front and Wi-Fi address

**Files:**
- Create: `crates/echo-bridge/src/bridge_connections/mod.rs`, `callback_front.rs`, `connect_tls.rs`, `wifi_address.rs`
- Modify: `crates/echo-bridge/Cargo.toml` (`rcgen`, `tokio-rustls`), `crates/echo-bridge/src/lib.rs`
  (`mod bridge_connections`), `crates/echo-bridge/src/bridge_state/layout.rs` (`RESERVED` gains `connect-tls`)

**Interfaces:**
- Produces:
  - `pub(crate) struct CertPair { cert_der: Vec<u8>, key_der: Vec<u8> }` and
    `pub(crate) fn load_or_create_cert(private: &Path) -> Result<CertPair, Error>`. This keeps `connect-tls/cert.pem`
    and `connect-tls/key.pem` under the private directory: mode 0600, atomic write, made once. The certificate is
    self-signed with CN `Echo` and is valid for 3650 days.
  - `pub(crate) struct CallbackFront`, with
    `pub(crate) async fn open(cert: &CertPair, bind: SocketAddr, codex_port: u16) -> Result<CallbackFront, Error>`,
    `pub(crate) async fn close(self)` and `pub(crate) fn forwarded(&self) -> u32`.
  - `pub(crate) fn wifi_ipv4() -> Result<Ipv4Addr, Error>`. It uses a UDP socket `connect` to a TEST-NET address
    (no packet is sent) and refuses loopback and unspecified addresses.

- [ ] **Step 1: Write the failing tests** (T3, loopback only, ephemeral ports):
  - `front_forwards_callback_path_and_query_unchanged`: a fake Codex listener records
    `GET /callback?code=c&state=s&iss=https%3A%2F%2Fas.test` and `GET /callback/abc123?code=c&state=s` exactly.
    The client sees status 200 and a body containing `You can go back to your Echo.`
  - `front_maps_codex_failure_to_retry_page`: Codex 400 gives a body containing `Sign-in did not finish`. No
    Codex body text is copied.
  - `front_refuses_other_paths_and_methods`: `GET /`, `GET /favicon.ico` and `POST /callback` return 404, and
    nothing is forwarded.
  - `front_caps_requests_and_head_size`: the 9th request and a request head over 8 KiB are refused, and
    `forwarded()` stays at most 8.
  - `front_close_releases_port`: after `close().await`, connecting to the port is refused.
  - `cert_is_created_once_with_private_modes`: a second call returns the same DER, both files are 0600, and the
    key is never in `Debug` output.
- [ ] **Step 2: Run and expect them to fail.** `cargo test -p echo-bridge bridge_connections`.
- [ ] **Step 3: Implement.** Use rustls with the `ring` provider (the crate's existing feature set), and
  `tokio-rustls`. Write a minimal HTTP/1.1 head parse or use hyper's http1 server, whichever stays within the
  lockfile. Forward with plain TCP to `127.0.0.1:{codex_port}`.
- [ ] **Step 4: Run and expect them to pass.** Then run `make lint-deps`.
- [ ] **Step 5: Commit** `feat(bridge): TLS callback front for connection sign-in`.

### Task 6: Screen state with the QR code (contract change: coordinator lane)

**Files:**
- Modify: `crates/echo-screen-contract/src/lib.rs`, `crates/echo-screen-contract/tests/screen_wire.rs` and its
  `screen_wire/` fixtures, `schemas/screen/*.json` (regenerated), `web/screen/src/model.ts` (regenerated),
  `web/screen/src/page.ts`, `web/screen/src/screen.css`, `web/screen/package.json` and `package-lock.json`
- Create: `web/screen/src/connect.ts`, a test in `web/screen/tests/`, `docs/adr/0043-screen-qr-generator.md`
  (indexed in `docs/adr/README.md`)

**Interfaces:**
- Produces:
  - `UiState::Connect { attempt_id: String, service: String, authorization_url: String, expires_at_unix: u64, muted: bool }`
    (wire `"state":"connect"`).
  - `UiState::ConnectDone { service: String, connected: bool, muted: bool }` (wire `"connect_done"`).
  - `UiAction::CancelConnect { attempt_id: String }` (wire `"cancel_connect"`).
  - TS `renderConnect(root, state)` in `connect.ts`. It draws the face's eyes (as the home page does), the
    service name, an SVG QR of `authorization_url` (`qrcode-generator`, type 0 = auto, error correction `L`),
    "Scan with your phone" and an `m:ss` countdown from `expires_at_unix` (reuse `expiry.ts`). A Cancel button
    sends `cancel_connect`. The URL is never shown as text.

- [ ] **Step 1: Write the failing tests:**
  - Rust wire: `connect_round_trips` and `connect_rejects_missing_fields` (follow the `open_ai_signin` cases), plus
    `cancel_connect_action_round_trips`.
  - Web: `connect page shows QR and countdown, never the URL`. Render `connect` with a 600-byte URL; assert one
    `svg` QR, the service name and a countdown, and that `document.body.textContent` does not contain the URL. The
    QR decodes back to the URL. Decode it with the library's own data model by comparing the module matrix from
    `qrcode(0,'L').addData(url)`; no decoder dependency.
  - Web: `connect_done shows connected then failed copy`: `Notion connected` / `Notion did not connect`.
- [ ] **Step 2: Run and expect them to fail.** Run `cargo test -p echo-screen-contract`, and in `web/screen`
  run `npm test`.
- [ ] **Step 3: Implement.** Add the variants, then regenerate the schemas and model (`npm run generate:schema`).
  Add the dependency and the page. ADR 0043 records why `qrcode-generator` was chosen: MIT, no dependencies,
  a small bundle, and SVG output. It also records the alternatives that were turned down.
- [ ] **Step 4: Run and expect them to pass.** Run `cargo test -p echo-screen-contract`, then
  `npm run lint && npm test` in `web/screen`, then `make lint-docs`.
- [ ] **Step 5: Commit** `feat(screen): connect state with QR code`.

### Task 7: Connections owner and the six runner tools

**Files:**
- Create: `crates/echo-bridge/src/bridge_connections/owner.rs`, `tools.rs`, `login.rs`, `credentials.rs`, and
  `tests.rs`
- Modify: `crates/echo-bridge/src/bridge_codex/call_events.rs` (route `mcpServer/oauthLogin/completed`),
  `crates/echo-bridge/src/bridge_codex/call_tools.rs` (`with_connections`, select arm),
  `crates/echo-bridge/src/bridge_voice/controls/voice_tools.rs` (specs, routing in `Session::call_tool`),
  the screen owner in `crates/echo-bridge/src/bridge_runtime/bridge_screen/` (hold `Connect` over voice-activity
  frames, as with `OpenAiSignin`), the session idle-end path (hold while a login waits), and `bridge_trace`
  (`connection.*` events)

**Interfaces:**
- Consumes:
  - Task 2: `resolve_connections`, `validate_connection_*`, `SettingsOverlay::with_connections`.
  - Task 3: `write_connections`, `connection_namespace`.
  - Task 4: `CONNECT_CALLBACK_PORT`.
  - Task 5: `CallbackFront`, `load_or_create_cert`, `wifi_ipv4`.
  - Task 6: `UiState::Connect`, `UiState::ConnectDone` and `UiAction::CancelConnect`.
- Produces:
  - Tool names (constants in `tools.rs`): `list_connections`, `connect_service`, `connect_status`,
    `cancel_connect`, `disconnect_service`, `set_connection_approval`. Each schema has
    `additionalProperties: false`. `connect_service` takes `{name}` or `{name, url}`. `set_connection_approval`
    takes `{name, mode: "approve"|"read_only"}`.
  - `pub(crate) struct ConnectionRequest { tool: ConnectionTool, args: Value, reply: oneshot::Sender<ToolResult> }`.
    These are routed like `SessionRequest`: `Session::call_tool` sends them and `ToolSession` answers them, because
    only the call owns the app-server IO.
  - `pub(crate) struct ConnectionsOptions { phone_port: u16, codex_port: u16, timeout: Duration, address: Arc<dyn Fn() -> Result<String, Error> + Send + Sync> }`.
    The production defaults are `CONNECT_CALLBACK_PORT`, the config port and timeout, and `wifi_ipv4`. T3 injects
    a port and the host name `echo.test`.
  - `Event::ConnectLogin { name: String, success: bool }`, from `Call::project` for the `mcpServer/oauthLogin/completed`
    notification (it has no `threadId`) while a login waits. Other thread-less notifications stay dropped.
  - `pub(crate) fn remove_server_tokens(codex_home: &Path, name: &str) -> Result<u32, Error>` in `credentials.rs`.
    It does an atomic, 0600 rewrite of `.credentials.json` without the entries for `name` (key shape from Task 1)
    and returns the count removed. A missing file counts as 0.
- Tool results are short text for the runner to speak from. States are `available`, `connecting`, `connected`,
  `needs_sign_in` and `error`, mapped from `mcpServerStatus/list` auth status plus the owner's pending login.

- [ ] **Step 1: Write the failing tests** (`tests.rs`, with a fake app-server IO and the Task 5 front on
  ephemeral ports):
  - `list_shows_catalog_and_user_with_states`: Notion `available`, user `docs` `connected` (status `oAuth`) with
    source `user`.
  - `connect_writes_config_opens_front_and_shows_qr`. The order of effects is: overlay write, `config/batchWrite`
    with `mcp_oauth_callback_url == "https://echo.test:<port>/callback"`, `config/mcpServer/reload`, front open,
    `mcpServer/oauth/login {name:"notion"}`, then screen `Connect` with the returned URL. The tool text does not
    contain the URL or `state`.
  - `connect_completion_closes_front_and_announces`: `ConnectLogin{success:true}` closes the port, shows
    `ConnectDone{connected:true}`, sends `thread/realtime/appendText` with `Notion is connected.`, and traces
    `connection.login` with `success=true` and no URL.
  - `connect_timeout_cancels_through_codex_listener`: at expiry the fake Codex listener receives
    `GET /callback?error=access_denied&state=<state from URL>`, the front closes, and `ConnectDone{connected:false}`
    shows.
  - `second_connect_cancels_the_first`.
  - `connect_without_wifi_address_refuses_before_login`: no front, no login call, and text says the Echo is not on
    Wi-Fi.
  - `connect_by_url_adds_user_connection`: an overlay entry with `source` user. A bad URL or name is refused with
    nothing written.
  - `explicit_end_cancels_login_and_idle_end_waits`.
  - `cancel_action_from_screen_cancels`: `UiAction::CancelConnect` with the current attempt cancels; a stale
    attempt id is ignored.
  - `disconnect_removes_config_and_tokens`. The overlay entry goes, `batchWrite` is sent without the server, and
    then reload. `remove_server_tokens` leaves other servers' entries byte-identical.
  - `set_approval_writes_overlay_and_codex_mode`: `read_only` gives `default_tools_approval_mode == "writes"`,
    then reload.
  - `runner_catalog_lists_six_connection_tools` (in `voice_tools` tests). Port OS tools named like a connection
    tool are refused by the catalog's reserved names.
  - `reconnect_clears_stored_registration_first`: `connect_service` on a connection that already has stored
    entries calls `remove_server_tokens` before `mcpServer/oauth/login`. DCR then runs again with the current
    redirect, whatever Codex does with a stored client after the Wi-Fi address changes (spec section 6).
  - `phone_port_constants_agree`: echo-config's `PHONE_PORT` equals `echo_boot::firewall::CONNECT_CALLBACK_PORT`.
- [ ] **Step 2: Run and expect them to fail.** `cargo test -p echo-bridge bridge_connections`.
- [ ] **Step 3: Implement.** Runs started through the Port OS endpoint use the same runner host, so they get the
  same six tools (spec 4.5: anyone at the Echo). If Task 1 step 3 failed, a connect made during a session adds the namespace and
  starts a fresh runner thread at the next turn boundary instead of relying on reload. Record which path was
  built in the lane report.
- [ ] **Step 4: Run and expect them to pass,** then `cargo test -p echo-bridge` and `make lint`.
- [ ] **Step 5: Commit** `feat(bridge): connection tools, sign-in flow and screen QR`.

### Task 8: Last-good covers connection tokens and the TLS pair

**Files:**
- Modify: `crates/echo-bridge/src/bridge_state/layout.rs` (`Item::McpCredentials`, `Item::ConnectTls`),
  `crates/echo-bridge/src/bridge_state/tests.rs`

**Interfaces:**
- Produces: `Item::McpCredentials` → key `codex-home/.credentials.json`, file, mode 0600, present when
  `codex.home` is set. `Item::ConnectTls` → key `connect-tls`, directory, mode 0700.

- [ ] **Step 1: Write the failing tests.**
  - `layout_lists_mcp_credentials_and_connect_tls`.
  - `snapshot_and_restore_round_trip_connection_state`: bytes are equal after restore, and the modes are kept.
  - `missing_credentials_file_is_not_an_error`: the file appears only after the first connect.
- [ ] **Step 2: Run and expect them to fail.** `cargo test -p echo-bridge bridge_state`.
- [ ] **Step 3: Add the two items.** Follow `ChatgptAuth` for the file and `Prompts` for the directory.
- [ ] **Step 4: Run and expect them to pass.**
- [ ] **Step 5: Commit** `feat(state): back up connection tokens and TLS pair`.

### Task 9: Spoof OAuth server and the T3 journey

**Files:**
- Modify: `crates/echo-spoof-mcp/src/lib.rs` (`Options::oauth_server`, `Fault::ExpireTokens`),
  `crates/echo-spoof-mcp/src/spoof_http.rs`
- Create: `crates/echo-spoof-mcp/src/spoof_oauth.rs`, `crates/echo-bridge/tests/pinned_media/voice/connections_journey.rs`

**Interfaces:**
- Produces, when `Options.oauth_server` is true:
  - `/.well-known/oauth-protected-resource` points to the spoof itself.
  - `/.well-known/oauth-authorization-server` has `authorization_response_iss_parameter_supported: true`.
  - `POST /register` refuses a non-loopback `http` redirect with 400 `invalid_redirect_uri` and the description
    `Redirect URI must use HTTPS unless it is a loopback HTTP URI`.
  - `GET /authorize` returns 302 to `redirect_uri?code&state&iss` (PKCE S256 required).
  - `POST /token` handles authorization code and refresh.
  - `/mcp` requires the bearer token.
  - `Fault::ExpireTokens` makes the access token and the refresh token invalid.

- [ ] **Step 1: Write the spoof tests:** `register_refuses_plain_http_lan_redirect`,
  `register_accepts_https_lan_and_loopback_http`, `authorize_redirects_with_iss_and_requires_pkce`,
  `token_exchange_and_refresh`, `expired_tokens_get_401`.
- [ ] **Step 2: Run and expect them to fail; implement; run and expect them to pass.** `cargo test -p echo-spoof-mcp`.
- [ ] **Step 3: Write `t3_pinned_connections_journey`.** The pinned app server runs with the real bridge
  connection owner, the spoof with `oauth_server`, and the address `echo.test`. The test client plays the phone:
  reqwest resolves `echo.test` to `127.0.0.1` and accepts the bridge's certificate. The fake Responses scripts the
  runner. Assert in order:
  1. `list_connections` lists `spoof` as `available`.
  2. `connect_service {name:"spoof"}` publishes a screen frame `connect` whose `authorization_url` is the spoof
     `/authorize`.
  3. The phone follows the URL and the 302 to the bridge front, and gets `You can go back to your Echo.`
  4. `ConnectDone{connected:true}` appears, and the phone port is refused afterwards.
  5. The next runner turn calls `test.echo` and `test.requires_approval` directly; the spoof shows one
     `tools/call` each and the client saw no approval request.
  6. `set_connection_approval {name:"spoof", mode:"read_only"}`, then a write call, gives zero new `tools/call`.
  7. `Fault::ExpireTokens`, then `list_connections`, shows `needs_sign_in`.
  8. `disconnect_service` leaves `spoof` out of `mcpServerStatus/list` and removes its entries from
     `.credentials.json`.
  9. The trace and the bridge log do not contain the access token, the refresh token, the code or the `state`
     value.
- [ ] **Step 4: Run on pe-ci.** `cargo test -p echo-bridge --test bridge_codex_media connections_journey`.
  Expected: PASS.
- [ ] **Step 5: Commit** `test(connections): T3 sign-in journey through the TLS front`.

### Task 10: Docs

**Files:**
- Modify: `docs/design/2026-12-02-mcp-connections.md` (status `approved`; fold in "Changes from the spec" 1–7),
  `docs/configuration.md` (`[connections]` and the overlay's `[[connections]]`), `docs/architecture.md`
  (`bridge_connections`), `docs/program/plan.md` section 3.3 (a connection's namespace is a
  direct-only namespace), and `docs/program/decisions.md` (the deferred "ask" mode as an open item)

- [ ] **Step 1: Edit the docs.** Use the exact names from Tasks 2–7.
- [ ] **Step 2: Run** `make lint-docs`. Expected: exit 0.
- [ ] **Step 3: Commit** `docs(connections): config, architecture and plan amendments`.

### Order and lanes

Task 1 goes first and gates everything. Tasks 2, 4, 5 and 6 are independent of each other. Task 3 needs 2.
Task 7 needs 2–6. Task 8 can run any time after 5. Task 9 needs 7. Task 10 goes last. After Task 9 the
coordinator runs T5 on the Echo: put the phone on the Echo's Wi-Fi, say "connect Notion", scan, accept the
warning, sign in, ask for a page, and close the loop through the Ring camera.
