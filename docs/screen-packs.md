---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 19
status: implemented; downloadable bridge-rendered layouts and characters
---

# Screen packs

For a first pack, follow [Create and install a screen pack](create-screen-pack.md).

Screen packs are downloadable layout and character data for the bridge's screen page.
The bridge owns their installation and rendering. No pack code or character art belongs
in hassmic or the echo-screen APK.

## Download configuration

`[screen] packs` defaults to an empty list, preserving existing configurations.
Each entry has exactly two required string fields: `url` and `sha256`.
The URL must use HTTPS without inline credentials, whitespace, backslashes or a fragment.
The digest must contain exactly 64 hexadecimal digits; uppercase digits are accepted.
Nonempty downloads require an absolute `[home] dir`.

```toml
[screen]
pairing_token_file = "private/screen-pairing.txt"
packs = []
```

A release pack will use a URL ending in `<name>-<version>.screenpack.tar.gz`.
Its digest pins the archive bytes. A placeholder digest never bypasses verification.
Parsing this configuration performs no downloads and does not open credential
files or create a home. Running the bridge installs configured archives serially
in the background. Each completion records `screen.pack_download` with a safe
installed identity or fixed failure reason in the bridge trace. Configured and
interactive downloads share one serial worker. The catalog exposes safe job
status, available through Settings > Load screen packs.

### Stage reports

The paired page says what its pack stage did. It posts each change to `/_screen/stage` with its
pairing token, and the bridge writes it as one `screen.stage` trace row. `stage` is `requested`
(a face was asked for), `revealed` (the clip is in view), `held` (a rising face stopped on its
peak, `at_ms` into the clip) or `failed`. A failed row has a `reason`: `play` (the clip would
not play), `error` (a media error, with its code as `detail`), `source` or `still`. The page then
drops the pack. Each row also carries `frame`, the state the page shows, `showing`, the pack
state on the stage, and `clip`, the pack file name. A face also carries `part`, `rise` or `fall`.
The rows hold only fixed words, file names and numbers. The server refuses anything else, and it
answers 503 while the bridge has 16 reports unread. A face that holds reads `requested`,
`revealed` and `held` for its rising clip, then nothing more until it falls. A VRM character
reports each emote it draws as `revealed` with `emote`, the emote's name, and `at_ms`, the time
from the page being asked for it to the first frame drawn with it. An emote the library lacks
draws nothing and reports nothing.

A held face is never a paused clip. From its peak the rising clip plays on, looping 150 ms
either side of it, so the face is drawn as any playing state is. The clip the face replaced
lets go of its media. On the device, a paused `<video>`, and a canvas over one, showed the frame
of an older clip, while playing clips showed. The fall starts on the peak, and the loop stops
when the fall is in view. Under reduced motion the face stands still as its peak frame drawn on
a canvas, the pose. The `held` row says how the face holds:

- `mode` is `loop`, between `from_ms` and `to_ms` of the clip.
- `time_ms`, `ready_state` and `paused`: the rising clip when it reached its peak.
- `pose`, `face` and `other`: how the pose, the rising clip and the stage's other clip are
  drawn. Each gives `hidden`, the computed `display` and `visibility`, `opacity` as a
  percentage and, for a clip still loaded, the `clip`.

A new clip plays in a new `<video>` that takes the place of the one before last. On the device a
held face reported as shown and playing while the screen kept the idle clip's frame, so no
element carries one clip's picture into the next. A loop's replay keeps the element that last
played it, and is not traced again: a minute of idle is one `revealed` row. After each hold and
each failed clip, two `layers` rows say what paints. `probe` is `point` for every element at the face's centre,
topmost first, at `point_x` and `point_y`. It is `media` for every video, image, canvas and
background image in the document. Each layer gives the `tag`, a `name` (the id, or up to three
classes), the `file` it shows as a base name, the computed `z`, `opacity`, `visibility` and
`display`, its box in whole pixels (`x`, `y`, `w`, `h`) and, for a video, `paused` and `time_ms`.
A row holds at most 16 layers and stays under 3584 bytes; `dropped` counts the rest. `page_id`, a
random number per page load, and `visibility_state` tell two pages apart.

The configured and Advanced installers require `codex.ca_file` and trust only
those PEM roots. The gallery uses the configured bundle if present and the
system roots otherwise. The installers disable
proxy use, retries and HTTP downgrade, permits at most three HTTPS redirects and
bounds each operation to 60 seconds. Missing or unreadable roots fail the download
without stopping the bridge. A sha256 mismatch is refused before archive parsing
or extracted writes. The compressed download is a temporary file, removed after use.

Installation refuses absolute paths, empty/dot/dotdot components, backslashes,
links, devices, FIFOs, GNU/PAX extensions, sparse entries and duplicate names.
Limits are 65 MiB compressed, 64 MiB expanded regular-file payload, 64 files
including `pack.json`, 8 MiB per WebM/MP4 clip and 48 MiB for a VRM model. Tar headers and
padding have their own bounded decoding budget. Only json/css/png/webp/webm/mp4/vrm files are
accepted; a model over its limit fails as `model_size_limit`. Validation stages files under `screens` before an atomic directory
rename to `<home>/screens/<name>@<version>/`; an existing conflicting identity is
retained. Paired installation is available from the settings panel.
Omitting selection uses the newest installed `default`, then the newest legacy `template`, then the built-in look.

## Paired controls

Open **Settings > Screen packs** to search the latest release by pack name or
version and see its preview and license. The bridge serves those previews to
the paired screen. Choose **Install** on a card to download its archive, verify
the release digest, and switch to that version without restarting the bridge.
The gallery marks the selected version **Active** after the setting is saved.
A checksum mismatch keeps the current appearance. If the release is
unreachable, use **Open Wi-Fi settings**, then **Retry**. Older releases may
have no gallery index.

Choose **Load screen packs** to manage installed packs. This explicit request keeps a
pack-hosting failure independent of conversation settings. The panel lists valid
installed identities and their authenticated rest previews (layout-only packs have
no preview). Select **Disable screen packs** or an installed pack,
then **Use screen pack** to save through the existing settings owner. Pack saves
require no restart and update the page without navigation.
While Settings covers the presentation, its catalog and preview reads take
priority. Appearance refreshes coalesce until **Back** exposes the presentation;
the saved selection takes effect then, without another save or reload event.

