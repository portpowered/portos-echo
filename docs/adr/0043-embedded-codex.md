---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: proposed
---

# Embedded Codex source and generation ownership

B0 prepares the same Codex release family as the standalone ARM build.
`make prepare-codex-embed` restores the commit recorded in
[codex.release](../../codex.release), the one Codex pin (owner, 2026-12-04). The helper
verifies the fetched commit and workspace version, then applies the
[Codex ARM source preparation](0028-codex-armv7.md) and exact version
requirements for private Cargo paths. The prepared checkout is disposable.
Its cache key includes the commit and the preparation script digest.
A newer release arrives as a pull request from `.github/workflows/codex-bump.yml`,
which moves the pin and reconciles the Cargo lock together; `make lint-rules`
fails when the lock's Codex packages and the pin disagree. Verify both target
graphs before merging it.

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
| [Helix Nucleo](https://github.com/helix-editor/nucleo) | `nucleo 0.5.0`, `nucleo-matcher 0.3.1` | `4253de9faabb4e5c6d81d946a5e35a90f87347ee` | Codex file search, first coordinator ruling |
| [MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) | `rmcp 3.6.0`, `rmcp-macros 3.6.0` | `b11a40d889e022087d7f2b8cd23aa28e19ceaf5b` | Codex app-server protocol and MCP client |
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

## Packages added to the combined lock

These package versions were added relative to Echo base `f2098e3d`. Cargo can
record optional and platform-specific packages outside either delivered target's
active graph. [Cargo.lock](../../Cargo.lock) supplies each registry checksum and
the resolved dependency edges. The Git-sourced entries are listed above with
their revisions and consuming edges.

### Echo and prepared Codex workspace packages

Echo owns `echo-codex-embed 0.1.0`. The other local packages come from the
prepared Codex release identified above.

- `codex-agent-graph-store 0.175.0`, `codex-agent-identity 0.175.0`, `codex-agent-message-board-client 0.175.0`,
  `codex-agent-message-board-extension 0.175.0`, `codex-agent-message-board-host 0.175.0`,
  `codex-agent-roles 0.175.0`, `codex-analytics 0.175.0`, `codex-api 0.175.0`, `codex-app-server 0.175.0`,
  `codex-app-server-client 0.175.0`, `codex-app-server-daemon 0.175.0`, `codex-app-server-protocol 0.175.0`,
  `codex-app-server-protocol-noop-macros 0.175.0`, `codex-app-server-remote-client 0.175.0`,
  `codex-app-server-transport 0.175.0`, `codex-apply-patch 0.175.0`, `codex-arg0 0.175.0`,
  `codex-async-utils 0.175.0`, `codex-attachment-store 0.175.0`, `codex-aws-auth 0.175.0`,
  `codex-backend-client 0.175.0`, `codex-backend-openapi-models 0.175.0`, `codex-build-info 0.175.0`,
  `codex-chatgpt 0.175.0`, `codex-client 0.175.0`, `codex-cloud-client 0.175.0`, `codex-cloud-config 0.175.0`,
  `codex-code-mode 0.175.0`, `codex-code-mode-protocol 0.175.0`, `codex-collaboration-mode-templates 0.175.0`,
  `codex-config 0.175.0`, `codex-connectors 0.175.0`, `codex-connectors-extension 0.175.0`,
  `codex-context-fragments 0.175.0`, `codex-core 0.175.0`, `codex-core-plugin-common 0.175.0`,
  `codex-core-plugins 0.175.0`, `codex-diagnostics 0.175.0`, `codex-direct-tool-timing 0.175.0`,
  `codex-environment-id 0.175.0`, `codex-exec-server 0.175.0`, `codex-exec-server-protocol 0.175.0`,
  `codex-execpolicy 0.175.0`, `codex-execpolicy-rules 0.175.0`, `codex-experimental-api-macros 0.175.0`,
  `codex-extension-api 0.175.0`, `codex-extension-items 0.175.0`, `codex-external-agent-migration 0.175.0`,
  `codex-features 0.175.0`, `codex-feedback 0.175.0`, `codex-file-search 0.175.0`, `codex-file-system 0.175.0`,
  `codex-file-watcher 0.175.0`, `codex-git-attribution 0.175.0`, `codex-git-utils 0.175.0`,
  `codex-goal-extension 0.175.0`, `codex-guardian-context 0.175.0`, `codex-guardian-reviewer 0.175.0`,
  `codex-guardian-v2 0.175.0`, `codex-guardian-v3 0.175.0`, `codex-history 0.175.0`,
  `codex-history-notes-extension 0.175.0`, `codex-home 0.175.0`, `codex-hooks 0.175.0`, `codex-http-client 0.175.0`,
  `codex-http-headers-helper 0.175.0`, `codex-image-generation-extension 0.175.0`, `codex-install-context 0.175.0`,
  `codex-keyring-store 0.175.0`, `codex-linux-sandbox 0.175.0`, `codex-login 0.175.0`, `codex-mcp 0.175.0`,
  `codex-mcp-extension 0.175.0`, `codex-memories-extension 0.175.0`, `codex-memories-read 0.175.0`,
  `codex-memories-write 0.175.0`, `codex-message-board 0.175.0`, `codex-message-board-mcp 0.175.0`,
  `codex-model-provider 0.175.0`, `codex-model-provider-info 0.175.0`, `codex-models-manager 0.175.0`,
  `codex-multi-env-copy-file 0.175.0`, `codex-mxc-sandbox 0.175.0`, `codex-network-policy-types 0.175.0`,
  `codex-network-proxy 0.175.0`, `codex-otel 0.175.0`, `codex-plugin 0.175.0`,
  `codex-plugin-archive-verification 0.175.0`, `codex-process-hardening 0.175.0`, `codex-prompts 0.175.0`,
  `codex-protocol 0.175.0`, `codex-queue-extension 0.175.0`, `codex-response-debug-context 0.175.0`,
  `codex-rmcp-client 0.175.0`, `codex-rollout 0.175.0`, `codex-rollout-trace 0.175.0`,
  `codex-runtime-agent-instance 0.175.0`, `codex-sandboxing 0.175.0`, `codex-secrets 0.175.0`,
  `codex-shell-command 0.175.0`, `codex-skills 0.175.0`, `codex-skills-extension 0.175.0`, `codex-state 0.175.0`,
  `codex-statsig 0.175.0`, `codex-terminal-detection 0.175.0`, `codex-thread-context-ids 0.175.0`,
  `codex-thread-store 0.175.0`, `codex-tool-call-id 0.175.0`, `codex-tools 0.175.0`, `codex-turn-milestones 0.175.0`,
  `codex-uds 0.175.0`, `codex-user-input 0.175.0`, `codex-user-verification 0.175.0`,
  `codex-utils-absolute-path 0.175.0`, `codex-utils-audio 0.175.0`, `codex-utils-cache 0.175.0`,
  `codex-utils-cached-str 0.175.0`, `codex-utils-cli 0.175.0`, `codex-utils-critical-path 0.175.0`,
  `codex-utils-git-discovery 0.175.0`, `codex-utils-head-tail-buffer 0.175.0`, `codex-utils-home-dir 0.175.0`,
  `codex-utils-image 0.175.0`, `codex-utils-json-to-toml 0.175.0`, `codex-utils-model-facing-id 0.175.0`,
  `codex-utils-output-truncation 0.175.0`, `codex-utils-path 0.175.0`, `codex-utils-path-uri 0.175.0`,
  `codex-utils-plugins 0.175.0`, `codex-utils-process 0.175.0`, `codex-utils-pty 0.175.0`,
  `codex-utils-redacted-string 0.175.0`, `codex-utils-rustls-provider 0.175.0`, `codex-utils-stream-parser 0.175.0`,
  `codex-utils-string 0.175.0`, `codex-utils-template 0.175.0`, `codex-web-search-extension 0.175.0`,
  `codex-websocket-auth 0.175.0`, `codex-websocket-client 0.175.0`, `codex-windows-sandbox 0.175.0`,
  `codex-workload-identity 0.175.0`.

### Registry packages

These additions resolve from the crates.io registry.

- `addr2line 0.25.1`, `aes 0.9.3`, `aes-gcm 0.10.3`, `age 0.12.1`, `age-core 0.12.0`, `aho-corasick 1.1.4`,
  `allocative 0.3.6`, `allocative_derive 0.3.6`, `allocator-api2 0.2.21`, `android_system_properties 0.1.5`,
  `annotate-snippets 0.9.2`, `anstream 0.6.21`, `anstyle 1.0.13`, `anstyle-parse 0.2.7`, `anstyle-query 1.1.5`,
  `anstyle-wincon 3.0.11`, `anyhow 1.0.103`, `arc-swap 1.9.0`, `arrayref 0.3.9`, `arrayvec 0.7.6`, `ascii 1.1.0`,
  `asn1-rs 0.7.1`, `async-compression 0.4.44`, `async-executor 1.13.3`, `async-fs 2.2.0`, `async-io 2.6.0`,
  `async-lock 3.4.2`, `async-process 2.5.0`, `async-recursion 1.1.1`, `async-signal 0.2.13`, `async-stream 0.3.6`,
  `async-stream-impl 0.3.6`, `async-task 4.7.1`, `async-trait 0.1.89`, `asynk-strim 0.1.5`, `atoi 2.0.0`,
  `atomic 0.5.3`, `atomic-polyfill 1.0.3`, `aws-config 1.14.0`, `aws-credential-types 1.3.2`, `aws-lc-rs 1.18.1`,
  `aws-lc-sys 0.45.0`, `aws-runtime 1.11.0`, `aws-sdk-signin 1.40.0`, `aws-sdk-sso 1.125.0`, `aws-sdk-ssooidc 1.127.0`,
  `aws-sdk-sts 1.133.0`, `aws-sigv4 1.7.0`, `aws-smithy-async 1.3.1`, `aws-smithy-http 0.64.3`,
  `aws-smithy-http-client 1.6.0`, `aws-smithy-json 0.65.2`, `aws-smithy-observability 0.3.1`,
  `aws-smithy-query 0.64.1`, `aws-smithy-runtime 1.17.0`, `aws-smithy-runtime-api 1.22.2`,
  `aws-smithy-runtime-api-macros 1.2.0`, `aws-smithy-schema 1.3.0`, `aws-smithy-types 1.10.0`,
  `aws-smithy-xml 0.64.2`, `aws-types 1.8.0`, `axum 0.8.8`.
- `backtrace 0.3.76`, `base16ct 0.2.0`, `base64 0.23.0`, `base64-simd 0.8.0`, `basic-toml 0.1.10`, `bech32 0.11.1`,
  `beef 0.5.2`, `bitflags 2.13.1`, `blake2 0.10.6`, `blake3 1.8.2`, `block-buffer 0.12.0`, `block-padding 0.3.3`,
  `block2 0.6.2`, `blocking 1.6.2`, `bm25 2.3.2`, `borsh 1.6.0`, `bstr 1.12.1`, `bumpalo 3.19.1`, `bytemuck 1.25.0`,
  `bytemuck_derive 1.10.2`, `byteorder-lite 0.1.0`, `bytes-utils 0.1.4`, `bzip2 0.6.1`, `bzip2-sys 0.1.13+1.0.8`.
- `cached 0.56.0`, `cached_proc_macro 0.25.0`, `cached_proc_macro_types 0.1.1`, `caseless 0.2.2`, `cbc 0.1.2`,
  `cfg-if 1.0.4`, `cfg_aliases 0.1.1`, `cfg_aliases 0.2.1`, `chacha20 0.9.1`, `chacha20poly1305 0.10.1`,
  `chardetng 0.1.17`, `chrono 0.4.43`, `chunked_transfer 1.5.0`, `cidr 0.3.2`, `cipher 0.5.2`, `clap 4.5.58`,
  `clap_builder 4.5.58`, `clap_derive 4.5.55`, `clap_lex 1.0.0`, `clatter 2.2.0`, `clipboard-win 5.4.1`,
  `clru 0.6.3`, `cmake 0.1.57`, `cmp_any 0.8.1`, `cobs 0.3.0`, `color-eyre 0.6.5`, `color-spantrace 0.3.0`,
  `color_quant 1.1.0`, `colorchoice 1.0.4`, `combine 4.6.7`, `compression-codecs 0.4.39`, `compression-core 0.4.34`,
  `const-hex 1.17.0`, `const-oid 0.10.2`, `const-oid 0.9.6`, `const_format 0.2.35`,
  `const_format_proc_macros 0.2.34`, `constant_time_eq 0.3.1`, `constant_time_eq 0.6.1`, `convert_case 0.6.0`,
  `cookie 0.18.3`, `cookie-factory 0.3.3`, `cookie_store 0.22.1`, `core-foundation 0.9.4`, `cpufeatures 0.3.0`,
  `crc-catalog 2.4.0`, `crc32c 0.6.8`, `crc32fast 1.5.0`, `critical-section 1.2.0`, `crossbeam-channel 0.5.15`,
  `crossbeam-deque 0.8.6`, `crossbeam-epoch 0.9.20`, `crossbeam-queue 0.3.12`, `crossbeam-utils 0.8.21`,
  `crypto-bigint 0.5.5`, `crypto_box 0.9.1`, `crypto_secretbox 0.1.1`, `csv 1.4.0`, `csv-core 0.1.13`, `ctor 1.0.6`,
  `curl 0.4.50`, `curl-sys 0.4.90+curl-8.21.0`, `curve25519-dalek 4.1.3`.
- `darling 0.20.11`, `darling 0.21.3`, `darling 0.24.0`, `darling_core 0.20.11`, `darling_core 0.21.3`,
  `darling_core 0.24.0`, `darling_macro 0.20.11`, `darling_macro 0.21.3`, `darling_macro 0.24.0`, `dashmap 6.1.0`,
  `data-encoding 2.10.0`, `dbus 0.9.10`, `dbus-secret-service 4.1.0`, `debugid 0.8.0`, `debugserver-types 0.5.0`,
  `deflate64 0.1.10`, `defmt 0.3.100`, `defmt 1.1.1`, `defmt-macros 1.1.1`, `defmt-parser 1.0.0`, `der 0.7.10`,
  `derivative 2.2.0`, `derive_more 1.0.0`, `derive_more 2.1.1`, `derive_more-impl 1.0.0`, `derive_more-impl 2.1.1`,
  `deunicode 1.6.2`, `dirs 6.0.0`, `dirs-next 2.0.0`, `dirs-sys 0.5.0`, `dirs-sys-next 0.1.2`, `dispatch2 0.3.0`,
  `display_container 0.9.0`, `displaydoc 0.2.5`, `dns-lookup 3.0.1`, `document-features 0.2.12`, `dotenvy 0.15.7`,
  `downcast-rs 1.2.1`, `dupe 0.9.1`, `dupe_derive 0.9.1`.
- `ecdsa 0.16.9`, `ed25519 2.2.3`, `ed25519-dalek 2.2.0`, `either 1.15.0`, `elliptic-curve 0.13.8`,
  `email_address 0.2.10`, `embedded-io 0.4.0`, `embedded-io 0.6.1`, `encoding_rs 0.8.35`, `endi 1.1.1`,
  `endian-type 0.1.2`, `endian-type 0.2.0`, `enum-as-inner 0.6.1`, `enumflags2 0.7.12`, `enumflags2_derive 0.7.12`,
  `env_filter 1.0.0`, `env_home 0.1.0`, `env_logger 0.11.9`, `equivalent 1.0.2`, `erased-serde 0.3.31`,
  `erased-serde 0.4.10`, `errno 0.3.14`, `error-code 3.3.2`, `etcetera 0.11.0`, `etherparse 0.21.1`,
  `event-listener 5.4.1`, `eventsource-stream 0.2.3`, `extended 0.1.0`, `eyre 0.6.12`.
- `faster-hex 0.10.1`, `fd-lock 4.0.4`, `fdeflate 0.3.7`, `ff 0.13.1`, `fiat-crypto 0.2.9`, `file-id 0.2.3`,
  `filedescriptor 0.8.3`, `filetime 0.2.27`, `find-crate 0.6.3`, `find-msvc-tools 0.1.16`, `fixed_decimal 0.7.2`,
  `fixedbitset 0.5.7`, `flatbuffers 25.12.19`, `flate2 1.1.8`, `fluent 0.17.0`, `fluent-bundle 0.16.0`,
  `fluent-langneg 0.13.1`, `fluent-syntax 0.12.0`, `fluent-uri 0.1.4`, `flume 0.12.0`, `fnv 1.0.7`,
  `foldhash 0.1.5`, `foldhash 0.2.0`, `foreign-types 0.3.2`, `foreign-types-shared 0.1.1`, `fsevent-sys 4.1.0`,
  `futures-intrusive 0.5.0`, `futures-lite 2.6.1`, `fxhash 0.2.1`.
- `generator 0.8.8`, `gethostname 1.1.0`, `getrandom 0.4.2`, `ghash 0.5.1`, `gif 0.14.1`, `gimli 0.32.3`,
  `gix 0.89.0`, `gix-actor 0.44.0`, `gix-attributes 0.37.0`, `gix-chunk 0.10.0`, `gix-command 0.12.0`,
  `gix-commitgraph 0.41.0`, `gix-config 0.62.0`, `gix-config-value 0.21.0`, `gix-date 0.18.0`, `gix-diff 0.69.0`,
  `gix-discover 0.57.0`, `gix-error 0.5.0`, `gix-filter 0.36.0`, `gix-fs 0.24.0`, `gix-glob 0.29.0`,
  `gix-hash 0.28.0`, `gix-hashtable 0.18.0`, `gix-lock 26.0.0`, `gix-macros 0.2.0`, `gix-note 0.3.0`,
  `gix-object 0.66.0`, `gix-odb 0.86.0`, `gix-pack 0.76.0`, `gix-packetline 0.24.0`, `gix-parallel 0.50.0`,
  `gix-path 0.14.0`, `gix-protocol 0.67.0`, `gix-quote 0.10.0`, `gix-ref 0.69.0`, `gix-refspec 0.47.0`,
  `gix-revision 0.51.0`, `gix-revwalk 0.37.0`, `gix-sec 0.16.0`, `gix-shallow 0.15.0`, `gix-tempfile 26.0.0`,
  `gix-trace 0.3.0`, `gix-transport 0.61.0`, `gix-traverse 0.63.0`, `gix-url 0.40.0`, `gix-utils 0.5.0`,
  `gix-validate 0.13.0`, `gix-worktree-stream 0.38.0`, `gix-zlib 0.3.0`, `glob 0.3.3`, `globset 0.4.18`,
  `group 0.13.0`.
- `h2 0.4.19`, `hash32 0.2.1`, `hash32 0.3.1`, `hashbrown 0.12.3`, `hashbrown 0.14.5`, `hashbrown 0.15.5`,
  `hashbrown 0.16.1`, `hashlink 0.11.0`, `headers 0.4.1`, `headers-core 0.3.0`, `heapless 0.7.17`, `heapless 0.8.0`,
  `heapless 0.9.3`, `heck 0.5.0`, `hermit-abi 0.5.2`, `hickory-proto 0.25.2`, `hickory-proto 0.26.3`,
  `hickory-resolver 0.25.2`, `hkdf 0.12.4`, `hkdf 0.13.0`, `home 0.5.12`, `hpke 0.12.0`, `http 0.2.12`,
  `http 1.4.0`, `http-body 0.4.6`, `http-body 1.0.1`, `http-body-util 0.1.3`, `http-range-header 0.4.2`,
  `hybrid-array 0.2.3`, `hyper 1.11.1`, `hyper-rustls 0.27.7`, `hyper-timeout 0.5.2`, `hyper-tls 0.6.0`,
  `hyper-util 0.1.20`.
- `i18n-config 0.4.8`, `i18n-embed 0.16.0`, `i18n-embed-fl 0.10.1`, `i18n-embed-impl 0.8.4`,
  `iana-time-zone 0.1.65`, `iana-time-zone-haiku 0.1.2`, `icu_collections 2.2.0`, `icu_decimal 2.2.0`,
  `icu_decimal_data 2.2.0`, `icu_locale 2.2.0`, `icu_locale_core 2.2.0`, `icu_locale_data 2.2.0`,
  `icu_normalizer 2.2.0`, `icu_normalizer_data 2.2.0`, `icu_plurals 2.2.0`, `icu_plurals_data 2.2.0`,
  `icu_properties 2.2.0`, `icu_properties_data 2.2.0`, `icu_provider 2.2.0`, `id-arena 2.3.0`, `ident_case 1.0.1`,
  `idna_adapter 1.2.1`, `ignore 0.4.30`, `image 0.25.9`, `image-webp 0.2.4`, `include_dir 0.7.4`,
  `include_dir_macros 0.7.4`, `indenter 0.3.4`, `indexmap 1.9.3`, `indexmap 2.14.0`, `Inflector 0.11.4`,
  `inotify 0.11.0`, `inotify-sys 0.1.5`, `inout 0.2.2`, `intl-memoizer 0.5.3`, `intl_pluralrules 7.0.2`,
  `inventory 0.3.24`, `io_tee 0.1.1`, `ipconfig 0.3.2`, `ipnet 2.11.0`, `iri-string 0.7.10`, `is-terminal 0.4.17`,
  `is_ci 1.2.0`, `is_terminal_polyfill 1.70.2`, `itertools 0.14.0`, `itoa 1.0.17`.
- `jiff 0.2.38`, `jiff-core 0.1.1`, `jiff-static 0.2.38`, `jiff-tzdb 0.1.6`, `jiff-tzdb-platform 0.1.3`,
  `jni 0.22.4`, `jni-macros 0.22.4`, `jni-sys 0.4.1`, `jni-sys-macros 0.4.1`, `jobserver 0.1.34`, `js-sys 0.3.85`,
  `jsonptr 0.7.1`, `jsonwebtoken 9.3.1`.
- `keccak 0.1.6`, `kem 0.3.0-pre.0`, `keyring 3.6.3`, `kqueue 1.1.1`, `kqueue-sys 1.0.4`.
- `landlock 0.4.4`, `lazy_static 1.5.0`, `leb128fmt 0.1.0`, `libbz2-rs-sys 0.2.5`, `libc 0.2.186`,
  `libdbus-sys 0.2.7`, `libredox 0.1.12`, `libsqlite3-sys 0.39.1`, `libz-sys 1.1.33`, `link-section 0.17.2`,
  `linkify 0.11.0`, `linktime-proc-macro 0.1.0`, `linux-keyutils 0.2.4`, `litemap 0.8.1`, `litrs 1.0.0`,
  `lock_free_hashtable 0.1.4`, `log 0.4.34`, `logos 0.15.1`, `logos-codegen 0.15.1`, `logos-derive 0.15.1`,
  `lru 0.18.2`, `lru-slab 0.1.2`, `lsp-types 0.97.0`, `lzma-rust2 0.22.0`.
- `managed 0.8.0`, `maplit 1.0.2`, `matchit 0.9.1`, `md-5 0.11.0`, `md5 0.8.0`, `memchr 2.8.1`, `memmap2 0.9.11`,
  `mime 0.3.17`, `mime_guess 2.0.5`, `miniz_oxide 0.8.9`, `mio 1.2.4`, `ml-kem 0.2.3`, `moka 0.12.13`,
  `moxcms 0.7.11`, `multimap 0.10.1`.
- `native-tls 0.2.14`, `ndk-context 0.1.1`, `new_debug_unreachable 1.0.6`, `nibble_vec 0.1.0`, `nix 0.28.0`,
  `nix 0.29.0`, `nix 0.30.1`, `nix 0.31.3`, `nom 8.0.0`, `nonempty 0.12.0`, `notify 8.2.0`, `notify-types 2.1.0`,
  `num-bigint 0.4.6`, `num-integer 0.1.46`, `num-iter 0.1.45`, `num_threads 0.1.7`.
- `oai-statsig-rust-client 0.1.1`, `oauth2 5.0.0`, `objc2 0.6.3`, `objc2-app-kit 0.3.2`, `objc2-cloud-kit 0.3.2`,
  `objc2-core-data 0.3.2`, `objc2-core-foundation 0.3.2`, `objc2-core-graphics 0.3.2`, `objc2-core-image 0.3.2`,
  `objc2-core-location 0.3.2`, `objc2-core-text 0.3.2`, `objc2-encode 4.1.0`, `objc2-foundation 0.3.2`,
  `objc2-io-surface 0.3.2`, `objc2-local-authentication 0.3.2`, `objc2-quartz-core 0.3.2`, `objc2-security 0.3.2`,
  `objc2-ui-kit 0.3.2`, `objc2-user-notifications 0.3.2`, `object 0.37.3`, `once_cell_polyfill 1.70.2`,
  `opaque-debug 0.3.1`, `openssl 0.10.82`, `openssl-macros 0.1.1`, `openssl-probe 0.1.6`, `openssl-probe 0.2.1`,
  `openssl-src 300.6.1+3.6.3`, `openssl-sys 0.9.118`, `opentelemetry 0.31.0`, `opentelemetry-appender-tracing 0.31.1`,
  `opentelemetry-http 0.31.0`, `opentelemetry-otlp 0.31.0`, `opentelemetry-proto 0.31.0`,
  `opentelemetry-semantic-conventions 0.31.0`, `opentelemetry_sdk 0.31.0`, `option-ext 0.2.0`, `opusic-sys 0.7.5`,
  `ordered-stream 0.2.0`, `os_info 3.14.0`, `owo-colors 4.3.0`.
- `p256 0.13.2`, `pagable 0.4.1`, `pagable_derive 0.4.1`, `paste 1.0.15`, `pastey 0.2.1`, `pathdiff 0.2.3`,
  `pbkdf2 0.12.2`, `pbkdf2 0.13.0`, `pem-rfc7468 0.7.0`, `petgraph 0.8.3`, `phf_shared 0.14.0`, `pin-project 1.1.10`,
  `pin-project-internal 1.1.10`, `pin-project-lite 0.2.16`, `pin-utils 0.1.0`, `piper 0.2.4`, `pkcs8 0.10.2`,
  `pkg-config 0.3.32`, `png 0.18.1`, `polling 3.11.0`, `poly1305 0.8.0`, `polyval 0.6.2`, `portable-atomic 1.13.1`,
  `portable-atomic-util 0.2.5`, `portable-pty 0.9.0`, `postcard 1.1.3`, `potential_utf 0.1.4`, `powerfmt 0.2.0`,
  `precomputed-hash 0.1.1`, `prettyplease 0.2.37`, `primeorder 0.13.6`, `proc-macro-crate 3.4.0`,
  `proc-macro-error-attr3 3.1.1`, `proc-macro-error3 3.1.1`, `proc-macro2 1.0.106`, `process-wrap 10.0.0`,
  `prodash 31.0.1`, `proptest 1.9.0`, `prost 0.14.3`, `prost-build 0.14.3`, `prost-derive 0.14.3`,
  `prost-types 0.14.3`, `protoc-bin-vendored 3.2.0`, `protoc-bin-vendored-linux-aarch_64 3.2.0`,
  `protoc-bin-vendored-linux-ppcle_64 3.2.0`, `protoc-bin-vendored-linux-s390_64 3.2.0`,
  `protoc-bin-vendored-linux-x86_32 3.2.0`, `protoc-bin-vendored-linux-x86_64 3.2.0`,
  `protoc-bin-vendored-macos-aarch_64 3.2.0`, `protoc-bin-vendored-macos-x86_64 3.2.0`,
  `protoc-bin-vendored-win32 3.2.0`, `psl 2.1.184`, `psl-types 2.0.11`, `publicsuffix 2.3.0`, `pulldown-cmark 0.10.3`,
  `pxfm 0.1.27`.
- `quick-error 2.0.1`, `quick-xml 0.41.0`, `quickcheck 1.1.0`, `quinn 0.11.9`, `quote 1.0.45`.
- `radix_trie 0.2.1`, `radix_trie 0.3.0`, `rama-core 0.3.0-alpha.4`, `rama-dns 0.3.0-alpha.4`,
  `rama-error 0.3.0-alpha.4`, `rama-http 0.3.0-alpha.4`, `rama-http-backend 0.3.0-alpha.4`,
  `rama-http-core 0.3.0-alpha.4`, `rama-http-headers 0.3.0-alpha.4`, `rama-http-types 0.3.0-alpha.4`,
  `rama-macros 0.3.0-alpha.4`, `rama-net 0.3.0-alpha.4`, `rama-socks5 0.3.0-alpha.4`, `rama-tcp 0.3.0-alpha.4`,
  `rama-tls-rustls 0.3.0-alpha.4`, `rama-udp 0.3.0-alpha.4`, `rama-unix 0.3.0-alpha.4`, `rama-utils 0.3.0-alpha.4`,
  `rand 0.10.1`, `rand 0.8.6`, `rand 0.9.3`, `rand_chacha 0.3.1`, `rand_regex 0.18.1`, `rand_xorshift 0.4.0`,
  `rayon 1.11.0`, `rayon-core 1.13.0`, `rcgen 0.14.9`, `redox_syscall 0.7.0`, `redox_users 0.4.6`,
  `redox_users 0.5.2`, `ref-cast 1.0.25`, `ref-cast-impl 1.0.25`, `regex 1.12.3`, `regex-automata 0.4.13`,
  `regex-lite 0.1.8`, `regex-syntax 0.8.8`, `reqwest 0.13.4`, `resolv-conf 0.7.6`, `rfc6979 0.4.0`,
  `rtc-crypto 0.21.2`, `rtc-datachannel 0.21.2`, `rtc-dtls 0.21.2`, `rtc-ice 0.21.2`, `rtc-interceptor 0.21.2`,
  `rtc-mdns 0.21.2`, `rtc-media 0.21.2`, `rtc-rtcp 0.21.2`, `rtc-rtp 0.21.2`, `rtc-sctp 0.21.2`, `rtc-sdp 0.21.2`,
  `rtc-shared 0.21.2`, `rtc-srtp 0.21.2`, `rtc-stun 0.21.2`, `rtc-turn 0.21.2`, `rust-embed 8.11.0`,
  `rust-embed-impl 8.11.0`, `rust-embed-utils 8.11.0`, `rust-stemmers 1.2.0`, `rustc-demangle 0.1.27`,
  `rustc-hash 2.1.1`, `rustls-native-certs 0.8.3`, `rustls-pki-types 1.14.0`, `rustls-platform-verifier 0.7.0`,
  `rustls-platform-verifier-android 0.1.1`, `rustls-webpki 0.103.16`, `rustversion 1.0.22`, `rustyline 14.0.0`,
  `ryu 1.0.22`.
- `salsa20 0.10.2`, `same-file 1.0.6`, `schannel 0.1.28`, `schemafy 0.5.2`, `schemafy_core 0.5.2`,
  `schemafy_lib 0.5.2`, `schemars 0.8.22`, `schemars 0.9.0`, `schemars 1.2.1`, `schemars_derive 0.8.22`,
  `schemars_derive 1.2.1`, `scrypt 0.11.0`, `sec1 0.7.3`, `seccompiler 0.5.0`, `secrecy 0.10.3`,
  `secret-service 4.0.0`, `security-framework 2.11.1`, `security-framework 3.5.1`, `security-framework-sys 2.15.0`,
  `self_cell 1.2.2`, `semver 1.0.27`, `sentry 0.46.1`, `sentry-core 0.46.1`, `sentry-types 0.46.1`,
  `sequence_trie 0.3.6`, `serde 1.0.228`, `serde_core 1.0.228`, `serde_derive 1.0.228`,
  `serde_derive_internals 0.29.1`, `serde_html_form 0.3.2`, `serde_ignored 0.1.14`, `serde_json 1.0.149`,
  `serde_repr 0.1.20`, `serde_spanned 1.0.4`, `serde_with 3.17.0`, `serde_with_macros 3.17.0`,
  `serde_yaml 0.9.34+deprecated`, `serial2 0.2.33`, `sha1 0.10.6`, `sha1 0.11.0`, `sha1_smol 1.0.1`, `sha1dc 0.1.5`,
  `sha2 0.10.9`, `sha2 0.11.0`, `sha3 0.10.9`, `shared_library 0.1.9`, `shell-words 1.1.1`, `shlex 1.3.0`,
  `signal-hook 0.3.18`, `signature 2.2.0`, `simd-adler32 0.3.8`, `simd_cesu8 1.2.0`, `similar 2.7.0`,
  `simple_asn1 0.6.4`, `siphasher 1.0.4`, `smallvec 1.15.1`, `smol_str 0.3.5`, `smoltcp 0.14.0`, `socket2 0.5.10`,
  `socket2 0.6.3`, `socks5-protocol 0.3.5`, `sorted_vector_map 0.2.1`, `spiffe 0.18.0`, `spin 0.9.8`, `spki 0.7.3`,
  `sqlx 0.9.0`, `sqlx-macros 0.9.0`, `sqlx-macros-core 0.9.0`, `sqlx-mysql 0.9.0`, `sqlx-postgres 0.9.0`,
  `sse-stream 0.2.5`, `starlark 0.14.2`, `starlark_derive 0.14.2`, `starlark_map 0.14.2`, `starlark_syntax 0.14.2`,
  `static_assertions 1.1.0`, `static_interner 0.1.2`, `stop-words 0.9.0`, `streaming-iterator 0.1.9`,
  `string_cache 0.11.0`, `stringprep 0.1.5`, `strong_hash 0.1.0`, `strong_hash_derive 0.1.0`, `strsim 0.10.0`,
  `strsim 0.11.1`, `strum 0.27.2`, `strum_macros 0.27.2`, `strum_macros 0.28.0`, `supports-color 2.1.0`,
  `supports-color 3.0.2`, `symphonia 0.6.0`, `symphonia-bundle-mp3 0.6.0`, `symphonia-common 0.6.0`,
  `symphonia-core 0.6.0`, `symphonia-format-isomp4 0.6.0`, `symphonia-format-mkv 0.6.0`, `symphonia-format-ogg 0.6.0`,
  `symphonia-format-riff 0.6.0`, `symphonia-metadata 0.6.0`, `syn 1.0.109`, `syn 2.0.117`, `syn 3.0.3`,
  `sys-locale 0.3.2`, `system-configuration 0.7.0`, `system-configuration-sys 0.6.0`.
- `tagptr 0.2.0`, `take_mut 0.2.2`, `tar 0.4.45`, `terminal_size 0.4.3`, `textwrap 0.11.0`, `thiserror 2.0.18`,
  `thiserror-impl 2.0.18`, `thiserror-impl-no-std 2.0.2`, `thiserror-no-std 2.0.2`, `thread_local 1.1.9`,
  `tikv-jemalloc-sys 0.7.1+5.3.1-0-g81034ce1f1373e37dc865038e1bc8eeecf559ce8`, `tikv-jemallocator 0.7.0`,
  `tiny_http 0.12.0`, `tinystr 0.8.3`, `tinyvec 1.10.0`, `tinyvec_macros 0.1.1`, `tokio-graceful 0.2.2`,
  `tokio-macros 2.7.0`, `tokio-native-tls 0.3.1`, `tokio-rustls 0.26.4`, `tokio-stream 0.1.18`, `tokio-test 0.4.5`,
  `tokio-util 0.7.18`, `toml 0.5.11`, `toml 0.9.11+spec-1.1.0`, `toml 1.0.6+spec-1.1.0`,
  `toml_datetime 1.1.1+spec-1.1.0`, `toml_edit 0.23.10+spec-1.0.0`, `toml_edit 0.24.0+spec-1.1.0`,
  `toml_parser 1.1.3+spec-1.1.0`, `toml_writer 1.0.6+spec-1.1.0`, `tonic 0.14.3`, `tonic-build 0.14.3`,
  `tonic-prost 0.14.3`, `tonic-prost-build 0.14.3`, `tower-http 0.6.8`, `tracelogging 1.2.3`,
  `tracelogging_macros 1.2.3`, `tracing-appender 0.2.4`, `tracing-error 0.2.1`, `tracing-opentelemetry 0.32.1`,
  `tracing-serde 0.2.0`, `tracing-subscriber 0.3.22`, `tree-sitter 0.25.10`, `tree-sitter-bash 0.25.1`,
  `tree-sitter-language 0.1.7`, `tree-sitter-powershell 0.26.4`, `triomphe 0.1.15`, `trybuild 1.0.126`,
  `ts-rs 11.1.0`, `ts-rs-macros 11.1.0`, `type-map 0.5.1`, `typed-path 0.12.3`, `typeid 1.0.3`, `typenum 1.20.0`.
- `uds_windows 1.1.0`, `unic-langid 0.9.6`, `unic-langid-impl 0.9.6`, `unicase 2.9.0`, `unicode-bidi 0.3.18`,
  `unicode-bom 2.0.3`, `unicode-general-category 1.1.0`, `unicode-ident 1.0.22`, `unicode-normalization 0.1.25`,
  `unicode-properties 0.1.4`, `unicode-segmentation 1.12.0`, `unicode-width 0.1.14`, `unicode-xid 0.2.6`,
  `universal-hash 0.5.1`, `unsafe-libyaml 0.2.11`, `ureq 3.3.0`, `ureq-proto 0.6.0`, `urlencoding 2.1.3`,
  `utf-8 0.7.6`, `utf8-zero 0.8.1`, `utf8_iter 1.0.4`, `utf8parse 0.2.2`, `uuid 1.20.0`.
- `vcpkg 0.2.15`.
- `walkdir 2.5.0`, `want 0.3.1`, `wasip2 1.0.2+wasi-0.2.9`, `wasip3 0.4.0+wasi-0.3.0-rc-2026-01-06`, `wasite 0.1.0`,
  `wasm-bindgen 0.2.108`, `wasm-bindgen-futures 0.4.58`, `wasm-bindgen-macro 0.2.108`,
  `wasm-bindgen-macro-support 0.2.108`, `wasm-bindgen-shared 0.2.108`, `wasm-encoder 0.244.0`,
  `wasm-metadata 0.244.0`, `wasm-streams 0.5.0`, `wasmparser 0.244.0`, `web-sys 0.3.85`, `webbrowser 1.2.4`,
  `webpki-root-certs 1.0.10`, `webpki-roots 1.0.10`, `weezl 0.1.12`, `which 8.0.0`, `whoami 1.6.1`, `whoami 2.1.2`,
  `widestring 1.2.1`, `wildcard 0.3.0`, `wildmatch 2.6.1`, `windows 0.58.0`, `windows 0.62.2`,
  `windows-collections 0.3.2`, `windows-core 0.58.0`, `windows-core 0.62.2`, `windows-future 0.3.2`,
  `windows-implement 0.58.0`, `windows-implement 0.60.2`, `windows-interface 0.58.0`, `windows-interface 0.59.3`,
  `windows-numerics 0.3.1`, `windows-registry 0.6.1`, `windows-result 0.2.0`, `windows-result 0.4.1`,
  `windows-strings 0.1.0`, `windows-strings 0.5.1`, `windows-sys 0.48.0`, `windows-sys 0.59.0`,
  `windows-sys 0.60.2`, `windows-targets 0.48.5`, `windows-targets 0.53.5`, `windows-threading 0.2.1`,
  `windows_aarch64_gnullvm 0.48.5`, `windows_aarch64_gnullvm 0.53.1`, `windows_aarch64_msvc 0.48.5`,
  `windows_aarch64_msvc 0.53.1`, `windows_i686_gnu 0.48.5`, `windows_i686_gnu 0.53.1`,
  `windows_i686_gnullvm 0.53.1`, `windows_i686_msvc 0.48.5`, `windows_i686_msvc 0.53.1`,
  `windows_x86_64_gnu 0.48.5`, `windows_x86_64_gnu 0.53.1`, `windows_x86_64_gnullvm 0.48.5`,
  `windows_x86_64_gnullvm 0.53.1`, `windows_x86_64_msvc 0.48.5`, `windows_x86_64_msvc 0.53.1`, `winnow 0.7.14`,
  `winnow 1.0.4`, `winreg 0.10.1`, `winreg 0.50.0`, `winreg 0.55.0`, `winresource 0.1.34`, `winsafe 0.0.19`,
  `wit-bindgen 0.51.0`, `wit-bindgen-core 0.51.0`, `wit-bindgen-rust 0.51.0`, `wit-bindgen-rust-macro 0.51.0`,
  `wit-component 0.244.0`, `wit-parser 0.244.0`, `writeable 0.6.2`.
- `x25519-dalek 2.0.1`, `xdg-home 1.3.0`, `xmlparser 0.13.6`.
- `yoke 0.8.2`, `yoke-derive 0.8.2`.
- `zbus 4.4.0`, `zbus_macros 4.4.0`, `zbus_names 3.0.0`, `zerocopy 0.8.37`, `zerocopy-derive 0.8.37`,
  `zerofrom 0.1.6`, `zerofrom-derive 0.1.6`, `zeroize 1.8.2`, `zeroize_derive 1.4.3`, `zerotrie 0.2.4`,
  `zerovec 0.11.6`, `zerovec-derive 0.11.3`, `zip 9.0.5`, `zlib-rs 0.5.5`, `zlib-rs 0.6.3`, `zmij 1.0.19`,
  `zopfli 0.8.3`, `zstd 0.13.5`, `zstd 0.14.3`, `zstd-safe 7.4.1`, `zstd-safe 8.2.0`, `zstd-sys 2.1.2+zstd.1.5.7`,
  `zune-core 0.5.1`, `zune-jpeg 0.5.12`, `zvariant 4.2.0`, `zvariant_derive 4.2.0`, `zvariant_utils 2.1.0`.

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
`make build-echo`. The path
overrides preserve the lock and apply only to this Android embedded build.
The preparation helper stages them outside Echo's Cargo workspace so the MXC
manifest inherits from its own workspace.

The bridge builds with embedded Codex by default and owns the only configured
Codex generation. Existing launch and binary string keys warn once each during
the compatibility release. The T3 M2 witness follows process creation through
teardown with `ECHO_LAB_M2_TRACE_PROCESS=1`.

## Runtime boundary

| Embedded preparation | Exact upstream anchor | Reason | Removal trigger |
| --- | --- | --- | --- |
| `codex-rs/core/src/tools/spec_plan.rs` | `register_code_mode_executors`' mode check immediately before `let mut code_mode_tool_names = BTreeMap::new();` | With `features.code_mode_host = false`, omit the generated `exec` and `wait` wrappers while preserving the model's mode and its remaining direct declarations. The standalone source does not receive this edit. | Upstream adds a supported wrapper-suppression option, or the facade accepts a per-thread `ToolPolicy`. |
| Locked `os_info` Linux module | The `lsb_release`, bitness and architecture calls in `src/linux/mod.rs` | Linux platform metadata uses the existing release file reader, Rust's pointer width and the native `uname` syscall. The source cache verifies the registry checksum before applying the edit and Cargo keeps the locked graph. | Upstream provides a Linux platform probe that runs without child processes. |
| Pending realtime startup during thread shutdown | `CodexThread::shutdown_and_wait` and the realtime start handler | Signal the thread's cancellation token before waiting on the submission queue. The existing cancellable provider setup unwinds so the thread can process shutdown and release its home. | Upstream thread shutdown cancels pending realtime setup before joining the session. |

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
