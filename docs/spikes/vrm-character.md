---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: measured on the Echo (Show 8 2nd gen, build 7809, WebView 138); not a product decision
---

# A live VRM character on the Echo screen

The owner asked whether the Echo could render a VRoid character, and chose a live VRM spike over pre-rendered clips.
The 2026-11-19 decision ("WebM/MP4 first; VRM is deferred") still stands; this spike measures what lifting it would
cost.

**Result: it works.** The Echo's WebView renders a VRoid-style VRM 1.0 character with MToon shading, spring-bone hair,
blinking, breathing and lip sync at the panel's full refresh (about 56 fps) with no jank, at full resolution. The cost
is CPU and memory, not the GPU:

- at 56 fps the screen app and its renderer use about 1.3 cores, against about 0.35 for today's face;
- capping at 28 fps brings that to about 0.9 cores, in the range of a 30 fps clip (the Error clip took about 0.71);
- graphics memory grows from 12 MB to 105–160 MB, and `MemAvailable` falls by 120–180 MB;
- the first frame appears 1.8–5.1 s after the model starts loading, most of it shader compilation.

The spike's code stays out of the repository, as S3's did.

## Setup

- **The Echo:** Echo Show 8 2nd gen (`athena`, MediaTek `mt8183`, 8 cores, about 1.9 GB RAM), Fire OS build 7809,
  GPU `ARM Mali-G72 MP3, OpenGL ES 3.2`. The page reported WebGL 2 (`WebGL 2.0 (OpenGL ES 3.0 Chromium)`),
  `MAX_TEXTURE_SIZE` 4096, `devicePixelRatio` 1.33 and a 1279 × 748 drawing buffer.
- **The client:** the installed `org.portos.echoscreen` app (WebView `com.amazon.webview.chromium` 138.0.7204.244),
  launched with the spike page's URL. Its saved paired URL was backed up on the device first and restored after; the
  normal face returned at its usual cost.
- **The page:** three.js 0.187.0 and `@pixiv/three-vrm` 3.6.1 in one esbuild bundle (786 KB minified), served from
  the operator's PC on `127.0.0.1` through `adb reverse`. Idle animation: breathing, a blink every 3–5 s, head sway and
  spring bones. Talk mode drives the `aa`/`ih`/`ou`/`ee`/`oh` expressions from a synthetic 50 Hz stream shaped like
  the bridge's mouth samples (`{open, vowel}`) with the same thresholds as `web/screen/src/packs/mouth.ts`.
- **Models:** both VRM 1.0 under the VRM Public License 1.0, never committed.
  - `VRM1_Constraint_Twist_Sample.vrm` from `pixiv/three-vrm` (the default): a VRoid-style character, 10.8 MB,
    36,470 triangles (70,116 drawn with the MToon outline pass), 13 MToon materials, 18 textures (three at 2048²),
    79 spring joints.
  - `Seed-san.vrm` from `vrm-c/vrm-specification`: 10.9 MB, 45,058 triangles, 10 MToon and 6 PBR materials,
    15 textures (1024² or smaller), 28 spring joints. Its licence requires credit to VirtualCast, Inc.
- **Measurement:** each configuration ran about 60 s. The page posted frame statistics every 5 s; windows from the
  second on are averaged. On the device a 40 s sample took CPU from `/proc/<pid>/stat` for the screen app and its
  WebView renderer (`sandboxed_process0`), `dumpsys meminfo` for the app and the hottest thermal zone.

## Results

CPU is the percentage of one core for the screen app and its renderer. Graphics is the app's `GL mtrack`. The
character talked in every row except the first.

| Configuration | fps | p95 frame | CPU app + renderer | Graphics | App PSS | First frame |
| --- | --- | --- | --- | --- | --- | --- |
| Today's face (Dots, idle), for reference | — | — | 19% + 16% | 12 MB | 73 MB | — |
| Idle, full resolution, 60 fps cap | 56.0 | 17.9 ms | 73% + 62% | 159 MB | 236 MB | 3.1 s |
| Talking, full resolution | 56.0 | 17.9 ms | 72% + 62% | 161 MB | 238 MB | 3.0 s |
| Talking, 0.75 scale | 56.1 | 17.9 ms | 71% + 61% | 150 MB | 228 MB | 3.1 s |
| Talking, 0.5 scale | 56.1 | 17.9 ms | 73% + 62% | 143 MB | 220 MB | 3.1 s |
| Talking, 30 fps cap | 28.0 | 35.7 ms | 43% + 46% | 155 MB | 233 MB | 3.0 s |
| Talking, 30 fps cap, 0.75 scale | 28.0 | 35.7 ms | 43% + 46% | 147 MB | 224 MB | 3.1 s |
| Talking, basic material instead of MToon | 56.1 | 17.9 ms | 69% + 60% | 127 MB | 200 MB | 2.0 s |
| Talking, no spring bones | 56.1 | 17.9 ms | 71% + 56% | 160 MB | 237 MB | 3.0 s |
| Talking, antialias on | 56.1 | 17.9 ms | 72% + 61% | 160 MB | 237 MB | 3.2 s |
| Talking, Seed-san | 56.1 | 17.9 ms | 75% + 76% | 132 MB | 208 MB | 5.1 s |
| Cheapest: 0.5 scale, 30 fps, basic, no springs | 28.0 | 35.7 ms | 40% + 40% | 105 MB | 176 MB | 1.8 s |

- **Frames:** every configuration held its cap. Across about 9 minutes of windows, 7 frames took longer than 50 ms
  (the worst 71 ms). Per frame the page spent about 3.4 ms at p95 updating the model (1.8 ms without spring bones)
  and 4.7 ms submitting the render (7.0 ms for Seed-san).
- **Resolution does not matter.** Halving the scale left CPU unchanged and saved only about 18 MB of graphics memory.
  The Mali GPU is not the limit; the per-frame cost is the page's JavaScript plus the WebView's compositing.
- **Frame rate does matter.** The 30 fps cap cut CPU by about a third. Further cuts would come from rendering only
  when something moves.
- **Memory:** the default model's textures dominate (an estimated 110 MB on the GPU as RGBA8 with mipmaps; Seed-san,
  with 1024² textures, used 29 MB less). The JavaScript heap stayed at 13–50 MB.
- **Heat:** the hottest zone read 41.9–44.9 °C after each run, against 38.3 °C before the matrix and 40.9 °C after
  restoring. The matrix ran 11 minutes in total; no long run was made.

## What a product version would need

These are inputs for the open question in `docs/program/decisions.md`, not a plan.

- A pack format for a 3D character: the VRM file, camera framing, expression names and the rest pose, validated and
  installed like other packs. A licence check reads the VRM meta.
- The bridge's existing mouth samples drive the mouth unchanged; the spike's mapping already uses them.
- A 30 fps cap while active and a lower rate or a paused render while nothing moves.
- Textures at most 1024² on this device, to keep graphics memory near 100 MB.
- Compile shaders and load the model while the previous face stays up; it takes 2–5 s.
- Measure a longer run for heat, the Show 5, and the cost together with the page's clock, captions and A2UI before
  making it a default.
