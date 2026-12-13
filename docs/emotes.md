---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 12
status: accepted
---

# Emotes the agent writes

A VRM screen character plays emotes. An emote is a short movement: a wave, a shrug, a laugh. Each emote is a small
JSON definition, not a video clip, so the agent can make new ones and change them while the Echo runs. Its
repertoire grows over time: what it saves today it can show next week, and refine when the user says so.

This page describes the format, the library, the tools and the page's player.
[ADR 0054](adr/0054-vrm-character-agent-emotes.md) records the decision. For VRM packs in general, see
[screen packs](screen-packs.md).

## How it fits together

```text
runner (Codex)                 echo-bridge                       echo-screen-server            screen page
──────────────                 ───────────                       ──────────────────            ───────────
save_emote {emote}  ──────▶  voice tool ──▶ EmoteLibrary.save ──▶ validate, write version ─┐
                                                                                            │  <home>/emotes/
show_emotion {name} ──────▶  Faces.call ──▶ presentation ──▶ UiState::Emotion{name} ──SSE──▶ page
                                                                                            │      │
                                            GET /emotes/v1/{name} ◀──────────────────────────┘      │
                                                                       definition ────────▶ emote player
                                                                                             (VRM runtime)
```

1. The agent calls `save_emote` with a definition. The screen server validates it and writes it as the emote's next
   version.
2. The agent calls `show_emotion` with the emote's name. The bridge projects `UiState::Emotion { name }` for the
   duration, as it does today.
3. A page whose active pack is VRM fetches `/emotes/v1/{name}` when the emotion frame arrives. It plays the current
   definition over the character's state pose, then eases back.

Clip packs are unchanged: they draw only their own `emotes` clips, and a library emote is skipped there with
`no_art`.

## The emote format

```json
{
  "format": 1,
  "name": "shrug",
  "description": "Palms up and shoulders raised: I don't know.",
  "duration_ms": 1800,
  "loop": false,
  "keyframes": [
    { "t_ms": 0 },
    {
      "t_ms": 500,
      "ease": "out",
      "bones": {
        "leftUpperArm": [0, 0, -50],
        "rightUpperArm": [0, 0, 50],
        "leftLowerArm": [0, -110, 0],
        "rightLowerArm": [0, 110, 0],
        "head": [0, 0, 8]
      },
      "expressions": { "surprised": 0.3 },
      "hands": { "left": "open", "right": "open" }
    },
    { "t_ms": 1300, "bones": { "head": [0, 0, -8] } },
    { "t_ms": 1800 }
  ]
}
```

| Field | Rule |
| --- | --- |
| `format` | `1`. |
| `name` | `^[a-z][a-z0-9_]{0,31}$`. A built-in name overrides the built-in. |
| `description` | 1–200 characters: what it looks like and when to use it. The agent reads it back in `list_emotes`. |
| `duration_ms` | 300–8000: the length of one pass. |
| `loop` | Optional, default `false`. When the show lasts longer than one pass, `true` repeats it and `false` holds the last keyframe. |
| `keyframes` | 2–32 keyframes. The `t_ms` values rise strictly, the first is `0` and the last equals `duration_ms`. |

Each keyframe:

| Field | Rule |
| --- | --- |
| `t_ms` | Its time in the pass. |
| `ease` | Optional, default `inOut`. How the motion eases into this keyframe from the one before: `linear`, `in`, `out` or `inOut`. |
| `bones` | Optional. Humanoid bone name → `[x, y, z]` rotation in degrees (see below). |
| `expressions` | Optional. Expression name → weight from 0 to 1. Names: `happy`, `angry`, `sad`, `relaxed`, `surprised`, `aa`, `ih`, `ou`, `ee`, `oh`, `blink`, `blinkLeft`, `blinkRight`. |
| `look` | Optional. `{ "yaw": -40…40, "pitch": -30…30 }` in degrees: where the eyes look, to the character's left when `yaw` > 0 and up when `pitch` > 0. |
| `hands` | Optional. `{ "left"?: shape, "right"?: shape }` with shape `relaxed`, `open`, `fist`, `point`, `peace`, `three`, `four`, `thumbs_up` or `middle_finger`. `three`, `four` and `middle_finger` fold the thumb across the palm. |

