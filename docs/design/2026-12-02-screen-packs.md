---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: proposed implementation plan
---

# Agent-authored screen packs for Echo

An owner should be able to say “install this face,” “make me an owl,” or “change the owl's eyes.”
The delegated agent loads an owner skill, prepares the files, installs the pack on the Echo and
selects it. The current face stays visible until its replacement is ready. Sharing a pack online
is optional. The same pack can also be installed from Settings or declared in configuration.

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