**Add from URL** requires an HTTPS URL and exactly 64 hexadecimal SHA-256 digits.
**Download pack** queues a background job; it does not wait for the download.
Use **Refresh packs** to read queued/downloading/installed/failed statuses and safe
failure categories. There is no automatic retry or polling. Failed requests keep
entered values; a queued request clears its URL/digest. Back, Escape and unload
cancel the panel's request, and an uncertain response asks the user to reopen and
check before saving again. Pairing failures request reopening the paired screen.

While a request is pending, editing and submission controls are disabled; Back
remains available. Completion restores keyboard focus to the initiating control,
or **Refresh packs** when saving replaces the selection form. Tab moves through
the native pack selector and submission controls. A failed preview displays
**Preview unavailable** without preventing selection. If the saved pack is
unavailable, the panel reports that the built-in appearance is being used.

## Authenticated pack files

Once the bridge mounts its home-backed installer (including an empty download
list), `GET /screen-packs/v1/<pack>/<file>?token=<pairing-token>` serves installed
data. `<pack>` is an exact local name or `name@version`; nested file paths use
normalized ASCII components. Percent-encoded path aliases are refused. The same
pairing admission as `/events` applies before disk access and again before a
response is returned; revoked tokens cannot read pack data.

Every read revalidates the whole editable pack, references, CSS and size/file
limits. Invalid packs, identity mismatches, symlinks, hardlinks and special
files return an empty 404. Missing pack hosting returns 503. Concurrent file,
catalog and selection reads wait in FIFO order for one foreground disk reader per server,
outside the async executor. The existing 128 HTTP/1 connection limit bounds
waiting handlers; no extra reader or retry is created. Disconnect/shutdown
cancels pending admission, and drain refuses queued work. Only
json/css/png/webp/webm/mp4/vrm are served (a `.vrm` model as `model/gltf-binary`), with exact MIME types and
`nosniff`, `no-store`, `no-referrer` headers. Single byte ranges support explicit
start/end, open end and suffix forms; malformed, multiple or unsatisfiable
ranges return 416 with `Content-Range: bytes */<total>`.

CSS is served with selectors scoped to `.screen-pack`. Validated image
references are rooted at this pack and acquire the encoded pairing token;
authors never include credentials in their stylesheet. These rewritten bytes
are the representation used for CSS ranges.

## Pack data validation

`pack.json` requires `format: 1`, `name`, `version`, and at least one of `layout`
and `character`. Unknown fields are refused. A character requires a PNG/WebP
`rest` file; states contain `clip` and optional `enter`/`exit` clips, each with
`mode` (`loop` or `once`) and at least one role-matching `webm`/`mp4` file.
All references must resolve to normalized relative files in the same pack.
Future `wake`, `dnd`, `timer` and `call` states validate but have no contract state
yet. Emote names have 1–128 characters. An emote clip may carry an optional `peak`: the second of the
clip its face holds, a number of at least 0. Only emotes take it; a state, `enter` or `exit` clip with a
`peak` is refused. A peak past the clip's end holds the last frame.

```json
"emotes": {"angry": {"webm": "face-angry.webm", "mode": "once", "peak": 0.9}}
```

A character may instead be a VRM model that the page animates itself
([ADR 0054](adr/0054-vrm-character-agent-emotes.md)): `vrm` names an in-pack `.vrm` file of at most
48 MiB that starts with the glTF binary magic (`glTF`). It still needs its `rest` still, which shows
while the model loads, and it takes no `states`, `emotes` or `mouth`: the model plays the states and
every [emote the agent writes](emotes.md), and its own blend shapes move the mouth. A VRM character
with any of those is refused.

```json
"character": {"rest": "rest.png", "vrm": "character.vrm"}
```

A character may also be a script character in Port OS's character pack format, as Claudia is:
`script` names an in-pack `character.json` (`format: 1`, `kind: "script"`, an `entry` script, a
`frame`, `states` with at least `idle`, optional `gestures`, and `assets` naming each file's size
and SHA-256, which must match). It takes no `vrm`, `states`, `emotes` or `mouth` of its own: the
page maps the screen's states, emotes and voice onto the definition's. A pack may carry a `.js`
file only when its SHA-256 is one the bridge was built to trust (`packs/manifest/script.rs`,
tied to `release/claudia.json` by a test), so no archive brings code of its own. A pack whose
art is not under this repository's licence names it in `license` (an SPDX expression or
`LicenseRef-…`) and its notice in `notice`, an in-pack `.txt` file.

```json
{"format": 1, "name": "claudia", "version": "0.1.0", "license": "LicenseRef-Claudia-Art",
 "notice": "NOTICE.txt", "character": {"rest": "poster.png", "script": "character.json"}}
```

The page loads the entry once, mounts it in the stage's character viewport (the whole page, or
its left 60% on a page wider than 5:4, so the setup card and side tiles keep the right) and shows
the rest still where the first frame will be until the script reports it drawn. It sends the
screen's state through the definition's `states`: idle as `idle`; wake, connecting, listening
and approval as `listening`; thinking, speaking and error as themselves; muted as `idle`; a
screen that cannot talk yet (setup before Wi-Fi or ChatGPT) as `asleep`, greyed as every stage
is; and `waking` on the way out of `asleep` to anything but speaking. Thinking and speaking
settle as a VRM figure's do. An emote is the gesture of that name in `gestures`, or none; the
voice's mouth shapes open her mouth (closed 0, half 0.35, open 0.85, vowels 0.45–0.8).

