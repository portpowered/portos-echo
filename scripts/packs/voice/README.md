# Voice screen packs

The release gallery ships the checked-in Dots 1.7.0, Voice Orb 1.4.0, Meta Muse 1.3.0 and Grok Bot 1.3.0 archives. Each tag gets its own
download URLs and previews from those exact bytes. Keeping each edition frozen
lets an Echo use the same pack identity across releases and encoder upgrades.
The runtime installer uses its existing checksum list. The gallery installer
verifies the archive digest in the release index.

The character sits left of center on a 768 by 448 stage. The clock and date share the 95% right anchor used by portrait-redhair 0.1.4.

Dots and Grok Bot put the date above the clock. Muse uses warm ivory and Voice Orb uses pale blue, both with the date below. Format 1 supports position, color, size and weight. The page supplies the font and the localized time and date strings. Separate AM/PM, custom date styles and layered portraits are proposed in the [screen-pack plan](../../../docs/design/2026-12-02-screen-packs.md).

While the bridge is ready, each avatar breathes on a continuous five-second loop. Dots and Muse keep their
eyes closed, Grok narrows its eyes, and the orb dims and expands. Connecting plays a half-second wake
gesture. Listening and speech use the awake poses. A direct jump to listening shows the awake pose immediately.

Dots 1.7.0 shows a still grey plush with crossed eyes while ChatGPT is signed out.
The [review board](codex/idle-disabled.png) compares the sleeping, awake and signed-out poses.

Dots 1.6.0 introduced an awake idle, its `wake` state, which the page shows while a conversation is open and
Dots is not speaking. It is a ten-second loop of a slight breath, one 12 px glance and two blinks at
uneven times. Every `show_emotion` face is an emote of its own: happy, sad, angry, surprised, laughing,
love, confused, sleepy, wink and thinking. Each one leaves the awake rest frame, holds its peak and
returns to the same frame, so it plays from the default position like a short GIF. The `thinking`
state, shown while the runner works, eases in, holds an upward glance and eases back out. These clips
run at 12 fps and draw each frame from the master in `dots_faces.py`, which paints the features
on the master's fur and reuses the master's own eye. The keyed poses are in `dots_clips.py`. Codex
designed the motion and reviewed three rounds of contact sheets from `dots_review.py`. Its prompts
are in [codex/](codex/). `tests/test_dots_faces.py` checks that each clip starts and ends on the rest
frame.

The [pose sheets](sheets/) show exhale, inhale, half-awake and listening. Their timing reference was the
[desk assistant Short](https://www.youtube.com/shorts/HSPuU272384), especially the resting lids near 54 seconds
and alert eyes near 10 seconds. Render each frame from the same master to keep the face and background stable.
Muse breathes through the plush body alone. The PNG supplies the neutral pose and gallery preview. The characters move at 8 fps while active, and use three frames
over ten seconds for a held pose. Setup, approval and error shift the artwork to
the left of the native prompt. Each pack has a speaking loop and eight
audio-driven stills. The bridge selects closed, half or open from reply amplitude
and can select A, I, U, E or O when it recognizes a vowel. Listening animates
while the microphone is open. Its motion follows session state.

To author a new edition, update the version in build.py and run the following
on Linux with Pillow, NumPy and ffmpeg with VP9 and H.264 encoders.

```sh
python3 scripts/packs/voice/build.py /tmp/voice-pack-edition
```

Review and copy the new archives here, then update the shipped filenames in
release/carried-screenpacks.json with the source tag and archive digest.

The built-in image generator used the central character in the [supplied banner](https://pinggy.io/images/use_openai_dots_as_chief_of_staff/use_openai_dots_as_chief_of_staff_banner.webp) as a visual reference.

> Create a new high quality isolated character render for an Echo screen pack using the small mascot in the exact center of the provided banner as visual reference. Render just that blue beret-wearing dot, clean and crisp enlarged. Match its distinctive irregular rounded four-lobed cloud silhouette, squat asymmetric soft cushion body with no separate head, brilliant saturated azure blue fine short flocked velvety fur, two simple small black vertical oval eyes spaced closely on the upper third and a wide slightly tilted matte-black French beret perched to the left with a tiny stem. Soft directional studio light, dimensional softly shaded lower lobes. Mouthless clean face for later animated speech compositing. Entire isolated character front view with both eyes visible evenly, no feet arms leaves or other props. No banner text logos diagrams or floor. Transparent background, generous clear margin, subject fills most of square frame.


## Meta Muse and Grok Bot

Muse uses the supplied cream plush reference and Grok Bot uses the idle avatar in the
[Grok Bot motion system](https://grok.com/news/designing-grok-bot). The built-in image
generator produced the master layers below. The renderer draws Muse's mouth and changes
Grok Bot's eye shapes with the reply. It composites every frame onto opaque navy RGB
before encoding. To render just these editions, pass `--pack meta-muse --pack grok-bot`
after the output directory.

**Muse prompt**

> Re-render this exact cream Meta Muse plush character alone as a polished front-facing full-body screen mascot. Preserve its hooded ivory microfleece silhouette, short legs, dangling arms, rounded warm beige face panel, blush and beady black eyes. Leave the face beneath the eyes blank for an animated smile to be composited. Detailed soft photography with gentle warm studio light. No frame, floor shadow or text. Transparent isolated source layer with clear margin, for compositing onto a fully opaque navy screen.

**Grok Bot prompt**

> Re-render the Grok Bot lifecycle avatar from the supplied screenshot as a crisp, almost flat graphic for a dark Echo display. Single perfectly round charcoal-black disc head, two small ivory rounded pill eyes grouped slightly above and right of center with the same slant as the reference, no mouth. Outline the disc with a thin cool silver rim light around the full silhouette so it reads on navy. Keep bold graphic simplicity. No body, other marks, lettering, ground or UI. Transparent isolated source layer with clear margin, for compositing onto a fully opaque navy screen.
