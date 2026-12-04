---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 3
status: proposed implementation plan
---

# Echo screen packs, face layouts and live content

An owner should be able to say “install this face,” “make me an owl,” or “change the owl's eyes.”
The delegated agent loads an owner skill, prepares the files, installs the pack on the Echo and
selects it. The current face stays visible until its replacement is ready. Sharing a pack online
is optional. The same pack can also be installed from Settings or declared in configuration.

A **character** supplies rest, speech and state artwork. A **face template** arranges the
character, clock, date and optional information. A **preset** pairs a character with a template
and style choices for one-tap selection. Today format 1 bundles one layout and one character per
pack. Sections 1–5 cover installation and asset costs. Sections 6–8 describe the current visual
pass and the proposed renderer work, in delivery order.

## 1. Give the agent the access the skill needs

Today the runner can read an enabled skill. It lacks the general execution and file access needed
to follow these instructions on the Echo. Add opt-in general HTTPS download and filesystem access
to the runner. Use ordinary file operations for staging, inspection and publication. If the
execution environment provides shell commands, verify the actual download, archive and image tools
available on the supported build before choosing commands for the skill. Keep bridge credentials
outside the agent's writable workspace. Record the change to the runner's authority in the program
plan and exercise it through a delegated turn before shipping. [Current runner contract](../program/plan.md)