A clip character may carry a `mouth` set for [lip sync](#lip-sync): PNG/WebP stills
`closed`, `half` and `open`, all three required, and any of the optional vowel
stills `a`, `i`, `u`, `e`, `o`. Each still is the whole character at the size of
the clips, with only the mouth different. Unknown keys are refused. A pack
without a `mouth` set is unchanged.

```json
"mouth": {"closed": "rest.png", "half": "mouth-half.png", "open": "mouth-open.png", "a": "mouth-a.png"}
```

Layouts require a percent viewport `safe_area` (`x`, `y`, `width`, `height`),
`slots` (optional `clock`, `date`, `status`, `link_code`, `approval`, `error`) and
`stage` (`anchor: {x,y}`, positive `scale` up to 2, `background: #RRGGBB`).
Areas must fit the viewport. Slots have percent `x`/`y`, optional `color` and
`font_scale` from 0.5 to 2. An optional `css` references an in-pack stylesheet.
A card's text (`approval`, `error`) is at least 20 px, with or without
`font_scale`. The `link_code` slot and `.pack-link-code` are still accepted but no
longer used: the link code shows on the page's own side card, the one ChatGPT's
sign-in uses, with the face beside it. While a card would run into the clock or date, both are hidden. A
finished sign-in's line that would cross the character (the rest still's opaque
pixels) moves beside it, on the `status` slot's side and at its height.

The CSS grammar accepts only `.pack-clock`, `.pack-date`, `.pack-status`,
`.pack-link-code`, `.pack-approval`, `.pack-error` and `.pack-stage`, including
comma-separated lists. Allowed declarations are six-digit hex `color`,
`background-color`, `border-color`; `background-image: url(local.png)` (or WebP);
`font-weight` (normal, bold, 400–700 in hundreds); `text-align` (left/center/right);
`opacity` (0–1); `font-size`, `border-radius`, `border-width`, `padding`, `gap`
(one nonnegative value up to 100 with px/rem/em/%); and `text-shadow` (one or two
comma-separated shadows, each `<x>px <y>px [<blur>px] <colour>` with offsets from
-16 to 16, blur from 0 to 16 and the colour `#RRGGBB` or `rgba(r, g, b, a)`).
Unsupported properties,
selectors, comments, escapes, at-rules, expressions and remote/data URLs fail
closed. All CSS files are checked, including unreferenced ones. Serving will
scope selectors and rewrite validated URLs with pairing admission; raw pack CSS
is never part of the built-in page.

## Sparse selection settings

The optional root `screen_pack` key in `<home>/settings.toml` selects a pack:

```toml
screen_pack = "template@0.1.0"

[voice]
session_listen_enabled = true
```

- Omitted: choose the newest installed `claudia`, then the newest `default`, then the newest
  `template`, then the built-in page. An install that already chose a pack keeps it.
- Empty string: explicitly disable packs.
- A bare name: select an exact local name, with `default` and `template` reserved for automatic
  default pack resolution.
- `name@version`: select an exact installed version.

Names start with a lowercase ASCII letter, contain only lowercase letters, digits and
hyphens, and have at most 48 characters. Versions have three nonempty decimal components
and an optional prerelease made of dot-separated nonempty ASCII alphanumeric components.
Paths, separators, extra `@` characters and build suffixes are rejected.

The bridge's existing settings writer preserves this key across voice or cap changes.
Selection-only persistence does not request a voice restart. Existing voice and cap
changes retain their restart behavior. Invalid settings reject the entire overlay and
retain the validated base with a safe diagnostic. Before rolling back to a bridge with
the older strict settings parser, remove the root `screen_pack` key.

## Catalog and selection API

`GET /screen-packs/v1?token=<pairing-token>` lists only validated packs. Hidden
staging directories and digest metadata are omitted. Bad manifests, mismatched
directory identities, unsafe files and missing references are omitted too.
Entries contain `id`, `name`, `version`, `manifest_url` and `rest_url`, and `vrm_url` for a VRM
character; URLs are relative to the screen server and contain no token. Append the pairing token
when requesting a manifest or preview. A layout-only pack has `rest_url: null`.

The snapshot's `active` is resolved from the existing settings owner's accepted
overlay. Omitted selection prefers `default` and falls back to legacy `template`. Within either name
automatic selection chooses the highest installed version, comparing release components numerically,
then prerelease identifiers (numeric before alphabetic, stable after prerelease).
Equal versions use the directory identity as a deterministic lexical tie break.
Other bare names select only an exact local directory. Invalid persisted choices
return `active: null` and `warning: "invalid_selection"`; an empty selection has
no warning. Catalog reads revalidate local data without restarting the bridge.

`POST /screen-packs/v1/selection?token=<pairing-token>` accepts JSON:

```json
{"version": 1, "screen_pack": "template"}
```

An empty `screen_pack` selects the built-in look. Unknown identities return 422
with `{"version":1,"reason":"invalid_selection"}` and preserve the accepted
choice. Valid choices use the same atomic 0600 settings writer as voice settings,
preserving sparse siblings and existing pending voice restart status. Selection
alone never requests a voice restart. Persistence errors use the existing fixed
settings diagnostic and retain the prior accepted choice on pre-rename failure.

Both routes require pairing admission and refuse a supplied foreign Origin.
Selection requires `application/json`, a version-1 object with exactly the two
fields above, and a body of at most 65536 bytes. Revocation, cancellation and
shutdown are checked again before the settings host commits a request. A missing
pack root or settings host returns 503.

## Interactive installation

`POST /screen-packs/v1/install?token=<pairing-token>` accepts an
`application/json` object with exactly `version: 1`, `url` and `sha256`.
The URL must be HTTPS without userinfo or fragment; the digest must contain
exactly 64 hexadecimal digits. Invalid inputs return 422 with a fixed
`invalid_url` or `invalid_sha256` reason, without creating a job. Authentication,
Origin, body size and version checks match selection; admission rechecks
revocation and shutdown before queueing work.

A 202 response contains `{"version":1,"job":"1"}`. Poll the catalog's `jobs`
array: each entry contains only `id`, `status` and `reason`. Status is `queued`,
`downloading`, `installed` or `failed`; reason is null or a fixed category such
as `checksum_mismatch`, `tls_failed` or `download_timeout`. Submitted URLs,
digests and local paths never appear in job status. IDs increase within the
server lifetime; history retains at most 32 entries, keeping unfinished work.
At most four interactive jobs may be unfinished at once; saturation returns
503 without creating a job. Configured pins run first on the same worker.
Jobs are transient, with no automatic retry or selection write. A failed job
keeps installed data and the current selection intact. Shutdown cancels active
work, joins validation and discards queued requests.

