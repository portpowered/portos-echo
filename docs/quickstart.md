---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: active; Windows/Linux installer and Linux source guide
---

# Run Echo on your Echo Show

Echo uses a rooted Echo Show 8 (2nd gen, `athena`) or Echo Show 5 (2nd gen, `cronos`) as a voice assistant.
On the Echo, `echo-bridge` is one
executable: its hassmic satellite role handles the microphone, speaker and wake word, and its core role runs the
conversation with the pinned Codex inside it. A Windows or Linux x86_64 PC installs and maintains it. It need not
stay in the audio path.
Start with the [configuration guide](configuration.md), especially voice access and permissions.

## Supported hardware

The release installer accepts only these models and firmware builds, and refuses any other:

| Model | Codename | Firmware (`getprop` property) |
| --- | --- | --- |
| Echo Show 8 (2nd gen, 2021) | `athena` | `ro.build.display.id` `PS75751.7809N` or `PS75741.7080N` |
| Echo Show 5 (2nd gen, 2021) | `cronos` | `ro.build.version.incremental` `0013759593604` (NS65751) or `0013222532484` (NS65741, 8149) |

`echo-setup install --untested-board` also takes the untested Echo Show 5 and 8 (1st gen, `checkers` and `crown`)
on any firmware build. The quickstart never does. [Other Echo Show models](devices.md) has the details.

