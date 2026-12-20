---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 19
status: accepted
---

# A live VRM character whose emotes the agent writes

## Context

On 2026-11-19 the owner chose WebM/MP4 clips for the screen character and deferred VRM. The
[VRM spike](../spikes/vrm-character.md) then measured a live VRM 1.0 character on the Echo. At a 30 fps cap it
costs about 0.9 cores and about 150 MB of graphics memory. A prototype outside the repository animates it with
procedural layers and holds 28 fps on the device:

- body: breathing, sway, fidgets;
- per-state poses: listening, thinking, speaking, muted covers the mouth, error faints, sleeping nods;
- face: springs, blinks, saccades;
- mouth: lip sync;
- arms: two-bone IK.

On 2026-12-08 the owner asked to bring the character in. The emote functionality must let the agent edit itself:
"Ensure that we can have the agent dynamically add its own emotes over time, and modify them." Today `show_emotion`
names one of 10 fixed faces, and only a pack's pre-rendered clip draws one. A pack cannot gain a face after it ships.

## Decision

The 2026-11-19 deferral is lifted for one pack kind:

- **A VRM pack kind.** A screen pack's `character` may name a VRM model, `"vrm": "model.vrm"`, beside its `rest`
  still. A VRM character carries no `states`, `emotes` or `mouth` clips, because the page animates it. A model is
  at most 48 MiB and must start with the glTF binary magic. The pack still counts against the 64 MiB expanded
  limit. Models stay where pack licences allow: no model is committed or shipped by this repository. A VRM pack is
  installed by local push or by a configured pin, like any other pack.
- **A page runtime.** The screen page loads three.js and `@pixiv/three-vrm` only when the active pack has a `vrm`,
  as a second script chunk, `vrm.js`. It ports the prototype's layers to TypeScript. Each `UiState` maps to a
  procedural pose with eased transitions, the bridge's mouth batches drive the visemes, and rendering is capped:
  30 fps while speaking or playing an emote, 20 fps otherwise, 10 fps while sleeping (15, 10 and 5 on a 1 GB Echo,
  with images capped at 1024 pixels: [screen packs](../screen-packs.md#vrm-characters)). The `rest` still shows until
  the first frame, and again if WebGL or the model fails.
- **Emotes are data.** An emote is a small JSON definition: keyframes of humanoid bone rotations, expression
  weights, gaze and hand shapes over at most 8 s ([format](../emotes.md#the-emote-format)). The page's emote player
  samples any definition. No emote needs code or art.
- **An emote library the agent owns.** The library lives in the bridge home under `emotes/`. It holds up to
  64 emotes, each with its last 10 versions, owned by `echo-screen-server`. The server validates every definition
  on save, names the field it refuses, and serves the current one to the page at `/emotes/v1/{name}`. The ten
  existing face names ship as built-in definitions. The agent may override a built-in, and removing the override
  brings the built-in back.
- **Runner tools.** Four new tools join `show_emotion`:
  - `list_emotes`: names, descriptions and versions;
  - `get_emote`: one definition, optionally an older version;
  - `save_emote`: create, or add a new version;
  - `remove_emote`.

  `show_emotion` names any emote the screen can draw: the pack's clips, plus every library emote when the active
  pack is VRM. Each change is traced as `emote.saved`, `emote.removed` or `emote.refused`.
- **When the agent writes one.** The runner guidance tells the agent:
  - when a face is asked for and none fits, save a new emote, then show it;
  - when the user comments on an emote ("too slow", "wave higher"), get it, change it, save it and show it again.

  The library persists across calls and restarts, so the agent's repertoire grows over time.
- **VTuber framing and motion (owner, 2026-12-08).** The camera frames a VTuber bust: from 0.53 torso lengths
  above the head bone (a little room over the hair) to 0.55 below it (the upper chest), left of centre on a wide
  page, at least a torso wide on a narrow one. The built-in gestures hold every hand by her face or shoulder, and a
  test checks each keyframe's hands against that frame. Over the body layer a bounce of damped springs, integrated
  in closed form so every frame rate moves alike, adds a breath lift, a bob and nod per spoken syllable, head tilts
  on emphasis, a lean-in on listening, small idle bounces and a hop with squash on cheerful emotes. The sway is
  larger and the spine follows the head. Sleeping and error only breathe. The numbers are in
  [screen packs](../screen-packs.md#vrm-characters).
- **Talking and idling (owner, 2026-12-08).** Lip sync moves her mouth under every emote: a VRM face takes lip
  samples under the emotion frame, and while she talks an emotion's mouth-shaping weight is lowered and moved to
  the eyes and brows. When she is idle and free, six short built-in variations play 8 to 20 s apart, never the same
  twice in a row, and anything else cuts them at once. Details in [emotes](../emotes.md#the-emote-format).

## Consequences

- The agent can grow and refine its own expressions without a pack release. A bad emote costs one validated
  definition and one version, and the previous version stays one `get_emote` away.
- A VRM pack uses roughly three times the CPU of a clip pack (spike numbers). Clip packs keep working unchanged and
  stay the default.
- The screen bundle grows by the three.js chunk (about 0.8 MB minified), fetched only by VRM packs.
- Only VRM packs draw library emotes; a clip pack draws only its own clips, as before.
- An agent's own emote is drawn in the same tight frame, so a hand it lowers below the chest leaves the picture;
  the built-ins show where hands stay visible.

## Packages covered

- `echo-screen-server`
- `echo-bridge`
- `echo-config`
- `three` and `@pixiv/three-vrm` in `web/screen` (MIT licence)
