---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: accepted
---

# ADR 0024: Bridge audio orchestration

`echo-bridge` owns the Wyoming to Live journey, using the existing `echo-audio`,
`echo-config`, `echo-contracts`, `echo-live` and `echo-wyoming` public APIs.
It reuses the locked `tokio`, `serde_json` and `thiserror` dependencies;
tests reuse `tempfile`. No external package is introduced.

Configured delegation mounted the existing `echo-delegation`, `echo-agent-loop`
and `echo-mcp-client` crates; `echo-agent-loop` was deleted in A5 and
`echo-delegation` keeps only the Codex dispatcher. The header adapter reuses locked `reqwest` types;
component tests reuse `echo-spoof-mcp`. These add dependency edges only, with no
new locked package. The first configured MCP server is the selected host, with
its existing exact tool allowlist. Bearer-file auth reads only its nominated,
bounded file. Unauthenticated spoof mode supplies an empty bearer because the
existing MCP client always sends that header; no credential is synthesized.
Port OS device-code onboarding is outside this slice and fails closed here.

One runner is retained between completed delegations. Only one delegation is
pending at a time; other targets or concurrent distinct requests are refused.
Duplicate ids are remembered within the Live call, with a bounded 1024-id set.
The worker owns no Live socket. The active call owner sends prepared commentary
and only then records `session.commentary.append`. A bounded sink adds run and
delegation correlation to tool dispatch attempts. It omits raw payloads and masks
unlisted tool names. Cancellation abandons the runner and its backend workers;
replacement sinks cannot attribute late observations to a new run. Host UTC-day
request reservations survive replacement and never refund uncertain dispatch.
Exhaustion returns fixed limit commentary without claiming an auth failure.

The application owner accepts an explicit UTC-day source and shutdown receiver.
The binary supplies real UTC and stdin EOF. Delegation reservations consult that
same host source after credential acquisition; cancellation never refunds them.
Monotonic call and journey deadlines use Tokio's clock, converted at the Live
boundary, so component T3 can advance application time without changing system
time. Shutdown abandons pending delegation before joining network cleanup.

Each admitted delegation extends the existing ten-second production budget by its
configured task window. Duplicate or refused events add no time. Wyoming's playback
ceiling covers the existing bounded 1024-id call capacity plus fifteen seconds for
cut, Played and transport completion, using the additive per-playback timeout API.
Ordinary Wyoming operations keep their original timer and reconnect reset. Playback
cannot apply its default
five-second request limit to a model/tool task. The delegated runner still owns
its exact configured task deadline and safe timeout commentary. Production expiry
cuts playback before reporting failure. Registration, describe, cut and close
retain independent five-second control limits. Once production ends, Played has
its own five-second limit rather than inheriting the longer task window. Kill
and shutdown remain selectable throughout the task and cleanup.

`mic.frames` records cumulative successful Live packet sends: `phase=first`
marks early microphone activity before reply processing; `phase=completed` is
emitted exactly once after successful playback acknowledgment and run drain.
Select the completed phase and run ID for a final total; never sum snapshots.
Empty successful runs report completed count 0, with no first snapshot; cancelled,
abandoned or failed runs have no completed snapshot. Missing phase in older traces
means legacy first activity, not a final total. The completed count equals
`mic.completed`, which retains sample/drop totals; `wyoming.mic_frames` stays
compatible. `reply.started` follows the first forwarded PCM payload, so arming
an empty reply no longer claims audible activity. A Played acknowledgment is
still required for terminal playback evidence.

Capture reaches the call through bounded backpressure. The media sender refuses
a frame when its queue is full instead of evicting the oldest; the run owner
keeps refused frames in order and hands them over as the sender makes room.
Speech buffered during call setup therefore arrives whole, as one burst. The
backlog holds 30 s; an eviction there is `mic.uplink_dropped {count, reason:
backlog_full}`. Mute discards the backlog.