`POST /screen-packs/v1/archive?token=<pairing-token>&sha256=<digest>` takes the
archive itself as an `application/gzip` body of at most 65 MiB, and answers as
install does: 202 with a job, 422 `invalid_sha256`, 413, 415 or 503. The archive
takes the same checks as a download. echo-setup installs the packs a release
bundle carries this way, over its adb forward (`install/packs.rs`), right after
the bridge starts and before setup takes the screen, so an Echo that never had
Wi-Fi shows its default character. Installing an archive again leaves it as it is.

## Reload notifications

A successful effective selection change publishes one named
`screen-pack-reload` event on the existing authenticated `/events` stream:

```text
event: screen-pack-reload
data: {"version":1,"revision":1,"active":"template@0.1.0"}

```

`active` is the resolved installed identity or null for the built-in look.
Revision increases independently of `ScreenFrame.seq` and is also returned by
catalog snapshots. Saving the same resolved identity (including changing from
`template` to its exact selected version) publishes nothing. Invalid choices,
pre-rename persistence failures and rejected admission leave revision unchanged.
Mounting or reading the catalog emits no event. Reconnecting returns only the
latest ordinary screen frame; fetch the catalog again for current pack state.
Pairing revocation closes both kinds of publication. Slow clients share the
existing bounded queue and are disconnected rather than blocking voice state.

Each newly published configured or interactive installation also emits one
reload, resolved against the settings owner's accepted selection. This includes
installing a pack while the built-in look is selected (`active: null`). The
completion notification precedes the job's `installed` status. Reinstalling
the same pinned identity and failed installations emit nothing. Notifications
use the existing bounded host inbox and recheck revocation and shutdown before
commit; they neither save settings nor request a voice restart.

The home-backed pack owner also watches `settings.toml`: two matching bounded
reads, 250 ms apart, settle an external edit or removal. It accepts at most
64 KiB of regular UTF-8 data and refuses symlinks and special files. The existing
settings owner validates the complete overlay and checks the read's file identity
again at commit, so a newer HTTP save supersedes a stale read. Overload retries
on a later poll rather than creating a queue. Invalid files retain accepted state
and are reconsidered when the file changes. File removal restores overlay defaults.
An effective pack change emits one reload; unchanged selections and the watcher's
observation of an HTTP save emit none. The watcher does not write settings.

Other externally edited values remain pending for the next normal startup;
they appear in the editable settings snapshot but never change running voice
policy or request a restart. A subsequent screen save preserves those accepted
sibling values. Existing restart requests and durability uncertainty remain intact.

The same lifetime also polls validated pack files off the runtime thread, using
that bounded file reader. Two matching observations settle content and file
metadata, so a touch or atomic replacement with identical bytes counts as an edit.
Only changes to the resolved active pack emit a reload; inactive edits do not.
An invalid active pack falls back to the built-in look and restoration reloads it.
Selection, installation and settled file observation share publication identity,
so an installation seen by the watcher emits one event. Shutdown joins reads;
revocation and draining still refuse final publication. Watching never writes
settings or requests a restart.

## Page playback and layout

The paired home-backed page reads the catalog on startup and SSE reconnect,
and refreshes it on `screen-pack-reload`. It derives authenticated same-origin
file URLs from the selected identity, cancels superseded reads, and changes the
look without navigating or changing the ordinary screen-frame sequence. Invalid
or unavailable packs restore the built-in presentation.

Ready selects `idle`, Connected selects `wake`, and LinkCode selects `setup`.
Both `open_ai_relink` and `open_ai_signin` select `disabled` immediately. A pack without a
`disabled` clip shows its rest still dimmed and desaturated until sign-in completes. Other current
states select the same lowercase name. Missing states use `idle`, then the rest
still. An Emotion name the pack has no emote for leaves the face as it was,
with no text (owner, 2026-12-04). A known emote plays from rest to its peak
and holds that frame while the bridge shows the face: `peak` when the pack
names one, else the clip's midpoint. A repeated Emotion frame keeps holding.
When the face ends, the rest of the clip plays back to rest and the page
settles into the state that replaced it. Listening, Error, Approval, Muted, setup and
disabled cut it at once. Reduced motion shows the peak frame still (owner,
2026-12-04: "not seeing the angry face drawn at all"). State clips with
`mode: once` return
to rest after completion. Enter and exit clips play once. Every clip must begin
and end at the same rest pose; loop clips must join seamlessly.

Two muted inline videos share one stage. The old video stays visible while the
next loads; the page reveals the next video on its first decoded frame. Every
state change cuts at once, without waiting for the current clip's end. When the
character's bright pixels sit in a different place in the next clip, the new
video glides from the old position (240 ms) while the old one fades out, so a
cut never jumps. Superseded media callbacks cannot advance newer clips.
VP9-capable browsers choose WebM; otherwise they choose MP4. Reduced-motion
preference applies states at once with no glide.

Connected (the open session while she is not speaking) plays the `wake` state
when a pack has one, else the `listening` state, else `idle`: a session that
is open shows listening before the reply, in its gaps and after it, until the
session closes with Ready. Speaking follows the bridge, which publishes Speaking
while reply audio plays and Connected in the gaps. The page debounces it in one
place: Speaking starts 100 ms after it arrives, and the mouth keeps moving
through gaps shorter than 500 ms; a longer silence closes it once. Listening,
Error, Approval, Muted, setup and disabled end Speaking at once. Thinking, which the bridge
publishes while the runner works, starts 400 ms after it arrives, so work that
ends sooner never shows it (owner, 2026-12-04). A pack draws it with its
`thinking` state: an `enter` clip that eases in from rest, a loop that holds,
and an `exit` clip that eases back to rest.

### VRM characters

A pack whose `character` names a `vrm` model draws a live character instead of
clips ([ADR 0054](adr/0054-vrm-character-agent-emotes.md)). The page then loads
`/vrm.js` from the screen server, once: three.js and the runtime live in that
chunk, so a clip pack never fetches them and `screen.js` stays as it was. The
rest still fills the stage until the model draws its first frame, and again if
WebGL, the chunk or the model fails; the stage reports `revealed` or
`failed` with the reason `script`, `webgl`, `model`, `render` or
`context`. Changing packs disposes the model and its WebGL context.

