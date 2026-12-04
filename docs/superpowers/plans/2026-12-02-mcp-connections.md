---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: proposed; device-side Tasks 1-10 accepted 2026-12-02, Tasks 11-15 added 2026-12-04 pending the owner's review
---

# Connections (user MCP servers) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or
> superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> In this repository the coordinator runs each task as a factory lane (`docs/program/coordinator.md`); the task text
> is the lane payload.

**Goal:** The voice agent lists, connects, disconnects and tunes connections ("connect Gmail", "connect Notion",
"connect Port OS") with a QR code on the home screen and the last step on a phone. The runner uses the connected
services' tools and shows their results on the screen, and every new screen passes the look check.

**Architecture:** Three sources behind one set of runner tools (spec 4.1):

- **ChatGPT connectors** through Codex's built-in `codex_apps` server: the QR is the app's `installUrl`, and the
  bridge polls `app/list {forceRefetch}` until the app is linked.
- **Device-side MCP servers** in the app server's `mcp_servers`: the bridge drives `mcpServer/oauth/login`, and
  the phone's browser returns to `https://<echo-wifi-ip>:8765/callback`, where a bridge TLS front forwards the
  request unchanged to Codex's plain listener on `127.0.0.1:8766`.
- **Port OS**: stays bridge-owned. Its device-code relink gains a QR.

The bridge keeps the list (ChatGPT's live directory, the shipped device catalog and the `settings.toml` overlay)
and writes Codex's config with `config/batchWrite`. The connection tools are runner tools (the realtime voice model
has no tools of its own; it hands work to the runner). Connector content reaches the screen through the existing
A2UI `screen_render`, never the trace.

**Tech Stack:** Rust (echo-config, echo-codex, echo-boot, echo-bridge, echo-screen-contract, echo-spoof-mcp),
rustls + tokio-rustls + rcgen (already in `Cargo.lock`), TypeScript screen page with `qrcode-generator` (new, ADR),
the render-snapshot harness in `web/screen/tests/render-snapshots/`.

**Spec:** [docs/design/2026-12-02-mcp-connections.md](../../design/2026-12-02-mcp-connections.md). Read it first.
Where this plan and the spec differ, the plan says so under "Changes from the spec" and the spec is updated in
Task 10.

**Testing (owner, 2026-12-04):** verify each task on hosted CI with targeted runs, not pe-ci. pe-ci is only for
release builds and the device.

## Changes from the spec (coordinator's calls, 2026-12-02; 8 and 9 added 2026-12-04)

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
8. **ChatGPT connectors are the first source** (spec 4.3). These rules apply:
   - Launch: `features.apps = true` in ChatGPT mode only; `features.plugins`, `tool_suggest` and the remote plugin
     and skill features stay off.
   - Approval: `[apps._default] default_tools_approval_mode = "approve"`.
   - Code mode: one direct namespace per linked connector, `mcp__codex_apps__<runtimeName>`. These come from
     `app/installed` before `thread/start`, because the namespace match is exact and has no wildcard.

   The same six tools route by source. Tasks 11 to 15 are added; Task 1 also proves the `codex_apps` path.
9. **Connector content is never traced.** `delegation.tool` rows for connection namespaces and for
   `screen_render` keep structure only, whatever `trace.payloads` says (Task 13). This lands before any connector
   tool is offered to a runner.

## Global Constraints

- Linux is the only supported platform. Workers run tiers T0–T4 only: never the Echo, the Ring, Notion or any real
  account.
- This repository is public. It holds no secrets, client ids from real registrations, tokens, serial numbers,
  account ids or personal details. The coordinator's 2026-12-02 Notion probe client id is never written anywhere.
- No relay of ours and no new hosts. The only parties in a sign-in are the phone, the Echo, ChatGPT (for its own
  connectors) and an MCP server's own authorization server.
- Test content is synthetic: no real emails, pages, calendars, names or addresses in fixtures or snapshots.
- The Ring camera snapshot used in the device look check is never saved or committed.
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
6. **The ChatGPT source in API-key mode or signed out:** `list_connections` shows no ChatGPT entries and
   `connect_service {name:"gmail"}` says why, with no QR. The `codex_apps` namespace is never declared. Pinned in
   Task 11.
7. **Connector content leaking:** with `trace.payloads = true`, a connector result and a `screen_render` built
   from it leave no content in the trace, log or tool-result echo. Pinned in Task 13.