A response window that passes with no finished reply ends that run, not the
process. The run owner returns `NoResponse`; the service closes the call, fails
the device run (`hassmic-end`, then an `echo-unavailable` error), records
`run.ended {reason: no_response}` and `live.closed {reason: no_response}`, and
publishes `bridge.ready`. The next wake opens a new call. A missing Played
acknowledgment remains a fatal `deadline`.

One multi-thread Tokio runtime drives one Live call owner. Conversion uses
fixed scratch and complete 20 ms Opus frames. Reply buffering is bounded and
evicts oldest frames. The local health listener accepts one bounded request
at a time, with a deadline. Trace records contain fixed categories and counters.

Lab mode and its `ECHO_LAB_*` inputs, including `ECHO_LAB_SESSION_IDLE_SECONDS`,
were deleted with the legacy direct Live owner (A5, 2026-12-04). The shipped
bridge reads only the Wi-Fi fixture variables; `echo-lab-sim-bridge` keeps its
own lab inputs. Loopback runs go to the Codex voice owner (ADR 0026).

Configured runs used `echo-signin` providers for Live credentials in both modes;
A5 deleted them, and the Codex owner authenticates through `signin_codex`.
Operator commands dispatch before run initialization; import requires an explicit
source and leaves it unchanged. No home-directory credential discovery is used.

Configured runs host the existing `echo-screen-server` page and authenticated
stream on literal IPv4 loopback. The nominated pairing file is bounded to 16 KiB,
UTF-8, nonblank and free of control characters after removing one LF or CRLF
terminator. Token or bind failure prevents readiness and Wyoming connection.
The token never appears in stdout or trace; `screen.listening` records only the
bound address. The synthetic lab route does not require a screen or pairing file.

The bridge publishes Ready initially, Listening on wake, Speaking after the first
forwarded PCM payload, and Ready after the acknowledged run completes. A bounded
32-state channel feeds the screen library; capacity or closed-input failure is
fatal rather than silently losing activity updates. EOF shuts down the screen
with the other owned resources. Relink and delegated activity remain part of the
same bridge assembly, using the existing screen contract.