Without a `layout`, a VRM pack's stage fills the page; a layout's `stage` still
places it. The camera frames a VTuber bust, measured in torso lengths (head
bone to hips) from the head bone when the model loads: the top edge is 0.53
above it, a little room over the hair, and the bottom edge 0.55 below it,
across the upper chest, so the head is big and the eyes sit about a third of
the way down. On a stage at least 1.25 times wider than tall, the figure's
centre stands at 30% of the width, as the portrait packs draw theirs, so the
right side stays free for the clock, the date and cards. On a narrower stage
it is centred and the frame is at least one torso wide, which keeps the
shoulders in. Gestures raise the hands by her face or shoulder, so every hand
stays in this frame. Draw the rest still the same way, at the page's 16:10, so
the first frame does not jump.

A model may instead carry authored poses in its scene's `portosMotion` extras
(the portrait player): up to 24 labelled poses, a rest pose and a `frame`, the
height, width and centre the camera fits. An emote whose name is a pose's label
plays that pose; `aliases` (at most 64) names other emotes and the pose each
plays, such as `"happy": "cheer"`, so the built-in faces and gestures move a
figure that has no hands for them. A reached pose holds at least 1.6 s before
it eases back, and a looping emote's pose holds for the whole show.

The runtime loads VRM 1.0 and 0.x models with MToon materials and spring bones
and animates them in layers on one clock: breathing, sway and fidgets, the
state's pose, blinks, saccades and gaze, the mouth, two hand gestures (a hand at
the collar while thinking, a hand over the mouth while muted), a bounce, and
the agent's emotes over all of them. Like a VTuber she is never quite still:
the sway is a little larger than a person's, the spine follows the head's sway
by 0.35 s at 30% of its size, and the breath lifts the chest, shoulders and the
whole figure (0.004 torso). The bounce is a set of damped springs integrated in
closed form, so it moves the same at 10, 20 or 30 frames a second. While she
speaks, each syllable of the lip sync (the mouth opening 0.3 past its last low
point, at most one per 250 ms) kicks a bob of about 0.004 torso and a nod of
about 0.4°, the voice's loudness lifts her about 0.002 torso, and a wide-open
syllable now and then tilts the head about 1°, alternating sides, at most once
every 1.5 s. The owner found the first cut "way too bouncy" while she talks
(2026-12-08): it bobbed three times and nodded and tilted twice as much, at
up to one syllable per 120 ms. Entering listening leans her in about 0.03 rad
past the pose and back. Idle, a small bounce (about 0.004 torso) and a head tilt come every
2.5 to 5.5 s. A cheerful emote starts with a hop of about 0.025 torso, after a
90 ms crouch, with at most 3% squash and 2% stretch about the hips: `happy`,
`laughing` (then giggles every 280 ms), `surprised` (no crouch), `wave`,
`thumbs_up`, and an agent emote whose name starts with one of them and `_`.
Sleeping and the error faint only breathe, at 60%. Hair and skirts swing on the
model's own spring bones. Listening keeps the mouth closed: it never uses
`surprised`, which opens a VRoid mouth, and both listening and thinking shut the
lips with VRoid's `Fcl_MTH_Neutral` morph until she speaks (a VRoid face rests
with them a little apart). Thinking looks pensive: eyes lowered aside under
heavier lids, and the inner brows raised by the brow-only morph `Fcl_BRW_Sorrow`
(not `sad`, which opens the mouth too). Each pack state takes a pose, eased in
with critically damped springs: `idle` the idle pose; `wake`, `connecting`,
`listening` and `approval` listening; `thinking`, `speaking`, `muted` and
`error` their own poses (error is a comic faint); `disabled` sleeping. The same
debounce as clips applies: Speaking after 100 ms and through gaps under 500 ms,
Thinking after 400 ms. The character draws at most 30 frames a second while she
speaks or plays an emote, 10 while she sleeps and 20 otherwise, and none while
Settings covers the stage. Disabled greys the stage as it does a clip pack's
rest still.

An Echo that reports 1 GB of memory (`navigator.deviceMemory` at most 1, the
Echo Show 5 2nd gen) draws her lean: at most 15 frames a second while she
speaks or plays an emote, 5 while she sleeps and 10 otherwise; every image of
the model scaled to at most 1024 pixels on its longer edge as it loads; and the
portrait's contact pass without multisampling. On every Echo each image is
uploaded once the model loads and its decoded copy is let go. The mouth follows
the voice's timeline between frames, so 15 frames a second show the same mouth
that 60 would at that moment. The caps live in `web/screen/src/vrm/budget/budget.ts`.
The canvas reports `data-budget="lean"` or `"full"`.

An Emotion frame is always the character's: the page fetches
`/emotes/v1/{name}` with its pairing and plays the definition while the frame
lasts ([emotes](emotes.md)). An emote the library lacks, or one that fails to
load, leaves the state pose. The mouth follows the same `mouth` samples as a
mouth set: each still's shape becomes the model's `aa`, `ih`, `ou`, `ee`
or `oh` weight, eased open and closed.

## Lip sync

A pack with a `mouth` set moves its mouth with the voice instead of playing a
fixed speaking loop. A pack without one keeps its speaking clip and ignores the
samples.

The bridge measures each 20 ms frame of reply audio as it hands the frame to the
Echo: an openness from 0 to 100 (loudness over a noise floor, opening fast and
closing slower) and a vowel (`a`, `i`, `u`, `e`, `o` or `none`) from the two
strongest resonances of the frame. It is plain arithmetic on the PCM the bridge
already holds: no model, no extra dependency.

Each sample is stamped with the time its sound will be heard: the frame's place
in the Echo's queue plus `[screen] mouth_delay_ms` (40 ms by default, at most
1000). The Echo plays a frame about 85 ms after its place in the queue and the
page draws a still about 35 ms after it is due, so 40 puts the picture about
15 ms ahead of the sound, the side the eye forgives. Samples leave in small
batches, at most five (100 ms), as a named `mouth` event on `/events`:

