---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 20
status: active; documentation index
---

# Documentation

[Documentation index](README.md)

## Run Echo

- [Guide](guide.md)
- [Quickstart](quickstart.md)
- [Other Echo Show models (untested)](devices.md)
- [Configuration and voice agent access](configuration.md)
- [Create and install a screen pack](create-screen-pack.md)

## Program

- [Program plan](program/plan.md)
- [Screen-pack configuration and authoring](screen-packs.md)
- [Emotes the agent writes (VRM characters)](emotes.md)
- [Standing rules](program/rules.md)
- [Coordinator and factory](program/coordinator.md)
- [Measured baselines](program/baselines.md)
- [Decisions](program/decisions.md)
- [Technical debt](tech-debt/README.md)
- [Required checks and branch protection](program/branch-protection.md)
- [TLA+ model checking](../specs/tla/README.md)

## Architecture decisions

- [Architecture and conversation lifecycle](architecture.md)
- [Five-target touch calibration](adr/0019-touch-calibration.md)

- [Port OS OAuth client dependencies](adr/0010-mcp-auth.md)
- [Provisional Live call adapter](adr/0011-live-call.md)
- [Provisional Responses agent loop](adr/0013-echo-agent-loop.md)
- [Independent ChatGPT credential source](adr/0015-chatgpt-auth.md)
- [S1 WebRTC transport](adr/0009-live-transport.md)

- [Runtime-free delegated-task seam](adr/0007-echo-agent-api.md)
- [PCM resampling and native Opus](adr/0008-echo-audio.md)
- [Shared bridge contracts](adr/0006-echo-contracts.md)
- [Bounded Wyoming client](adr/0012-echo-wyoming.md)
- [ADR guide](adr/README.md)
- [Native camera shutter boundary](adr/0033-native-camera-shutter.md)
- [Vendored Wyoming satellite](adr/0034-vendored-device-satellite.md)
- [Workspace harness dependencies](adr/0000-workspace-baseline.md)
- [TOML lanes declarations](adr/0001-xtask-toml.md)
- [Local milestone schema validation](adr/0003-echo-lab-schema-validation.md)
- [Bridge TOML configuration](adr/0005-echo-config.md)
- [Private Cargo metadata parsing](adr/0002-xtask-parsing-deps.md)

- [Checked screen messages](adr/0004-screen-contract.md)

## Spikes

- [S2 Wyoming reply cancellation](spikes/s2-barge-in.md)
- [S3 The screen client](spikes/s3-screen-client.md)
- [A live VRM character on the Echo screen](spikes/vrm-character.md)
- [A Vocaloid voice for the VRoid character](spikes/vocaloid-voice.md)
- [The Codex app server as the voice backend](spikes/codex-app-server.md)
- [Port OS tool catalog measurement](design/tool-catalog-spike.md)

## Original drafts

