---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: proposed
---

# Embedded Codex source and generation ownership

B0 prepares the same Codex release family as the standalone ARM build.
`make prepare-codex-embed` restores the commit recorded in
[embedded-source.toml](../../third_party/codex/embedded-source.toml). The helper
verifies the fetched commit and workspace version, then applies the
[Codex ARM source preparation](0028-codex-armv7.md) and exact version
requirements for private Cargo paths. The prepared checkout is disposable.
Its cache key includes the commit and the preparation script digest.
`CODEX_EMBED_REFRESH=1 make prepare-codex-embed` stages the newest permitted
stable release for reconciliation. Publish its source identity and the
reconciled Cargo lock together after verifying both target graphs.

The prepared source carries the upstream Apache-2.0 license and complete
NOTICE. Both are included in `echo-bridge notices` on builds with
`codex-embed`. The standalone build distributes the same files with its
binary.

## Dependency resolution

The combined lock was seeded from the prepared upstream lock, then resolved
against Echo's workspace. It retains Echo's `crypto-bigint 0.7.11` and
`curve25519-dalek 5.1.0` for its existing callers and selects fixed Tokio,
URL, cookie, zstd and etherparse releases. The prepared Linux sandbox manifest
selects `etherparse 0.21.1` within the same minor release to fix
`RUSTSEC-2026-0596`. The preparation checks that no other field changes.

Cargo applies the upstream SQLx and WebSocket patches at the outer workspace
root. The SQLx pair shares the upstream commit that accepts the locked SQLite
binding. The WebSocket pair supplies Codex's compression and proxy support.
Echo's separate WebSocket release still resolves from the registry. The
prepared upstream manifest gives both Git dependencies with implicit wildcard
requirements their locked versions. On ARM it likewise gives OpenSSL's
vendored input its locked version. The combined workspace keeps wildcard
checking across every package.