```text
event: mouth
data: {"sent_ms":1180,"samples":[{"at_ms":1300,"open":70,"vowel":"a"}]}

```

Both times are milliseconds on the bridge's monotonic clock. The page learns the
difference between that clock and its own from the quickest batch it has seen,
and shows each sample when its `at_ms` comes, not when it arrives. The schema is
[`mouth_batch.json`](../schemas/screen/mouth_batch.json).

Only a stream opened with `mouth=1` in its query gets these events; the page asks
for them when the screen server has pack hosting. They never consume
`ScreenFrame.seq` and are never replayed on reconnect. Sending never waits: a
batch goes only to a client with most of its queue free, a busy screen server or
a slow page loses the batch, and audio delivery is not delayed either way. While
no stream has asked, the bridge analyses nothing.

The page decodes every mouth still before the pack shows. While the pack is
speaking, the still for the sample due now covers the speaking clip: under 10
the `closed` still; a vowel still when the sample names a vowel the pack has and
openness is at least 30; otherwise `half`, or `open` from 55. With no sample for
150 ms the mouth shuts. The speaking clip stays on the stage until the next
clip's first frame is ready, so the shut mouth stays over it until then: through
a pause between words, where samples still move it, and after any other state,
which shuts it at once. A stage that shows no other clip uncovers it after 2 s.
Reduced motion shows no mouth stills.

When a reply is cut (a barge-in or a stop word), the bridge drops the samples it
still holds and sends one shut sample stamped now. The page replaces every
queued sample due later with it, so the mouth never moves for sound that was
never played.

Tune `mouth_delay_ms` on the device: raise it when the mouth moves before the
voice, lower it when the mouth trails. Measure it from a recording of the
screen and the sound together, never from the bridge's send times. Each reply's `reply.quality` trace record
carries `lips`: `batches`, `samples`, `dropped` (batches no page took),
`publish_max_ms` (the longest a sample waited from hand-off to being sent),
`lead_min_ms` (the least time a sample was sent ahead of its sound) and `late`
(samples sent at or after their sound).

The page never shows a state name or the Ready message over a pack's face; only
the link code, approval and error cards keep their heading. A known emote is
dismissed by a tap anywhere, with no visible button.

Safe-area coordinates are percentages of the viewport. Slot coordinates are
percentages within that safe area. Clock and date stay on screen in every state;
the clock updates once a second. Their slot `x` is the line their `text-align`
anchors to, so centred text centres on `x`. A clock or date without a slot, as in
every pack without a `layout` (a VRM pack, for one), sits in the bottom right
corner on the gear's right edge, right-aligned, the time over the date. That
keeps them clear of a face drawn left of centre on the Show 5 and the Show 8. Card slots right of the stage, or in
the right half over a full-page stage, are fitted to the right edge. Action
feedback floats at the top centre, between the corners, and neither takes
layout space. The stage anchor is its center within the safe area;
scale 1 occupies half its width and height. Text is clamped inside the area,
with oversized cards scrollable and native approval controls retained. Character
only packs keep default positions; layout only packs retain built-in content.
Pack CSS is scoped to this presentation, never to Settings.

## Generate the template and release asset

On Linux with Python 3 and ffmpeg (libvpx-vp9 and libx264 enabled):

```sh
pack_root=$(mktemp -d)
sh scripts/make-template-screenpack.sh --version 0.3.0 --name default --out "$pack_root/generated"
cd "$pack_root/generated"
sha256sum --check default-0.3.0.screenpack.tar.gz.sha256
```

`--name` is `template` (the default) or `default`; it sets the pack name, the
`name@version` directory and the `name-version.screenpack.tar.gz` archive.

The output directory must not exist. Generation publishes it only after every
file and archive succeeds; failure leaves an existing output untouched. No media,
fonts or artwork are downloaded.

Default 0.3.0 is a big friendly face that fills the page. Its stage is the whole
960 × 600 page (anchor 50/50, scale 2) and its nineteen silent clips are 960 × 600
at 30 fps, one frame pixel per CSS pixel. Two round eyes, each 240 px across,
span 65% of the width; blinks and lids squash the circle vertically and glances
move it. Idle wanders and blinks with no mouth. Once woken (`wake`, listening,
thinking, speaking) a closed mouth sits below the eyes; only speaking opens it.
Listening widens the eyes in cyan, thinking narrows them and looks up, muted
holds two red slits and error narrows them in red-orange. The link code,
approval and error clips draw a smaller face on the left so the card has the
right 40% of the page. Frames are transparent outside the face; nothing covers
the rest still, so no static eyes show behind a glance. The clock and date share
the page's centre line along the bottom (`pack.css` centres them).

Default 0.3.0 has an emote for every `show_emotion` face but `thinking` (its
`thinking` state shows while the runner works), each played once from
rest and back (1.2 to 2.5 s). `happy` lifts the eyes into arcs; `laughing` does
the same with a bouncing open mouth; `love` arcs them in pink with a pulse; `sad`
lowers them in blue under lids that slant down to the outer edge; `angry` narrows
them in red under lids that slant down to the nose, with a tremble; `surprised`
widens them with a round mouth; `confused` squints one eye and widens the other
while they glance; `sleepy` droops them to dim slits; and `wink` closes the right
eye into an arc. Other packs show a `show_emotion` face as a pack emote of the
same name. A pack without that emote keeps its normal face, and the tool reports
the face as skipped (`no_art`). The screen never draws a text face.

Template 0.2.0 draws two glowing eyes in a
transparent still and ten silent 640 × 400 clips at 30 fps. The 16-second idle
loop looks around and blinks. Listening holds a cyan gaze at center, thinking
looks upward, and speaking animates a small mouth. Muted holds two still red
slits, error narrows the eyes in red-orange, and the `happy` emote lifts the eyes
into arcs before returning to rest. At 960 × 600 the stage occupies 696 × 435
pixels, with the clock and date below and native prompts and controls in a
column to its right. Earlier template versions retain their original art and
layout.