**Channels are independent.** Each bone, expression, `look` and hand is its own track. A keyframe that leaves a
channel out does not stop it: the track runs between the keyframes that name it, and holds its first and last
values outside them. Hands switch shape at their keyframe and blend over 150 ms. A keyframe with nothing but `t_ms`
returns every channel to the character's own state pose, so `{ "t_ms": 0 }` is "start from wherever she is".

**Bones.** The allowed bones and the limit on every component, in degrees:

| Bones | Limit |
| --- | --- |
| `hips` | ±30 |
| `spine`, `chest`, `upperChest` | ±45 |
| `neck`, `head` | ±80 |
| `leftShoulder`, `rightShoulder` | ±45 |
| `leftUpperArm`, `rightUpperArm`, `leftLowerArm`, `rightLowerArm` | ±180 |
| `leftHand`, `rightHand` | ±90 |

Legs are left out on purpose: the stage frames a VTuber bust, from just above the hair to the upper chest
([screen packs](screen-packs.md#vrm-characters)). A hand below the chest leaves the picture, so the built-in gestures
hold every hand by her face or shoulder: from the arms at her sides, `rightUpperArm` about [0, 56, 39] with
`rightLowerArm` about [25, 1, -152] and `rightHand` [0, 4, 20] puts the right hand beside her face, palm to the
viewer.

**Keep the wrist straight.** A VRoid sleeve is skinned only to the forearm and the hand, so a hand bent far on its
own x folds the cuff rim through the palm and fingers. Turn the palm with the forearm's twist instead and keep the
hand's x near 0: the built-ins do. The same pose written as `rightLowerArm` [-67, 152, 0] with `rightHand`
[88, 4, 20] puts the hand in the same place but clips.

**Rotations** are local Euler angles, applied in the order XYZ, on three-vrm's normalized humanoid bones. Their
zero is the model's T-pose: the character faces the viewer (+Z) with her arms straight out to her sides. With her
left on the viewer's right:

| Rotation | Effect |
| --- | --- |
| `head` / `neck` x > 0 | Nods down. |
| `head` / `neck` y > 0 | Turns to her left. |
| `head` / `neck` z > 0 | Tilts toward her right shoulder. |
| `spine` / `chest` x > 0 | Leans forward. |
| `leftUpperArm` z < 0 | Lowers the left arm from the T-pose; about −70 is at her side. |
| `rightUpperArm` z > 0 | Lowers the right arm; about +70 is at her side. |
| `leftUpperArm` z > 0, `rightUpperArm` z < 0 | Raises the arm above shoulder height. |
| `leftUpperArm` y < 0, `rightUpperArm` y > 0 | Swings the arm forward. |
| `leftLowerArm` y < 0, `rightLowerArm` y > 0 | Bends the elbow forward. |

The page runtime's tests pin each row of this table, so the agent can trust it.

**Playing.** A show blends the emote in over 200 ms from the moment its definition arrives. The page does not know the
show's duration (`show_emotion`'s `duration_ms`, 500–8000, default 4000): the emotion frame carries none. When the
bridge replaces the frame, the emote blends out over the next 300 ms, so a show looks about 300 ms longer than its
`duration_ms`. A new emotion while one plays starts at once. The old one holds under it until the new one reaches its
first keyframe that names a channel (at least the 200 ms blend-in), then blends out over 300 ms, so a run of emotes,
such as a count, never drops to the state pose between two of them. A definition that fails to load, or does not parse,
leaves the state pose. Bones the emote names replace the state pose's rotation for those bones. Breathing and spring
bones go on. While the voice speaks, lip sync owns `aa`, `ih`, `ou`, `ee` and `oh`, and the emote's weights for them are
ignored. A blink is skipped while an emote sets `blink`.

**Talking under an emote.** The emotion frame covers the speaking frame, but a VRM face keeps taking lip samples
under it, and she takes the speaking pose when one arrives. While the mouth moves, every expression's
`overrideMouth` is set to `none` (a VRM 1.0 model may set `block`, which would hold the visemes at zero), and
70% of each emotion's weight above her state's own face moves to the eye and brow parts of a VRoid face
(`Fcl_EYE_*`, `Fcl_BRW_*`): VRoid's whole-face `Fcl_ALL_*` emotions also shape the mouth. The eyes and brows
stay readable and the visemes show. The talk weight eases in and out over about 120 ms, and the saved overrides
return when the voice stops. A clip pack still shuts its mouth under an emote clip.

**Idle variations.** While she is idle and nothing else moves her (no emote, no lip sync), the page plays one of
six short built-in variations every 8 to 20 s, at random and never the same twice in a row: `look_around`
(3.6 s), `head_tilt` (2.8 s), `stretch` (3.2 s), `hum_sway` (4.8 s), `touch_hair` (3.0 s, left hand at her ear)
and `peek` (3.0 s). Each blends in and out of her pose in the emote format. Any other state, an emote or the
mouth cuts one within 150 ms, and the wait starts over once she is free. Sleeping never gets one. They are page
code, not library emotes, so the agent cannot show or change them.

## The library

The screen server owns the library under the bridge home:

```text
<home>/emotes/<name>/<version>.json      version 1, 2, 3, …; the highest is current
```

- At most 64 saved emotes; the built-ins do not count. Each keeps its last 10 versions; the oldest is deleted when
  an 11th is saved.
- A definition is at most 16 KiB. Writes are atomic (a temporary file and a rename), so a restart never sees half a
  file.
- The ten names `show_emotion` always had (`happy`, `sad`, `angry`, `surprised`, `laughing`, `love`, `confused`,
  `sleepy`, `wink`, `thinking`) and eighteen gestures ship as built-in definitions compiled into the bridge, so
  no one installs them. The gestures are `wave`, `nod`, `shake_head`, `thumbs_up`, `one` to `five` (fingers held up
  by her face, palm to the viewer), `six` to `ten` (her right hand open and her left showing the rest),
  `rock`, `paper` and `scissors` (two fist shakes, then the throw) and `middle_finger`, which the agent makes
  only when the user asks or gives one first. A saved emote with one of
  those names overrides the built-in. Removing it brings the built-in back; a built-in itself cannot be removed.
  A built-in's own definition is version 0, so an unchanged built-in lists as version 0 and an overridden one
  lists `0` among its `versions`.
- A file that fails validation at load is skipped, never served, and traced as `emote.load_skipped` with its
  `name` and `version` (null when the path is not one) and the refused `field` and `reason`. Besides the format's
  reasons, a load can skip a file as `unreadable`, `mismatch` (its `name` is not its directory's) or `too_many`
  (past the 64th name).
- Until the bridge opens the library under its home, only the built-ins are listed and served, and nothing can be
  saved.

The page reads it at:

| Route | Answer |
| --- | --- |
| `GET /emotes/v1` | `{"emotes":[{"name","description","version","builtin"}]}`, current versions only. |
| `GET /emotes/v1/{name}` | The current definition plus `"version"`; 404 for an unknown name. |

Both need the screen's paired URL, like every other route.

## The agent's tools

The runner gets these tools when a screen is served.

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_emotes` | none | `{"emotes":[{name, description, version, builtin, overridden}], "drawable": bool, "clips": [name, …], "rules": text}`. `drawable` says whether the active pack draws library emotes now, that is, whether it is VRM. `clips` are the active pack's own emote clips. `rules` is the format above in one paragraph, generated from the limits the validation uses. |
| `get_emote` | `name`, optional `version` | `{"emote": definition, "version": n, "versions": [n, …]}`. Version 0 is a built-in's own definition. |
| `save_emote` | `emote`: a definition | `{"saved": name, "version": n, "created": bool}`. A refusal is a tool error, `{"error":"invalid_emote","field":"keyframes[2].bones.head[0]","reason":"out_of_range"}`. It names the field and never echoes the value back. |
| `remove_emote` | `name` | `{"removed": name, "builtin_restored": bool}`. |
| `show_emotion` | `name`, optional `duration_ms`; or `steps` | As before, but `name` may be any emote the screen draws, not only the ten. `steps` instead of `name` shows 2 to 12 faces one after another, each `{name, duration_ms}` for its own 500–8000 ms and 20000 ms in all (a longer one plays shortened: each step keeps 500 ms and the time above that is scaled to fit, and the result says `capped`): the agent picks a fitting emote for each step and times it, such as counting to ten on her fingers. Every name is checked before the first face goes up; each step stays up 1 s past its turn so the next replaces it, and any later call or a clear stops the rest. On a realtime voice's own call, a sequence follows her voice instead: each face comes with her next word: her mouth opening after 250 ms closed, from the screen's lip sync on the Echo's playout clock (a little ahead of the sound). The first waits at most 2 s; a later step she leaves unspoken goes on 2 s past its own duration. The result tells her to say the words the steps stand for, such as a count, one per step. `emotion.sequence` then says whether her voice started it (`voice`) and how long it waited (`waited_ms`), and each `emotion.shown` says whether her voice brought that step (`voice`). The trace has `emotion.sequence`, then an `emotion.shown` per step with its `step` and `at_ms`. A name the library has but the pack cannot draw is skipped with `no_art`. A name known nowhere fails with `unknown_emotion`. Every refused call is traced as `emotion.refused` with its `error`. |

The declared schema of `save_emote` takes `emote` as a plain object, and its description carries the rotation
conventions. The rules come from `list_emotes`, and the screen server checks each one, so the declaration stays
small and the same on every bridge.

Other tool errors are `{"error": code}`: `invalid_arguments` for a malformed call, `unknown_emote` for an unknown
name or version, `builtin_emote` for removing a built-in that has nothing saved, `library_full` (with `"limit": 64`)
for a 65th name, `library_unavailable` before the library is open, and `storage_failed` when the disk refuses. The
refusal reasons are `unsupported`, `bad_name`, `wrong_type`, `missing`, `empty`, `too_long`, `out_of_range`,
`unknown_field`, `too_few`, `too_many`, `must_be_zero`, `not_ascending`, `must_equal_duration`, `unknown_value`,
`unknown_bone`, `unknown_expression` and `too_large`. A key the agent made up shows as `*` in the field when it is
not a plain identifier.

Trace rows:

- `emote.saved`: `{name, version, created, keyframes}`;
- `emote.removed`: `{name, builtin_restored}`;
- `emote.refused`: `{field, reason}`.

As before, `show_emotion` writes `emotion.shown`, `emotion.skipped` and `emotion.cleared`.

## How the agent uses it

The runner's face guidance (`RUNNER_EMOTION_GUIDANCE`) adds:

- When asked for a face or a gesture and no listed emote fits, write a new one with `save_emote`, then show it. Give
  it a plain name and a description that says when to use it.
- When the user comments on an emote ("slower", "wave higher", "less angry"), call `get_emote`, change only what was
  asked, save it and show it again.
- Do not make near-copies: prefer changing an existing emote to adding a second one that does the same thing.

The Live voice still has no function tools, so a request like "make up a dance" reaches the runner as a hand-off.

## Faces from her words

On the GPT-Live (`live`) protocol the voice cannot call `show_emotion` without a hand-off, which costs seconds. So
the bridge picks a fitting face from her own output transcript while she speaks (owner, 2026-12-12). There is no model
call: a small table of English cues maps to built-in faces, and it is conservative, since no face is better than a
wrong one.

| Cue (`cue` in the trace) | Words | Face |
| --- | --- | --- |
| `laugh` | "haha", "hahaha", "hehe" | `laughing` |
| `delight` | "great", "awesome", "wonderful", "fantastic", "amazing", "excellent", "yay", "hooray", "congratulations", "congrats" | `happy` |
| `ponder` | "hm", "hmm", "let me think", "let me see", "let me check", "let's see" | `thinking` |
| `surprise` | "wow", "whoa", "oh!", "really?", "no way!" | `surprised` |
| `sorrow` | "sorry", "unfortunately", "sadly", "oh no" | `sad` |

- A cue is read only once its last word is whole, and a phrase only within one clause. A word with a capital letter
  inside a sentence is a name ("Great Britain") and never cues, nor does a word joined to the next by a hyphen
  ("great-grandmother"), a `delight` or `sorrow` word after a negation ("not great", "isn't sorry"), "Sorry?" or the
  "hmm" of "mm-hmm". A bare "!" cues nothing.
- **Timing.** The face shows when the cue's words are heard, not when the text arrives, on the captions' playout clock
  (the Echo's hand-offs, as for lip sync). The cue's place is its utterance's first audio frame plus the characters
  before it at 67 ms a character, the captions' default speaking rate. A cue whose words are never heard, such as one
  past the end of its reply's audio or cut by a barge-in, shows nothing; one heard more than 1 s late is skipped.
- **Hold.** A face stays 2 s, then the screen returns to what the call is doing; the next auto face comes at least
  2 s after the last one. A barge-in ends the auto face at once.
- **Precedence.** A face asked for with `show_emotion` (by the runner or the screen) wins: while it is up no auto face
  covers it, and it replaces an auto face at once. A face the active pack cannot draw is skipped (`no_art`), as for
  `show_emotion`.
- **Setting.** `[screen] faces_from_transcript`, default `true`
  ([configuration](configuration.md)). It never runs on the `realtime` protocol, whose voice shows faces itself.
- **Trace.** `emotion.auto` `{name, cue}` for a face shown, and `emotion.auto_skipped` `{name, cue, reason}` with
  `reason` `rate`, `late`, `no_art`, `explicit` (a face asked for is up) or `screen_busy` (mute or a card covers the
  face). Her words never reach the trace.

## Testing it

- **Device-free.** Rust tests cover validation (every rule above, with the refused field) and the library on disk
  (versions, the cap of 10, atomic writes, built-in override and restore). They also cover the tools' results and
  trace rows, and `show_emotion` drawing a library name only under a VRM pack. The page's tests sample definitions
  at fixed times with a fake clock: easing, channel holds, loop and hold, blend in and out. They also check the
  rotation table against a generated test model, and that every built-in gesture and idle variation keeps its
  hands inside the bust frame, idle, speaking and listening. Lip sync is checked to open the mouth under every
  built-in emote on VRM 0.x and 1.0, and the idle variations on a fake clock (only idle, the interval, no repeat,
  the cut).
- **On the Echo** (a VRM pack pushed locally): ask the agent to make up a new emote and show it, then ask it to
  change one thing about it. The trace must show `emote.saved` version 1, `emotion.shown`, `emote.saved` version 2
  and `emotion.shown`, and the Ring camera must see the movement change.

### Measured on the Echo (2026-12-08)

The cycle above passed on dev.8 (3598dd38) with a VRM pack. The requests came from Port OS text starts on the
`realtime` Live protocol.

1. **Make.** Asked for "a cheerful wave, called wave hello". The runner called `list_emotes`, then `save_emote` with
   9 keyframes (`emote.saved wave_hello`, version 1, `created: true`), then `show_emotion`. The voice answered.
2. **Change.** Told "too slow and too low". The runner called `get_emote`, `list_emotes` and `get_emote` again. It
   then saved version 2 (`created: false`) and showed it.
   - It changed only the two things asked. It shortened the emote from 3200 to 2070 ms, with a stroke every 180 ms
     instead of every 300.
   - It raised `rightUpperArm` z from −18 to −42 and kept every other channel.
3. **Show again.** A screen recording showed the hand raised above the head, waving faster, then lowering.

Each delegation took 10–15 s, almost all of it the runner writing the definition. The tools themselves took at most
16 ms. Versions 1 and 2 both stay in the library.

The same cycle also passed on the GPT-Live (`live`) protocol:

- **Spoken, dev.8 with a VRM pack.** Asked through the Ring speaker to make a wave and then to make it "too slow and
  too low, change it". The voice handed off each request to the runner.
  - First request: the runner called `list_emotes`, `save_emote` and `show_emotion`.
  - Second request: it called `get_emote`, `save_emote` and `show_emotion`.
  - The new version shortened the emote from 2900 to 1900 ms and raised `rightUpperArm` z from 33 to −22.
- **Text starts, dev.17 with the dots pack.** Since #591, a `live` text start first runs as an agent turn with tools
  (`call.text_sent via=agent_turn`), and then the voice speaks the answer.
  - The make and change requests saved a new emote, version 1 (`created: true`), then version 2.
  - Under dots, `show_emotion` traces `emotion.skipped` with reason `no_art`, as designed: library emotes play only
    under a VRM pack.
  - Each request takes about 10 s more before the voice starts.
