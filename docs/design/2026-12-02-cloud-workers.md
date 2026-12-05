---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 5
status: accepted direction; dispatch-only scope (owner, 2026-12-05); source reviewed at rust-v0.174.0, runtime and device witnesses pending
---

# Voice-launched cloud workers

A user can say “Have Codex look into the failing screen test on main.” The voice agent starts a Codex
Cloud task under the signed-in ChatGPT account, says it started, and the session ends normally.
Later the user asks “How is that Codex task doing?” and the agent reads the task's status and result.
Tasks use the signed-in plan's Codex allowance. Quota and sign-in errors are spoken as they are.

**Scope (owner, 2026-12-05).** A cloud task is a dispatched job. The bridge starts it, lists it and reads it
on request. It does not track jobs after the voice session, announce completion, or apply results.
A completion announcement (“dynamic wake”) is a separate track, built when it is appropriate (section 5).

## 1. What Codex provides at the pinned release

The pinned release (`codex.release`, `rust-v0.174.0`, commit `2d42293d`) ships `codex-cloud-tasks-client`.
Its `HttpClient` calls `https://chatgpt.com/backend-api/wham/…` and implements the `CloudBackend` trait.
[Cloud client contract][codex-api] · [HTTP implementation][codex-http] · [Upstream wiring][codex-wire]

| Operation | Upstream call | Notes |
| --- | --- | --- |
| Create | `create_task(env_id, prompt, git_ref, qa_mode, best_of_n)` → `POST /wham/tasks` | Returns the task ID. Not idempotent. |
| List | `list_tasks(env, limit, cursor)` → `GET /wham/tasks/list` | Title, status, updated time, environment, diff counts. |
| Read | `get_task_summary`, `get_task_text`, `get_task_messages`, `get_task_diff` → `GET /wham/tasks/{id}` | Status is `pending`, `ready`, `applied` or `error`; the attempt is pending, in progress, completed, failed or cancelled. |
| Environments | `GET /wham/environments` (and `/by-repo/{provider}/{owner}/{repo}`) | Lives in the CLI crate's private `env_detect`, not in the client. The bridge makes this one GET itself. |
| Stop | none | Neither `CloudBackend` nor `codex-backend-client` has a cancel, stop or archive call. |
| Apply | `apply_task`, `apply_task_preflight` | Applies the diff to a local git checkout. Not used: the Echo has no checkout. |

A task runs in a Codex Cloud environment the user created on chatgpt.com, bound to a GitHub repository.
The bridge cannot target an arbitrary repository. ChatGPT sign-in is required; API-key auth is refused.

## 2. Voice tools

The bridge declares these as dynamic tools beside its other voice tools. Each is one call to the client.

| Tool | Arguments | Returns |
| --- | --- | --- |
| `codex_cloud_environments` | none | ID, label and repository for each environment. |
| `codex_cloud_start` | `brief`, optional `environment` (ID or label), optional `branch` | Task ID, environment label, task URL. |
| `codex_cloud_tasks` | optional `environment`, `limit` (default 5) | Recent tasks: ID, title, status, updated time, diff counts. |
| `codex_cloud_task` | `task_id` | Status, attempt status, the latest assistant messages and the diff counts. The diff itself goes to the screen, not to speech. |

- **Environment choice.** With one environment, use it. Otherwise match the label like `codex cloud exec`
  does: an exact ID, then one case-insensitive label match. An ambiguous or missing label returns the list,
  so the agent asks.
- **Branch.** The user's named branch, else `main`. The Echo has no checkout to read a current branch from.
- **One attempt.** `best_of_n = 1`, `qa_mode = false`.
- **No duplicate creates.** The bridge refuses a second `codex_cloud_start` with the same brief and environment
  within one voice turn and returns the first task's ID.
- **No stop tool.** If the user asks to stop a task, the agent says it cannot from the Echo and names the
  task so the user can stop it at chatgpt.com/codex. Add a stop tool only when upstream ships the call.
- **Errors.** Not signed in, quota exhausted, no environments and HTTP failures map to fixed tool errors,
  as `codex.voice` errors do today. Responses never carry tokens, account IDs or the raw backend body.