| Reviewed Git source | Locked packages | Commit | Consuming edge |
| --- | --- | --- | --- |
| [Helix Nucleo](https://github.com/helix-editor/nucleo.git) | `nucleo 0.5.0`, `nucleo-matcher 0.3.1` | `4253de9faabb4e5c6d81d946a5e35a90f87347ee` | Codex file search, first coordinator ruling |
| [MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) | `rmcp 3.6.0` | `b11a40d889e022087d7f2b8cd23aa28e19ceaf5b` | Codex app-server protocol and MCP client |
| [SQLx](https://github.com/transact-rs/sqlx) | `sqlx-core 0.9.0`, `sqlx-sqlite 0.9.0` | `10462fa4414c6c7f1ed1d39bb31678e3b726878c` | Codex SQLite state |
| [Tokio Tungstenite](https://github.com/openai-oss-forks/tokio-tungstenite) | `tokio-tungstenite 0.28.0` | `7a920470d62138955446b64220c7609e46ad770e` | Codex realtime and app-server transports |
| [Tungstenite](https://github.com/openai-oss-forks/tungstenite-rs) | `tungstenite 0.27.0` | `e19950ef7828cb311e6d51a6bedcebf0192e055c` | Codex realtime and Tokio Tungstenite |
| [MXC](https://github.com/microsoft/mxc) | `mxc-sdk 1.1.0` | `c66201839d63cae2239db5e92f1f1d6076cf5181` | Codex MXC sandbox library |

These sources are used with the embedded feature on. The second coordinator
ruling authorizes the exact source URLs in the table in addition to the first
Nucleo ruling. Android resolves the same MXC revision. The compile-only
private copy applies the existing host gate and retains that provenance,
while the Linux host uses Cargo's unmodified Git checkout.

The coordinator's package-version license policy adds 0BSD only for
`managed 0.8.0` and `smoltcp 0.14.0` in the Linux sandbox, and CC0-1.0 for
`notify 8.2.0` in the Codex file watcher. The MPL-2.0 rows cover the Nucleo
file-search pair above, `option-ext 0.2.0` in `dirs-sys`, and the named
Symphonia 0.6.0 packages in [deny.toml](../../deny.toml) under Codex audio
decoding. The exact registry checksums are in [Cargo.lock](../../Cargo.lock).

Using native roots on Echo's existing HTTP and WebSocket clients leaves two
CDLA-Permissive-2.0 inputs in the embedded graph. `webpki-root-certs 1.0.10`
comes through MXC's ureq native-TLS features. `webpki-roots 1.0.10` remains
through upstream hyper-rustls, Rama and SQLx. Both rows apply only to the
locked versions under the conditional coordinator approval.

## Inherited advisories

The exact advisory rows in [deny.toml](../../deny.toml) follow the
coordinator's inherited-advisory ruling. Available compatible fixes are
selected first.

- Hickory 0.25 remains through Rama in the Codex managed network proxy.
  Fixed 0.26 comes from a different requirement. B0 disables the managed
  proxy and refuses embedded startup if effective policy requires it.
- The old `crypto-bigint` remains through age's HPKE and P-256 dependency.
  The Codex local secret store supplies only a scrypt recipient and identity
  to age. P-256's `elliptic-curve 0.13` requirement cannot take the fixed
  `crypto-bigint 0.7` release.
- The `curve25519-dalek 4` AVX-512 backend is compiled only on nightly
  x86-64. Echo uses stable Rust on host and targets ARMv7 on device.
  The inherited Ed25519, X25519 and crypto-box dependencies still require
  Dalek 4 and cannot take the fixed major release.
- Unmaintained notices retain their exact identifiers. Basic TOML,
  chrono, derivative, fxhash, paste, pin-utils, unsafe-libyaml and the
  older zbus names and variant packages have no fixed release within their
  retained dependency requirements.

## Android preparation

The prepared source applies ADR 0028's anchored mode-width and vendored
OpenSSL edits. Once Cargo has fetched the combined lock,
`scripts/prepare-codex-embed-armv7.sh` makes its existing pagable and MXC
compile fixes available through a private Cargo paths configuration. Pass the
printed path as `ECHO_CODEX_EMBED_ARMV7_CONFIG` to
`make build-echo ECHO_CARGO_FEATURES=echo-bridge/codex-embed`. The path
overrides preserve the lock and apply only to this Android embedded build.
The preparation helper stages them outside Echo's Cargo workspace so the MXC
manifest inherits from its own workspace.

On Linux, pass `ECHO_CARGO_FEATURES=echo-bridge/codex-embed` to `make lint`,
`make test-unit`, and `make test-sim` to check the feature-enabled build with
the existing suites. The default selection is feature-off. The targeted M2
witness selects `launch = "embedded"` explicitly.

## Runtime boundary

| Embedded preparation | Exact upstream anchor | Reason | Removal trigger |
| --- | --- | --- | --- |
| `codex-rs/core/src/tools/spec_plan.rs` | `register_code_mode_executors`' mode check immediately before `let mut code_mode_tool_names = BTreeMap::new();` | With `features.code_mode_host = false`, omit the generated `exec` and `wait` wrappers while preserving the model's mode and its remaining direct declarations. The standalone source does not receive this edit. | Upstream adds a supported wrapper-suppression option, or the facade accepts a per-thread `ToolPolicy`. |

The child remains the default. The optional in-process app server uses the
same bridge RPC lifecycle and an exclusive home lease for its generation.
Supply a custom Codex CA through `CODEX_CA_CERTIFICATE` in the launch
environment before the runtime starts. Keep certificate and hostname
verification active for provider calls and the sideband.

Each embedded generation has a dedicated task draining facade events into a
bounded bridge queue. Overflow retires that generation. Trace the number
of drained events per second and the bridge queue's high-water mark for that
generation, without event payloads.
Set `RUST_LOG=echo_codex_embed::generation=debug` in the bridge launch
environment to collect those records on stderr.

The facade keeps server-response and notification methods on the event-stream
owner. The adapter submits those operations to that owner one at a time, waits
for acknowledgement within the request ceiling, and joins shutdown while the
home lease is held. Each restart creates new request state and channels.

The upstream facade worker drains the lower runtime queue into an unbounded
channel. The lower runtime can discard notifications outside its reliable set
if that bounded queue saturates before the facade drains it. These two queue
behaviors limit what Echo can guarantee upstream. The worker normally keeps the
lower queue drained while the process is alive. The facade channel can grow if
the bridge drain goes unscheduled. On the two-worker runtime, a prolonged stall
of the drain falls under the bridge watchdog and boot supervision. B1's
coordinator-run Echo witness will inform whether upstream bounds are needed.
See the [facade worker](https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/app-server-client/src/lib.rs#L293-L404)
and [runtime overflow handling](https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/app-server/src/in_process.rs#L872-L894).

## Deferred

- An instance-scoped Codex CA API.
- A bounded event stream option on the Codex facade.
- An observable saturation signal from the upstream `in_process` runtime.
- Draft upstream issue: “Expose wrapper suppression in the in-process app
  server. A client with no code-mode host can disable
  `features.code_mode_host`, but a model with `CodeModeOnly` still receives
  `exec` and `wait`. Provide a supported option to omit these two
  declarations while preserving the model mode and its direct tools, or
  let embedded clients supply a per-thread `ToolPolicy`.”

## Default declaration inspection

`echo-bridge codex tools --json` uses the default delegate model, search mode
and bridge session catalogue in a temporary Codex home. Embedded source
preparation adds a private in-process reader that invokes Codex's speculative
step planner and its provider serializers. The CLI opens an ephemeral thread
and reads its declaration plan before admitting a turn. The reader adds no
RPC method. Replace these anchored additions when upstream exposes a
read-only declaration accessor with the same model-facing serialization.

The eighth coordinator ruling splits TOOL-ON into an exact three-way
comparison on the default policy and an exact child/embedded comparison on
the M4 fixture with its synthetic MCP catalogue and one direct receipt.
Configuration input for the diagnostic is deferred to B2.
