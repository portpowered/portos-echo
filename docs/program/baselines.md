---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 15
status: active; measured facts, each with its date and source
---

# Measured baselines

Windows measurements and installation procedures below are historical evidence only.
Since the owner decision of 2026-11-18, Linux is the only supported build, test and runtime platform.
Measurement values, dates and their original limitations are retained.

Facts measured on the real device, bench and services. Each row has its date and how it was measured. Plans and
factory payloads cite these instead of rediscovering them. Add a row whenever a measurement changes a decision.

## Live VRM character (2026-12-08)

The `docs/spikes/vrm-character.md` page on the Echo (WebView 138, Mali-G72 MP3, WebGL 2), a VRoid-style VRM 1.0 model
(36,470 triangles, MToon, 79 spring joints), each configuration about 60 s. CPU is one core's percentage for the
screen app plus its WebView renderer.

| Measure | Result |
| --- | --- |
| Frame rate | 56 fps (the panel's refresh) in every uncapped configuration, 28 fps with a 30 fps cap; 7 frames over 50 ms in about 9 minutes |
| CPU, today's face for reference | 19% + 16% |
| CPU, VRM at 56 fps | 72% + 62%, unchanged from 0.5 to 1.0 render scale |
| CPU, VRM at 28 fps | 43% + 46% |
| Graphics memory (`GL mtrack`) | 12 MB today; 143–161 MB with the default model; 105 MB at its cheapest |
| First frame after the model load starts | 1.8–5.1 s, mostly shader compilation |
| Hottest thermal zone after a run | 41.9–44.9 °C (38.3 °C before, 40.9 °C after restoring); no long run |

## A1 direct clock calls (2026-11-22)

This ratchet counts direct references to the standard clock methods, including
aliased imports and test assertions. A1 routes four wall reads through `Clock`,
including the Codex lease test. The new `SystemClock` definition calls each method once.
The legacy counts exclude those defining calls. Tokio time remains available
for pauseable scheduling.

| Standard method | Legacy production | Legacy test |
| --- | ---: | ---: |
| `SystemTime::now` | 18 | 19 |
| `Instant::now` | 25 | 55 |

## A2 warmed audio allocations (2026-11-23)

Counts cover Rust allocation and reallocation calls on the current Tokio thread. The fenced
column includes runtime, local peer and probe work in each window. Native Opus allocations
and work on other threads are outside the measurement.

| Command and revision | Host and profile | Frames per path | Core allocations | Fenced allocations |
| --- | --- | ---: | --- | --- |
| `make test-alloc`, `bc0da236` | Hosted Linux x86_64, Rust 1.100.0, nextest `ci`, 64 warm-up frames | 500 | Capture 0, uplink 0, downlink 0, pacing 0, playback 0, mute 0, barge-in 0 | Capture 2, uplink 195,587, downlink 68,127, pacing 101, playback 4,576, mute 44,501, barge-in 501 |

## Echo camera stills (2026-12-03)

`scripts/e2e/camera-t5.sh check bench` on the Echo, release built from main `848e33a7`. There were ten "What do you
see?" turns played through the Ring camera, in a dim indoor room with the shutter open. Each turn took one still from
the Echo's own camera (2560x1920 source, 1440x1080 JPEG). The bench passed 4 of 4 with the checker from `96d16446`.

| Measure | Result |
| --- | --- |
| Stills | 10 of 10 served locally, 0 frames in the trace |
| Exposure state | `flash_required` on all 10: converged for a dark scene, as the camera has no flash |
| Warm-up frames | 4 on 8 stills, 10 and 13 on the other two |
| Exposure, ISO | 41.663 ms on every still; ISO 609 to 655 |
| Settled | 606 to 1005 ms, median 622 ms |
| Encoded | 1167 to 1635 ms, median 1186 ms |
| Total still time | 1228 to 1702 ms, median 1272 ms; 10 of 10 within 3000 ms |
| JPEG size | 120623 to 132010 bytes |
| Luma mean, deviation | 150 to 159; 54 to 57 |

The open turn before the bench: the delegation called `control` directly, without looking up its own endpoint. The
still took 1482 ms, the delegation 8461 ms, and the model got the JPEG and answered without a refusal. The other-camera
turn ("What does the Ring camera see?") went to Port OS and used no local still. Wake clips must put "Computer." first,
then a pause of about 2.5 s before the question. The same words run into one phrase stopped waking the Echo.

## Development profile size (2026-11-17)

The owner requested smaller dev/test output. These initial measurements use source `707282e`, Rust 1.100.0
(`0ef1bc386`), native Windows MSVC and isolated clean targets. Baseline profiles were Cargo defaults; the
candidate sets workspace dev debuginfo to `line-tables-only` and dependency debuginfo to `false`, with test
inheriting dev and incremental unchanged. These are clean-build measurements, distinct from the supplied
41 GB stale-target observation. The Windows observations are historical; Linux measurements below establish
the required size reduction, while coverage parity remains unproved.

| Measurement | Default profiles | Candidate profiles |
| --- | --- | --- |
| `cargo build --locked --workspace --all-targets` | Exit 0; 121.735 s | Exit 0; 100.687 s |
| Allocated target after build (`du -sh`, `du -sk`) | Separate checkpoint unavailable: initial size command timed out | 3.4G; 3,501,686 KiB |
| Target after nextest compilation | 11G; 10,807,462 KiB; exit 0 | 3.4G; 3,518,830 KiB; exit 0; 26.344 s |

The baseline nextest command was `cargo nextest run --locked --workspace --all-targets --no-run
--config-file .github/nextest.toml --profile ci`; its total wall time was not captured. The original long-path
Windows checkout failed with MSBuild FTK1011; the shorter-path recovery above compiled successfully.
An external dependency-free scratch test built with the candidate profiles and run with `RUST_BACKTRACE=1`
exited 101 as intended, with an actual stack frame at `src/diagnostics.rs:2`. Allocated Windows output after
the complete build/nextest sequence fell 67.4%. Existing `echo-config` `config_load` tests passed (exit 0;
7.266 s) with the candidate profiles. These timings are single observations on a shared host.

Coordinator-run Linux measurements on source `c2a1a63`, relayed 2026-11-17 at 09:35 UTC, used isolated clean
baseline/candidate targets and the same source with only the two dev profile tables removed in the baseline.
The shared pe-ci lock was acquired at 09:18:03 UTC. Rust was 1.100.0 (`0ef1bc386`), LLVM 23.1.5,
`x86_64-unknown-linux-gnu`, nextest 0.9.152. Commands match the Windows build/nextest sequence above.

| Linux measurement | Default profiles | Candidate profiles |
| --- | --- | --- |
| All-target build | Exit 0; 54.057 s | Exit 0; 48.728 s |
| Allocated target after build | 9.2G; 9,543,200 KiB | 3.4G; 3,469,964 KiB |
| Nextest compilation | Exit 0; 0.604 s | Exit 0; 0.678 s |
| Allocated target after nextest | 9.2G; 9,573,868 KiB | 3.4G; 3,500,596 KiB |

Linux output after build/nextest fell **63.44%**. Timings are single observations on shared capacity, not
portable latency guarantees. Candidate `config_load` passed (exit 0; 2.809 s). The external compiled scratch
panic exited 101 with actual backtrace frames at `./src/diagnostics.rs:2:26` and `:2:23`.

Coverage used `make coverage COVERAGE_BASE=b54b627`, nightly-2026-11-05, LLVM 23.1.5 and cargo-llvm-cov 0.9.1.
Candidate coverage exited 0 (269.995 s), passing every floor: workspace 52,481/53,697 lines (97.73%),
echo-bridge 12,130/12,354 (98.18%), echo-lab 15,528/16,116 (96.35%); all 21 scope counts are in the PR comment.
Baseline coverage exited 2 (177.624 s): the existing idle-probe failure/recovery test failed at
`mcp_failures.rs:161:13` (95 passed, 1 failed). Thus no per-crate comparison or coverage parity is claimed.
The coordinator identified the main-branch fix in PR 152 and directed a rebase followed by a coverage-only
same-source pair; no size or diagnostic rerun is required under that binding response.

The requested coverage-only pair ran on source `732ed61`, with both variants using
`make coverage COVERAGE_BASE=407ccef054a57071a87e5b97bfcece96cc9a5dd0`, isolated targets and the
shared lock (acquired 09:50:47 UTC). The coordinator relayed results at 10:03 UTC. Candidate coverage exited 0
(376.057 s): workspace 59,812/61,261 lines (97.63%); every unchanged line, branch and changed-line floor passed.
All 23 scope counts are published in PR 157. Baseline exited 2 (306.977 s):
`bridge_refusal_live_error_before_pcm_then_same_connection_recovers` failed at
`crates/echo-bridge/tests/bridge_refusal/mod.rs:82`, reporting 1359.430 ms against a 1000 ms ceiling.
No baseline LCOV was produced. Per-crate comparison: **not obtained: baseline run hit the known
refusal-timing flake fixed by #155**. No measured parity or per-crate delta is claimed.
The coordinator explicitly accepted A-3/E-COV on the passing candidate floors plus this baseline-failure
explanation, and directed no further coverage pair. This supersedes the pending comparison disposition
above; historical observations remain scoped to their measured source. Hosted CI and independent review
own final-head quality and validation.

The coordinator's 2026-11-17 amendment leaves one-shot incremental suppression inconclusive: ci-latency is
unproved, the full local CI comparison is withdrawn, the optional coverage pair was not run, and default
incremental is retained. Hosted CI is the quality gate. Raw output and per-crate evidence belong in PR 157
comments; no scratch or evidence files are committed.

## The device

| Fact | Value | Measured |
| --- | --- | --- |
| Model | Echo Show 8 (2nd gen), `ro.product.model` `AEOAT`, device `athena` | 2026-11-15, `adb shell getprop` |
| OS | Fire OS 7.0 (Android 9), build `PS75751.7809N` | 2026-11-15, `getprop ro.build.display.id` |
| ABI | `armeabi-v7a`, 32-bit userland | 2026-11-15, `getprop ro.product.cpu.abi` |
| Memory | about 1.9 GB (`MemTotal` 1973744 kB) | 2026-11-15, `/proc/meminfo` |
| Access | rooted; `adb shell` runs as `uid=0` | 2026-11-15, `adb shell id` |
| Assistant software | `hassmic` 2026.11.13.185908 (echo-dot-assist `8646a4f`, the signed release build) installed in `/system`, running as `hassmic -P wyoming -D -E`: a Wyoming satellite on TCP 16700, the microphone streaming during replies, no wake sound. Its self test passes on 7809. Alexa's apps are off and out of `/system` (kept in `/system/hassmic-removed`), and hassmic's lockdown limits Amazon's programs to the LAN | 2026-11-15, `boot.log` (`wyoming on 16700, wake=local`, `self test: passed`), `netstat` (LISTEN `0.0.0.0:16700`), `/proc/<pid>/cmdline` |
| Wyoming from the operator's PC | `describe` over the LAN answers `info` with the satellite's name | 2026-11-15, a TCP client on the PC |
| Wake word on the Echo | "Computer": the firmware's complete set `/system/local/models/keyword/en-US/COMPUTER/` copied unmodified to hassmic's model set `computer-en-US` (`wake word: computer-en-US "Computer" (en), active`). Offline, the firmware's `/system/hassmic/pryon_test -m <set>/pryon.manifest` accepted "COMPUTER" in 30 of 30 VibeVoice clips of "Computer, what time is it?" (16 kHz mono, onset 0.58 s to 1.14 s on the first) and in 0 of 30 clips without the word. Over the air (T5, 2026-11-16 03:18): three of those clips, padded and resampled to 48 kHz and played through the Ring camera's speaker, each produced a `wake: COMPUTER` line in hassmic's `boot.log` (5 lines for 3 clips; the first line of a burst is `type=0`, repeats are `type=2`). Nothing follows the wake while no Wyoming client is connected to port 16700, so the Echo shows no listening state and gives no answer until `echo-bridge` connects | 2026-11-16, `boot.log`, `pryon_test`, Ring `play-audio` |
| A wake reaches a Wyoming client (M1, Echo side) | A minimal client on the operator's PC connected to 16700 and sent `describe` then `run-satellite`. A Ring-played "Computer, what time is it?" then produced, 13–14 s in, one `run-pipeline` (`start_stage` `asr`, `end_stage` `tts`) and a stream of `audio-chunk` (16 kHz, 16-bit, mono; about 1,530 chunks, about 32 s) until hassmic's `pipeline timeout` returned it from listening to idle. Three of three runs did this. The stream opens with 800 ms of zeros on purpose (`LEAD_IN_MS`, hassmic `main.c`, for Home Assistant's VAD), then replays from the wake word's tail. Through the Ring's speaker that speech arrives at about −26 dBFS for about 0.25 s over a −58 dBFS floor; Whisper small.en transcribed it as "Hold on." and, for the phrase played twice, "Computer louder." hassmic reports `wake_word_name: "alexa"` and `active_wake_words: ["alexa"]` whatever word is loaded (hard-coded in `proto_wyoming.c`) | 2026-11-16, hand client, `boot.log` |
| Screen client on the Echo | A minimal WebView app as hassmic's home app shows the screen server's page in 1280×774 (hassmic keeps a 16 px grip at the top and its 10 px light band at the bottom); WebView `com.amazon.webview.chromium` 138; the app's PSS 70 MB, its renderer 164 MB RSS; Used RAM 630 MB with hassmic's face, 852 MB with the page; focused 33 s after `adb reboot` | 2026-11-15, spike S3 (`docs/spikes/s3-screen-client.md`) |
| Wake word models | Pryon models for "Alexa", "Amazon", "Computer" and "Echo" in `/system/local/models/keyword/<locale>/` (21 locales); hassmic supports all four. "Computer" is the decided wake word (2026-11-16); its en-US set is complete, `pryon.manifest` included | 2026-11-15, `ls /system/local/models/keyword/en-US/` |
| Free memory with stock Alexa running | `MemAvailable` about 670 MB | 2026-11-15, `/proc/meminfo` |
| SELinux | `Enforcing` (the unlock's policy; hassmic's install extends it) | 2026-11-15, `getenforce` |
| Installing from Windows | echo-dot-assist's scripts run from Git Bash with `MSYS_NO_PATHCONV=1` (otherwise adb gets `C:/Program Files/Git/data/...`). `scripts/otatool.py` needs `os.fchmod`, which Windows Python has only from 3.13. With 3.11 or 3.12, a `sitecustomize.py` that defines it as a no-op (on Windows it only sets read-only) lets the bundle verify and unpack; the Echo-side `chmod` sets the real modes. `HASSMIC_FIRMWARE_OK=1` answers the 7809-vs-7080 question | 2026-11-15, the install run |

## Firmware probe of build 7809

Probed 2026-11-15, read only: the same reads as echo-dot-assist's `scripts/device/probe.sh`, run over `adb shell`
without pushing a file, plus `getevent -lp`, `getevent -il`, `/proc/bus/input/devices`, `tinymix`, `dumpsys input`,
`/proc/asound` and `wm size`. Raw output stays in the operator's artifact directory; it holds the device serial.

echo-dot-assist's `devices/athena` profile is pinned to 7080 (`probe.md5`), verified on 7077 and 7082, and was
installed and self-tested on 7806 (2026-11-01), whose `libpryon.so` and `libaudioflinger.so` differ from 7080's.

| File (under `/system`) | 7809 md5 | Same as 7080 |
| --- | --- | --- |
| `lib/libpryon.so` | `5f213d89d39114c6b5d58fd6489b5598` | No |
| `vendor/lib/libasp.so` | `ac5e8985aa9d67461d3b054bde179363` | Yes |
| `lib/libaspclient.so` | `aeb4f3dc3d9ace3157d5c36bf9739836` | Yes |
| `lib/libaudioflinger.so` | `9318b38640edfdba31c3663e202df0d4` | No |
| `vendor/lib/hw/audio.primary.mt8183.so` | `cc54a24e1499090ac648adccae2033dd` | Yes |
| `lib/libwakewordserver_jni.so` | `0926fadcaefc0b8723a6d7d5988cae54` | Yes |

The two that differ are the two that differed on 7806. echo-dot-assist does not record 7806's hashes, so whether
7809's are byte-identical to 7806's is unknown; hassmic's setup will ask before installing (`HASSMIC_FIRMWARE_OK`).
Kernel `4.4.146+`, SDK 28, incremental `0036811211140`.

Re-probed 2026-11-15 19:32 UTC with `echo-lab probe` (PR 38) by the coordinator under T5: the build, kernel, SDK, all six
hashes, the display and the amplifier value above reproduce exactly, and 21 keyword-model directories are listed.
The device serial appears in none of the 41 saved artifacts.

| Signal | 7809 value | Matches the athena profile |
| --- | --- | --- |
| Volume keys | `gpio-keys`: `KEY_VOLUMEDOWN`, `KEY_VOLUMEUP` | Yes |
| Mute latch | `gpio-privacy-state`: `SW_MUTE_DEVICE`; `/sys/devices/platform/gpio-privacy/state` read `0` (unmuted) | Yes |
| Mute button | `gpio-privacy-button`: `KEY_POWER` | Yes |
| Touch | two devices: `fts_ts` (`ABS_MT_POSITION_X` 0–1280, `Y` 0–800) and `amazon_touch` (0–1279, 0–799). Which one carries the glass is not yet known (plan section 8.6, layer 4) | New fact |
| Light sensor | `tcs3400_als` | Yes |
| Display | 1280 × 800, density 213 | Yes |
| Speaker amplifier | card 0 `mt-snd-card`; control 83 in tinymix's list `Master TAS5805m Playback Volume` = 100 | Yes |
| Event node numbers | `event0`–`event5` this boot; never a stable id, devices are found by name | — |

## Echo Show 5 2nd gen, cronos (2026-12-15)

| Fact | Value | Measured |
| --- | --- | --- |
| Model | Echo Show 5 (2nd gen), device `cronos`, MediaTek MT8163, Android 7.1 (SDK 25) | 2026-12-15, TWRP `adb devices -l`, `build.prop` |
| Firmware | `ro.build.display.id` `NS65751`, `ro.build.version.incremental` `0013759593604` (Fire OS build 8892); the fork pins 8149 (`0013222532484`) | 2026-12-15, `build.prop` read in TWRP |
| Front end against 8149 | `libasp.so`, `libaspclient.so`, `libaudioflinger.so`, `vendor/lib/hw/audio.primary.mt8163.so`, `libwakewordserver_jni.so` byte-identical to the fork's `devices/cronos/probe.md5`; `libpryon.so` differs (md5 `9f0517ea…`) but exports every symbol in both the athena and cronos stub lists | 2026-12-15, `md5sum` on the device and in the unpacked NS65751 image, `readelf --dyn-syms` |
| Wake word models | `ALEXA`, `AMAZON`, `COMPUTER`, `ECHO` in `/system/local/models/keyword/en-US/` | 2026-12-15, `ls` |
| Root | the fork's root boot image built from NS65751's own `boot.img` (sha256 `599d2875…acc7`): `adb shell` is `uid=0` in `u:r:su:s0`, SELinux `Enforcing`; the policy has `type hassmic`, `permissive adbd`, the init→su transition, no `permissive hassmic` | 2026-12-15, `id`, `getenforce`, `magiskpolicy --print-rules` |
| Shell tools | no `awk` and no `sha256sum`. toybox has `sed -E`, `find` with `-exec … {} +`, `-path`, `-maxdepth` and `-prune`, `stat -c`, `tail -c`, `tee`, `tr`, `wc`, `sort`, `md5sum`, `sha1sum`; its `head` takes only `-n` (usage `head [-n number] [file...]`). `dd` and `ps` are toolbox's; toolbox `dd` takes the NetBSD operands `bs`, `ibs`, `obs`, `count`, `skip`, `seek`, `if`, `of` and `conv`. `/system/bin/sh` is mksh R52 (2016/01/20) with no `printf` builtin | 2026-12-15, `/system/bin` links and toybox usage text in the unpacked NS65751 system image |
| `df -k /data/local` | a header line, then `/dev/block/mmcblk0p16 3915824 461952 3453872 12% /data`: free KiB is field 4 of the last line | 2026-12-15, on the device |
| Camera | one lens, id `0`, front, orientation 270; Camera1 HAL, so Camera2 runs at LEGACY. JPEG sizes 320x240, 640x480, 1024x768, 1280x720, 1280x768, 1280x960, 1600x1200; YUV sizes 176x144 up to 1280x960, with 640x480; fixed focus, no flash | 2026-12-19, `dumpsys media.camera` |
| Own camera through the screen app | JPEG and YUV in one session are accepted. Before branch `cronos-camera`: stills 1280x960 (about 230 KB, about 2.0 s), stream 9 frames of 640x480 (about 26 KB) in 10 s at a 1000 ms interval, as encode time added to every tick. On `cronos-camera`: 3 of 3 stills 1440x1080 from a 1600x1200 source (about 120 KB, about 2.2 s, warm-up ended by the 15-frame cap with `ae=unknown`); stream 640x480 frames 1000 ms apart at 1 fps and 500 ms apart at 2 fps, first frame after 0.7–1.3 s | 2026-12-19, bridge parked, a probe serving the camera link on 127.0.0.1:16900; sizes only, no image kept |

## The test bench

The bench is a Ring pan-tilt indoor camera next to the Echo, driven by the Port OS CLI (`port`, v0.1.27 or later)
under one held camera session.

| Fact | Value | Measured |
| --- | --- | --- |
| Held session listens and talks | `port session hold <ring> --camera --listen` reports `listening: true`, `talking: true` | 2026-11-13 |
| Ambient room level | about −70 dBFS mean over 3 s (`port message record --audio-only`) | 2026-11-13 |
| Speaker to microphone delay | 320 ms from send to first heard, for the full 0.5 s chirp (`play-audio --chirp --listen 3`) | 2026-11-13 |
| Stock Echo answers a question played through the Ring | "Alexa, what time is it?" spoken by the `you` factory's local `tts` model, normalized to −1 dBTP, answered; Whisper `large-v3-turbo` transcribed "The time is 7:49 p.m." | 2026-11-13 |
| Ring microphone during its own playback | sometimes ducked to about −80 dBFS while the Ring speaker plays; record replies after the clip ends | 2026-11-13 |
| Synthetic voices | quiet or robotic Windows voices woke the Echo but were rejected as false wakes; a natural TTS voice at full level worked | 2026-11-13 |
| Held session lifetime | a hold can be preempted when another viewer takes the camera (`reason: preempted`); open a new hold and retry | 2026-11-13 |
| Wake word | the owner set this Echo's wake word to "computer" (2026-11-15); bench clips say "Computer, what time is it?" | 2026-11-15 |
| A play without `--listen` returns early | `play-audio --file` alone returns when the clip is queued, about 0.7 s after it starts and about 2 s before it ends; wait for the returned `playEndedAt` before the next command on the hold | 2026-11-15 |
| Snapshot during playback, before the fix | port main 5ef4727: a snapshot about 1.5 s into the 2.8 s question → the Echo answered with the time 13 of 22 times (3 no answer, 6 wrong reply); controls with no snapshot 15 of 15. Late talkback packets (worst 34 ms) and a keyframe request (never sent) ruled out; the Ring-side mechanism is unknown | 2026-11-15 |
| Snapshot during playback, with the fix | port main 179c4ab (portos-monolith PR 2741): a snapshot sent mid-clip waits until the clip stops, returns 2.3–3.4 s after it was sent, frame 0.38–0.49 s after `playEndedAt`; the Echo answered with the time 8 of 8, controls 2 of 2 (Fisher one-sided against before, p ≈ 0.035). Whisper `large-v3-turbo` on 8 s after the clip | 2026-11-15 |
| Ring talkback loss | Bare go-ring harness: 4/5 and 8/9 confirmed wakes; Port CLI: 4/6, 11/20 and 4/4 in separate windows. Coordinator matching playback to `boot.log`, 07:54–08:02 UTC: 12/16 full `wake: COMPUTER type=2` detections across CLI relay/direct and harness none/premic. Misses had no detection at all. Ring's media server acknowledged every packet over RTCP even for lost plays: successful play-audio delivery does not prove speaker playback. Hit onset was 1.3–1.8 s after clip start, with late hits at +3.6–3.8 s. These independent windows are not a pooled reliability estimate; physical replay recovery and wakes beyond six seconds remain unmeasured | 2026-11-19, coordinator playback/`boot.log` matching, supplied Ring replay mission |

Device-cycle acceptance allows at most one replay for a suspected lost say clip, with the first-try wake rate
and actual replay count reported separately. A positive wake never authorizes a loss replay; the existing
reply and recovery oracles still apply. M1 retains its 10 bridge and 10 hassmic-host restart recovery counts.
This policy and its synthetic tests do not establish physical replay reliability or a new T5 milestone.

Not measured yet: the Echo's listening bar in a Ring frame (the bar runs along the bottom edge of the screen,
which the current camera angle cuts off; see the B0 row under Milestones), and the Ring's lockout threshold for
repeated sessions.

## Services

| Fact | Value | Source |
| --- | --- | --- |
| Port OS MCP transport | stateless streamable HTTP: POST only, no `Mcp-Session-Id`, `GET /mcp` answers 405, no elicitation | Port OS plan review, 2026-11-13 |
| Port OS MCP auth | `/mcp` admits any access token with `token_use=access`, the issuer, the MCP audience, a subject and an active `grant_id`, whatever grant minted it. Authorization code + PKCE (DCR or CIMD) works on the pilot today; device-code tokens work once portos-monolith PR 2731 (merged 2026-11-15) is deployed | Port OS plan review, 2026-11-13; portos-backend coordinator, 2026-11-15 |
| Port OS device-code grant | `POST /auth/device-authorization` needs `resource` = the protected resource's `/mcp` URL (anything else: 400 `invalid_target`; none: a first-party token `/mcp` refuses with 401). Access token 24 h, refresh token 30 days bound by `cnf.jkt`; refresh tokens rotate and a replay revokes the grant. The built-in public CLI client already allows `device_code` and `refresh_token`; DCR and CIMD clients cannot use the device flow. Code lifetime 1800 s, poll interval 5 s | portos-backend coordinator, 2026-11-15 (PR 2731); `docs/user-guides/oauth/oauth-device-auth.md` |
| Port OS pilot device grant, live | 2026-11-15, from a fresh client: `POST /auth/device-authorization` (built-in CLI client, `endpoint:read`, `resource` = `https://api.portoperatingsystem.com/mcp`, ES256 DPoP proof), approved in a browser, then the `device_code` grant returns `token_type` Bearer, `endpoint:read` and a refresh token. `/mcp` `initialize` 200 and `tools/list` 200 with 10 tools (`control`, `endpoint_*`, `group_*`, `subscription_*`) on plain Bearer with no proof; `refresh_token` with the same key 200. Discovery on the auth and api origins advertises `device_authorization_endpoint` `https://auth.portoperatingsystem.com/auth/device-authorization`. PB-4 is deployed (portos-monolith PR 2735): a proof whose `htu` names `https://auth.portoperatingsystem.com/auth/token`, sent to `/auth/device-authorization`, now answers 400 (200 before PB-4), and the whole flow above still passes with a proof signed for each exact endpoint URL. Query strings in `htu` are ignored and the `Host` header is never trusted | portos-backend coordinator; first run on the pilot image from main `8b7b405`, PB-4 rerun on main `35aa60d` |
| Port OS pilot access token lifetime | 300 s, so a 30-minute run refreshes about six times | Port OS pilot runbook |
| Muse gadget SDK: sending | `musegadget send-user-msg [--session-id <uuid>] [--wait <s>] "<text>"`. A new `--session-id` starts a side chat and reusing it keeps later messages there; with it, the answer comes only from that side chat. `--wait` is 1 to 600 s and prints the answer. Exit 3: no answer in time, or Muse was still answering (what arrived is printed). Exit 78: the trust store is unreadable. Other exit codes and the stdout format are not documented. One waiting request per chat at a time. No credentials of its own: it talks to the local service over `/run/musegadget/musegadget.sock` | upstream `facebookincubator/muse-gadget-sdk` `linux/README.md` and `linux/AGENTS.md` (Apache-2.0), read 2026-11-15 |
| Muse gadget SDK: commands | One JSON file per command in `/etc/musegadget/commands.d/<name>.json` (`MUSEGADGET_COMMANDS_DIR` overrides). Names are lowercase words joined by dots; `system.`, `file.`, `device.` and `link.` are reserved. Fields: `description`, `exec` (argv, no shell), `required` and `optional` (each parameter `{type, description}`), `timeout_ms` (default 30000). The handler gets the parameters as one JSON object on stdin; a JSON object on stdout goes back to Muse; failure is a non-zero exit with the last stderr line as the reason; stdout and stderr are kept up to 96 KiB each. At most four commands run at once. New specs load only on `systemctl restart musegadget` | the same, read 2026-11-15 |
| Live prompt on the ChatGPT call route | The pinned app server (`rust-v0.160.0`) puts `thread/realtime/start` `prompt` into `session.instructions` of the one `POST /backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas` body and sends no `session.update` on a v3 WebRTC sideband (`codex-api/src/endpoint/realtime_call.rs`, `realtime_websocket/methods.rs`). On the Echo the app-server log shows our prompt in the start request, yet the Live voice ignored two marker instructions placed in `prompts/voice.md` on fresh calls (a code word to repeat; a word to begin every reply with): 0 of 2 followed. Arithmetic was answered directly and the time question was handed off, consistent with a default prompt rather than ours. So `session.instructions` does not reach the Live model on this route; whether `session.initial_items` does is not measured yet | 2026-11-20, Echo at main `1e2e682a`, Ring speaker clips, `logs_2.sqlite` counts and booleans only |

## The hassmic wire

| Fact | Value | Source |
| --- | --- | --- |
| Microphone stream from hassmic at pin `8646a4f` | The host sends `run-pipeline`, then `audio-chunk` events with positive payloads. It never sends a microphone `audio-start`: `start()` in `src/hassmic/proto_wyoming.c` emits `run-pipeline` and `audio()` emits `audio-chunk`. The reply direction is different, because there the client sends `audio-start` (`tests/fixtures/wyoming/duplex-reply.jsonl`). `echo-contracts` and S2 must accept a microphone stream with no `audio-start` | 2026-11-15, el-w0-hassmic-host captures `tests/fixtures/wyoming/wake-word.jsonl` and `duplex-reply.jsonl`, PR 39 |

## Reply cancellation (S2)

Measured by spike S2 (PR 44, `docs/spikes/s2-barge-in.md`) against `hassmic-host` at pin `8646a4f` with `-D`. The
reply was 3 s of 24 kHz s16 mono, sent whole up front and cut at 1 s, with ten trials per strategy. **No Wyoming action
discards audio hassmic has already received.** An early `audio-stop` drains the queue: the sink closes after a median
of 2004.3 ms (max 2005.4 ms), which matches the 2004.1 ms of doing nothing. `pause-satellite` and closing the
connection never closed the sink within 4 s. A wake (SIGUSR1) while speaking emits no new `run-pipeline`: under
`-D` the existing microphone stream continues. So the time to cut a reply is bounded by the reply audio the bridge
has already sent and not yet played.

## Reply audio on the Echo (2026-11-18)

Measured on the Echo with an instrumented armv7 `echo-bridge` at 34cbe231 and hassmic aaf1ca0 in `-D` mode,
`chatgpt` realtime call over Wi-Fi. Every reply now records these values in a `reply.quality` trace record
(`arrival_gap_max_ms`, `late_arrivals`, `underruns`, `underrun_max_ms`, `depth_min_ms`, `depth_max_ms`,
`discarded.{after_reply,idle,cut,audible}`, `rtp_lost`; since the adaptive playout also
`target_ms.{min,max,final}`, `reprimes`, `concealment_ms`, `fade_ins`, `drained_frames`; since 2026-11-19 also
`cuts.{count,trigger}` and `cuts.holds`). Depth and underruns
are the bridge's model of the device queue (20 ms of playout per frame written); hassmic logs no underrun of
its own.

| Fact | Value |
| --- | --- |
| Call frame arrival at the bridge, 2,065 frames over 41.1 s | mean gap 19.9 ms, longest 62 ms; 7 gaps over 40 ms, 108 in 26–40 ms, 165 at or under 15 ms |
| Same arrivals forwarded frame by frame (no prime), 8 replies of 5 s | 41 modelled underruns in 40 s, longest dry spell 40 ms, median depth 21 ms |
| Same arrivals with a 40, 60, 80 or 100 ms prime | 0 underruns; median depth 43, 69, 91 and 119 ms |
| Live run with the 100 ms prime, 4 replies (1,430, 250, 267 and 279 frames) | `late_arrivals` 5, 4, 1, 2; `underruns` 2, 3, 1, 1; `rtp_lost` 0; `dropped_frames` 0 |
| Where the remaining underruns fall | one per `call.receive_reset` (5 resets, 7 underruns); `arrival_gap_max_ms` 162–443 spans the reset window |
| Audible frames discarded while a reply was being cut | 0, 20, 9, 8 per reply (`discarded.cut` equal); cause not yet determined |
| Cause of those discards (2026-11-19, traces pulled from the Echo) | each user transcript fragment during a reply cut it at once, while the model talked on; playback resumed at the next assistant fragment, 117–353 ms later |
| `arrival_gap_max_ms` in a reply with cuts, same traces | the retired stretch, not the network: 13,072 ms beside 660 `discarded.cut` frames (13.2 s), 1,178 ms beside 67, 480 ms beside 21 |
| `arrival_gap_max_ms` in a reply without a cut, same traces | 64–311 ms, in replies up to 49 s long; `rtp_lost` 0 after each call's first reply |
| RTP sequence gaps | 0 in every measured reply |

The pacing unit test `bridge_pacing_measured_jitter_never_runs_the_primed_echo_dry` replays the measured
gap pattern and fails if a primed stream underruns. This is one device, one network and one evening; it
establishes no Wi-Fi-wide bound. Room recordings through the Ring were too noisy to count clicks (ambient
alone scored 16 "dropouts"), so no acoustic before/after count exists.

## Barge-in on the Echo (2026-11-19)

Measured on the Echo from hassmic's boot log and the bridge trace of one owner run: `echo-bridge` at
e707712d, hassmic aaf1ca0 in `-D` mode, a `chatgpt` realtime call. The owner talked over the replies.

| Fact | Value |
| --- | --- |
| Flushes in the run | 9 in 47 s |
| Reply audio each flush found left to discard | 0 to 5,760 bytes (at most 120 ms); `written` equals `before` in all 9 |
| Flush receipt to closed player in hassmic | 1 to 13 ms |
| Audio written to one reply before its flush | 1,279,680 bytes over 27.1 s: real time at 48,000 bytes/s, not a backlog |
| Replacement playback opened after each flush | 1 to 14 ms later (`speaking -> listening -> speaking`) |
| Model's next assistant fragment after a cut (`call.receive_reset`) | 0.1 to 0.6 s later, after 8 of the 9 cuts |
| After the last cut, with no further model audio | hassmic's duplex failsafe ended the open playback 30.04 s later and went idle |
| Bridge after that failsafe | held the run 35 s more, to the response deadline plus the played timeout, then `live.closed` `failed`, `bridge.recovering` `deadline` |
| A wake 13.5 s after the failsafe | not answered: the bridge still owned the dead run |
| `reply.played` and `reply.quality` rows for the run | none: a reply's rows were written only when it ended uncut |

The cuts came late and the flush had nothing to stop; the flush itself is prompt. One run, one room.

Second owner run, `echo-bridge` at 00287e17 (holds on a sign of user speech), from the bridge trace: 12
replies.

| Fact | Value |
| --- | --- |
| Replies cut | 6 of 12, every one with `cuts.trigger` `user_transcript` |
| Holds with no cut (the model talked on) | 2 replies; 74 and 93 silent frames dropped to give the delay back, 0 audible frames lost |
| Replies in which the Echo ran dry | 5 of 12; `underrun_max_ms` 241, 292, 185, 249, 324 |
| Jitter target when those stalls came | `target_ms.min` 100, 220, 180, 180, 100 against arrival gaps of 299, 268, 146, 181, 233 ms |
| `depth_max_ms` | 180 in every reply: the 200 ms lead less one 20 ms frame, by construction |

Speech onset to a silent device is not measurable from this trace: nothing in it marks the onset. On a
scripted T3 timeline (`bridge_barge_mic.rs`: transcript 700 ms after the speech, loopback device, echo at a
tenth of the reply) it was 785 ms with the transcript as the only sign and 133 ms with the microphone's.
The 700 ms and the echo level are assumptions of that timeline, not measurements of the Echo.

Third owner run, `echo-bridge` at c2844e60 (the microphone holds; cushion kept 120 s): one call, 3 replies.

| Fact | Value |
| --- | --- |
| Reply 1 (first of the call) | `underruns` 1, `underrun_max_ms` 185, `reprimes` 2, `arrival_gap_max_ms` 262, `late_arrivals` 6, `rtp_lost` 4, `target_ms.min` 100 |
| Reply 2 | 93 frames received, 0 played; `cuts` 1 by `user_transcript`, `hold_ms` 1748. hassmic: playback opened, `written=0`, flushed 1.9 s later |
| Reply 3 | 462 frames received, 455 played; cut by `mic_speech` with `hold_ms` 12 |
| Replies 2 and 3, arrival | `arrival_gap_max_ms` 29 and 37, `late_arrivals` 0, `underruns` 0, target held at 300 ms |
| Microphone | `coupling` 4855 per mille; `echo_max` equals `level_max` in all three (15576, 6354, 5788); `onsets` 1, 0, 1; `lead_ms` null |
| Echo load during the run | load average 14; audio HAL 72% and hassmic 62% of one core, of eight |

Fourth owner run, same build, the owner mostly silent: one call, 5 replies, all cut.

| Fact | Value |
| --- | --- |
| Cuts | 5 of 5 by `user_transcript`; over this run and the third, 7 of 8 |
| Microphone speech onsets under those replies | 0 in all 5 |
| Frames played of received | 104 of 175, 107 of 214, 185 of 282, 0 of 30, 12 of 99 |
| `hold_ms` | 1305, 2045, 2002, 611, 1637 |
| Loudest microphone frame under each reply (RMS) | 7214, 12950, 7600, 5595, 15104 |

The session transcribed the Echo's own speaker as the user and interrupted its replies. The transcripts
were not in the trace; `reply.quality` `cuts.text` now carries them.

T3 on the scripted timeline with the session as the only judge (`bridge_barge_mic.rs`): from the session's
transcript to a silent device 187 ms (`cuts.silent_ms` 179, the 200 ms lead less one frame); from the
transcript to the cut 796 ms (`cuts.cut_ms`), which is the model talking on for 300 ms and the 500 ms
quiet stretch. A voice at the microphone alone holds nothing.

Fifth owner run, `echo-bridge` at a7d0f49c with hassmic capturing through the Echo's call pipeline
(2026-11-20): the owner heard every reply speak a little, pause and then finish. Two calls, 7 replies.

| Fact | Value |
| --- | --- |
| `cuts.hold_ms` of each reply's first hold | 2016, 2018, 2041, 2038, 2036, 2036, 2007: the 2 s barge-in window, run out with the model talking on |
| `reprimes` | 1 in all 7: the Echo ran dry during the hold |
| `timing` `first_audio_after_endpoint_ms` | none for 2 replies, among them a call's first (no user transcript had come before the reply's audio); 317, 311 and 372 ms for 3 (its first fragment came as the reply's first frames did) |
| Replies then cut | 4 of 7, `cuts.cut_ms` 26 to 37: the next question's transcript found the delayed reply still playing after the model had ended its turn. No audible frame was discarded |
| `mic.echo_max` (RMS) | 5 to 257, against 5543 to 17309 before the call pipeline |

The session's transcript of a question trails the start of its answer, so the question held its own
answer. The session was not transcribing the Echo's speaker in this run.

## Barge-in with quiet speech on the Echo (2026-12-09)

Measured on the Echo with dist 0.2.3-dev.36 (branch `claude/barge-fix`), a v2 call (`protocol = "realtime"`,
streaming vision on), call-mode capture (source 7, ASP volume index 80), reply volume 15 of 30 (hassmic 60).
Spoken turns were clips played through the Ring camera's speaker at the owner's usual talking spot: a hot wake
("what time is it"), a story request, and an interrupt 14 s later, over the story. The interrupt clips are TTS
scaled linearly to a speech RMS of -26 to -45 dBFS at the source, with no compression. A trial passes when
`barge.cut` fires on `speech_started` during the story. Runs where the wake was missed are left out.

| Interrupt | Story request | Server turn settings | Passed |
| --- | --- | --- | --- |
| Hot clip (-13 dBFS, compressed) | hot | `server_vad` 0.5, `near_field` | 3 of 3 |
| -26 and -33 dBFS | hot | `server_vad` 0.5, `near_field` | 8 of 8 |
| -26 and -33 dBFS | -26 and -33 dBFS | `server_vad` 0.5, `near_field` | 8 of 8 |
| -39 dBFS | -33 dBFS | `server_vad` 0.5, `near_field` | 3 of 5 |
| -45 dBFS | -33 dBFS | `server_vad` 0.5, `near_field` | 2 of 7 |
| -39 / -45 dBFS | -33 dBFS | `far_field` | 3 of 3 / 0 of 3 |
| -39 / -45 dBFS | -33 dBFS | `server_vad` 0.3 | 2 of 2 / 0 of 3 |
| -39 / -45 dBFS | -33 dBFS | `semantic_vad`, eagerness `high` | 1 of 3 / 0 of 3 |
| -39 / -45 dBFS | -33 dBFS | no noise reduction | 1 of 3 / 0 of 1, and one cut before the interrupt |
| -39 / -45 dBFS | -33 dBFS | `server_vad` 0.5, `near_field`, reply volume 10 of 30 | 2 of 2 / 3 of 3 |

A -45 dBFS clip played alone, after the reply, was heard in 1 of 2 tries.

The HAL's capture of hassmic's input (`vendor.streamin.pcm.dump`, 16 kHz, 20 ms frames) shows where the
quiet interrupt goes. Over the reply the window that holds the -45 dBFS clip matches reply windows without
one. Alone, the same clip lifts frames out of the floor:

| Window | Frames under -60 dBFS | -60 to -40 dBFS | Over -40 dBFS |
| --- | --- | --- | --- |
| Reply, no interrupt | 89% | 6% | 6% |
| Reply and the -45 dBFS interrupt | 88% | 5% | 6% |
| The -45 dBFS clip alone | 83% | 17% | 0% |
| Room, nothing playing | 98% | 1% | 0% |

The call-mode echo canceller removes near-end speech that is not well above the reply's echo, before hassmic
and the bridge see it. Earlier the same day, with the Ring closer, a louder interrupt reached the same dump
only 3 to 5 dB under its level alone. No server turn setting brings back speech that is not in the uplink. A
reply about 6 dB quieter (10 of 30 against 15, by the stock speaker curve, not measured) let the -45 dBFS clip
through.

## Lip sync on the Echo (2026-11-20)

Measured on the Echo with the Companion pack and its mouth set. Picture: `adb shell screenrecord --bugreport`, whose
overlay stamps each frame with the device's wall clock; the still on screen is read from the mouth region of each frame.
Samples: the `mouth` events of `/events`, with their `sent_ms` and `at_ms`. Sound: the Ring camera's recording, and the
Echo's AudioFlinger log (`AT::add`, `AT::remove`, and the kernel's frame and time pair in each standby record). All
recordings were deleted after analysis.