Ship one owner skill at `<home>/skills/screen-packs/SKILL.md`. Enable it through the existing
`[codex].skills` list and restart once. Its description should trigger for installing, creating,
changing or switching an Echo face. Reuse an installed pack when the owner asks for it by name.
For an original design, the agent can draw or compose art from available inputs. Rich image generation
depends on an available generator. Document what the installed environment actually supports.
[Owner skills](../configuration.md#owner-skills)

## 2. Stage, validate, install and select

1. Resolve the configured bridge home. On the standard on-device install it is
   `/data/local/echo-bridge/home`. Read the current selection and installed identities.
2. For an installed face, skip straight to selection. For a URL, download to staging and check any
   supplied digest against the original bytes. Inspect archive entries before extraction. For a
   generated pack, write a format-1 manifest and optimized assets directly into staging.
3. Validate paths, regular files, size limits, manifest references and CSS using the existing pack
   rules. Make that validation callable locally if needed. Keep unfinished packs outside the visible
   catalog and stage on the same filesystem as `screens/`.
4. Publish the complete directory by atomic rename to `<home>/screens/<name>@<version>/`. Treat
   the same installed content as success on retry. Give changed content a new version. A conflict
   or validation failure leaves the prior pack selected.
5. Set the root `screen_pack` key in `<home>/settings.toml`. Preserve sibling settings, owner and
   mode. Coordinate this update with the existing settings writer so a simultaneous Settings save
   cannot lose edits. The existing paired selection route is available if a safe shared file-write
   mechanism is unavailable. Confirm the catalog reports the requested active identity before
   reporting success. Rollback selects the previous identity.

The bridge already watches selection and active assets. A version switch reloads the face, and
a settled edit to an active file reloads it too. For an explicit “reload this face” request, a
timestamp change on an active regular asset is enough under the current watcher. Verify the catalog
revision advances. Re-saving the same selection alone produces no reload. [Reload behavior](../screen-packs.md#reload-notifications)

## 3. Make download digests optional across entry points

Accept a URL alone in the agent workflow, each `[screen].packs` entry in `bridge.toml`, and the
paired Settings download form and API. A blank form field omits `sha256`. A supplied digest must
be 64 hexadecimal characters and must match before extraction. Keep existing pinned configs valid.
Compute the archive digest internally even for an unpinned URL so retries can identify the same
bytes and a changed archive cannot silently replace an installed version. The release gallery
continues to verify the digest from its catalog. [Gallery contract](../adr/0042-release-screen-pack-gallery.md)

Configured downloads still run at bridge startup. Interactive downloads and local selection work
during a running session. A locally authored pack needs neither an archive nor hosting. To share
one, publish the versioned archive to a GitHub Release or another direct HTTPS file host. Include a
digest when recipients need an exact version of the bytes. Update the [screen-pack documentation](../screen-packs.md)
when URL-only installation ships.

## 4. Resize once when building the pack

Choose a device profile before exporting. These are starting budgets for full-screen artwork.
Size smaller characters for the largest area they occupy. Keep source masters outside the installed
pack and use identical dimensions and alignment for all poses.

| Target | Panel | Full-screen export |
| --- | --- | --- |
| Echo Show 8, 2nd gen (Port OS target) | 1280 × 800 | Start animated faces and mouth stills at 960 × 600. Allow 1280 × 800 for a detailed static background. Also preview at 1280 × 748. |
| Echo Show 5 | 960 × 480 | Export at up to 960 × 480. Reframe for its 2:1 aspect ratio and check that the clock and controls clear the face. |

The Show 8 default face already uses 960 × 600, or 44% fewer pixels than its panel. The Show 5
profile is based on panel dimensions and needs a Port OS viewport check. The 2025 Show 8 has a
different 1340 × 800 panel and falls outside the second-generation profile.
[Echo measurements](../program/baselines.md) · [Pack layout targets](../program/decisions.md) ·
[Display sizes](https://developer.amazon.com/docs/video-skills-multimodal-devices/getdisplayableitemsmetadata) ·
[2025 Show 8 specifications](https://www.amazon.co.uk/echo-show-8/dp/B0DTQFN969)

Compare PNG with WebP at the chosen size and keep the smaller acceptable rendition. Use a single
rest still for a static face. Start lip sync with closed, half-open and open poses. Add vowel
poses when they improve the result. The renderer decodes the whole set up front. For eight
960 × 600 poses, the decoded RGBA pixels alone total about 18 MiB. Account for that separately
from archive size. For clips with long pauses, encode held poses with variable frame timing.
The existing Companion measurements found a static Error pose encoded at 30 fps consumed about
71% of one core. [Companion measurements](../screen-packs.md#a-still-pose-is-a-hold)

### Idle motion across artwork

Author idle as a seamless periodic movement or a short gesture followed by a held pose.
Choose the moving region and anchor per character: rotate a plush gently, keep the feet fixed
for a breath, blink only the eye region, or move a procedural texture within its silhouette.
Use one registered master or aligned pose images on the same canvas as the speaking stills.
Keep the clock, background and native content outside the motion. Render the gesture at build
time and encode the long hold with sparse timestamps in both codecs. The four voice packs
use 40 frames over five seconds for a continuous sleeping breath and four frames for the connecting wake gesture.
The existing player can interrupt idle when listening begins.

For future variation, let authors describe several neutral-ended gestures with a minimum rest
interval and choose between them at gesture boundaries. Define a still-only reduced-motion
policy and measure first-frame latency and idle CPU on hardware before adding runtime scheduling.
Verify the first and final authored frames match rest, intermediate frames differ, and both
encodings preserve the intended hold and total duration.

## 5. Verify the full workflow and measure the gain

- **Functional checks on Linux.** From a delegated turn in a synthetic bridge home, switch to an
  installed pack, create one, download one by URL, edit it, reload it, and roll back. Verify the active
  ID, reload event, preserved sibling settings, and continued voice session. Exercise interrupted
  publication, conflicting versions and concurrent Settings saves.
- **Compatibility.** Exercise URL-only and correctly pinned downloads through config and paired
  Settings. Try a wrong digest and an unsafe archive. Both must leave the current face intact.
- **Performance.** Compare the same art as a large original, a target-size PNG and a target-size
  WebP. Measure bytes on disk, time from selection to first visible frame, peak WebView memory
  during load, CPU while idle and speaking, and mouth timing. Check cropping, transparency,
  prompt readability and controls at both target aspect ratios.
- **Device evidence.** After simulation passes, use the coordinator's Show 8 procedure. Report
  observed results separately from Show 5 layout previews until a supported Show 5 can be measured.
  If speaking still consumes too much memory or misses mouth timing, prototype a single base face
  with small mouth overlays and repeat the same comparison before extending the pack format.

## 6. Give each existing avatar a clock using format 1

Keep the opaque navy stage, large left-side character, right-aligned time and native prompt
positions of the current gallery editions. Dots places a blue date above a bold white clock.
Grok Bot places a cool gray date above a compact off-white clock. Muse pairs an ivory clock
with a warm date below. Voice Orb pairs a regular-weight ice-blue clock with a softer date
below. These are pack assets. Installing an edition selects its new style through the gallery.

Format 1 supplies two independently positioned text boxes, CSS colors, sizes, alignment and
a limited weight range. Both boxes use the page font. Time and date are each one localized
string. Keep the device's language and 12/24-hour choice. The static design mockups illustrate
additional typefaces, smaller day periods and different date formats. Those require renderer work.
Gallery previews show the archived rest still; inspect the paired page to see the live clock.

## 7. Share templates across packs and keep characters reusable

Start with a system Classic template derived from format 1 and a Portrait template with stacked
hours and minutes. Add Dashboard once a real data provider can fill its slots. Support named,
validated layers for background, time, date and character. Allow a subject focal point, crop,
anchor and draw order. Paint an opaque final frame. A portrait that crosses the digits needs
foreground art with an alpha channel across its poses; old clips with a baked background can
use Classic directly. Moving the subject to the opposite side and mirroring its pixels are
independent choices.

Expose hour, minute, day period and separators from Intl.DateTimeFormat.formatToParts. Provide
a single localized accessible time label, a small set of available font families and localized
date styles. Apply the device's hour cycle and numeral system in each variant. Keep user preset
selection separate from automatic fitting: the same Portrait preset can use wide and tall
arrangements based on available bounds. Add round safe areas when a round target exists.

A pack can reference a system template and supply style values or declare a template using the
same bounded layer vocabulary. Store preset selection alongside pack identity in a versioned
contract. Resolve assets once per character. Keep format-1 selection valid and show only
compatible presets to older clients. On resize or a clock tick, preserve the active animation
and voice session. Before extending the catalog or manifest, land the contract and compatibility
tests under the repository's normal contract process.

Prove this first with Muse Classic and Muse Portrait sharing one set of poses. Switch during
speech, reverse subject placement, resize, and exercise reduced motion, long localized dates,
12/24-hour time, and approval controls at both Show sizes. Verify the minute tick does not
decode character media again.

### Captions in a face template

Today the renderer times and wraps captions in a two-line strip. It measures the clock and date,
narrows or raises the strip to clear them, and allows extra height for pronunciation guides.
Keep that strip as the default for format-1 packs and as the fallback when a template's preferred
region is too small. [Current caption placement](../../web/screen/src/captions/strip.ts)

Give face authors three optional presentation choices in the new contract: a preferred caption
region, text alignment and a background treatment. For example, Muse can suggest a region below
the character and Dashboard can reserve a footer. The user's caption visibility, reading size
and high-contrast background preferences apply across faces and take precedence. The renderer
owns final placement and contrast, speech timing, wrapping, glyph fallback, pronunciation guides
and reduced motion. Apply the user's settings before measuring the region. Reuse the same caption
stream and timing when switching faces or presenting live content.

Verify Classic, Portrait and a format-1 pack at both Show sizes. Exercise captions off, large text,
a two-line utterance with Japanese readings, and a face change during speech. Check that readings
fit, text clears the clock, and switching faces preserves the current utterance.

## 8. Present live components while the agent speaks

Reuse the existing A2UI surface for transient agent content. The current screen handles one
surface, moves the avatar into a badge, and reserves room for the clock and date. Native
pairing, approval and error states take priority. An existing HTTPS QR image can use the basic
Image component today. [A2UI screen contract](../adr/0044-a2ui-screen-content.md)

Add an optional content region to each template. The agent requests a semantic component and
supplies its data. The renderer measures the region, reserves captions and native controls,
and falls back to the existing badge-and-surface arrangement if the component needs more space.
When captions are enabled, reserve the measured height of two caption lines, including room
for readings, before placing the content. Keep the QR square, its quiet zone and native button
bounds stable as words arrive, wrap or fade. Recompute on a viewport, preference or surface
change. If the text no longer fits beside a card, use the renderer's fallback composition.
A persistent dashboard slot can subscribe to a bridge-provided value such as a timer when that
provider exists. Keep its update schedule independent of speech, character animation and time.

For the first new component, add QRCode to the validated Echo catalog and the existing screen
skill. Encode the supplied value on-device. Draw a high-contrast square with a quiet zone and a
readable label. Use the existing rendered acknowledgement before saying the code is visible.
Keep it steady through the reply and give the user time to scan after speech ends. Define a
scan-friendly idle policy and support touch or spoken dismissal. Closing restores the selected
face. No pack-specific agent tool is needed.

Verify the compact and fallback compositions with captions on and a native approval arriving
mid-reply. Compare QR bounds across one-line and two-line captions and after they fade. Check
that successive caption events leave the approval button's touch target in place. Decode the displayed QR at both
viewport sizes, check its value, exercise dismissal and reconnect, and confirm speech continues.
A physical phone scan on an Echo is separate device evidence.
Share templates and expose native QR only after these behaviors pass.
