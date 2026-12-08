---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: active
---

# Create and install a screen pack

A screen pack gives Echo a character, a layout, or both. A first character needs just two files
— a picture and a manifest that tells the screen when to show it. If you already have a pack's
download URL and SHA-256, skip to [installing the pack](#3-install-the-pack).

## 1. Make a character

On Linux, start in the repository root. This example uses the Companion artwork so you can try
the whole workflow before drawing anything. Substitute your own PNG for `neutral.png` to use
your character. Echo shows this still whenever the pack has no animation for the current state.

```sh
work=$(mktemp -d)
pack="$work/night-owl@1.0.0"
mkdir "$pack"
cp scripts/packs/companion/art/neutral.png "$pack/rest.png"
cat > "$pack/pack.json" <<'JSON'
{
  "format": 1,
  "name": "night-owl",
  "version": "1.0.0",
  "character": { "rest": "rest.png" }
}
JSON
```

To animate the character, add state clips such as `listening` and `speaking`.
Add a `disabled` state clip to draw your character while ChatGPT is signed out. Without it,
the screen shows your rest image dimmed and desaturated.
For a mouth that follows the reply audio, supply whole-character stills for the closed, half-open
and open mouth. The [format reference](screen-packs.md#pack-data-validation) describes the
manifest fields. The [Companion generator](../scripts/packs/companion/build.py) shows a complete example.

## 2. Package and publish it

In the same shell, build the archive and print the digest of the exact bytes you'll upload.

```sh
archive="$work/night-owl-1.0.0.screenpack.tar.gz"
tar --format=ustar -czf "$archive" -C "$pack" pack.json rest.png
tar -tzf "$archive"
sha256sum "$archive"
```

The listing should show `pack.json` and `rest.png` at the archive root. When adding assets,
list each file by its path relative to that root. The installer accepts regular files and
rejects directory entries, links and paths starting with `./`.

Upload the archive as an asset on a GitHub Release you control, or to an HTTPS file host the
bridge can reach without signing in. Copy the asset's **direct download URL** and keep the
**64-digit SHA-256** printed above. Share those two values together. When releasing changed
art, increment the manifest version, package it under the new version and compute a fresh digest.
The bridge preserves an already-installed identity if the bytes conflict.

## 3. Install the pack

**From the paired screen.** Open **Settings > Load screen packs**. Under
**Add from URL**, paste the URL and digest, then choose **Download pack**. Choose **Refresh packs**
until the job says **installed**. Select your pack, choose **Use screen pack**, then **Back**.

**From configuration.** In the existing `[screen]` section of `bridge.toml`, add an entry to
the `packs` list. Keep any entries you already use. Replace both example values below before
starting the bridge. The bridge needs an absolute `[home] dir` and a readable PEM bundle in
`[codex] ca_file` that trusts the download host and its HTTPS redirects.

```toml
[screen]
packs = [
  { url = "https://packs.example.org/night-owl-1.0.0.screenpack.tar.gz", sha256 = "<paste the SHA-256 here>" },
]
```

On an installed Echo, apply the changed file with the
[forced reinstall](quickstart.md#change-settings-update-or-remove), which restarts the bridge.
The bridge reads the download list at startup and installs the archive in the background
under `<home>/screens/night-owl@1.0.0/`. Check the job with **Refresh packs**. To select it
through configuration, set this root key **before the first table header** in
`<home>/settings.toml` (`home/settings.toml` under the install root), preserving the rest of that file.

```toml
screen_pack = "night-owl@1.0.0"
```

The screen picks up the selection without a restart. Choose **Back** if Settings is open.
You should see the character from `rest.png`. To return to the built-in appearance, set
`screen_pack = ""` or select **Disable screen packs** and save. If a download reports a checksum
mismatch, compare the published asset's digest with the configured value. If the pack installs
but the old face stays on screen, check the selected name and version.

## Create a pack with an agent

A coding agent with a workspace can produce the same files. For example, give it your artwork
and this request:

> Create a format-1 Echo screen pack named night-owl, version 1.0.0, using my supplied PNG
> as its rest pose. Give me the archive, its SHA-256 and the two config snippets to install
> and select it. Follow the archive layout in this guide.

The Echo's delegated agent has no built-in tool to install or select a pack. Its shell and file tools
([ADR 0049](adr/0049-b2-exec-role.md)) can download files and build an archive in its workspace, but they
run as a separate user that cannot write the installed packs or the settings. An owner skill can describe
the format. The [agent-authored screen pack plan](design/2026-12-02-screen-packs.md) proposes the install
and select step.