| Fact | Value |
| --- | --- |
| Page draws a still after its sample is due | 30 to 35 ms in seven recordings; the still agrees with the sample's shape 83 to 93% of the time |
| Sound after a frame's place in the modelled queue | about 85 ms: the frame cannot be mixed before it is written, hassmic's track starts within 30 ms of the first data, and the mixer's output is 66 to 73 ms behind it by the kernel's timestamps |
| The 200 ms used before | hassmic reports `played` a fixed 120 ms (`TAIL_MS`) after the player took the last slot |
| Output opened from standby | first frame 102 to 203 ms after `AT::add`; a reply never starts cold, because hassmic opens the player on `audio-start`, 240 to 350 ms before the first reply frame |
| Drift over one reply | none: 2 s pieces of a 35 s reply stay within 10 ms of each other |
| Picture against sound, default 200 ms | picture about 145 ms late; the Ring's own recording shows 320 ms |
| Picture against sound, default 40 ms, state at 80 ms | picture 15 to 25 ms early over two 10 s replies (2 s pieces -35 to -15 ms and -70 to +10 ms); the Ring's own recording shows 165 to 185 ms |
| Second and third turns of a call | within 30 ms of the first turn |
| Mouth shut after a reply's last sound | +5, +35 and +70 ms in three replies |
| Barge-in | the mouth is shut within 30 ms of hassmic's flush and no mouth still shows after it |
| Speaking clip showing after a reply, before the fix | about 0.4 s of its own mouth animation, starting 0.5 s after every reply and barge-in; after the fix at most one frame as the next clip eases in |
| Ring camera | its sound leads its picture by about 180 to 200 ms; its microphone is ducked while its speaker plays; the wake earcon, written to a cold output, is heard up to 85 ms later than the kernel's timestamps say |

