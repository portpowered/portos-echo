---
author: Port OS Team
owner: Port OS Team
last modified: 2027, january, 2
status: active; the full user guide the README links to
---

# Port OS Echo guide

The [README](../README.md) is the short version. This guide has the details behind it.

Port OS Echo puts ChatGPT on an Amazon Echo Show 8 (2nd gen, 2021, codename `athena`) or Echo Show 5 (2nd gen,
2021, codename `cronos`) in place of Alexa.
Read [why and how it works](https://portoperatingsystem.com/blog/chatgpt-on-alexa/) or follow the
[step-by-step guide](https://portoperatingsystem.com/blog/how-to-put-chatgpt-on-an-echo-show/).

Say **"Computer"** and talk: ChatGPT Live answers out loud, a delegated Codex agent handles requests that need tools
or live data, Port OS controls your home, and an animated character shows what the assistant is doing.

Everything runs on the Echo. `echo-bridge` owns boot, wake, audio and the screen app. Embedded Codex
handles the conversation inside the bridge. Your PC installs and maintains the release.

> [!CAUTION]
> Rooting wipes the Echo, unlocks its bootloader and can brick it. See [Known limits](#known-limits).

## Quick start

Use a rooted Echo Show 8 (2nd generation, 2021, codename `athena`) or Echo Show 5 (2nd generation, 2021, codename
`cronos`) with Wi-Fi and a Linux or Windows x86_64 PC with Android platform-tools. The [Athena rooting guide][athena]
covers athena's supported firmware and root steps. On cronos, follow the [cronos device guide][cronos] up to its root
boot image: the fork's `scripts/install-boot.sh` builds it from your Echo's own `boot.img`, and its SELinux policy
must carry the hassmic domain the installer checks. The fork's hassmic install is not needed. Supported cronos builds
are listed in [Supported hardware](quickstart.md#supported-hardware).

1. Connect the rooted Echo over USB with root adb enabled; `adb devices` lists exactly one device.
2. Run the paired bootstrap for the latest release. It downloads `echo-setup`, checks it against the release's
   `SHA256SUMS` and runs `install`, which verifies the release bundle, pushes the bridge and waits for the Echo
   to reboot.
   - Windows PowerShell, the whole install in one script that also finds adb, waits for the Echo, joins Wi-Fi and
     offers to resume: `irm https://github.com/portpowered/portos-echo/releases/latest/download/quickstart.ps1 | iex`
     (`install.ps1` in the same place is the minimal bootstrap)
   - Linux: `curl -fsSLO https://github.com/portpowered/portos-echo/releases/latest/download/install.sh`, then
     `sh install.sh`
3. Open the ChatGPT URL printed in the terminal on a phone or PC and enter its code. Use a ChatGPT account with
   access to Codex and the ChatGPT Live preview.
4. Open the Port OS URL and enter the next code; the Echo screen shows it too, with a QR of the URL. Review the
   permissions requested for home control.
5. When setup asks, say **"Computer"** near the Echo. Setup confirms the fresh wake and prints the doctor summary.

If setup is interrupted or a code expires, run the same command again; it resumes and keeps a finished sign-in.

To check the installer by hand instead, download `echo-setup-<version>-linux-x86_64` (or the Windows `.exe`) and
`SHA256SUMS` from the release and compare its SHA-256 with its row. On Linux, make it executable with
`chmod u+x FILE` and run `./echo-setup-<version>-linux-x86_64 install`.
[Install a release with echo-setup](quickstart.md#install-a-release-with-echo-setup) has the details, the
Windows command and how to pass your own `bridge.toml`. Releases before v0.2.0 (manifest format 1) need
[Root your Echo and install hassmic](#1-root-your-echo-and-install-hassmic) first.

[athena]: https://github.com/portpowered/echo-dot-assist/blob/main/devices/athena/README.md
[cronos]: https://github.com/portpowered/echo-dot-assist/blob/main/devices/cronos/README.md

**See it working:** [demo video on YouTube](https://www.youtube.com/shorts/Dgh7j3M_-kc).

## Screenshots

Captured from the Echo's own screen. For the assistant in motion, watch the
[demo video](https://www.youtube.com/shorts/Dgh7j3M_-kc).

<!-- markdownlint-disable MD033 -->
<table>
  <tr>
    <td><img src="img/screens/echo-kitten-idle.jpg" width="420"
      alt="Orange kitten character at rest on a yellow background, clock and date bottom right"><br>
      Orange kitten pack at rest</td>
    <td><img src="img/screens/echo-kitten-listening.jpg" width="420"
      alt="Orange kitten character with a blue light band along the bottom edge"><br>
      Mid-conversation: the blue band shows it is listening or answering</td>
  </tr>
  <tr>
    <td><img src="img/screens/echo-junco-idle.jpg" width="420"
      alt="Junco bird character on a branch, yellow background, clock and date bottom right"><br>
      Junco bird pack at rest</td>
    <td><img src="img/screens/echo-companion-idle.jpg" width="420"
      alt="Cel-shaded companion character in a green jacket on a dark background"><br>
      Companion pack, included in the release</td>
  </tr>
  <tr>
    <td><img src="img/screens/echo-default-idle.jpg" width="420"
      alt="Two large round glowing eyes on a dark background, clock and date bottom centre"><br>
      Default pack</td>
    <td></td>
  </tr>
</table>
<!-- markdownlint-enable MD033 -->

## Advanced

### 1. Root your Echo and install hassmic

The fork-managed route remains available with a verified format 1 release. Follow the
[echo-dot-assist fork's README](https://github.com/portpowered/echo-dot-assist) and the
[Athena device guide][athena] to unlock and root, then use the fork's `scripts/setup.sh athena` to install
`hassmic`. Skip integration with Home Assistant.

For that route, set the following in `/data/local/hassmic/hassmic.conf` over root adb and reboot.

```sh
PROTO=wyoming
ARGS="-D"
LISTEN_FROM="127.0.0.1"
```

Complete the hassmic installation, configuration and reboot above before running the Port OS installer.
Choose a format 1 tag such as [v0.1.1](https://github.com/portpowered/portos-echo/releases/tag/v0.1.1).
Download `echo-<version>-armv7.tar.gz` and `SHA256SUMS` from that tag and match the archive's SHA-256
(`sha256sum FILE` on Linux, `Get-FileHash FILE` in PowerShell) to its row. Then check that
`tar -xOf echo-<version>-armv7.tar.gz MANIFEST` shows `"format": 1` and the tag's version.
Download the `echo-setup` executable for your PC from the same tag and verify its SHA-256 against its exact
filename row in that same checksum file. On Linux, make it executable with `chmod u+x FILE`.
Run `./echo-setup-<version>-linux-x86_64 install` on Linux or
`.\echo-setup-<version>-windows-x86_64.exe install` in PowerShell, substituting the verified version.
Follow any ChatGPT and Port OS prompts, then say **"Computer"** when setup asks to confirm a fresh wake.
If setup is interrupted, repeat the same install command. Run the matched installer's `doctor` command
separately for diagnostics.
The [advanced quickstart](quickstart.md) documents the fork's configuration and troubleshooting.

### Release assets and maintenance

| Asset | What it contains |
| --- | --- |
| `echo-setup-<version>-linux-x86_64`, `echo-setup-<version>-windows-x86_64.exe` | Native host installers |
| `install.sh`, `install.ps1` | Bootstraps that verify and run the matching installer |
| `quickstart.ps1` | The whole Windows install: adb, device and model checks, verified installer, Wi-Fi, resume |
| `echo-<version>-armv7.tar.gz` | `echo-bridge`, one executable with the hassmic satellite, Codex and the screen APK built in, plus the CA bundle, example configuration and licenses |
| `default-<version>.screenpack.tar.gz`, `companion-0.2.3.screenpack.tar.gz` | Character packs |
| `screenpacks.json`, `<pack>-<version>.screenpack.tar.gz`, `<pack>-<version>.preview.png` | The screen-pack gallery index with the archives and previews it lists |
| `SHA256SUMS` | Release digests |
| `echo-update.json` | Signed version, byte count and digest of the stable ARMv7 archive |

With a format 2 release the installer owns the whole Echo setup under `/data/local/echo`: no separate hassmic
install or configuration is needed. At boot, `echo-bridge` supervises itself: one role keeps the firewall, one
runs the hassmic satellite in Wyoming mode with `-D`, and the core runs the conversation with Codex inside it.
If a new release fails its first three starts, boot runs the retained previous release. The core recovers a
broken `bridge.toml` or a refused ChatGPT sign-in from its on-device last-known-good copies
([last-known-good state](configuration.md#last-known-good-state-and-snapshots)).

Run `echo-setup status` or `echo-setup doctor` to inspect the installation. Doctor's `camera` line asks the
running bridge to take one still and two stream frames, and prints the shutter state, the camera the screen app
opened, the sizes and the timings. The images are dropped on the Echo and never leave it. The line says OK when
both arrive, WARN with the shutter closed (snapshots are refused then), and FAIL on a capture error or a camera
that does not answer in time. `doctor --json` gives the same fields under the check's `report`. Use
`echo-setup update --version VERSION` to install a compatible release, `echo-setup rollback` to restore a
verified previous slot, and `echo-setup uninstall` to remove the runtime. Add `--purge` to delete private data
during uninstall. The [installer ADR](adr/0041-a2-rooted-install.md) describes compatibility and recovery.

### Update from the Echo

On a paired display, open **Settings → Device → Software update**. Save or discard any pending changes.
Tap **Check for updates**. Review the offered stable release and download size, then tap **Update** and
confirm the exact version. Keep the Echo powered. The assistant pauses briefly during installation.
The screen shows the installed version once the new release is stable. If startup fails repeatedly, the
Echo returns to the retained release. Use `echo-setup status` to inspect the selected slot.

An older installation needs one computer-assisted update to a release with the updater and the pinned
signing key. Developer builds without that key show the computer-assisted option. A change to the shared
CA bundle or an incompatible screen signer also requires a computer. No background installation occurs.

Releases sign the screen app with one persistent release key. `update` and `rollback` refuse a release whose screen
app is signed with a different key than the installed one, and leave the Echo unchanged. An Echo that runs a screen
app you built from source, or one from a test build, therefore cannot `update` to a published release. Run
`echo-setup uninstall`, then remove the old screen app with `adb shell pm uninstall org.portos.echoscreen`, and run
the release's `install`. Android does not finish booting without an enabled home app, and an uninstall that v0.2.0
ran can leave the fork's home app disabled: first run `adb shell pm enable org.hassmic.home` on an Echo that had
the fork. Your ChatGPT and Port OS credentials stay in the Echo's private files, so `install` keeps them.

On v0.2.0, `uninstall` and a `rollback` to the fork stop with `uninstall_failed` or `rollback_failed` after their
reboot: the installer parks the retired hook as `/system/etc/init/portos-echo.retiring`, and Android init loads
every file in that directory, so the Port OS services start again. To finish, move that file out of
`/system/etc/init` as root (remount `/` read-write first), reboot, and run
`/data/local/echo/bin/boot install --host finish-retirement` as root; it prints `retired`. v0.2.1 and later keep
the retired hook outside the directory init reads.

### Or use an OpenAI API key

Instead of a ChatGPT sign-in, the Echo can use an OpenAI API key. Usage is then billed to the key at API token rates.
Prepare a `bridge.toml` ([quickstart](quickstart.md#prepare-and-install-configuration)) with `mode = "api_key"`
under `[live]`, and save the key alone on one line in a file that only you can read, such as `openai-key.txt`. The
installer streams the key to the Echo's private files, never prints it, skips the ChatGPT step and continues with
Port OS.

**Linux:**

```sh
./echo-setup-<version>-linux-x86_64 install --config ./bridge.toml --openai-api-key-file ./openai-key.txt
```

**Windows PowerShell:**

```powershell
$env:ECHO_SETUP_CONFIG = (Resolve-Path .\bridge.toml).Path
$env:ECHO_SETUP_OPENAI_API_KEY_FILE = (Resolve-Path .\openai-key.txt).Path
irm https://github.com/portpowered/portos-echo/releases/latest/download/install.ps1 | iex
```

To switch an installed Echo from ChatGPT, run the installer directly:
`echo-setup install --config ./bridge.toml --force --openai-api-key-file ./openai-key.txt`. To replace the
key later, use **Save key** under **Settings > Accounts > OpenAI (GPT Live)**, or run `update --openai-api-key-file`
again. The [configuration guide](configuration.md) has the details.

## Character packs

Character packs are downloadable layouts and animated characters for the screen. The default pack installs with the
release. These packs are published as GitHub release assets:

| Pack | Asset (in [v0.2.2](https://github.com/portpowered/portos-echo/releases/tag/v0.2.2)) | SHA-256 |
| --- | --- | --- |
| default 0.2.2 | `default-0.2.2.screenpack.tar.gz` | `3ef957bd9748391a30de1827f2eeccbed57af888ae73e49c9abc74d0343e2f49` |
| companion 0.2.3 | `companion-0.2.3.screenpack.tar.gz` | `f7b8cf3653643aae2376b509c79d808e8a74543aaf79ce12413f01b86a06bcb6` |
| dots 1.6.0 | `dots-1.6.0.screenpack.tar.gz` | `fa54c9dfc4f1a20ace59736df623f89d80fc823034bde3748a40fc9b5259476f` |
| grok-bot 1.3.0 | `grok-bot-1.3.0.screenpack.tar.gz` | `2a8426b82c620945fbd30eb1166c24247f3fbd309271806c9ff6df73270ba2b8` |
| meta-muse 1.3.0 | `meta-muse-1.3.0.screenpack.tar.gz` | `753758a92e279909232665aa7f3fcbd6eb39a12b28022577bd58d266d6be4826` |
| portrait-redhair 0.1.5 | `portrait-redhair-0.1.5.screenpack.tar.gz` | `bc51d76933c7f716d217e78faa617e5552ad2bc4d958be2a7ca7b77cd43a8dc1` |
| voice-orb 1.4.0 | `voice-orb-1.4.0.screenpack.tar.gz` | `1d0bf7e99c0edb55f169eb3b2335a4f09312811c5e5fd641126ce74fb269743b` |

Each asset's URL is `https://github.com/portpowered/portos-echo/releases/download/v0.2.2/<asset>`. The same digests
are in the release's `SHA256SUMS` and `screenpacks.json`. The older orange-kitten 0.1.0 and junco-bird 0.1.0 packs
stay in [v0.1.0](https://github.com/portpowered/portos-echo/releases/tag/v0.1.0) with SHA-256
`6707445a222aec37f222018e9bd94819a596c893dd51bc9882c7af874384a7b2` and
`2e750126cabacc7cc0c790d48694848d1cf94b21a30878f1db3f2bc072ff73f5`.

**From the gallery.** Open **Settings > Screen packs** to browse the packs listed by the latest release's
`screenpacks.json`, with previews, and choose **Install** on one.
See [paired controls](screen-packs.md#paired-controls).

**From the Echo screen (no PC needed).** Open **Settings > Load screen packs**. Under **Add from URL**, enter the
asset's URL and its SHA-256, then choose **Download pack**. Choose **Refresh packs** until the pack shows as installed.
Then select it, choose **Use screen pack** and **Back**. The Echo verifies the digest before it unpacks anything.
To go back, select another pack or **Disable screen packs**.

**From a Linux PC with adb.** Unpack the archive into a directory named `<name>@<version>` and push it with the
helper from a checkout of this repository. Then select it in **Settings > Load screen packs** as above:

```sh
mkdir orange-kitten@0.1.0
tar -xzf orange-kitten-0.1.0.screenpack.tar.gz -C orange-kitten@0.1.0
sh scripts/echo-screen-pack.sh push orange-kitten@0.1.0
```

The helper validates the pack before it touches the device and prints `screen-pack: pushed orange-kitten@0.1.0`.
To make your own pack, follow [Create and install a screen pack](create-screen-pack.md).

## Port OS

[Port OS](https://portoperatingsystem.com) lets the assistant control your smart home. It also lets Port OS reach
the Echo as a device.

1. **Link your account.** The installer shows a Port OS code after the ChatGPT sign-in. To link later, choose
   **Link Port OS** under **Settings > Accounts > Port OS**. Open the URL on your phone, sign in to Port OS, and
   review the requested permissions before you approve them. You can narrow them with `mcp.scopes` and
   `mcp.server.allow_tools` ([quickstart](quickstart.md#prepare-and-install-configuration)).
2. **Control your home by voice.** Say "Computer, turn off the kitchen lights." The voice model hands the request to
   the delegated agent. The agent calls the Port OS MCP tools your grant allows, and the bridge executes every call on
   the Echo. If the Echo asks you to link again, a tool needs a permission the grant lacks; link again and review it.
3. **Add the Echo to Port OS.** In **Settings > Accounts > Port OS**, set **Name in Port OS**, tick **Connect this
   Echo to Port OS** and choose **Save Port OS endpoint**. The Echo registers as a named endpoint under the same
   link: it registers its own OAuth client, keeps a DPoP-bound refresh token and reads its route back from Port OS.
4. **Use it from Port OS.** You can start the assistant with text (the Echo speaks the reply) and end a session. You
   can take a camera snapshot while the shutter is open, and send volume and mute commands.
5. **Unlink** with **Remove**, then **Remove link**, under **Settings > Accounts > Port OS**. This revokes the grant.
   It does not sign you out of ChatGPT.

Details: [Port OS endpoint](configuration.md#port-os-endpoint),
[camera snapshots](configuration.md#camera-snapshots) and [troubleshooting](quickstart.md#troubleshooting).

### Play a video or send a message

With the matching services linked, say “Play a video about the northern lights” or “Play northern
lights time lapse.” A title request defaults to YouTube. The assistant searches for a video and opens
it on this Echo. Say “Send a message to Alex” to use WhatsApp. The assistant looks up the contact and
asks for the message or a choice between matching contacts when needed. Name a different service to
override the default. The voice assistant needs the Port OS tools and access to those endpoints.

The owner can also [enable remote assistant settings](configuration.md#port-os-endpoint) to edit voice
and delegated task instructions or change selected runtime options through Port OS.

### Play audio from a URL

Use `endpoint_query` to find this Echo's `media-player` interface. With a paired display, the player
accepts public HTTPS MP3 audio and clear HLS audio playlists. Send `play-uri` with, for example,
`{"uri":"https://example.org/radio.m3u8","sourceType":"LIVE_STREAM","title":"Radio"}`, replacing the
example address with your own. Use `FILE` for a recording. A web page or a music service's catalog link
is not an audio stream. The player rejects private network destinations and encrypted HLS playlists.
Widevine and other license-based playback are unsupported.

Read `playback-state` and `now-playing` to check progress. The playhead must move before the player
reports `PLAYING`. Use `pause`, `play` to resume or `stop`. Opening a YouTube video stops the audio
player. Audio URLs stay out of the endpoint's reported state.

## Known limits

- **Supported hardware.** Port OS Echo targets the rooted Echo Show 8 (2nd gen) and Echo Show 5 (2nd gen) on the
  firmware builds in [Supported hardware](quickstart.md#supported-hardware). On the Echo Show 5, `echo-setup wifi`
  uses Android 7.1's Wi-Fi calls, which have not yet been run on a device. The Echo Show 5 and 8 (1st gen) are
  untested: `echo-setup install` refuses them unless you add `--untested-board` ([other models](devices.md)).
- **ChatGPT Live preview.** Voice depends on preview access through Codex in the bridge. Access and terms may change.
- **One voice session at a time.** A wake word and a Port OS remote start share one voice slot.
- **Snapshots need the shutter open.** With the camera shutter closed, snapshots are refused (`SHUTTERED`). On the
  Echo Show 5 the mute button also turns the camera off, so a muted Echo Show 5 refuses snapshots too
  (`CAMERA_MUTED`): unmute it to use the camera.
- **Transcripts stay on the Echo.** Audio and text still pass through OpenAI to run the conversation.
- **Early software.** Tested on an Echo Show 8 (2nd gen) and, since v0.3.0, an Echo Show 5 (2nd gen).

## Build from source

Building, testing and running from source is supported on Linux only; `echo-setup` also runs on Windows x86_64.
Install Rust through rustup (`rust-toolchain.toml` pins the toolchain), then follow
[Build from source](quickstart.md#build-from-source). It covers `make build-echo` (with Codex inside the bridge),
`make build-echo-screen` and `scripts/echo-install.sh`. `make dist DIST_VERSION=X.Y.Z` builds the release assets
listed under [Release assets and maintenance](#release-assets-and-maintenance).
Hosted CI ([.github/workflows/ci.yml](../.github/workflows/ci.yml)) is the quality gate. Locally, run
focused targets such as `make test-unit`, `make test-sim` or `make lint-docs` for the paths you change.
Device operations are operator-run only.

## Documentation

| Document | What it covers |
| --- | --- |
| [Quickstart](quickstart.md) | Install options, custom configuration, sign-in, lifecycle and troubleshooting |
| [Configuration](configuration.md) | Files, every accepted key, voice agent access, Port OS endpoint, camera |
| [Screen packs](screen-packs.md) | Pack format, validation, paired controls, local push, generators |
| [Architecture](architecture.md) | Components, boot and install layout on the Echo, and the conversation lifecycle |
| [Program plan](program/plan.md) | Architecture decisions, milestones and test tiers |
| [AGENTS.md](../AGENTS.md) | Instructions for agents and contributors working in this repository |

## Related projects

- [echo-dot-assist](https://github.com/Gamer92000/echo-dot-assist) (MIT) and
  [our fork](https://github.com/portpowered/echo-dot-assist): the rooted Echo work this project builds on, including
  board profiles, the `hassmic` C code, the unlock and deploy scripts, and the Pryon wake word path.
- [Port OS](https://portoperatingsystem.com): the smart-home MCP server, and the `port` CLI that drives the test
  bench ([portos-cli](https://github.com/portpowered/portos-cli)).

## License

Apache License 2.0. See [LICENSE](../LICENSE).