Configured call-creation and model-credential acquisition failures keep both listeners alive, set
`live=error` and `relink_required=true`, and emit `auth.relink_required` with a
fixed reason. With the Settings account owner mounted, selecting Relink on the
paired screen requests ChatGPT device-code sign-in. The screen shows the
verification URL, code and expiry while keeping the microphone mute cue visible.
Cancel clears the challenge, and Get a new code clears it before queuing a
replacement. Both actions apply only to the displayed attempt. Expiry clears
the challenge and returns the screen to Relink with a short reason.
The bridge reaps the voice child before starting the sign-in child against the
same private home. After matching completion it reaps that child, re-reads the
account in a new voice child, and clears relink when the bridge becomes ready.
The bridge process and paired listener stay up throughout.
When configured, the existing loopback operator endpoint accepts explicit
start and status requests for the same account operation. See
[operator sign-in recovery](../architecture.md#operator-sign-in-recovery) for
the requests. Health reports the relink flag. The trace reports start,
completion, expiry and categorized failure with no challenge values.
The standalone sign-in command remains available for maintenance.
Call-creation outages display a non-relink error and permit the
next wake to try again. The synthetic lab route retains its fatal-error protocol.
Active producer failures cut playback while its receiver remains alive and wait
for the satellite's Played acknowledgment before publishing the safe error.
They close the failed call and abandon delegation without recording successful
commentary or playback. Ordinary model outages retain fixed failure commentary;
request-cap refusal remains distinct from relink.
`echo-bridge kill --config PATH` atomically creates and syncs a zero-byte
`bridge-kill` marker inside the configured `audit.log_dir`. Repeating it is
idempotent. `kill --clear` removes the marker; an absent marker is success.
Non-regular, nonempty or inaccessible marker paths produce the fixed `control`
diagnostic without success output. Invalid startup inspection prevents readiness;
inspection failures during operation refuse work. No mutation HTTP endpoint exists.

The call owner checks the marker before wake admission and on bounded 20 ms
control ticks, including idle, call setup, reply production and waiting for Played.
The shared signin Providers receive the observed kill state. Kill abandons pending
delegation, closes Live, discards unsent reply audio and uses the existing paced
Wyoming cut; already transmitted audio remains the host's responsibility. Played
is still required for playback evidence. Health exposes `kill_switch=true` and
`live=error`; the screen displays a fixed clear instruction without relink.
`kill.enabled`, `kill.cleared`, `live.closed` with reason `kill`, and `run.refused`
with reason `kill` contain no credential or provider data. Restart retains the
marker. Clear permits a fresh call and never resumes abandoned work.

The optional `[audio]` table sets `reply_lead_ms`, default 200, as a positive
multiple of 20 that fits `u16`. Existing configurations keep the default. The
bridge sends at most ten initial frames at that default, then uses echo-audio's
20 ms Pacer without catch-up bursts. Underflow does not replenish initial credit.

The provisional `response.done` event with `response.status = "cancelled"`
stops production. The bridge clears its complete backlog and calls Wyoming's
additive `cut_with_stats`. Wyoming joins its source pump before counting retained
source and queue frames; prior capacity evictions are excluded. Only the session
writes the early stop, and playback still requires real `played`. `reply.cut`
records `bridge_dropped`, `transport_dropped` and their sum `dropped_frames`.
Neither partial resampler tails nor audio already transmitted are counted.
The same record reports `bridge_evicted` separately for earlier bridge capacity
evictions and `reply_frames` for complete decoded frames offered to its queue.
With no transport eviction, transmitted plus retained cut plus earlier bridge
evictions equals `reply_frames`; the cut never counts an earlier eviction again.
`reply.overflow` reports the first bridge eviction per run with capacity 128.
The overload witness sends bounded synthetic batches until this observation;
it never assumes that a UDP burst arrives without loss.

The pinned-host timing regression reuses one bridge and host for ten trials.
The host's FIFO observer timestamps cancellation dispatch at playback start plus
one second, before instructing the fake to send the event. Sink EOF minus that
timestamp includes controller/pipe dispatch overhead. It never substitutes
`played` for sink closure or treats a missing EOF as zero. The fake offers 150
encoded 20 ms frames per trial. No physical silence or provider claim follows.

Healthy completed runs retain their Live call for `live.session_idle_seconds`.
The call owner drives WebRTC while idle and discards idle audio. Each wake gets
fresh codecs and counters, while RTP sequence/timestamps and the synthetic
fake's cumulative packet acknowledgment remain scoped to the retained call.
Idle expiry wins at the exact deadline; an unrepresentable `u64` duration has
no reachable expiry rather than panicking or narrowing the config contract.
Cancellation closes this provisional call before accepting another wake, so
late audio cannot cross the cut into another run.

Idle describe probes observe the existing Wyoming reconnect supervisor; the
bridge never creates a competing dial loop. Health and fixed trace events show
loss and recovery. Registration remains the supervisor's responsibility. EOF
cancels probes and closes the owned call, client and health listener.

The remaining lifecycle failure matrix and final quality proof stay
in this lane. Until final assembly and quality proof are complete the lane is
not ready for acceptance.

## Port OS grant freshness amendment (2026-12-02)

The MCP and endpoint audiences share one rotating refresh token. `AuthClient` holds the grant mutex while it
fences the previous generation, submits the refresh, commits the live grant and copies the committed bytes
to last-good. Pairing starts at generation zero and later commits advance the durable high-water generation.
Each audience retains its own access token. An unsuccessful backup write leaves the live commit usable and
the old copy fenced. If the pairing fence cannot be persisted, the already admitted grant stays usable.
The v1 guard lives in `last-good/portos-freshness.json` beside `current`, so snapshot replacement cannot
reset it. The adjacent `portos-freshness.scope` file binds the guard to the configured store path, resource
and client selection. Before changing that binding, the bridge durably archives the previous store's guard
under its binding digest and clears the active guard. A fence remains effective if the switch is interrupted.
An unbound active guard cannot authorize recovery or discard.

At Ready the grant owner can copy an admitted live record and trace the changed Port OS item. A Ready copy
does not establish recovery eligibility. Only the pairing and rotation commits can establish it.

Port OS recovery requires the configured destination, a current generation and the exact saved grant bytes.
The CLI and automatic recovery can stage a known-current copy for a missing or damaged live file. Startup
verifies the installed bytes and marks the attempt durably before the issuer refresh. An issuer-approved
replacement is the success signal. The 2026-12-22 amendment below decides what a failed or interrupted
attempt leaves. A newly approved pairing advances past that fence. The existing ChatGPT recovery uses the app server's
account read and can put back the original file after a failed attempt.

### Only the issuer's refusal unlinks (2026-12-22)

An Echo Show 5 restarted on 2026-12-20 and stayed at Relink. At boot the endpoint's installation refresh
rotated the MCP grant, committed and copied generation N, then fenced N and wrote ahead the record without
its grant for the endpoint-audience refresh. That refresh met a status other than `invalid_grant`, traced as
`token_transport`. The pinned grant owner puts the grant back only after an unanswered request, a 5xx, a
408 or a 429. Every other status left the write-ahead record on disk. On the next start, the fence alone
was read as a relink: the write-ahead record started unlinked, and a reinstated grant was discarded. The
copy of N was never offered. The issuer rotates a refresh token only when it accepts it, so that copy was
still valid.

A fence that no commit followed says only that a refresh, a restore or an unlink began. Only the issuer's
refusal of a refresh (`invalid_grant`) is definitive. At startup:

- A linked live grant under a blocked or attempted fence serves, and the issuer decides at its next
  refresh. It is confirmed again when it is the exact copy an earlier start attempted, because the
  write-ahead precedes the request.
- A live record of the fenced generation without its grant is a write-ahead whose request met no refusal.
  The copy committed at that generation is staged and confirmed with one refresh. A missing or damaged
  live record says nothing about its generation, so it stays unlinked.
- A confirmation the issuer refuses discards the grant and removes the copy from every last-good set, so
  it is never offered again (`state.restore_failed{reason:not_admitted}`). Any other failure keeps the
  attempt for the next start (`state.restore_deferred{reason}`). A transient one has already put the grant
  back, and it serves.
- A deliberate unlink removes the copy before it revokes, so a cut-off revoke cannot come back.

A refresh the issuer consumed whose answer was lost is asked once more. The issuer refuses the spent token
and revokes its family; the device had lost the family's newest token anyway. The endpoint retries pairing
with the exchange backoff (1 s doubling to 60 s) after every failure except a refused grant, which shows
Relink. Grant writes stay atomic: a temporary file, an fsync, a rename and a directory fsync.

Since 2026-12-23 the pinned grant owner (portos-rs #15) reinstates the grant on every answer except
`invalid_grant`, so a refusal such as `invalid_dpop_proof` from a clock still skewed at boot no longer erases
it. The gateway link still stops on such a refused token (`token_protocol`).

A gateway link that stops unavailable no longer ends pairing (2026-12-23). The shared link stops on a 3xx
or 4xx upgrade (a 404 or 429 during a Port OS deploy, a 401), on close 4409, after three 4401 closes or a
4403 after a refreshed token, on a token error other than an unanswered one, and when its reply task ends.
Pairing used to take that as final, so the Echo stayed off Port OS until a reboot, a name change or a new
sign-in. It now traces `endpoint.pair_failed{reason:unavailable,retry:true}`, shows unavailable, and pairs
the same installation again on the exchange backoff (1 s doubling to 60 s). Only Relink, an unlink or a
name change end it.

### Deferred Port OS gateway incident

The Port OS gateway close observed on the Echo remains to be classified in a coordinator device run.
The bridge records a fixed `reason` on `endpoint.gateway_closed` alongside `close_code` and `next`.
The loopback peer can stop the gateway with replacement (`4409`, `server_replaced`) or after the
refreshed retries are refused (`4401`, `server_unauthorized` or `4403`, `server_forbidden`). A cycle
(`4000`, `server_cycle`), retry (`4503`, `server_retry`), or transport loss (`transport_ended`)
reconnects. A report task ending locally also reconnects (`local_report_ended`). Other peer closes,
including those without a code, use `server_other_close`. The trace excludes peer reason text.

## M5 simulated epoch amendment (2026-11-16)

The operator approved a bounded clock hook for M5's exact independent expiry
oracle. Two wall-clock samples (auth and presentation) can straddle a second;
pausing Tokio alone cannot synchronize them. `AuthClient::open_at_epoch` replaces
only the initial UTC sample with the fixture's plain unsigned epoch value.
Normal `AuthClient::open` and elapsed-Tokio arithmetic are unchanged, as are
storage, rotation, refresh and the default mock.

Only the guarded bridge `--sim-clock --sim-epoch UNIX_SECONDS` route selects the
hook. It requires the existing explicit loopback Live/model overrides, rejects
lab environment mixing, and supplies the same epoch to MCP presentation without
a second wall sample. An epoch without the guard is refused before startup.
The fixture records the epoch independently, reuses it across child restarts,
and resumes elapsed fake time before another operation. Exact expiry and proof
checks use that fixture UTC; bridge output never supplies expected values.
No dependency is added. The integrated M5 scenario remains required separately.

## Idle probe completion trace amendment (2026-11-16)

The operator authorized `wyoming.probe_ok` as a readiness barrier for T3 tests.
The idle conversation owner emits it once when it receives a successful describe
probe result, including when health is already connected. Failed, timed-out or
cancelled probes emit no new event. `wyoming.connected` keeps its existing health
transition meaning; the reconnect supervisor remains the only dial owner.

The record carries only the existing JSONL envelope: `event`, `elapsed_ms`,
`provider_auth_mode` and fixed `run_id` `connection-1`. It contains no Info payload,
identity or payload-derived counters. `elapsed_ms` is time since trace creation,
not probe duration. Tests receive the outstanding describe, capture their trace
cursor, send Info, and wait for a fresh complete success before advancing clocks.
This replaces scheduling assumptions with observed readiness, without sleeps.

Raw readers retain and validate these records. M4 golden normalization ignores
only this exact payload-free envelope before assigning identity aliases. All
other records and fields retain strict comparison.

The coordinator revised the cadence on 2026-12-02 after steady probes made up
most of the device trace. The legacy conversation reports its existing
`wyoming.reconnecting` and `wyoming.connected` edges. Configured voice reports
the first failed idle probe with the existing `bridge.recovering` event, then
the first succeeding idle probe with the existing `wyoming.probe_ok` envelope.
An outage remains open across supervised borrowers until an idle probe succeeds.
The probe schedule and recovery policy stay in their existing owners. Tests
observe describe and Info progress through the controlled peer, using existing
wire or owner receipts to establish progress when fake time is held.

## Private trace retention amendment (2026-12-02)

The existing trace writer owns the active file and both archives. Its default cap is 16 MiB per
file. Base configuration can set `trace.max_file_mib` at restart. Startup removes over-cap
history and trims incomplete final rows. When a complete encoded row would cross the cap, the
writer rotates the files and acknowledges that row after writing it to the new active file.
The JSON Lines envelope and the active filename stay the same.

### Deferred

Standalone last-good state diagnostics use the default trace policy when they open an independent
writer outside the admitted voice generation. Passing the available base override to those
diagnostics belongs to the last-good state surface.

## Barge-in: one cut per user turn (2026-11-21)

The owner's rule: the first time the user talks over a reply, the reply is cut,
once. For the rest of that user turn, agent audio such as a backchannel ("mm-hm")
plays and is not cut. The cut arms again only after the user's turn ends.

### Which layer does what

Barge-in is partly free. The Live model already stops talking when the user talks
over it. The bridge adds only a local hold and flush of audio it has already
received. Checked against Codex `rust-v0.171.0`:

| Layer | What it does on the pinned V3 route |
| --- | --- |
| OpenAI Live session | Decides when to yield. The call session sets no turn detection, interruption or input audio: `codex-api/.../methods_frameless_bidi.rs:52-100`, built via `methods_common.rs:140-165`. V2 would set server VAD with `interrupt_response` (`methods_v2.rs:93-105`); V3 does not. |
| Codex core | Passes V3 events through and never truncates or cancels a reply. `core/src/realtime_conversation.rs:722` treats the V3 parser as a V1 session, and the truncate on speech start runs for V2 only (`:2906-2931`, `:3058-3081`). The V3 parser keeps only session, audio, transcript, `turn.done`, delegation and error events (`protocol_frameless_bidi.rs:15-35`); `turn.done` with role `user` ends the user transcript (`:58-68`). So no speech-start event reaches the bridge on V3. |
| Codex app server | Forwards transcripts, audio and the item events (`app-server/src/bespoke_event_handling.rs:527-616`). `ThreadRealtimeStartParams` (`app-server-protocol/src/protocol/v2/realtime.rs:301-376`) and the `[realtime]` config (`config/src/config_toml.rs:691-699`) have no turn-taking field, so the bridge cannot configure turn detection without a Codex change. |
| Bridge | Holds playback at the first talk-over sign. It cuts after 500 ms with no new model audio (`BARGE_QUIET`), or at once if the reply has ended. The cut empties the bridge queue and the device queue and marks call audio stale until the next assistant delta. Nothing is sent upstream. |
| WebRTC track to the speaker | About 0.4 to 0.6 s of audio is already buffered: `audio.reply_lead_ms` (200 ms), the jitter cushion (100 to 320 ms; each call starts at 300 ms) and the Echo's output delay (about 85 ms). |

There is no double handling upstream: Codex neither truncates nor cancels on V3.
The local cut only removes audio the model has already sent. The gap is that the
local cut did not know about user turns. Every talk-over sign could cut again, and
a backchannel that arrived while a cut was pending was thrown away with the reply.
The T3 pinned test `pinned_media` now records the turn-taking fields Codex sends
in its call session. A Codex release that starts to configure them fails that
test, and this section must then be reviewed.

### The rule in the bridge

A per-run floor counts user turns from 1.

- The first talk-over sign in a turn claims the floor and arms the cut. Each
  later sign in the same turn passes; agent audio plays on.
- The user turn ends when the session's turn ends: a whole user transcript (V3
  `turn.done` with role `user`), a speech stop, the end of capture, or the
  20 s silent speech-start expiry (2026-11-21, `el-w6-barge-reply-hang`).
- A speech stop followed by a new speech start therefore counts as two turns.
  This follows the model's own turn semantics rather than guessing pauses
  locally, and no local voice detector is added. The risk is that gpt-live
  closes the user's turn around its own backchannel. If so, the device trace
  shows `barge.rearmed` followed by a second `barge.cut` on a short reply.
- The floor arms again when a spent turn ends. If the turn has already ended
  when the cut fires, it arms again at once.

The existing `Question` rule is unchanged: a reply is never cut by its own
question. The PR 326 silent speech-start expiry is unchanged, and so are explicit
end supersession and the farewell play-out.

Known limit: a backchannel that arrives inside the pending hold, before the cut
fires, is still emptied with the reply.

### Switch

`voice.local_barge_cut` (default `true`) keeps the hold and the cut. With
`false`, the bridge never holds or cuts. The yield is left to the model, and the
audio already buffered (0.4 to 0.6 s) plays out. The floor still counts turns, so
the trace stays comparable.

### Trace

These events carry structure only, with no transcript text:

- `barge.cut` (`turn`, `trigger`)
- `barge.suppressed_in_turn` (`turn`, `trigger`, `count`)
- `barge.rearmed` (`turn`, `reason`: `cleared`, `expired` or `ended`)
- `barge.model_only` (`turn`, `trigger`): a talk-over that the switch left to
  the model.

### Keep and delete

Keep the turn floor and the hold-then-empty of the local buffer. Without them,
up to 0.6 s of stale reply plays after the model yields. If the device A/B with
`local_barge_cut = false` shows that the tail is acceptable, the hold, the
`BARGE_QUIET` window and the cut meter can be deleted, leaving only an empty of
the buffer at the first talk-over sign in a turn. Revert `voice_floor.rs`, the `Floor` type, the
switch and this section together.