## CJK fonts on the Echo (2026-12-03)

Probed read-only by the coordinator with the commands in the captions design (section 7.2) for captions phase 6.
The Echo already has CJK fonts, so captions build no font into the binary; the page sets `lang` on each line and the
system fallback picks the glyph forms.

| Fact | Value |
| --- | --- |
| `/system/fonts/NotoSansCJK-Regular.ttc` | present, owner root, mode 644, 19,474,972 bytes |
| Other CJK fonts in `/system/fonts` | `NotoSerifCJK-Regular.ttc`, `NotoSansJP-Regular.otf`, `NotoSansHans-Regular.otf`; no `DroidSansFallback` |
| Files in `/system/fonts` | 347 |
| `/system/etc/fonts.xml` fallback | lang `zh-Hans` to `NotoSansCJK-Regular.ttc` index 2, `zh-Hant zh-Bopo` index 3, `ja` index 0, `ko` index 1; `NotoSerifCJK-Regular.ttc` is the serif fallback |

## CJK fonts on the test hosts (2026-12-03)

Checked for captions phase 7, so the CJK render rubric and the readings e2e draw real glyphs off the Echo too. No
font package is added: Playwright's own dependency list already brings CJK fonts.

| Fact | Value |
| --- | --- |
| Hosted CI (`ubuntu-latest`, Ubuntu 24.04) | Every job that runs the page provisions Chromium with `sh scripts/screen-chromium.sh` (`.github/workflows/ci.yml`, `xtask/src/ci_parity/shards.rs`), which installs every package `playwright install-deps --dry-run chromium` reports missing, from cached `.deb` files first and then APT. Playwright 1.62.1's `ubuntu24.04-x64` (and `ubuntu22.04-x64`) dependency list installs `fonts-ipafont-gothic` and `fonts-wqy-zenhei`, with `fonts-noto-color-emoji`, `fonts-unifont`, `fonts-liberation`, `fonts-freefont-ttf` and others |
| pe-ci (Ubuntu 24.04.5) | `fonts-ipafont-gothic`, `fonts-wqy-zenhei` and `fonts-unifont` installed. `fc-list :lang=ja`: IPAGothic, IPAPGothic, WenQuanYi Zen Hei Mono, Unifont-JP; `:lang=ko` and `:lang=zh`: WenQuanYi Zen Hei, Unifont |
| Without them | The strip's glyph check reports the line's characters missing and shows the Latin notice; the CJK render test and the readings e2e then fail by name ("no tofu", "has no font for it") rather than pass on blank boxes |