WebM uses lossless VP9 with alpha (`yuva420p`, `-auto-alt-ref 0`); MP4 uses H.264
`yuv420p`, CRF 18 and fast-start metadata. MP4 has no alpha: transparent portions
are rendered against the page and stage color `#101827`. Loop endpoints join in
the state's pose so Listening and Muted hold their expression from the first
frame. The `happy` emote returns to the centered idle pose used by `rest.png`.
Keep any new clips silent and within the size limits above.

`make dist DIST_VERSION=0.3.0` generates a separate
`default-0.3.0.screenpack.tar.gz` and adds its exact digest to `SHA256SUMS`. The
runtime archive carries it and Claudia's pack under `screenpacks/`, digested in
`MANIFEST`, and its example config pins no pack (`packs = []`): echo-setup installs
the carried packs, so neither a published release nor a network is needed.
Claudia's art and script are never in this repository. `scripts/package_packs.py`
fetches them unmodified from the repository and commit `release/claudia.json`
names, checks each file against that pin and her `character.json`, and packs them
with her notice's Claudia section (`NOTICE.txt`) and `license:
"LicenseRef-Claudia-Art"`; `ECHO_CLAUDIA_DIR` reads a local checkout of that
commit instead. Moving her to another repository changes only that file.
The runtime archive keeps the pack media separate. Packaging refuses full generated
payloads embedded in the real bridge binary or the built JavaScript. The release
workflow publishes the Default and Companion archives, the carried packs,
`screenpacks.json`, and each pack's archived rest still on tag releases.

### Release a pack without source

A pack built outside this repository reaches the gallery through the carried
list, `release/carried-screenpacks.json`. Each tag release re-hosts the listed
packs, because the bridge accepts only gallery URLs on the index's own release.

1. Upload `<name>-<version>.screenpack.tar.gz` and `<name>-<version>.preview.png`
   to an existing release. The preview must be the archive's rest still, byte
   for byte.
2. Add an entry with `name`, `version`, the archive's `sha256` (lowercase), an
   SPDX `license` and the `source_tag` of that release. Keep entries sorted by
   name. A name may not match another entry or any pack the release ships
   (`default`, `companion` and any pack built from this repository). Remove
   the entry when the pack gains source here.
3. Run `python3 -B tests/test_screenpacks_carry.py` and open a pull request. The
   list holds public URLs and digests only.

The next tag release downloads each entry, refuses a digest, manifest or
preview mismatch, and lists the pack in `screenpacks.json`. Carried archives are
not added to `SHA256SUMS`. To retire a pack, remove its entry; later releases
drop it from the gallery.

For a local installation without device access, place the generated
`template@0.2.0` directory under a fresh bridge home's `screens/` directory, then
start the bridge with that home and open its paired page. With both versions
installed, omitted selection activates 0.2.0. Select `template@0.1.0` or
**Disable screen packs** to roll back without deleting either pack or restarting
the bridge. A download test must serve the generated archive from a
local HTTPS peer trusted exclusively by the configured CA; never use public
release downloads in tests.

## Companion pack

Companion 0.2.3 is an optional cel-shaded character with poses for Echo's screen
states and an emote for every `show_emotion` face but `thinking`, each a generated pose played
once from rest and back in 1.5 s. In Listening, she tilts her head with her mouth closed.
Beside a card (link code, approval, error) she stands left of centre from the
clip's first frame. The idle loop is one slow breath at 10 fps and then a
12-second hold with two blinks; while nothing changes the clip carries no
frames, which keeps the display's idle cost low. The still state poses are
holds too (see [A still pose is a hold](#a-still-pose-is-a-hold)); Listening,
Speaking and the emotes are 30 fps throughout. Her `mouth` set drives
[lip sync](#lip-sync): the neutral frame is the closed mouth, `mouth-half.png`
and `mouth-open.png` the other two, and each vowel drawing under `scripts/packs/companion/art/` is published when it exists.
The clock and date sit bottom right, over the character. Codex image generation
produced an original reference sheet and edited it into the poses and faces
(`scripts/packs/companion/emotes.py` holds the face prompts and reruns them). The checked-in PNGs and their
[generation prompts](../scripts/packs/companion/prompts.md) are the source for
the offline video build.

### Mouth frames change only the mouth

Each generated edit redraws the whole picture, so its hair, clothes and
outlines sit a little off the master's even after the per-edit colour map. A
mouth shape changes every few frames while she speaks, and that drift would
flicker over her whole body. The build therefore composites every mouth frame
(the speaking clip's half and open shapes and each lip-sync still) from the
master:

- The edit's region is data beside the pose table in
  `scripts/packs/companion/render.py`: a feather radius and shapes in master
  pixels (the 1024 × 1536 art), each an ellipse or a rectangle. Companion's
  mouth region is one ellipse around the lips with a 16-pixel feather. Never
  hand-paint a mask.
- Inside a shape the frame is the colour-matched edit; over the feather it
  fades into the master with a smooth step, mixed with premultiplied alpha;
  outside the region every pixel is the master's own, so the difference
  between two mouth frames there is exactly zero.
- Every `mouth-*` drawing needs a region; the build stops on one without.

The state poses (Listening, Thinking and the rest) and the blink stay whole
edits: their head and eye motion is meant. A future pack that adds a frame
played while she speaks gives it a region the same way, sized to what the
frame is meant to change. `tests/test_companion_screen_pack.py`
(`CompanionMasks`, run by `make test-unit-python`) checks that the placed mouth
frames equal the master outside their region, that every two mouth frames agree
there, and that the feather adds at most 12 levels between neighbouring pixels.

### A still pose is a hold

A static state is a hold, not a 30 fps clip. The display decodes and redraws
every frame a clip gives it, whether or not the picture changed: on the Echo a
playing clip costs about 16% of a core with nothing changing and about 3% more
for each frame it shows a second, and the Error screen took about 71% as a
30 fps clip. A state clip whose pose does not move therefore carries a frame
only where the picture changes: the cross-fade at each end, at 30 fps, and the
clip's last frame, so the loop keeps its length. Otherwise one frame is shown
until the next, coded with variable frame timing (`-fps_mode vfr`) like the
idle loop's hold, so the display is given no frame while the pose holds. The
player has a still only for the rest frame and the lip-sync mouths, never for a
state, so a held pose is a short clip rather than an image.

- Companion's held clips are listed in `HELD` in
  `scripts/packs/companion/render.py`: Connecting, Thinking, Muted and the three
  card poses (setup, approval, error). A new state whose pose is still joins
  `HELD`. Listening, Speaking and the emotes move every frame and stay
  30 fps; the idle loop is a breath and a hold.
- A held clip also keeps its second frame. The page reveals a clip on the first
  frame it presents once the clip plays, and without that frame it would be
  the last one, seconds later, with the previous state's clip still in view.
- A held loop costs nothing while it holds, so it can be long: Muted loops every
  10 seconds, like the approval and error cards.
- The MP4 is selected after the background is laid under it, and its frames
  are coded in order (`-bf 0`). Otherwise the MP4 comes out at a constant rate
  with its holds dropped, or lists a shorter length than its frames span.

`tests/test_companion_holds.py` (`CompanionHolds`, run by
`make test-unit-python`) encodes every held clip both ways from the same
frames and decodes both at 30 fps. The 30 fps encodes are built once beside the
shared packs (`scripts/screen_fixture_packs.py`, `companion-continuous/`, keyed
by the same sources plus the test itself), or by the test when
`SCREEN_COMPANION_FIXTURE` stages the held pack: each VP9 frame of the held clip equals the
30 fps clip's frame of that time, each H.264 frame is within 1 mean level of it,
and a held clip codes at most 23 frames. `CompanionPack` checks that every clip
lasts its full length in both codecs. `tests/test_companion_shown.py`
(`CompanionShown`) reads the frames each clip carries without decoding it: the
idle loop codes at most 7 a second, the link code at most 4 and error, approval
and muted at most 2, each from time 0, where every 30 fps clip codes 30. The
pack page unit test `a playing clip arms nothing per frame and has no per-frame
effect` (`web/screen/tests/packs/page.mjs`) checks, under a fake clock, that the
page adds no frame callback, short timer or visual effect of its own while a
clip plays, so the display is given the frames the clip codes.

On Linux with Python 3 and ffmpeg (libvpx-vp9 and libx264 enabled):

```sh
pack_root=$(mktemp -d)
sh scripts/make-companion-screenpack.sh --version 0.2.3 --out "$pack_root/generated"
cd "$pack_root/generated"
sha256sum --check companion-0.2.3.screenpack.tar.gz.sha256
```

For a released build, use the HTTPS URL for
`companion-0.2.3.screenpack.tar.gz` and that file's digest from the same
release's `SHA256SUMS`. Enter both in **Settings > Presentation > Advanced**. After
installation, select **companion 0.2.3**, choose **Use screen pack**, then
choose **Back** to see the new appearance. To roll back, select the installed default pack or **Disable screen packs**,
save with **Use screen pack**, and choose **Back**.

## Local push

On a Linux authoring host with Python 3 and adb:

```sh
sh scripts/echo-screen-pack.sh push "$pack_root/generated/template@0.2.0"
```

Physical device operations belong to the coordinator's authorized T5 procedure.
Worker tests put a recording fake adb on PATH; they never contact a device. The
helper uses adb's existing device selection. It targets the installed bridge
home only:
`/data/local/echo-bridge/home/screens/<name>@<version>/`. A custom bridge home
requires copying validated local data into that home's `screens/` directory
through the operator's own file procedure.

Before any adb call, the helper snapshots bounded regular files and checks the
format-1 schema, references, layout, file caps and the same restricted CSS grammar
documented above. Links, special files and executables are refused. The source
directory must be stable while it is read; transfers consume the private snapshot.
The bridge independently revalidates local data when discovering or serving it.

A private hidden directory under `screens/` holds transfers. An exclusive hidden
lock refuses concurrent helper runs. The staged directory has the final pack
identity as its basename, so toybox `mv -n` can publish it into `screens/`
without nesting it inside a competing pack. The helper refuses existing
identities, including a competing publication during transfer. Use a new version
for replacement. Direct active-file editing remains available through the settled
watcher described above.
Directories are private (0700), files are 0600, and ownership matches the installed
bridge (9999:9999). Symlinked destination ancestors are refused. Transfer and
publication failures remove this helper's staging and lock when adb remains
reachable. If cleanup fails, inspect the final identity, hidden `.push-*` entry
and lock before removing this run's leftovers and retrying. A cleanup failure
after publication may leave a complete pack installed. Leave another helper's
lock in place.

Success prints `screen-pack: pushed <name>@<version>`. An adb failure names the
step and reports a recognized reason from stderr.
For example, `adb transfer failed: Permission denied`.
Other stderr is redacted to protect serial numbers and paths. Cleanup errors
appear separately after any original failure. Push does not write settings or
restart the bridge. Select the installed identity from the paired Settings page. Omitted
selection automatically adopts an installed default or legacy template pack; an explicitly empty
selection keeps the built-in appearance. Select **Disable screen packs** to roll
back without deleting downloaded data.

## Device-free verification

On Linux with the repository's pinned Rust/Node tools, Python 3, OpenSSL, ffmpeg
(VP9 and H.264 encoders), and the pinned Playwright Chromium already provisioned:

```sh
cd web/screen
npm ci --offline
npm test
```

The suite owner builds the screen fixtures and runs the generation command above
once in a fresh temporary directory. The integration journey consumes those
prebuilt artifacts, a fresh home and a local HTTPS archive peer. It follows the
paired controls above: download with the generated digest, refresh, disable,
select the template, refuse a wrong digest, observe a touched clip, and roll back
to **Disable screen packs**. It checks the atomic selection file and native SSE,
fetch and decoded video frames; only the incoming voice states and external
archive peer are controlled. The production settings service reports whether a
restart was requested when the fixture shuts down.

The existing release-helper test entry point exercises the generation/checksum
and local-push instructions with a recording fake adb:

```sh
python3 tests/test_release_kit.py
```

These procedures never contact a device or account. Generated data and temporary
homes are removed after the suite. Hosted Linux evidence belongs in the PR;
independent release-artifact and clean-room checks remain review-owned. Chromium
decoding does not establish physical WebView behavior: device playback remains
coordinator-owned T5 proof.