The source of truth for task state is the backend. The bridge keeps no job store. `codex_cloud_tasks`
recovers anything started in an earlier session.

## 3. Sign-in

Today every signed-in call goes through the in-process app server, which owns the `AuthManager` for
`codex-home`. The voice call is one example: the bridge sends its SDP offer in `thread/realtime/start`,
the app server posts it to OpenAI with the account's token and returns the answer in
`thread/realtime/sdp`. Media then flows directly between the bridge and OpenAI. The account voice
(`account/voiceSettings/*`) works the same way. The bridge never holds a token.

The app server has no cloud-task methods, and `InProcessClientStartArgs` does not expose its `AuthManager`.
The cloud client therefore gets its own `AuthManager` over the same `codex-home`, built the way
`codex cloud` builds it (`load_auth_manager`, then `codex_backend_client::Client::from_auth_with_runtime_without_redirects`).
Codex supports several holders of one home: credential commits are serialized by the `auth.json.lock`
sidecar with compare-and-save, and a 401 reloads `auth.json` from disk (when the account ID matches)
before it refreshes. The Codex CLI and IDE extension share a home this way. Rules for the bridge:

- Build the cloud `AuthManager` after the app server's account read admits the account, never before.
  The last-good `auth.json` restore (`bridge_state/restore.rs`) runs before admission, so the two never race.
- Never log in, log out or write auth from the cloud path. Sign-in stays `account/login/start`.
- Keep upstream types inside `echo-codex-embed`. The bridge sees an Echo-owned trait and plain structs.

## 4. Build and acceptance

1. Add `codex-cloud-tasks-client` and `codex-backend-client` to `echo-codex-embed` behind the
   `embedded` feature, read through `make prepare-codex-embed` like the other Codex crates. This is a new
   dependency and goes through the normal review.
2. Wrap the client and the environments GET in an Echo-owned `CloudTasks` trait in `echo-codex-embed`.
3. Declare the four tools in the bridge and map their errors.

| Evidence | Where |
| --- | --- |
| A fake `wham` server sees create, list, read and environments with the expected body and headers, and no token reaches a tool result or trace. | T2, Linux |
| One environment, two labels, an ambiguous label and none each give the documented tool result. | T1 |
| A 401 on a cloud call reloads a rotated `auth.json` written by a second manager over the same home, and both managers keep working. | T2, Linux |
| Duplicate start in one turn returns the first ID. | T1 |
| ARMv7 cross-build passes; record the release size delta. | CI |
| Coordinator, signed-in: one voice-started task on a real environment, then status and result read back in a later session. | T5 |

No CLI subprocess. The owner's single-binary rule applies.

## 5. Later tracks

These are out of the dispatch scope. Each starts on its own when it is wanted.

- **Completion wake.** A bridge service polls tasks started from the Echo and announces the result through
  the output-only playback path without opening the microphone. It needs a persistent job list,
  owner-scoped delivery and playback acknowledgement.
- **Remote MCP access.** Record which tools a worker could reach and show missing access next to its result.
  The pinned client has no MCP inventory call; for Codex, inspect the selected environment. [Codex Cloud environments][codex-env]
- **Grok workers.** The signed-in TypeScript Agent SDK can launch, list and inspect Grok cloud agents. It has no
  native Rust client, and the documented REST API uses API keys. Probe the SDK on a Linux companion before
  proposing anything on the Echo. Check that a dirty checkout is not uploaded and that the model is available.
  [Signed-in SDK extension][grok-sdk] · [REST authentication][grok-rest] · [Cloud send][grok-send] · [Eligibility][grok-plan]
- **Grok voice.** Section 6.

## 6. Separate Grok WebRTC track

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
[xAI example][grok-rtc] · [Voice auth][grok-auth]

[codex-env]: https://help.openai.com/en/articles/20001545-using-codex-cloud
[codex-api]: https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/cloud-tasks-client/src/api.rs
[codex-http]: https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/cloud-tasks-client/src/http.rs
[codex-wire]: https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/cloud-tasks/src/lib.rs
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