## Caption readings in the binary (2026-12-03)

Measured for captions phases 5 and 6 (`echo-ruby`, PRs #415 and #419). Accepted by the coordinator for now; shrinking
it is an open item in the captions design (section 7.4).

| Fact | Value |
| --- | --- |
| Stripped armv7 `echo-bridge`, main before readings (`86e19f8b`) | 17,410,980 bytes |
| With the reading tables linked (#419) | 19,399,460 bytes (+1,988,480) |
| Per language (crate size examples, armv7 stripped) | Japanese +1,418,936; Chinese +479,608; Korean +76,360 |
| Resident after the first sentence (x86_64 host) | Japanese +832 kB, Chinese +396 kB, Korean +0; clean file-backed pages, heap +12 kB |

## Captions T5 on the Echo (2026-12-03)

Measured on update 2 (main 27b50222). Prompts were played through the Ring camera (design
`2026-12-02-agent-captions.md`, section 7.2) and the trace was checked with
`scripts/e2e/captions_t5_check.py`.

| Phase | Checker | Lines | lead_ms p50/max | Notes |
| --- | --- | --- | --- | --- |
| C1 | PASS 10/10 | P1 2, P2 3 | P1 234/245, P2 111/118 | P2 was cut by "Stop."; `cleared` = `cut`; the reply to "Stop." was counted apart (`after_cut=1`) |
| C2 | PASS 10/10 | P1 2, P2 2, P3–P5 1 | P1–P5 at most 207/215 | `lang`: P3 `ja`, P4 `zh-hans`, P5 `ko`, each annotated; `dropped` 0 everywhere |

- **Resident memory.** VmRSS of the two bridge processes, before P1 and after P5: 45,056 to 45,148 kB, and 39,796 to
  41,880 kB. That is about 2.1 MB after the first CJK answers.
- **Ring snapshots.** Viewed, then deleted. The strip was at the bottom of the screen, below the face and clear of the
  clock, with at most two lines. The CJK lines showed their readings above the text.
- **Wake clip lesson.** The wake take must be a single utterance. A take that held a stray second utterance after
  "Computer." got its own reply, which added a row to every prompt.

## A2 update and the Codex asset (2026-12-03)

An A2 update refuses a release whose shared assets differ from the installed ones (`check_assets` in
`install/transaction/lifecycle/rotation.rs`): both slots run against the same `bin/codex-app-server` and
`bin/cacert.pem`. The Codex ARMv7 build is not byte-reproducible ([ADR 0028](../adr/0028-codex-armv7.md)). So no
fresh dist could update an A2 Echo.

| Fact | Value |
| --- | --- |
| Update from `d9de92f1` to `da44354a` on the Echo | Refused before parking ("release changes shared A2 assets"); the Echo was unchanged |
| `codex-app-server`, both rust-v0.173.0 at `fcff6f63` | Installed `6a5caf76…`, rebuilt `f77c5a66…`; `cacert.pem` equal (`427c0642…`) |

`make dist` with `ECHO_CODEX_ARMV7_FROM=<dir>` skips the Codex build and carries the earlier release's
`codex-app-server`, `cacert.pem` and Codex attribution. Before any build work, `scripts/package-dist.py` checks:

- The preferred source is the earlier release's dist directory. Its `SHA256SUMS` and the full kit verifier check the
  archive, and the files come from that archive.
- When that dist is gone, the recovery source is its extracted bundle. Its `MANIFEST` must pass the kit checks and
  list exactly the files present, each with a matching digest.
- Either way, the Codex `source_commit` must equal the pinned release.
- A bare directory of executables is refused.

The new `MANIFEST` records the carry as `components.codex.carried_from`: the source version, its commit, the form,
the dist archive digest, and the two asset digests.

The input expired with B1 story 003 (2026-12-03), which removed `ECHO_CODEX_ARMV7_FROM` and the carry. The
bridge-only release ships no `codex-app-server`: it left `release.assets()`, so the asset check compares only
`bin/cacert.pem`, which stays byte-identical because every release takes the same pinned curl.se bundle
(`427c0642…`). An update from a release that installed `bin/codex-app-server` leaves that file in place for the
previous slot's rollback; the T3 test `t3_b1_lifecycle_update_from_codex_release_keeps_its_asset_and_rolls_back`
covers update and rollback.

## A2 update peak on /data (2026-12-03)

Computed, not measured on the device. S is the staged `echo-bridge`, C the release in `bin/current`, P the one in
`bin/previous`. The stage is on `/data/local` before the transaction starts. Digest files and the receipt are a few
bytes each.

| Rotation | Extra bytes on `/data` at the peak |
| --- | --- |
| Before: copies (installed `bin/boot` ran the update) | S (stage) + C + P (backups) + S (copy into `next`) + C (copy of the retained slot) = 2S + 2C + P |
| After: rename and rename-exchange (the staged candidate runs the update) | S (stage, moved into the slots by rename) |

| Update | Before | After |
| --- | ---: | ---: |
| Update 4 (C = P ≈ 29 MB) to a main build (S ≈ 216 MB) | ≈ 520 MB | ≈ 216 MB |
| The next update (C ≈ 216 MB, P ≈ 29 MB) | ≈ 890 MB | ≈ 216 MB |
| Steady state (S = C = P ≈ 216 MB) | ≈ 1,080 MB | ≈ 216 MB |

`echo-setup update` now refuses with `insufficient_device_space` unless `/data` has S plus the bundle's CA, `MANIFEST`
and example config, plus the 64 MiB margin free: about 283 MB for a main build. The release that leaves both slots
is freed after the receipt commits: the first update frees update 3 (≈ 29 MB). `bin/codex-app-server` (159,199,640
bytes) stays while update 4 is the previous slot. Since #477 a committed update or rollback removes it once
`bin/current`, `bin/previous` and `bin/boot` all carry a bridge-only marker
([ADR 0041](../adr/0041-a2-rooted-install.md)), so the update after update 5 frees it and records the bytes in
`bin/.install/retired-assets`.

## CI job-minutes per pull request (2026-12-04)

The CI compute lane (owner, 2026-12-04: less total compute first, wall clock second). Each row is the CI run that
went green on the pull request's last head: the sum of every job's start-to-end time in minutes, skipped jobs
excluded, from `gh run view --json jobs`. Pull request runs, not main pushes: since #495 a pull request never saves
the large caches and its warm host job does nothing. Runs of the same commit differ by about 1 to 3 minutes, and
main gained tests between rows, so a row's delta is only roughly its own effect.

| Pull request | Change | CI run | Job-minutes |
| --- | --- | --- | ---: |
| #469 | Before the audit | 47266961502 | 100.25 |
| #473 | Before the audit | 47292533144 | 93.80 |
| #472 | One build per test job, docs-only skips, superseded-run cancel | 47297738152 | 79.08 |
| #481 | C1: restore main's ARMv7 cache on pull requests; skip ARMv7 when no input changed | 47332291280 | 77.35 |
| #484 | B1 + B5: one job per sim gate; 3 sim restart cycles | 47345077539 | 73.20 |
| #487 | A1 + A2 + A9: screen packs built once; A2UI e2e inside `test-unit-screen` | 47358762448 | 71.55 |
| #495 | Only main saves caches over 100 MB | 47363357485 | 61.87 |
| #496 | A3: no standalone Codex install; catalog replay on the embedded server | 47378699651 | 64.92 |
| #501 | A8: ARMv7 builds only `echo-bridge`, as the release dist does | 47385598027 | 61.22 |
| #517 | Base of the halving lane: test jobs 36.85, wall 9.67 | 47425274277 | 59.72 |
| #519 | Companion holds reference built with the shared packs | 47433190649 | see below |
| #521 | Dev builds optimize `jsonschema` and its regex crates | 47441780948 | 77.82, cold |
| #528 | Companion draw cost counted from the clips and under a fake clock | 47446931662 | 57.95 |
| #532 | `test-sim-suites` runs its bridge and component parts side by side | 47453664946 | 54.73 |
| #535 | Three flaky tests fixed at their cause | 47458743922 | 60.97 |
| #536 | The bridge's 20 s idle CPU window retired | 47460616277 | 59.93 |
| #537 | The m5 fake tool posts its call without the serving peer's imports | 47462624192 | 57.48 |
| #539 | A pending entry clip checked on the pack page under a fake clock | 47463847250 | 46.22, no ARMv7 |
| #540 | A type-level probe shows a secret cannot be formatted | 47464965054 | 59.05, cold |
| #542 | Where the halving lane stopped (docs only; the test jobs skip) | 47466477536 | 7.42, docs only |

The base of #496 had 20 more tests than that of #495 (#490, #493, #498). Main at that base, run 47377407009,
took 67.10, so A3 itself saved about 2.2. Main at the base of #501 (03ba8d77, run 47382074514) took 64.88;
A8 cut the ARMv7 job from 10.03 to 8.43.

The change in #519 altered the screen-pack cache key, so its own run built the packs cold (`test-unit-screen`
11.45). The rerun of that job on the saved cache took 6.62 against 7.73 at #517, with `CompanionHolds` at 11.7 s
instead of 91.2 s.

The change in #521 moved `.cargo/config.toml`, which keys the build cache, so its run compiled cold (test jobs
51.40, wall 15.90). Its tests, without the compile: the `test-unit-rust` nextest step took 257.9 s against 323.5 s
at #517, and echo-lab's 103 `run_cli` tests summed 341 s instead of 469 s.