- [Agent-authored screen packs and rendering optimization](design/2026-12-02-screen-packs.md)
- [Captions of the agent's speech, with CJK readings](design/2026-12-02-agent-captions.md)
- [Execution plan](design/echo-live-execution-plan.md)
- [RFC](design/echo-live-rfc.md)
- [Single-binary plan](design/2026-11-22-single-binary-plan.md)
- [Voice-launched Codex and Grok cloud workers](design/2026-12-02-cloud-workers.md)
- [Single-binary quick start](design/2026-11-22-single-binary-quickstart.md)
- [The Echo as a Muse gadget](design/2026-11-22-muse-direct-gadget.md)
- [The Echo's camera through Port OS](design/2026-12-02-echo-camera-via-portos.md)
- [Agent-driven screen content with A2UI](design/2026-12-02-a2ui-screen.md)
- [Connections: MCP servers on the Echo, set up by voice](design/2026-12-02-mcp-connections.md)
- [Every Echo capability as a Port OS endpoint command](design/2026-12-05-endpoint-commands.md)
- [On-screen setup checklist](design/2026-12-08-setup-checklist.md)
- [Setup checklist implementation plan](design/2026-12-08-setup-checklist-plan.md)
- [Out-of-box experience: today and a screen-first proposal](design/2026-12-06-oobe.md)
- [Streaming vision on a Realtime API call](design/2026-12-07-streaming-vision.md)
- [Wakes, loops and a shared media bus](design/2026-12-09-wakes-loops-media-bus.md)
- [Implicit state machines and where a model checker pays](design/2026-12-09-state-machines-tla.md)
- [Settings structured like a game's options menu](design/2026-12-13-settings-structure.md)
- [GPT-Live 1.2 on an API key, with camera video and custom MCP servers](design/2026-12-23-gpt-live-12-api-key-video.md)
- [The look rubric for new screens](design/look-rubric.md)
- [The A2UI render checklist](design/a2ui-render-checklist.md)
- [Connections implementation plan](superpowers/plans/2026-12-02-mcp-connections.md)
- [Wakes, loops and media bus implementation plan](superpowers/plans/2026-12-09-wakes-loops-media-bus.md)

## Checking documentation

Provision the pinned tools before running offline validation:

~~~sh
npx --yes markdownlint-cli2@0.20.0 --version
npx --yes @mermaid-js/mermaid-cli@11.12.0 --version
~~~

Install missing lychee with `cargo install --locked --version 0.24.2 lychee`, as permitted by the Phase F packet.
Use Python 3.12 (`python` and `python3` on PATH), Node 24, GNU Make and POSIX sh on Linux.
The Mermaid CLI requires its supported local headless browser; a missing browser fails the gate.

~~~sh
make lint-docs
make lint
~~~

The default gate checks local links and anchors without external requests after provisioning.
`make lint-docs-online` also checks external links and is reserved for explicit scheduled validation.
`lychee.toml` excludes hosts that reject automated clients (xdaforums.com, Amazon storefronts) and expiring
Actions artifact links; cite a hosted build by its run URL (`actions/runs/<id>`), which does not expire.
Both modes compile every actual Mermaid block in tracked Markdown.
Add each new tracked documentation page to this index in the same change.

- [Stateless MCP HTTP transport](adr/0014-mcp-http.md)
- [Bridge-hosted delegation runner](adr/0017-echo-delegation.md)
- [Loopback screen transport](adr/0016-screen-server.md)
- [Operator sign-in command library](adr/0018-signin.md)
- [Correlated Muse core](adr/0020-muse-core.md) (superseded by 0048)
- [Authenticated Muse service](adr/0022-muse-service.md) (superseded by 0048)
- [Direct Muse gadget protocol](adr/0035-muse-direct-protocol.md)
- [A1 World composition](adr/0036-a1-world.md)
- [A2 live call subsystem](adr/0037-a2-live-call.md)
- [A2 audio allocation boundaries](adr/0038-a2-audio-allocation.md)
- [A2 boot supervision](adr/0039-a2-boot-supervision.md)
- [A2 Wi-Fi device socket](adr/0040-a2-wifi-device-socket.md)
- [A2 rooted Athena installation](adr/0041-a2-rooted-install.md)
- [A2UI 1.0 for agent-driven screen content](adr/0044-a2ui-screen-content.md)
- [Built-in reading dictionaries for captions](adr/0045-echo-ruby-readings.md)
- [Shared Port OS client crates](adr/0046-shared-portos-rs-crates.md)
- [B1 delegated tool lifecycle in World](adr/0047-b1-world-delegation.md)
- [Muse link inside echo-bridge](adr/0048-muse-link-in-process.md)
- [B2 exec role for Codex's shell and file tools](adr/0049-b2-exec-role.md)
- [B2 Port OS and timers in World; the core tick](adr/0050-b2-world-portos-timers.md)
- [QR codes on the screen page with qrcode-generator](adr/0051-screen-qr-generator.md)
- [Codex Cloud tasks through codex-cloud-tasks-client](adr/0052-codex-cloud-tasks-client.md)
- [Realtime API (v2) calls through the embedded Codex app server](adr/0053-realtime-v2-call-protocol.md)
- [A live VRM character whose emotes the agent writes](adr/0054-vrm-character-agent-emotes.md)
- [Size and test-time caps for workspace crates](adr/0055-crate-budgets.md)
- [Split echo-bridge into library crates](adr/0056-echo-bridge-library-crates.md)
- [Split echo-lab into library crates](adr/0057-echo-lab-library-crates.md)
- [GPT-Live calls on an API key, through the published Live API](adr/0058-live-api-key-calls.md)
- [Maintained WebView screen client](adr/0023-echo-screen.md)
- [Bridge audio orchestration](adr/0024-echo-bridge.md)

- [Protocol-neutral Echo link](adr/0025-echo-link.md)
- [Codex Android ARM build](adr/0028-codex-armv7.md)
- [Embedded Codex source and generation ownership](adr/0043-embedded-codex.md)
- [Codex app-server client](adr/0026-codex-client.md)
- [Native installer orchestration](adr/0030-echo-setup.md)
- [Codex local fake: S5](spikes/codex-local-fake.md)
- [Frame-based Codex media peer](adr/0027-echo-media.md)
- [Screen-pack archive decoding](adr/0029-screen-pack-archives.md)
- [Release screen-pack gallery](adr/0042-release-screen-pack-gallery.md)
- [Vendored Port OS design tokens](adr/0031-portos-tokens.md)
- [Port OS endpoint WebSocket transport](adr/0032-portos-endpoint-websocket.md)

## Linux hosts

Linux is the only supported platform for building, testing and running Echo.
Use the provisioned tools in `.github/actions/setup/action.yml`; helpers never
install a toolchain implicitly. Build once with `make hassmic-host` and
`cargo build -p echo-lab -p echo-bridge --bins --locked`, then run the documented
`echo-lab run <scenario> --driver sim` entry points with local fake providers.
The host controller launches `hassmic-host` directly as a Linux process.

Hosted CI is the quality gate. Use `targeted.yml` for focused Linux witnesses;
never queue a full local `make ci`. The supported local Linux host is pe-ci.
Authorized local builds/tests source `/opt/pe-ci-env.sh`, hold
`/var/tmp/pe-ci.lock`, and use a private `/var/tmp` target removed on exit.
Use relative worktree gitdir links when sharing a checkout with the host OS.

Coordinator device runs also execute from Linux pe-ci with explicit Linux
`adb` and `port` paths and the existing forwarding, firmware and
session safeguards. No networking or device configuration is changed by the
platform removal. Physical reachability and acoustic proof remain coordinator
T5 work; workers use explicit local fake adb/port binaries only.