On athena, the installer adds its SELinux rules to `/vendor/etc/selinux/precompiled_sepolicy` and puts the
original back on uninstall. cronos has no such file; its policy lives in the boot image. Root cronos with the root
boot image that part 1 of the [fork's](https://github.com/portpowered/echo-dot-assist) `scripts/install-boot.sh`
builds from your Echo's own `boot.img`. It gives root adb, turns off dm-verity for `/system`, and adds the hassmic
SELinux domain. The installer only checks the running policy for that domain and stops with
`live SELinux policy lacks the hassmic domain; flash the root boot image built with the hassmic policy` when it is
missing. It never changes the boot image, so uninstall leaves the root boot image in place.

On cronos, `echo-setup wifi` falls back to Android 7.1's Wi-Fi calls. `wifi status` works on a device once the
Echo software runs; `wifi join` has not yet run on one.
[ADR 0041](adr/0041-a2-rooted-install.md#echo-show-5-2nd-gen-addendum-2026-12-15) records the details.

## Before installing

You need a probed, rooted Echo with working root adb access. A format 2 release takes over the whole device
setup under `/data/local/echo`: the hassmic satellite in Wyoming mode with `-D`, the firewall and boot startup.
You do not install or configure hassmic yourself. A fork-managed install (a verified format 1 release, or the
source install below) instead needs the project's [hassmic fork](https://github.com/portpowered/echo-dot-assist)
already installed in Wyoming mode with `-D`, as summarized in
[step 1 of the guide](guide.md#1-root-your-echo-and-install-hassmic), including its `hassmic.conf` lines.
This guide does not unlock the device or change firmware.
The configured wake word is **Computer**; the [baselines](program/baselines.md) record the supported device facts.
Keep Wyoming restricted to loopback for this placement.

Install Android platform-tools (`adb`) and connect exactly one ready adb device. The native installer looks
for adb on PATH and in the platform's default Android SDK locations. Use `--adb PATH` for a custom location
or `--serial DEVICE` to select a device when multiple are connected.
Root is used to prepare files and to run the boot supervisor; the bridge core runs as `nobody` (uid 9999)
with groups `3990,inet,input`. A release install starts it from `echo-bridge boot run`; a fork-managed
install starts it through `/data/local/hassmic/runas`. Do not run the bridge as root.
The shared `nobody` identity is not a separate runner sandbox.

Usable ChatGPT access is required before normal startup. Successful sign-in does not establish Live entitlement;
see [voice agent access](configuration.md#voice-agent-access-and-what-it-may-do).
Port OS linking is a separate authorization, performed after the bridge starts.

All device and account commands below are operator actions. Factory workers only inspect their defining source.

## Choose release assets or source builds

### Install a release with echo-setup

On Windows PowerShell, one command does the whole install:

```powershell
irm https://github.com/portpowered/portos-echo/releases/latest/download/quickstart.ps1 | iex
```

`quickstart.ps1` finds adb (on PATH or in the default Android SDK folders) and, if there is none, prints the
[platform-tools](https://developer.android.com/tools/releases/platform-tools) download link and stops. It waits
for one ready adb device, refuses a model other than `athena` or `cronos`, then downloads `echo-setup` and checks
it against the release's `SHA256SUMS`. You only answer its prompts:

1. The Wi-Fi network name and password, when the Echo is not on Wi-Fi. The Wi-Fi command needs the Echo software,
   so on a first install it asks after `install` has put the software on the Echo and stopped with
   `setup_wifi_required` (see [An Echo that was never on Wi-Fi](#an-echo-that-was-never-on-wi-fi)). The password
   goes to `echo-setup wifi join` on stdin only: never on the command line, in a file or on the screen. Pass
   `-Ssid NAME` to skip the name prompt; there is no password option.
2. ChatGPT sign-in on the Echo screen, the Port OS code approved in a browser, and **Computer**, said near the
   Echo. With an API key there is no ChatGPT sign-in, and the script asks only for the Port OS code and
   **Computer**; it knows API-key mode from `-OpenAIApiKeyFile`, a `-Config` file with `[live] mode = "api_key"`,
   or else the `auth_mode` that `status --json` reports.
3. `Run install again with the same options to resume?` after a timeout or an expired code (`echo-setup` exit 3),
   or once the Echo is on Wi-Fi. Other failures stop with `echo-setup`'s message and its fix. When no **Computer**
   was heard before the deadline (`setup_wake_unheard`), it first says that the install itself is done; say
   **Computer** to check voice, or resume to wait for it.

Before each run it reads `status --json`. On an Echo that already runs another release, it prints
`Updating the Echo from X to Y.` and runs `update` with the same release and device options instead of
`install`, which resumes only the release it installed. When the status read fails and `install` stops with
`a2_version_mismatch`, it reads the status once more and updates. The same release resumes with `install`, as
before. Without `-Config`, `install` and `update` keep the config already on the Echo. With `-Config FILE`, the
script passes `--config FILE --force` to either one, so FILE replaces the installed config, and prints
`The -Config file replaces the config installed on the Echo.` when the Echo already has a release.

To switch an installed Echo from ChatGPT sign-in to an OpenAI API key, run the quickstart with a config whose
`[live] mode` is `api_key` and the key's file
([API-key mode](configuration.md#voice-agent-access-and-what-it-may-do)):

```powershell
.\quickstart.ps1 -ReleaseDir . -Config .\bridge.toml -OpenAIApiKeyFile .\openai-key.txt
```

It ends with the installed version and whether the bridge runs. For an unpacked release or an `echo-release-<sha>`
GitHub Actions artifact, run the copy inside it. It checks `echo-setup-VERSION-windows-x86_64.exe` and
`echo-VERSION-armv7.tar.gz` against that folder's `SHA256SUMS`, unpacks the bundle into a private temporary
folder and runs `install --from-dir`:

```powershell
powershell -ExecutionPolicy Bypass -File .\quickstart.ps1 -ReleaseDir .
```

`-Version VERSION`, `-Config FILE`, `-OpenAIApiKeyFile FILE`, `-Adb PATH` and `-Serial DEVICE` work as they do for
`echo-setup`; `-Help` lists them. With `irm | iex`, set `ECHO_SETUP_CONFIG` and `ECHO_SETUP_OPENAI_API_KEY_FILE`
first, as below.

`install.ps1` is the minimal paired bootstrap. It downloads `echo-setup`, checks it against the release's
`SHA256SUMS` and runs `install --version VERSION` with the release's own version, and nothing else. `install`
verifies the release bundle itself. On Windows PowerShell:

```powershell
irm https://github.com/portpowered/portos-echo/releases/latest/download/install.ps1 | iex
```

On Linux (it uses curl or wget and sha256sum):

```sh
curl -fsSLO https://github.com/portpowered/portos-echo/releases/latest/download/install.sh
sh install.sh
```

For a specific release, replace `latest/download` with `download/vVERSION`. Without `--config`, the installer
uses the release's example configuration: the public Port OS endpoints and the release's default screen pack. To
customize it, for example to set `codex.time_zone`, prepare a local `bridge.toml` using
[Prepare and install configuration](#prepare-and-install-configuration). A first install seeds it. On an Echo that
already has a different config, the installer stops before changing anything; replace it with `install --force` as
shown below. Pass it to the Linux bootstrap with
`sh install.sh --config ./bridge.toml`; in PowerShell, set it first:

```powershell
$env:ECHO_SETUP_CONFIG = (Resolve-Path .\bridge.toml).Path
irm https://github.com/portpowered/portos-echo/releases/latest/download/quickstart.ps1 | iex
```

To check the installer by hand instead, download `echo-setup-VERSION-windows-x86_64.exe` or
`echo-setup-VERSION-linux-x86_64` and `SHA256SUMS` from the same
[release](https://github.com/portpowered/portos-echo/releases), compare the hash with its row, and run it
directly:

```powershell
Get-FileHash -Algorithm SHA256 .\echo-setup-VERSION-windows-x86_64.exe
.\echo-setup-VERSION-windows-x86_64.exe install --config .\bridge.toml
```

```sh
sha256sum echo-setup-VERSION-linux-x86_64
chmod u+x echo-setup-VERSION-linux-x86_64
./echo-setup-VERSION-linux-x86_64 install --config ./bridge.toml
```

The installer also has `status --json` and `doctor`. The raw source bootstrap needs an explicit
`--version VERSION` (`-Version VERSION` for PowerShell). An already unpacked release bundle can be installed with
`echo-setup install --from-dir ./bundle --config ./bridge.toml`.

At step 3, finish ChatGPT sign-in on the Echo screen: **Set up your Echo** shows **Sign in** for ChatGPT, then a
code, its URL and a QR of the URL. The installer waits until the Echo is signed in. Then approve the Port OS
code shown in the terminal and on the Echo screen, and say **Computer** when prompted. With `--host-signin`,
`install` and `update` instead stop the bridge core and show the ChatGPT code only in the terminal, as earlier
releases did. Use it when the Echo screen cannot be operated. If setup times out, a code
expires or you cancel, run the same bootstrap or native `install` command again. Keep the same release
source options (`--from-dir DIR` for an unpacked bundle, or any `--version VERSION` and `--release-base URL`
you used) and device options (`--adb PATH`, `--serial DEVICE`). Omit `--force` to
resume with the installed base config.

#### An Echo that was never on Wi-Fi

A rooted Echo that has never joined Wi-Fi has no network for ChatGPT, Port OS or the release download. Use
`-ReleaseDir` with an unpacked release, or `install --from-dir`, so the install itself needs no network. Before
step 3, `install` checks that the Echo reaches the internet. When it cannot, `install` starts the Echo software,
which shows **Set up your Echo** with its Wi-Fi row, and stops with `setup_wifi_required` (exit 1). With
`quickstart.ps1` the prompts come in this order:

1. `Wi-Fi network name (SSID) for the Echo`, asked once the Echo's Wi-Fi listener answers. Status is retried for
   about 30 seconds while the Echo software starts. If the Echo screen already joined a network, there is no
   name or password prompt.
2. `Password for NAME (press Enter for an open network)`.
3. `Run install again with the same options to resume?`. The resumed install finds the release installed,
   checks the network again and continues with ChatGPT sign-in on the Echo screen.

By hand: `echo-setup wifi join --ssid NAME` (the password is read from stdin), or join on the Echo screen, then
run the same `install` command again. A failed ChatGPT sign-in never leaves the Echo software stopped: `install`
starts it again before it reports the failure, so Wi-Fi and on-screen sign-in stay available.

`status --json` shows the installed version and runtime identity. `update --version VERSION` installs
another release, retains the installed base config and prompts, and keeps the running release as the previous
slot for `rollback`. Boot also returns to that slot by itself when the new release fails its first three starts.
`uninstall` retains credentials and settings. Use `uninstall --purge` to remove them as well. A format 2
release maintains the device with its own `echo-bridge install`; a format 1 release uses its bundled shell.
Existing screen app installs are retained.

`install` and `update` also give the Echo this PC's time zone, so its screen clock shows local time: Amazon's
setup sets it, and the install takes Alexa over. The installer reads the PC's IANA zone (on Linux `TZ` when it
names a zone, else `/etc/localtime`; on Windows the system zone). It changes the Echo only while its
`persist.sys.timezone` is empty or UTC/GMT and its tzdata lists the zone, and then says what it set. A zone
already chosen on the Echo is kept. The running screen picks the zone up at once. A failure here never stops
the install.

### Build from source

Use Linux with POSIX sh, Git, GNU Make, Python 3.12 and adb on PATH. Use a matching checkout and provision the
tools pinned in [CI setup](../.github/actions/setup/action.yml) before building. The bridge needs Rust 1.100.0,
the `armv7-linux-androideabi` target, Android NDK 27.3.13750724 (Linux API-24 clang), CMake and cached dependencies.
Codex runs inside `echo-bridge`, so the bridge build also needs Git, curl, patch, Perl, Python, tar and
sha256sum: `make prepare-codex-embed` fetches the pinned Codex source and the helper prepares its ARMv7 overrides.
Set `ANDROID_NDK_HOME` to the installed NDK, then:

```sh
make prepare-codex-embed
export ECHO_CODEX_EMBED_ARMV7_CONFIG="$(sh scripts/prepare-codex-embed-armv7.sh)"
make build-echo
make build-echo-screen
```

The Echo has no system CA store. Fetch the pinned Mozilla CA bundle that releases ship as `bin/cacert.pem`
and check its digest:

```sh
curl --fail --location -o /tmp/echo-cacert.pem https://curl.se/ca/cacert-2026-11-05.pem
echo '427c064216761a1e72a8b30f0d954d08cb6e4435a82091fb865afd20c8497285  /tmp/echo-cacert.pem' | sha256sum -c -
```

The screen build needs Java and `ANDROID_HOME` pointing to Android SDK platform 34/build-tools 35.0.0.
Use an operator keystore via `ECHO_SCREEN_KEYSTORE` for a stable update identity; preserve it privately.
The bridge output is `target/armv7-linux-androideabi/release/echo-bridge` (or under `CARGO_TARGET_DIR`).
The APK is `target/echo-screen/echo-screen.apk`.

`make dist DIST_VERSION=X.Y.Z` builds the release assets cold, in a temporary directory it deletes afterwards. It
builds `echo-bridge` with the `dist` profile in `.cargo/config.toml`: fat LTO, size optimisation (the real-time audio
crates keep `opt-level = 3`) and stripped symbols; `make build-echo` and CI keep `release`. To reuse build outputs
between dists, set `DIST_CACHE_DIR` (`scripts/package-dist.py build --cache-dir DIR`) to an absolute directory
outside the checkout and your home, such as `/var/cache/echo-release`. It keeps the Cargo home, the bridge and
installer target directories and the ARMv7 Codex overrides at fixed paths, and one dist at a time holds it. Cargo
rebuilds by source modification times, so a wrapper that cleans the checkout before a dist must keep the prepared
Codex source in `.cache` as well as `target`: `git clean -qfdx -e target -e .cache`. Without it,
`make prepare-codex-embed` fetches and prepares Codex again and every Codex crate recompiles.

During an operator-started A1 T5 window, the coordinator can run `sh a1-override.sh install /data/local/tmp/echo-bridge`
from an authorized root shell on the Echo after verifying the ARMv7 build and confirming that the fork's Wyoming
supervisor is already running one child from `/data/local/hassmic/hassmic`. Keep other writers out of the override
directory during the swap. The helper keeps a dated backup, atomically replaces the executable, prints the old and
new SHA-256 prefixes, and signals the verified child once. Check that the supervisor restarts `hassmic` and it
survives the one-minute process check. `sh a1-override.sh rollback` restores the newest complete backup through
the same procedure. If the helper fails, check the live executable and supervisor before retrying. A missing child
or stale staging file or lock needs coordinator recovery first. Keep the backups for recovery.

## Prepare and install configuration

Copy [the Echo example](../examples/bridge.echo.toml) to a private local `bridge.toml` and edit it.
Keep its `/data/local/echo-bridge` paths: a release install maps the installer-owned paths to `/data/local/echo`
when it writes the config. For a fork-managed install, the example's CA path predates the installer's `bin/`
layout: change it to:

```toml
[codex]
home = "/data/local/echo-bridge/private/codex-home"
ca_file = "/data/local/echo-bridge/bin/cacert.pem"
```

Edit the existing section rather than appending a duplicate. Keep `[home]` separate at
`/data/local/echo-bridge/home`; credentials belong under `private/`.
Use loopback for `echo.host`, `screen.listen` and `mcp.operator_listen`, with their example ports.
Configure your deployment's MCP resource URL and only the needed scopes/tools. The example uses public pilot
endpoints and the development CLI OAuth client; it is not proof of account access or a production registration.
Review the [full reference](configuration.md#configuration-reference) before granting effects.

The Port OS device-code default requests `endpoint:read`, `endpoint:write`, `message:send`, `group:read`,
`group:manage`, `subscription:read` and `subscription:write`, and permits the eleven Port OS MCP tools:
`control`, `endpoint_query`, `endpoint_show`, `endpoint_manage`, `group_query`, `group_manage`, `guide`,
`subscription_list`, `subscription_inspect`, `subscription_cancel` and `subscription_label_edit`.
You can set narrower `mcp.scopes` and `mcp.server.allow_tools` lists; an explicit empty tool list permits no tools.
An existing grant keeps its granted permissions until you explicitly link again. These defaults request
subscription permissions but do not start an event subscription consumer. Real-light control is authorized for
installed use; factory validation uses local synthetic devices and never acts on real lamps.

For source builds on a fork-managed Echo, from the checkout:

```sh
sh scripts/echo-install.sh install --config ./bridge.toml \
  --bridge target/armv7-linux-androideabi/release/echo-bridge \
  --ca /tmp/echo-cacert.pem
sh scripts/echo-screen-install.sh
```

Expected install success: `echo-install: installed`; screen success: `echo-screen installed`.
The installer copies files and seeds missing prompt files; it does not validate or rewrite TOML.
It retains an existing `bridge.toml` unless given `--force`, and always retains existing prompts.
It creates private/home directories with mode 0700 and configuration/prompts with mode 0600.
On a fork-managed install, on reboot the
[updated hassmic fork's satellite service](program/decisions.md#decided) starts the
bridge as `nobody` when both `private/launch.sh` and `private/bridge.toml` are present under
`/data/local/echo-bridge`. Update older fork scripts through the fork's own update procedure for boot
startup. Check `status` after reboot.

## Sign in, start, link and speak

A release install runs these steps through `echo-setup` as shown above. For a fork-managed source install,
stop before ChatGPT sign-in: the bridge and operator command cannot own the Codex home simultaneously.
Run the sign-in as the same non-root identity, with an interactive adb session:

```sh
sh scripts/echo-install.sh stop
adb shell -t /data/local/hassmic/runas nobody 3990,inet,input /data/local/echo-bridge/bin/echo-bridge signin --config /data/local/echo-bridge/private/bridge.toml
```

The terminal shows a URL and device code; the Echo screen does not. Open that URL on a phone or computer, sign
into the intended ChatGPT account and authorize the code. Wait for `signed in` before leaving the command. The
command has a five-minute deadline. On denial, expiry or failure, repeat sign-in for a fresh code; do not reuse
an expired code.
Codex keeps the credential in its private home (`codex.home`). Importing a desktop credential with `import-codex`
is deliberately unsupported in this backend. `signin --browser` exists for browser-capable hosts;
the device-code flow is appropriate on the Echo.

On the running bridge, **Set up your Echo** lists the remaining steps. Tap **Connect** to open Settings at Wi-Fi,
choose a network and return with **Back**. Tap **Sign in** for ChatGPT or **Link** for Port OS and follow the QR
instructions. Cancel returns to the checklist. The Wi-Fi row appears only on bridges that manage device Wi-Fi.
An API-key bridge counts ChatGPT as done, and a bridge without Port OS configured counts Port OS as done. Once
all applicable steps finish, the checklist stays complete across restarts and Wi-Fi outages.

When the running bridge later needs ChatGPT sign-in again, for example after a sign-out, the Echo screen offers
it itself: tap **Sign in to ChatGPT** and it shows the code, the URL, a countdown and a QR of the URL. Scan the
QR or open the URL, enter the code, and the screen returns to idle once ChatGPT approves. A short fanfare confirms the
account check when the speaker is idle and unmuted. The same sound confirms a new Port OS pairing.

```sh
sh scripts/echo-install.sh start
sh scripts/echo-install.sh status
adb shell /data/local/hassmic/runas nobody 3990,inet,input /data/local/echo-bridge/bin/echo-bridge link --config /data/local/echo-bridge/private/bridge.toml
```

Start requires the exact `echo-bridge` process name and a fresh hassmic `client connected` line within 20 seconds.
Status shows process identity, uptime, the sanitized hassmic link and five bridge log lines.
It is an observation command: exit 0 alone does not mean the bridge is running.
`link` talks to the running bridge's loopback control endpoint. The CLI prints `Verification URL: ...` and
`User code: ...` as soon as the Echo screen shows the fresh code. Open that URL on your phone, enter the code,
and review the requested permissions under the intended Port OS account. The CLI prints `MCP linked` after it
stores the approved grant. Run the same command for a fresh code if approval is denied or expires.

Say **“Computer, what time is it?”** and check that the screen and spoken reply agree.
Conversation is the default; requests needing tools are delegated to the runner. Further speech during the
default 15-second listening window continues the same run. The separate Live idle timeout reuses the call
between wakes. Device/audio/provider success still needs the operator's actual observation.

## Change settings, update or remove

Open Settings on the screen for voice, continued-listening enable/duration, daily cap and tool-call cap.
Changes are saved in `home/settings.toml`. During a call they remain pending until a safe between-call boundary;
the screen reports applied or pending. If automatic replacement fails, stop/start applies the saved settings.

For other base settings, edit your local `bridge.toml` and keep a private backup of the installed config.
Use a matching native installer and release bundle with `--force` support. On Windows PowerShell run:

```powershell
.\echo-setup-VERSION-windows-x86_64.exe install --config .\bridge.toml --force
```

On Linux run:

```sh
./echo-setup-VERSION-linux-x86_64 install --config ./bridge.toml --force
```

Include the release source and device options you used for the original install. The installer stops
the bridge, replaces `private/bridge.toml`, and guides startup and setup. Existing prompts, the saved
settings overlay, credentials and grants are retained. A saved overlay still wins for its five keys.
Native `rollback` returns to the previous verified release and starts the bridge. Restore a previous
base config separately from its private backup.

For a Linux source build, run the following from the checkout. Continue after each command succeeds.

```sh
sh scripts/echo-install.sh stop
sh scripts/echo-install.sh install --config ./bridge.toml \
  --bridge target/armv7-linux-androideabi/release/echo-bridge \
  --ca /tmp/echo-cacert.pem --force
sh scripts/echo-install.sh start
```

For an optional screen pack, use the [local directory push](screen-packs.md#local-push) from a Linux
authoring host. It places a validated `<name>@<version>` directory under the installed home’s `screens/`.
For a hosted pack, open Settings > **Load screen packs** on the paired screen, enter the HTTPS URL and
its 64-digit hexadecimal SHA-256 digest under **Add from URL**, then choose **Download pack**. Use
**Refresh packs** to check installation. Select the installed pack and choose **Use screen pack**
in the same [paired controls](screen-packs.md#paired-controls).

### Connections from a PC

Settings on the Echo and the voice can add [connections](configuration.md#connections). `echo-setup connection`
does the same from a PC over USB, while the bridge runs. `echo-setup` below stands for the installer you downloaded:

```sh
echo-setup connection list
echo-setup connection add notion
echo-setup connection add https://mcp.example.test/mcp --name docs --auth key
echo-setup connection add gmail --client-id CLIENT_ID
echo-setup connection signin gmail
echo-setup connection key docs
echo-setup connection app gmail --client-id CLIENT_ID
echo-setup connection approval docs read-only
echo-setup connection remove docs
```

- `add` takes a name that `list` shows, or an https address with `--name`. `--auth` picks the way in: `oauth` (a
  sign-in), `own-app` (a sign-in with your own app) or `key`. `--header` sends the key in another header; it is only
  for a key at an address.
- A key, or the secret of your own app, is asked for and not shown as you type. A script can pipe it in as one line
  of stdin. There is no argument, environment variable or file for it. The client id is not a secret.
- `signin`, and `add` for an `oauth` service, open the sign-in page in this PC's browser and wait until it ends.
  `--no-browser` only prints the address. The PC must be on the Echo's Wi-Fi, and the browser warns once about the
  Echo's own certificate. The Echo starts a sign-in once no conversation is open.
- Your own Slack or Asana app must list the Echo's redirect address exactly. `echo-setup connection add slack` (or
  `asana`) prints it on a line of its own, also before you have a client id. `add` and `app` print it again before
  they ask for the secret, and `list` shows it too. Google apps need no such address here.
- After `add` or `app` stores your own app, wait until no conversation is open, then run `signin`.

Some services, such as Google, send a finished sign-in to `127.0.0.1` on the PC. While a sign-in waits, `echo-setup`
leads port 8766 of the PC to the same port on the Echo with `adb forward`, and removes that forward at the end, also
after an error or Ctrl+C. For these services the page that opens is the Echo's own: choose **Sign in** there, and
ignore its box for a copied address. If another program holds port 8766, the command stops before it asks the Echo.

To unlink Port OS while the bridge is running:

```sh
adb shell /data/local/hassmic/runas nobody 3990,inet,input /data/local/echo-bridge/bin/echo-bridge unlink --config /data/local/echo-bridge/private/bridge.toml
```

Unlink is handled by the grant owner and revokes/removes its grant. It does not sign out of ChatGPT.
For removal:

```sh
sh scripts/echo-install.sh stop
sh scripts/echo-install.sh uninstall
```

Uninstall verifies stop and removes installed bridge artifacts while retaining `private/` and `home/`.
`sh scripts/echo-install.sh uninstall --purge` also deletes those directories, including credentials, audit,
notes, settings and prompts. Purge is destructive; local credential deletion is not provider-side revocation.
For a source-installed screen, `sh scripts/echo-screen-install.sh --uninstall` removes the home selection and APK.
Neither bridge uninstall nor screen uninstall removes hassmic.

## Troubleshooting

| Observation | Meaning and recovery |
| --- | --- |
| `no Home Assistant link` in hassmic `boot.log` | hassmic has no Wyoming client. This is also the signature when Echo's bridge is absent, not a requirement to install Home Assistant. Check bridge status, configuration and loopback Wyoming port. |
| Process not found by name | Lifecycle uses `ps -A -o PID,NAME` and exact `echo-bridge`, then checks uid. A renamed process is not a safe lifecycle match. Use installed binary paths and the supplied launcher; do not bypass a failed identity check. |
| SIGTERM around 17 seconds after an adb-launched start | The recorded attached-shell launch died with its adb session. Use the installer start path: `setsid` detaches and the launcher holds stdin open. Redirecting stdin to EOF also stops the bridge. |
| Network deadline despite working root networking | The non-root launch needs Android network group 3990 as well as inet. Use `runas nobody 3990,inet,input`; do not switch to root to hide the error. |
| TLS/certificate failure | The Echo has no system CA store the bridge can use. Set absolute `codex.ca_file` to the installed PEM bundle; it also supplies bridge OAuth/MCP trust roots. |
| Echo asks to link Port OS again, or `/healthz` shows `"mcp":"relink_for_scope"` | The current grant lacks a permission required by a called tool. Run the link command above and review the requested permissions. Then ask for the action again. |
| Native `start_failed` | Installed files remain available. Use the same installer and device options with `doctor` to diagnose startup and `status --json` to check runtime identity and version. After fixing the prerequisite, repeat the original `install` with the same release source and device options and omit `--force`. If the installed base config is invalid, correct your local file and use the [forced reinstall](#change-settings-update-or-remove) to replace it. |
| Home already owned / second start refused | Stop the existing owner and wait for cleanup before sign-in/start. Do not delete the lease or blindly kill an unknown process. |
| Invalid base / rejected settings | An invalid base prevents startup. An invalid overlay is rejected wholly and the validated base is retained with a warning. Correct the reported field and retry. |

These signatures and launch constraints come from [measured baselines](program/baselines.md) and
the [launch contract](architecture.md). Logs can contain private operational data;
keep them private and redact before sharing. A successful lint or status command does not prove microphone,
credential isolation, release availability or Live entitlement.