The run of #528 was warm: test jobs 36.13. `test-unit-screen` took 7.22 against 7.73 at #517, with the three
real-time Companion cost tests (42.8 s) replaced by frame counts from the clips and a 0.9 s fake-clock page test.
Its wall clock, 22.78, was mostly runners queued behind other pull requests.

The run of #532 was warm: test jobs 33.12. The `test-sim-suites` step took 360 s against 439 s at #528 and 368 s
at #517; its job took 7.17 against 9.08. Running all three parts at once had cut the step to 228 s, but the M3
scenario then missed its real-time budgets (run 47450485387), so the scenarios run alone first.

The run of #535 changed no test's length; its test jobs summed 36.43 against 33.12 at #532 on the same work, which
shows the run-to-run spread of these jobs (`test-unit-rust` 7.82 against 6.40).

The run of #536 removed a 20 s test from the bridge part of `test-sim-suites`, which runs beside the component part
since #532, so the step took 349 s against 360 s. Test jobs summed 35.52.

The run of #537 cut the 44 echo-lab m5 tests from 199.4 s summed to 140.0 s, and `test-unit-rust` from 7.37 to
6.83. Test jobs summed 35.83; the wall clock was 8.38.

The run of #539 replaced a 14.0 s integration test with a 0.4 s pack-page test. Test jobs summed 32.35 and the
wall clock was 8.35; the total, 46.22, skipped the ARMv7 build (7.87 at #537) because none of its inputs changed.

The run of #540 changed `Cargo.lock`, so it compiled cold (test jobs 34.37, wall 11.08). The Secret check took
0.017 s against 10.5 s.

Where the halving lane stopped: summed test jobs went from 36.85 at #517 to between 32.35 and 35.83 on the warm
runs of #537 and #539. The same work varies by about 3 minutes from run to run (#532 and #535), so the lane
saved roughly 2 to 4 job-minutes, against a target of 18. The PR wall clock went from 9.67 to 8.35 and 8.38,
against a target of 5. Each job's own setup takes 0.7 to 1.5 minutes, and the remaining time is spent in real
processes: the T3 sim scenarios and host tests, the echo-lab `run_cli` sessions, and the screen's browser tests.

The sim jobs on 2026-12-11, branch `claude/ci-speed-sim2` (dispatched runs, warm caches). Main's run 48713400592
took 471 s for `test-sim-suites` (step 372 s) and 445 s for `test-sim-host` (step 382 s). Each `sim-prereqs` built
its binaries with `-p` selections, which unify features differently from the warm workspace cache, so about 180
dependencies recompiled (42 to 45 s); the host job then built and ran `sim_host` and echo-lab's own tests as two
nextest runs (63 s + 126 s and 17 s + 126 s), and the suites ran the scenarios alone (168 s) before the bridge and
component parts. Run 48731427108 built the sim binaries with the workspace's features, kept hard links of them for
the scenarios, ran the host tests in one nextest run and the suites' parts side by side, the scenarios as two
partitions: `test-sim-suites` took 319 s (step 223 s: build 38 s, then the bridge part's 68 s test build and
105 s run as the longest part, the scenario partitions 117 s and 157 s) and `test-sim-host` 297 s (step 184 s:
build 46 s, test build 14 s, run 120 s). Each job's setup took 92 to 110 s of that.

Main's warm host build compiled only `cargo build --workspace`, so every pull request's `test-unit-rust` rebuilt
all of the workspace's test targets and the test-only dependencies. On an unchanged tree at main 85501428 that took
126 to 168 s (probe runs 48783058323 and 48784196333). With the test binaries built too (`make build-unit-rust`),
an unchanged tree built its tests in 2.6 s, touching echo-bridge in 79 s (77 s of it the bridge's own lib test
target) and touching echo-config in 90 s; nextest reused the `cargo test --no-run` artifacts for both the unit and
`sim_host` selections (probe 48787436006: 4 s and 1 s). The warm cache grew from about 1.76 GB to 2.55 GB packed
(6.1 to 13 GB on disk).

## Milestones

| Fact | Value | Measured |
| --- | --- | --- |
| M0 repository harness | Admitted at main `c9a044e`. All 15 T0 gates run in CI and are green on main (run 43748406902). Each gate was seen to fail on a seeded violation in its own lane's PR: F1 15, F2 18, F6 19, F7 20, F4 21, F8 22, F3 23, F9 27, F10 30 (hosted seeds for format, shape and coverage). `echo-lab check --milestone M0` exits 0. The Phase F loopback re-ran every seed from a fresh clone; four narrower gaps it found run as batch `m0-gaps-c9a044e-20261115-v1` alongside W0 (see `decisions.md`) | 2026-11-15, coordinator, from the PRs' seeded-proof comments and the Phase F loopback |
| B0 bench, stock Echo | `echo-lab run` with the device driver passed at T5 on main `7a78937` with port main `179c4ab`: hold, play "Computer, what time is it?", wait for `playEndedAt`, snapshot, record 10 s, release. Whisper `small.en` heard "The time is 6.03 pm." and the time oracle matched. Mouth, ear and STT are proven by the tool, not by hand. Whisper writes the time with a dot (`6.01`), so the scenario's time pattern accepts `[:.]`. Eye: partly. Frames 1–3 s after the question show the Echo's screen wake and show the clock; the frame taken just after `playEndedAt` shows it still dark. The listening bar at the screen's bottom edge is out of frame, and the camera does not tilt lower (`step-ptz DOWN` reported −15° with an unchanged view). Proving the bar needs the camera or the Echo moved by hand | 2026-11-15, coordinator, runs at 18:01 (failed only on the dot) and 18:02 (passed) |
| M1 on the Echo, without the mute steps | `echo-lab run --driver device --bench ring` passed at T5 at 03:27 local with echo-lab and echo-bridge built from main `bc9a5e1` plus the `--allow-quiet-hours` change, port play-audio through the Ring camera, and an `adb forward` of Wyoming 16700. Scenario: `m1-hassmic-bridge.yaml` with its two mute presses and the muted `say` left out (owner decision, `decisions.md` 2026-11-17). Each `say` played one 3.0 s 48 kHz wake clip, spoken "Computer. What time is it?". Results: 22 of 22 acoustic wakes started a Wyoming run (`wyoming.run_started`, `wyoming.mic_frames` at least 10, `wyoming.run_ended`); 10 of 10 bridge restarts and 10 of 10 hassmic-host restarts recovered; 0 bridge errors; 408 s wall. The clip matters. A local VibeVoice voice (`you models invoke tts`), upsampled to 48 kHz, padded 0.3 s and compressed to about −13 dBFS RMS, gave hassmic a confirmed wake (`wake: COMPUTER type=2`) on 2 of 2 test plays. The earlier recorded clip woke the Echo once and then gave only an unconfirmed `type=0` candidate, failing a run at its second `say`. Generic Windows text-to-speech is not used: the owner reports that the wake word rejects it. Mute (`mic.mute_window`) is still unproven at T5 | 2026-11-17, coordinator, runs at 03:19 (failed at the second `say`) and 03:27 (passed) |
| W4 first on-device turn (2026-11-18) | The whole voice path ran on the Echo with no PC in it. `echo-bridge` was the armv7 build of main `77e4c16e` (`make build-echo`), started beside hassmic and reaching Wyoming at `127.0.0.1:16700`; its child was our armv7 `codex-app-server` (`make build-codex-armv7`, a standalone app server, not the `codex` multi-tool). One wake: earcon, GPT-Live connected in about 1.9 s, reply played. Reply: 543 frames, 0 dropped. Microphone: 1405 chunks, 0 dropped. Three workarounds made the run possible: a shell wrapper that removed the `app-server` argument, a wrapper that exported `SSL_CERT_FILE`, and `umask 077` in the launcher, since `adb shell` runs with umask 000 and the audit directory and trace came out world-writable. `codex.launch`, `codex.ca_file` and owner-only creation replace them. A bridge left in the adb session's process group received SIGTERM about 17 s after launch; started with `setsid` it kept running. This is one turn, not an M1 or M4 pass | 2026-11-18, the coordinator's run on the Echo; trace counters |
| W4 egress on the Echo | The bridge reaches the internet when it runs with gid 3990, hassmic's egress group (`runas nobody 3990,inet` for launches from 2026-11-19, `3990,inet,input` since 2026-11-21, row below; the original measurement used root). hassmic's firewall chain already lets that gid out, so no firewall rule was added or changed | 2026-11-18, the same run |
| Bridge identity and the camera shutter (2026-11-21) | Launched as `runas nobody 3990,inet`, the bridge has groups 3990 and 3003 only. The shutter's evdev node (`SW_CAMERA_LENS_COVER` on `gpio-keys`) is `crw-rw---- root input`, so it cannot be opened and every snapshot failed with `CAMERA_ERROR` in 0 ms. Relaunched as `runas nobody 3990,inet,input`, the bridge has groups 1004, 3003 and 3990, and `get-snapshot` returned a 1280x720 JPEG. The current launch identity is `nobody 3990,inet,input` | 2026-11-21, coordinator, on the Echo |
| W5 existing identity probes | SELinux Enforcing; adb shell uid 0, context `u:r:su:s0`. Helper grammar: `runas [-r GROUP] [-Z CONTEXT] USER GROUP[,GROUP...] CMD [ARGS...]`; only named users accepted (numeric 3991 returns “unknown user 3991”). Existing nobody uid is 9999. As nobody (and shell) with groups 3990,inet, TCP to 127.0.0.1:16950 and chatgpt.com:443 works; without gid 3990 it is blocked by egress policy. Creating a file in hassmic and listing the legacy root-owned 0700 private directory are denied; /system is read-only. `id` cannot name gid 3990, harmless. These probes do not prove migrated bridge/child identity or wake | 2026-11-19, supplied coordinator measurements; not rerun by this lane |
| W4 bridge as plain root | Started as root without gid 3990, the bridge reached Wyoming on loopback and then got a network deadline: the firewall chain drops its outbound traffic. Being root is not enough; the gid is what the chain matches | 2026-11-18, the same run |
| Reply pacing on the Echo after PR 224 (2026-11-18, main `85a3e770`, bridge on the Echo) | One 10.2 s reply, from `reply.quality`: 510 frames played of 525 received, 0 dropped; 1 underrun (max 102 ms); `arrival_gap_max` 279 ms; `late_arrivals` 3; depth 0–179 ms; `rtp_lost` 5; discarded: audible 0, `after_reply` 15. Microphone: 1363 chunks received, 0 dropped. Before PR 224 the model counted 41 underruns in 40 s of reply. The one remaining underrun follows a 279 ms network gap | 2026-11-18, the coordinator's run on the Echo; trace `reply.quality` |

## Bridge on the Echo: cross-build

`make build-echo` targets `armv7-linux-androideabi` in release mode with Rust 1.100.0 and the installed NDK's
`armv7a-linux-androideabi24-clang` (API 24). Run it on Linux or WSL after provisioning the pinned Rust target
and locked dependency cache. `ANDROID_NDK_HOME` selects the NDK; `ANDROID_NDK_LATEST_HOME` is the fallback
when the first variable is unset or empty. An invalid explicit selection fails. The command downloads nothing.
The bundled Opus build uses the same NDK with `ANDROID_PLATFORM=android-24`; existing Rust crypto features stay
unchanged.

`ECHO_PACKAGES` in the Makefile is the package list. Since 2026-12-04 (A8) it is `echo-bridge` alone, built
`--lib --bin echo-bridge`, which is what the release dist builds (`scripts/package-dist.py` runs
`make build-echo ECHO_PACKAGES=echo-bridge`), so CI's ARMv7 features unify as the shipped binary's do. The
earlier list (echo-contracts, echo-config, echo-wyoming, echo-audio, echo-live, echo-chatgpt-auth,
echo-agent-api, echo-agent-loop, echo-mcp-auth, echo-mcp-client, echo-screen-contract, echo-screen-server,
echo-delegation, echo-signin and echo-link) are all normal dependencies of echo-bridge for
`armv7-linux-androideabi` (`cargo tree -p echo-bridge --target armv7-linux-androideabi -e normal`), so each still
compiles for ARMv7. Executable architecture, Android interpreter, binary size and upload require the matching
hosted artifact evidence; configuration alone does not prove them.

The every-PR `build-echo` job logs the installed NDK revision and compiler versions. When echo-bridge exists,
it checks ELF32, ARM, EABI5, `/system/bin/linker` and dynamic dependencies (rejecting OpenSSL), prints its size
and uploads the release binary.

Measured on main at e8fb346, CI run 43827230421 (all jobs green). All 15 packages above compiled for
`armv7-linux-androideabi` (release), with NDK r27d (13750724). `echo-bridge` is an ELF 32-bit LSB PIE executable,
ARM EABI5, interpreter `/system/bin/linker`, for Android 24, unstripped, 10,440,840 bytes. The artifact was
downloaded and checked independently. This establishes no device-runtime or T5 result.

For the A1a satellite comparison, both builds used hosted Linux, Rust 1.100.0,
NDK 27.3.13750724 at API 24, and `make build-echo` with separate Cargo targets.
Both executables were copied and stripped with the same NDK `llvm-strip`.

| Measurement | Main `dd07ed4d` | A1a `4d04312f` | Signed delta |
| --- | ---: | ---: | ---: |
| Stripped armv7 `echo-bridge` (2026-11-22) | 14,942,724 bytes | 15,449,940 bytes | +507,216 bytes |

The A1b comparison used the same Linux toolchain, API and strip command.

| Measurement | Main `7c21b28d` | A1b `000c987f` | Signed delta |
| --- | ---: | ---: | ---: |
| Stripped armv7 `echo-bridge` (2026-11-22) | 15,449,940 bytes | 15,400,804 bytes | -49,136 bytes |

| Measurement | Coordinator observation (2026-11-22) |
| --- | --- |
| ARMv7 `echo-bridge` dependencies and bridge-role startup | The ELF listed `NEEDED libpryon.so` and `NEEDED libOpenSLES.so`. With those dependencies, the bridge role started as `nobody` on the Echo and completed a full voice turn. |

### B0 embedded Codex

The release build used Rust 1.100.0 and NDK 27.3.13750724 at Android API 24,
with the optional screen APK payload omitted.
The prepared Codex source was `rust-v0.173.0` at
`fcff6f6317b59220fa4a928b10c8f75cc706960d`.

| Measurement | Echo source `c6f474c283b4` on 2026-12-02 |
| --- | ---: |
| Stripped `armv7-linux-androideabi` release `echo-bridge` with `codex-embed` | 211,129,876 bytes |

The [hosted build](https://github.com/portpowered/portos-echo/actions/runs/46933108759/job/143647277402) published
[`echo-bridge-codex-embed-armv7-c6f474c283b4d0398c9476a9bb354ffc70f2f402`](https://github.com/portpowered/portos-echo/actions/runs/46933108759).
The downloaded artifact contained one ELF32 ARM EABI5 executable with interpreter `/system/bin/linker`.
Its byte count matched the hosted build summary after NDK stripping.

### Release dist size profile (2026-12-04)

Measured on pe-ci on 2026-12-04 by the coordinator investigation. Same source (main `ed017054`, Codex
`rust-v0.173.0` at `fcff6f63`), Rust 1.100.0, NDK 27.3, `armv7-linux-androideabi`, 24 cores, a cold target
directory for each build. The sizes are stripped `echo-bridge` without the embedded screen APK (about 1.41 MB).

| Profile | Stripped bytes | `.text` | `.ARM.extab` + `.ARM.exidx` | Cold build | CPU |
| --- | ---: | ---: | ---: | ---: | ---: |
| `release` (no LTO, 16 codegen units, `opt-level = 3`, unwind) | 214,377,044 | 172.1 MB | 22.7 MB | about 14 min (161 s + 679 s) | 5,841 s |
| `lto = "fat"`, `codegen-units = 1`, `opt-level = "s"`, unwind | 76,470,828 (-64%) | 57.0 MB | 6.1 MB | 18.1 min (1,087 s) | 3,309 s |

With the size profile, the final `echo-bridge` unit (LTO and code generation) ran 785 s serially at about 9 GB
resident. The shipped `bin/echo-bridge` of a main dist at the time was 215,790,792 bytes, APK included. The
measured variant had no per-package overrides. The `dist` profile in `.cargo/config.toml` adds them for the
real-time audio crates (`echo-audio`, `echo-media`, `rubato`, `opus`, `opusic-sys`), so the first dist built
with it will measure slightly larger than the 76,470,828 bytes above.

### CI ARMv7 build profile (2026-12-10)

Hosted CI, `ubuntu-latest` (4 cores), run 48725593549 on an experiment branch of main `b7ebc55a`, Rust 1.100.0,
NDK 27.3, the embedded-Codex `echo-bridge` for `armv7-linux-androideabi`. "Rebuild" is the build after a one-line
change to `crates/echo-bridge/src/lib.rs` on a warm target directory: the final `echo-boot` and `echo-bridge`
units only. The main push run 48713400592 spent 616 s in its warm ARMv7 job, 497 s of it in that final step.

| Profile | Cold build | Rebuild | Unstripped binary |
| --- | ---: | ---: | ---: |
| `release` (`opt-level = 3`, 16 codegen units) | about 14 min (pe-ci, above) | 409 s | about 360 MB |
| `ci` (`release` with `opt-level = 0`, 256 codegen units, no debug info) | 420 s | 35 s | about 540 MB |

CI builds the `ci` profile since this change. It has the release cfg and features: no debug assertions, no
overflow checks, panic unwind. CI compiles, links and inspects the binary and never runs it.

### Realtime API vision probe (2026-12-06)

Measured on the operator's PC on 2026-12-06 with the operator's ChatGPT sign-in (the Codex CLI's access token
and `chatgpt-account-id`), from throwaway scripts outside the repository. Model `gpt-realtime-2.1`.

| Measurement | Result |
| --- | --- |
| `POST https://api.openai.com/v1/realtime/calls` (multipart `sdp` + `session`) with the ChatGPT token | 201, call created; the session reports `gpt-realtime-2.1` |
| Sideband `wss://api.openai.com/v1/realtime?call_id=` with the same headers | attaches; `session.update` answered with `session.updated` |
| One `input_image` user item (synthetic JPEG with text), 640x480 | read correctly; about 323 image tokens; text reply in about 1.0 s |
| One `input_image` user item, 1280x720 | read correctly; about 323 image tokens |
| Images already in the conversation on a later reply | billed again on each reply, cached at about 10% |
| H.264 video m-line in the WebRTC offer (canvas track, 10 fps) | answered `recvonly`; frames flow; image tokens 0 on typed and spoken turns |
| Codex `rust-v0.174.0` v2 over WebRTC, unpatched | refused: AVAS realtime calls require realtime v1 or v3 |

On the Echo on 2026-12-07 (dist 0.2.1-dev.1, branch `claude/streaming-vision`): a 640x480 frame from the
preview stream was 34–39 KB, the first frame arrived about 1.3 s after `vision.stream_started`, and the model
described objects that only the streamed frames showed.

On the Echo on 2026-12-07 (dist 0.2.1-dev.4, `35c5247b`, the same config), from the bridge trace; spoken turns
were clips played through the Ring camera's speaker:

| Check | Result |
| --- | --- |
| Spoken "what do you see" | answered from the streamed frames (room, desk, keyboard, lighting); no snapshot tool call |
| Frames per run | 39–41 KB each; about 1 per 3 s while the user is silent; frames stop at `run_ended` |
| Re-wake on a live call | a new run on the same call, no new call setup; the question heard and answered |
| Barge-in over a reply | `barge.cut` on `speech_started`, cut in 0–1 ms; re-armed when the user stopped; a second cut in the same run on a later user turn |
| Reply tails, replies of 218–1,997 frames | `discarded.audible` 0, except a short reply right after a cut (16–18 frames lost) |
| Notion question by text start | background agent: `notion.search`, `notion-list-private-pages`, `notion-list-recent-pages`, `notion.fetch`; spoken answer played whole |
| Port OS question by text start | background agent: two `endpoint_query` calls; spoken answer gave the endpoint count |
| Call setup on a wake | `call.realtime_start_sent` to `call.live_connected` 1.3 s |

Deaf runs on 2026-12-07: four Ring wakes per setup (a cold call, then re-wakes 15–60 s after the previous run
ended). A deaf run is one where the server raised no `input_audio_buffer` event for 60 s and the run ended
`no_response`, with the bridge writing about 50 audio packets a second throughout.

| Setup | Deaf runs |
| --- | --- |
| dev.6, GPT-Live (`protocol = "live"`), no streaming | 0 of 4 |
| dev.6, v2 call, streaming | 3 of 4 (two cold calls, one re-wake after 47 s) |
| dev.6, v2 call, no streaming | 1 of 4 (the re-wake after 48 s; one after 20 s was heard) |
| dev.7 (`0d25fde2`, silence on the waiting uplink), v2 call, streaming | 0 of 4 (re-wakes after 13–59 s) |

On dev.7, frame sends on the data channel took at most 2.2 ms, with at most 54 KB buffered and no send refused.
