---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: accepted direction; source reviewed, runtime and device witnesses pending
---

# Voice-launched cloud workers

A user can say “Have Codex and Grok investigate this failing test and tell me when they finish.”
The bridge acknowledges accepted assignments, releases the microphone normally, and tracks the work.
Later it can say “Both finished. Codex reproduced the failure on Linux. Grok proposed a patch, but CI failed.”
The screen holds the evidence for each claim. Launches use the signed-in user's eligible plan allowance.
Quota exhaustion is reported to the user. Switching to separately billed credentials requires an explicit choice.

## 1. Where dispatch belongs

**Codex can dispatch directly from Rust.** The local B1 integration branch
(`sb-b1-codex-inprocess`) prepares upstream tag `rust-v0.173.0`, commit
`fcff6f6317b59220fa4a928b10c8f75cc706960d`, and already links Codex libraries through
`echo-codex-embed`. Its manifest does not yet declare the cloud client. Build on the embedded integration
when it lands. The [single-binary design](2026-11-22-single-binary-plan.md) describes the target runtime.

At this revision, `codex-cloud-tasks-client` exports an HTTP client and the `CloudBackend` trait.
`create_task` accepts an environment ID, brief, Git ref, QA mode and attempt count. Use one attempt per
assignment and save the returned task ID. Fetch the summary, result text and diff through the same client.
The CLI builds the backend with Codex's account-aware auth machinery. Follow that construction inside the embed
boundary, sharing sign-in and refresh ownership. Keep upstream types private and pin compatibility tests to the
reviewed source. The inspected trait has no remote cancel operation. Only advertise cancellation where proven.
[Cloud client contract][codex-api] · [HTTP implementation][codex-http] · [Upstream wiring][codex-wire]

**Grok has a signed-in SDK path.** The official TypeScript Agent SDK extension can launch, list, inspect and
steer cloud agents under the SDK host's signed-in account. Its completion wake is unavailable off Grok Build
hosting, so an Echo integration needs status reconciliation. Verify whether the extension can be invoked
deterministically with a supplied brief and can refresh the user's session unattended. The documented REST
integration uses a user or service-account API key. A supported native Rust client or a documented consumer
OAuth flow for direct REST dispatch remains unverified.
[Signed-in SDK extension][grok-sdk] · [REST authentication][grok-rest]

Prefer the SDK on an existing Linux companion if a companion is part of the installation. Measure runtime
size and architecture support before proposing an on-device SDK. Keep Echo-only Grok support open until a
supported native or on-device route passes. If the SDK requires an extra agent turn or cannot expose the
needed result, the signed-in Grok Build 2.x CLI is a fallback on supported hosts. Prove cloud send, get and
result retrieval from a clean checkout tracking the configured remote branch. Sending a dirty checkout may
upload uncommitted work. Check model availability before promising a Grok-model worker.
[Cloud send][grok-send] · [Eligibility and usage][grok-plan]

### Check each remote worker's MCP access

A worker starts in its provider's cloud environment. Keep the bridge's home-control credentials on the bridge.
For Codex, inspect the selected published environment. The pinned cloud client has no MCP inventory method.
For Grok, inspect team-configured MCPs and the built-in cloud diagnostics server. The v1 API also documents
per-run inline MCPs. Verify which of these the signed-in SDK or CLI launch actually exposes.
[Codex Cloud environments][codex-env] · [Grok cloud capabilities][grok-caps] · [Grok run configuration][grok-rest]

At run start, collect the visible server and tool names from runtime discovery where supported. For tools the
brief requires, use an authorized read-only probe against the intended resource when available. Record the
evidence and run ID alongside each finding. Distinguish configured, advertised, verified for this resource,
denied and unknown. A worker's own description alone is unverified. Keep credentials and tool payloads out
of the inventory. Show missing access in status and in the final summary if it limited the result.

Acceptance: run both provider adapters against a fixture with a visible read tool, a denied resource and
an absent server. Simulate a provider without inventory. Verify each result is attributed to the correct
worker and that unknown access never becomes verified. On a coordinator-run cloud witness, record the actual
inventory and one read-only probe per provider where available. Repeat discovery when a new run changes tools.