8. **A connector-supplied image URL** (an email's inline image or tracking pixel), literal or bound through the
   data model, is refused by `screen_render`. Pinned in Task 13.

---

### Task 1: Gate spike: Codex calls a connection's tool directly

Proves spec section 5 before anything else is built. **If Step 1 fails, stop and report:** the device source falls
back to approach A. Steps 3 and 5 are informative: their answers decide how Tasks 7 and 11 handle a connect in the
middle of a session.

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
- [ ] **Step 4: Write `t3_pinned_codex_apps_tool_is_called_directly`** (the ChatGPT source, spec 3.2). Serve the
  spoof at `<spoof>/backend-api/ps/mcp` and point the app server's `chatgpt_base_url` at `<spoof>/backend-api`.
  The spoof's `tools/list` marks `test.echo` and `test.requires_approval` with a connector id and connector name
  `Spoof Mail` in `_meta`, the way the hosted server does (read `codex-mcp/src/codex_apps.rs` at the pinned
  release). Launch with `features.apps = true`, ChatGPT-mode auth from the pinned harness's ChatGPT fixture, and
  `[apps._default] default_tools_approval_mode = "approve"`. The thread lists `mcp__codex_apps__spoof_mail` as
  direct. Assert the same four points as Step 1, then repeat with `writes` and assert the Step 2 refusal. If the
  harness has no ChatGPT-mode fixture that makes `uses_codex_backend` true, **stop and report** rather than
  building one.
- [ ] **Step 5: Add a live-thread case:** with `codex_apps` serving no tools at `thread/start` and the namespace
  already listed, add the tools at the spoof, call `app/installed {threadId, forceRefresh:true}`, and run a second
  turn that calls `test.echo`. Record pass or fail; do not fail the lane on it.
- [ ] **Step 6: Run it on hosted CI** (targeted run of `bridge_codex_media`, filter `connection_direct`).
  Expected: Steps 1, 2 and 4 pass; Steps 3 and 5 recorded. The lane report also states the exact
  `mcp__codex_apps__…` namespace Codex built and whether a custom connector missing from the directory would
  still be exposed (read from source).
- [ ] **Step 7: Commit** `test(connections): prove direct MCP and codex_apps tool calls through the pinned app server`.

If Step 1 or 2 fails, the device source falls back to approach A. If Step 4 fails, the ChatGPT source is dropped
(Task 11 is not run) and the rest of the plan stands.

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
  - In the bridge:

    ```rust
    pub(crate) async fn write_connections(io, servers, callback_url: Option<&str>, port: u16) -> Result<(), Error>
    ```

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
  `cargo test -p echo-bridge --test bridge_codex_media` as a hosted CI targeted run.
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
  - `UiState::Connect { attempt_id: String, service: String, authorization_url: String, expires_at_unix: u64,
    muted: bool }`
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
  - Render snapshots: add `connect`, `connect-done` and `connect-failed` to the `STATES` of
    `web/screen/tests/render-snapshots/render.test.mjs` with new references. Attach the sheet to the lane report
    for the coordinator's rubric review (spec 4.9). Task 15 adds the automatic look checks.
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
  - `ConnectionsOptions`:

    ```rust
    pub(crate) struct ConnectionsOptions {
        phone_port: u16,
        codex_port: u16,
        timeout: Duration,
        address: Arc<dyn Fn() -> Result<String, Error> + Send + Sync>,
    }
    ```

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
  same six tools (spec 4.5: anyone at the Echo). If Task 1 step 3 failed, a connect made during a session adds
  the namespace and starts a fresh runner thread at the next turn boundary instead of relying on reload. Record
  which path was built in the lane report. Build the tools with a per-source dispatch (`ConnectionSource::{ChatGpt, Device,
  PortOs}`). This task implements `Device`; `ChatGpt` and `PortOs` return "not available yet" until Tasks 11 and
  12 fill them in.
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
- [ ] **Step 4: Run it as a hosted CI targeted run.** `cargo test -p echo-bridge --test bridge_codex_media connections_journey`.
  Expected: PASS.
- [ ] **Step 5: Commit** `test(connections): T3 sign-in journey through the TLS front`.

### Task 11: The ChatGPT-connector source

Runs only if Task 1 Step 4 passed.

**Files:**

- Create: `crates/echo-bridge/src/bridge_connections/chatgpt.rs` and its tests
- Modify: `crates/echo-bridge/src/bridge_operator/codex_routes.rs` (launch overrides: `features.apps` follows the
  auth mode; `apps._default.default_tools_approval_mode`), `crates/echo-codex/src/lib.rs`
  (`ThreadSettings::with_connections` takes the `codex_apps` namespaces too), `crates/echo-config/src/config_connections.rs`
  (overlay `source` pin; a ChatGPT entry keyed by app id), `crates/echo-spoof-mcp` (a ChatGPT stand-in:
  `/backend-api/connectors/directory/list`, `/backend-api/ps/apps/batch` and the `ps/mcp` server, with a fault
  that flips an app to accessible)

**Interfaces:**

- Consumes: Task 7's tools and dispatch, Task 6's `UiState::Connect`, and the Task 1 report (the namespace shape and
  whether `app/installed {forceRefresh}` refreshes a live thread).
- Produces:
  - `pub(crate) struct ChatGptApps`, with these methods:
    - `list(io, force: bool) -> Result<Vec<AppEntry>, Error>`, over `app/list`, paged;
    - `installed(io, thread_id: Option<&str>, force: bool) -> Result<Vec<InstalledApp>, Error>`;
    - `namespaces(&[InstalledApp]) -> Vec<String>`, giving `mcp__codex_apps__<sanitized runtimeName>` with the same
      sanitizing as Codex.
  - `AppEntry { id, name, install_url, accessible, enabled }`. `install_url` never appears in a tool result or a
    trace.
  - The `ChatGpt` arm of the six tools:
    - connect: show `Connect` with `installUrl`, then poll every 5 s with `forceRefetch` until `isAccessible`,
      cancel or the timeout;
    - disconnect: `[apps.<id>] enabled = false`, then reload;
    - approval: `[apps.<id>] default_tools_approval_mode`.

- [ ] **Step 1: Write the failing tests:**
  - `apps_launch_follows_auth_mode`: ChatGPT mode gives `features.apps = true` and
    `apps._default.default_tools_approval_mode = "approve"`, with `features.plugins` still false. API-key mode
    gives `features.apps = false`.
  - `name_resolves_portos_then_chatgpt_then_device`, plus a case where a `source = "device"` pin wins.
  - `connect_chatgpt_shows_install_url_and_polls_until_linked`: the stand-in flips after 3 polls. Expect
    `ConnectDone{connected:true}`, voice text `Gmail is connected.`, and the namespace in the next thread's direct
    list.
  - `connect_chatgpt_times_out_with_same_account_hint`.
  - `chatgpt_source_absent_in_api_key_mode`.
  - `disconnect_chatgpt_disables_and_says_unlink_in_chatgpt`.
  - `namespaces_match_codex_sanitizing`: `Google Drive` gives `mcp__codex_apps__google_drive`.
  - `list_trims_directory_for_speech`: 200 directory entries give connected entries in full and a count for the
    rest.
- [ ] **Step 2: Run them and expect failures. Implement. Run them and expect passes.** Then run
  `cargo test -p echo-bridge bridge_connections` and `make lint`.
- [ ] **Step 3: Extend `t3_pinned_connections_journey`** (Task 9) with the ChatGPT stand-in leg from spec
  section 5. Run it as a hosted CI targeted run.
- [ ] **Step 4: Commit** `feat(bridge): ChatGPT connectors as a connection source`.

### Task 12: Port OS QR and "connect Port OS"

**Files:**

- Modify: `crates/echo-screen-contract/src/lib.rs` (`UiState::LinkCode` gains `verification_uri_complete:
  Option<String>`), its wire tests and fixtures, the regenerated schemas and `web/screen/src/model.ts`, the
  `link_code` view in `web/screen/src/` (QR beside the code, through Task 6's `connect.ts` QR helper),
  `crates/echo-mcp-auth` (keep `verification_uri_complete` when the issuer sends it), and the `PortOs` arm in
  `bridge_connections` (start the existing relink through the account owner)

- [ ] **Step 1: Write the failing tests:**
  - `link_code_round_trips_with_and_without_complete_uri`.
  - The web test `link_code shows a QR of the complete URI, else of the verification URI, and the code`.
  - `connect_portos_starts_relink_when_unlinked`.
  - `connect_portos_when_linked_says_so_and_does_nothing`.
- [ ] **Step 2: Run them and expect failures. Implement. Run them and expect passes.** Run
  `cargo test -p echo-screen-contract`, `cargo test -p echo-mcp-auth`, `cargo test -p echo-bridge
  bridge_connections`, and in `web/screen` run `npm run lint && npm test`.
- [ ] **Step 3: Commit** `feat(screen): Port OS link code with a QR; connect Port OS by voice`.

### Task 13: Connector content stays out of traces and images

This task lands before Task 11 offers any connector to a runner (change 9).

**Files:**

- Modify: `crates/echo-bridge/src/bridge_trace/native_tools.rs`, `tool_receipts.rs` and `delegation_payload.rs`
  (structure-only rows for connection namespaces and `screen_render`), and `crates/echo-bridge/src/bridge_a2ui/validate.rs`
  (bound URLs get the `https` check; images from connector results are refused)

**Interfaces:**

- Produces:
  - `fn is_connection_namespace(ns: &str) -> bool`, true for `mcp__codex_apps__*` and every configured device
    connection's namespace.
  - A `content_free` receipt shape: tool, namespace, status, arguments and result byte counts, duration.
  - `screen_render` keeps a per-call set of URLs seen in connection results during the current runner turn
    (hashes only, dropped at turn end). It refuses an `Image` or `Gallery` URL in that set, literal or bound, with
    the reason `images from connected services are not shown`.

- [ ] **Step 1: Write the failing tests:**
  - `connection_tool_payloads_are_not_traced`: `trace.payloads = true`, and an `mcpToolCall` in
    `mcp__codex_apps__spoof_mail` whose result holds a fixture body sentinel. The trace and log have no sentinel,
    and the row has the byte counts.
  - `screen_render_payloads_are_not_traced`.
  - `non_connection_tools_keep_payload_tracing` (no regression).
  - `bound_image_url_must_be_https`.
  - `image_from_connector_result_is_refused`, with a literal case and a data-model-bound case.
  - `runner_chosen_https_image_still_renders`.
- [ ] **Step 2: Run them and expect failures. Implement. Run them and expect passes.** Then run
  `cargo test -p echo-bridge bridge_trace bridge_a2ui`.
- [ ] **Step 3: Commit** `fix(trace,a2ui): keep connector content out of traces and connector images off screen`.

### Task 14: A2UI ready for long content

**Files:**

- Modify: `crates/echo-screen-contract/src/a2ui/basic.rs` and the page's Text renderer (text variants `h1`, `h2`,
  `h3` and `strong`, if Step 1's look-check comparison picks them over the markdown renderer),
  `web/screen/src/a2ui/surface.ts` (a scroll counts as a touch for the 300 s idle close), and
  `crates/echo-bridge/src/bridge_a2ui/tools.rs` (`screen_control` gains `scroll_down` and `scroll_up`, one panel
  height each). Create `crates/echo-bridge/src/bridge_connections/plain_text.rs`: HTML to plain text for
  connector results the runner asks to render, with no dependency beyond the lockfile, or an ADR if one is
  needed.

- [ ] **Step 1: Choose headings.** Render the Task 15 Notion fixture twice, once with heading variants and once
  with `@a2ui/markdown-it`. Attach both contact sheets to the lane report. Pick the one that passes Task 15's
  checks with the smaller change. A new npm dependency is a stop-and-report.
- [ ] **Step 2: Write the failing tests:**
  - `text_heading_variants_round_trip`.
  - The web test `scroll resets the idle close`.
  - `screen_control_scrolls_panel_by_one_height`.
  - `plain_text_strips_tags_scripts_styles_and_keeps_paragraphs_and_links_as_text`.
  - `plain_text_drops_images_and_tracking_pixels`.
- [ ] **Step 3: Run them and expect failures. Implement. Run them and expect passes.** Run the crate tests, then in
  `web/screen` run `npm run lint && npm test`.
- [ ] **Step 4: Commit** `feat(a2ui): headings, scroll by voice and touch-idle, plain-text email bodies`.

### Task 15: Recipes and the look check

**Files:**

- Modify: the `echo-screen` skill text in `crates/echo-bridge/src/bridge_a2ui/skill.rs` (one recipe each for an email
  list, one email, a page and an agenda) and `web/screen/tests/render-snapshots/` (new states, checks and
  references)
- Create: `web/screen/tests/render-snapshots/look.mjs` (the automatic checks),
  `web/screen/tests/render-snapshots/connections.test.mjs`, synthetic fixtures under
  `web/screen/tests/render-snapshots/fixtures/connections/`, and `docs/design/look-rubric.md` (the rubric from
  spec 4.9, short, with one good and one bad example sheet described in words)

**Interfaces:**

- Produces: `checkLook(page, {face, clock, captions}) -> Finding[]`, which checks these:
  - overlap with the face badge, the clock and the captions strip;
  - clipped or overflowing text, using `scrollWidth`/`scrollHeight` against the box and ellipsis detection;
  - minimum font sizes of 20 px for body text and 16 px for labels;
  - a WCAG contrast of at least 4.5:1, computed from the rendered colors;
  - no horizontal scroll;
  - for a QR, a quiet zone of at least 4 modules, a module size of at least 4 px, and that it decodes to its URL
    (the same matrix compare as Task 6).
  The existing render states (ready, link code, captions and so on) are also run through `checkLook`. Any
  finding there is reported in the lane, not fixed in this task.

- [ ] **Step 1: Write the fixtures.** Synthetic only. Emails: 0, 1 and 50 items; a long subject, a long sender and a
  CJK sender; an RTL subject; unread mixed with read; a long plain-text body. Notion: three heading levels, nested
  bullets, an image, a long page. Calendar: an empty day, eight events and two overlapping events. Connect:
  Gmail (ChatGPT), Notion (device), a failed connect, and Port OS `link_code` with and without the complete URI.
- [ ] **Step 2: Write `connections.test.mjs`.** Render each fixture through its recipe's A2UI messages, exactly as
  the skill teaches, in the default pack and one more installed pack. Assert `checkLook` returns no findings.
  Compose one contact sheet per content type and compare it with `references/` as `render.test.mjs` does.
- [ ] **Step 3: Run it and expect failures. Fix the recipes and styles until no findings remain.**
- [ ] **Step 4: Review.** Self-review each contact sheet against `docs/design/look-rubric.md` and write one line per
  rubric item in the lane report. Attach the sheets to the lane report and the pull request; never commit device
  images. The coordinator reviews the sheets against the rubric and shows the owner each new state's sheet
  before the references are committed.
- [ ] **Step 5: Commit** `test(screen): connection screens, recipes and the look check`.

### Task 10: Docs

**Files:**

- Modify: `docs/design/2026-12-02-mcp-connections.md` (status `approved` once the owner has reviewed it; fold in
  "Changes from the spec" 1–9), `docs/configuration.md` (`[connections]`, the overlay's `[[connections]]` and the
  `[apps]` keys the bridge writes), `docs/architecture.md` (`bridge_connections` and its three sources),
  `docs/program/plan.md` section 3.3 (connection namespaces, including `mcp__codex_apps__*`, are direct-only
  namespaces), `docs/design/2026-12-02-a2ui-screen.md` (headings, scroll, connector-image rule) and
  `docs/program/decisions.md` (the deferred "ask" mode as an open item)

- [ ] **Step 1: Edit the docs.** Use the exact names from Tasks 2–15.
- [ ] **Step 2: Run** `make lint-docs`. Expected: exit 0.
- [ ] **Step 3: Commit** `docs(connections): config, architecture and plan amendments`.

### Order and lanes

Task 1 goes first and gates everything.

Tasks 2, 4, 5, 6, 13 and 14 do not depend on each other. Land them one open pull request at a time
(owner, 2026-12-03).

| Task | Needs |
| --- | --- |
| 3 | 2 |
| 7 | 2–6 |
| 8 | 5, at any time after it |
| 9 | 7 |
| 11 | 7 and 13, and Task 1 Step 4 passed |
| 12 | 6 and 7 |
| 15 | 6, 11 (or 9), 12 and 14 |

Task 10 goes last.

After Task 15 the coordinator runs T5 on the Echo, as spec section 5 lists:

- With the phone on the Echo's Wi-Fi and signed in to the Echo's ChatGPT account, say "connect Gmail", scan, and
  link it in ChatGPT. Then "show my latest emails" and "open the first one".
- "Connect Notion" through the device source: accept the certificate warning, sign in, then "show my page about X".
- "Connect Port OS" while it is unlinked.
- Judge each screen through the Ring camera against the rubric (snapshots never saved), and close the loop
  through the Ring camera. No audio before 09:00 PST.