## 2. Runtime and delivery

1. **Pair and configure.** Bind each provider identity to the requesting owner and notification destination.
   Select an existing Codex Cloud environment or a connected Grok repository and an allowed ref.
   Check account access, sign-in expiry and quota errors independently of the Live session.
2. **Submit.** The bridge's delegated tool accepts a batch of briefs with an acceptance check for each.
   Persist batch ID, per-assignment ID, owner, provider, repo/ref and launch intent before network I/O.
   Bound parallelism. Return accepted, pending or rejected per assignment so a partial launch is visible.
   Deduplicate repeated tool calls. If the provider may have accepted a launch before the ID was saved,
   reconcile using a provider-supported identifier or a uniquely matched assignment marker.
   When the match is ambiguous, show “launch unconfirmed” and require explicit retry.
3. **Observe.** A bridge service survives the voice run. Persist provider IDs, state and next check time.
   Resume on boot and network recovery with bounded backoff. Separate queued, running, awaiting user input,
   terminal and temporarily unreachable states. Surface a required user action before the rest of the batch ends.
   Scope lookups and retries to the original account, including after sign-out or account switching.
4. **Evaluate.** Save the worker's claim separately from its evidence. Compare requested checks against
   returned test output, commit/ref and available CI results. Distinguish verified, failed and unverified.
   Record an empty diff as valid for a research task. Link the artifact, patch or PR on the screen.
   Workers deliver findings and proposed changes. Applying or merging changes is a separate user action.
5. **Notify.** Commit the final batch summary and one pending notification together. If a conversation is active,
   offer the summary at the next safe turn boundary. After session end, use an output-only announcement path:
   render the stored summary, acquire the speaker, play through the existing audio path and record playback
   acknowledgement. Prove idle speech generation and playback without opening the microphone.
   Defer while busy or output-muted. Keep the result available on screen and at the next wake.
   If power fails between playback and its acknowledgement, mark delivery uncertain and retain the screen
   notice. This avoids replaying a possibly heard announcement automatically.

## 3. Implementation order and acceptance

| Milestone | Deliverable | Evidence required |
| --- | --- | --- |
| A. Direct dispatch | Codex adapter in the prepared source build. Separate signed-in Grok SDK feasibility probe. | Linux fake provider observes create, read and auth refresh. Codex launches no CLI subprocess. Cross-build the Codex adapter for ARMv7 and record size delta. Coordinator separately verifies one real signed-in hosted job per provider, its identity, result and quota behavior where observable. |
| B. Jobs outlive voice | Persistent batch service, submit/status tools and screen results. | End the voice session after acknowledgement. Restart the bridge with one job finished and one pending. Recover both outcomes. Inject duplicate submit, lost create response, offline provider, expired credentials and mixed success. |
| C. Audible completion | One owner-scoped summary, active-session and idle delivery, playback acknowledgement. | Simulator completes two jobs after session end. Observe one idle playback with capture closed. Repeat with busy and muted speaker, interruption and crash around acknowledgement. Coordinator then witnesses the idle announcement on the Echo. |
| D. Grok voice | Independently selectable Grok Live transport using the same tools. | Verify direct provider SDP offer/answer, authentication, supported audio and tool events before scheduling implementation. Prove media and barge-in on the Echo, then launch a job and end the call before completion. |

Start A and the fake-provider portion of B independently. Ship Codex after B and C pass. Add Grok where its
signed-in runtime passes A. If production Grok requires a Linux companion, label that deployment requirement.
Changes to shared contracts and new dependencies follow the repository's normal review process.

## 4. Separate Grok WebRTC track

xAI's published WebRTC sample sends PCM over a data channel to an application relay, which opens a WebSocket
to xAI. That verifies a relay topology. It leaves direct bridge-to-provider WebRTC signaling and consumer
sign-in for third-party voice unproven. Ask for a supported signaling endpoint and credential flow, then exercise
a direct call using the existing media peer. Check ICE, codec negotiation, tool results and interrupted playout.
OpenClaw Talk supplies a working sign-in precedent. Its gateway opens a realtime WebSocket to xAI using
an xAI OAuth credential or an API key. Verify an Echo-authorized OAuth client, voice billing and direct SDP
independently. Keep relay deployment and API-key billing as separate product choices.
For custom speech, accept the team's voice ID from the xAI Voice Library and send it as
`session.update.session.voice`. Validate access with the signed-in identity before offering a preview.
[OpenClaw Talk provider][claw-xai] · [xAI custom voices][grok-custom]

### Sign-in and billing evidence

xAI endorses subscription sign-in for OpenClaw. Its issuer advertises device authorization and token endpoints.
The discovery document has no dynamic registration endpoint. OpenClaw uses a shared client ID. For a distributed
Echo build, confirm with xAI whether Port OS can use that client or obtain its own registration with voice access.
OpenClaw accepts OAuth for realtime voice and speech. Published developer prices cover realtime and TTS;
the public terms reviewed do not assign either Echo usage to a consumer subscription.
[Provider announcement][grok-claw] · [Issuer metadata][grok-issuer] · [API pricing][grok-pricing]

Test each billing path independently on an eligible account with an authorized Echo client and API-key fallback
disabled. Record the plan, available subscription usage and API ledger before and after a brief realtime call,
then repeat for one standalone TTS announcement using a team-owned voice ID. Allow for ledger delay. A playable
clip proves access. Attributing the charge requires an itemized ledger or provider confirmation.

### Audio implementation scope

The current bridge already runs capture and playout against `VoicePort` with 320-sample mono PCM frames.
Keep the existing pacing, backpressure, mute, interruption and device playback acknowledgement. Move
`MediaEvent` and the shared parts of its control vocabulary out of `bridge_codex`. Select the call provider
before acquiring its authenticated host. Each adapter owns signaling, credentials and wire-level tool events.
Keep Codex's SDP milestones and RTP diagnostics transport-specific. Reuse the reply sink for an idle announcement
without acquiring a capture lease. Test late audio after interruption and independent control/audio completion.

Planning estimate for one engineer familiar with Echo: 3–5 days for the shared boundary and ChatGPT regression
tests, 3–5 more for a Grok WebSocket reference adapter if selected, and 2–4 more for standalone TTS playback.
Allow another 3–5 days for device integration and recovery checks. Direct Grok WebRTC needs a documented signaling
and credential path before its effort can be estimated. These estimates exclude worker orchestration.
Worker launch and completion delivery can ship independently. [xAI example][grok-rtc] · [Voice auth][grok-auth]

[codex-env]: https://help.openai.com/en/articles/20001545-using-codex-cloud
[grok-caps]: https://docs.grok.com/build/agents-window/cloud-agent
[codex-api]: https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/cloud-tasks-client/src/api.rs
[codex-http]: https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/cloud-tasks-client/src/http.rs
[codex-wire]: https://github.com/openai/codex/blob/fcff6f6317b59220fa4a928b10c8f75cc706960d/codex-rs/cloud-tasks/src/lib.rs
[grok-sdk]: https://docs.grok.com/build/agents-window/agent-sdk/guides/cloud-agents
[grok-rest]: https://docs.grok.com/build/agents-window/cloud-agent/api/endpoints
[grok-send]: https://docs.grok.com/build/features/cloud-send
[grok-plan]: https://docs.grok.com/build/agents-window/cloud-agent
[grok-rtc]: https://github.com/xai-org/xai-cookbook/tree/main/examples/voice-agent-webrtc
[grok-auth]: https://docs.grok.com/developers/model-capabilities/audio/ephemeral-tokens
[claw-xai]: https://docs.openclaw.ai/providers/xai
[grok-custom]: https://docs.grok.com/developers/model-capabilities/audio/custom-voices
[grok-claw]: https://grok.com/news/grok-openclaw
[grok-issuer]: https://auth.x.ai/.well-known/openid-configuration
[grok-pricing]: https://docs.grok.com/developers/pricing
