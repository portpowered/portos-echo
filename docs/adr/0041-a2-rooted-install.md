---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: proposed
---

# A2 rooted Athena installation

## C1 native release

Format 2 releases use the A2 transaction by default. The signed screen APK is embedded in the bridge.
Release assembly compares the exact bytes against the signed APK input, records its SHA-256 in the manifest
and verifies the archived bridge before publishing. The stand-alone APK and device-side scripts are absent
from format 2 releases. Verified format 1 releases keep the fork path and their matched native installer.

The host pushes only the bridge into a protected stage. It streams the manifest, compatible runtime members
and the separately verified policy tool on bounded stdin. The native installer verifies the candidate again
before publishing `bin/next` under the existing transaction lock. Format 2 updates require the same shared
runtime assets and retain the selected previous bridge and its embedded screen. Before parking the
supervisor, an update compares the candidate's signing certificate with the retained screen and with
the installed screen, when present. Rollback also checks the installed screen before promoting the
previous slot. A signer mismatch leaves both slots and the active receipt intact.

The Release workflow requires a single persistent signing key. The release owner supplies the base64-encoded
single-key PKCS#12 keystore and its password through `ECHO_SCREEN_RELEASE_KEYSTORE_BASE64` and
`ECHO_SCREEN_RELEASE_KEYSTORE_PASSWORD` and pins its lowercase certificate SHA-256 in
`ECHO_SCREEN_RELEASE_SIGNER_SHA256`. Android SDK verification and the pin comparison run before the signed
APK is passed to release assembly. Local and targeted builds can use disposable keys for testing.

- `echo-install.sh` maps to `echo-bridge install` and the boot supervisor for transaction and lifecycle work.
- `echo-install-release.sh` maps to native archive verification and private staging with `echo-setup`.
- `echo-install-setup.sh` maps to the boot role's screen installation and the native account, wake and doctor
  operations. The host confirms a changed boot ID before preparing the paired screen and starting account setup.

### Deferred from C1

- Screen Presentation in World and the simulated lip-sync and pacing goldens remain at C1-WORLD.
- In-process Codex and `tools: parity ok` remain at B2-PARITY. The installer prints the observed device checks.
- Provision the release signer at TAG-RELEASE. Android Package Manager compatibility, HOME behavior and
  fresh setup with real accounts remain at C1-T5.
- Public index and asset publication are verified at TAG-RELEASE.

## Format 1 and A2 compatibility

The native installer on Windows and Linux offers `install --install-path a2` for an already rooted athena or cronos.
The default on an unowned or fork-managed device remains the legacy bundle through coordinator A2 T5.
An active A2 receipt resumes through the A2 owner. Conflicting ownership stops setup before either installer
runs.

The host verifies the release and downloads the Magisk policy tool separately. It pins the APK over HTTPS,
extracts the bounded ARM32 deflate member, and verifies its digest. For A2, the native host checks archive
members against the manifest and pushes the same verified snapshot used for an offline bundle.
The device install command verifies the staged release again and publishes
`bin/next` under the installer lock. The transaction creates the A2 layout and removes newly created
directories when a deterministic failure restores the previous state. It retains the fork hook and policy
preimages during takeover. Migration remaps installer-owned paths in the copied live and saved configurations.
The release's A2 boot role owns screen installation and starts the core and local Wyoming device roles.

Native setup retains the selected adb device over reboot. It parks the new install before reboot. That park once
kept a signed-out core from exhausting the boot attempts; since `bridge.awaiting_signin` counts as healthy
(2026-12-07), it only keeps setup in charge of the first start. Setup hands the bridge back before ChatGPT
sign-in: see [First install without Wi-Fi](#first-install-without-wi-fi-2026-12-18). Before account work it
observes a different boot ID and verifies the
installed release and the identity of any running core. A2's private transport uses the boot role's supplied
core credentials and park acknowledgement for account and credential operations. The existing prompt and
forward owners handle ChatGPT, Port OS and API-key mode. Setup verifies that the requested release stabilized as nobody
after account admission, then captures the local run cursor before asking the operator to wake the device.
A2 wake confirmation uses a fresh run from the local satellite and the existing paired setup observations.

An A2 update verifies the staged release, waits for the supervisor to park, and promotes the candidate while retaining
the last stable release ([try accounting at update](#try-accounting-at-update-2026-12-23)). `bin/boot`, the
supervisor the init hook runs, is never a copy: a first install makes it a second hard link to the installed release,
and every update or rollback re-links it to the release that already ran (the retained previous slot, or the restored
current one; an update that retains nothing keeps it). One file exists per release, and a bad update can never be
the supervisor that judges it. The slot checks allow a link count of two only when the other link is `boot`, `current`
or `previous` in the same root-owned `bin` directory. The current and previous slots share the CA bundle and, for a
format 1 release, the screen APK. Updates require those assets to match byte for byte so boot can switch slots without
changing their dependencies. Releases before the bridge-only release (#461) also ran `bin/codex-app-server`
(≈ 159 MB); no release ships it now, so it is a retired asset that stays only while a release that may need it can
still run. Boot owns candidate readiness and the three-tries policy. Setup checks the boot journal and
observed core identity before reporting the requested version as running.

Setup runs an update with the staged candidate's own installer (`STAGE/bin/echo-bridge install --host update STAGE`),
as receive-stage and repair already do; rollback and uninstall still run the installed `bin/boot`. So an installed
installer never has to understand a newer bundle layout. The rotation copies no release: it renames the staged
executable into the rotation directory, then changes slots with `renameat2(RENAME_EXCHANGE)` (an update swaps the
candidate into `current` and the old current into `previous`; a rollback swaps `previous` into `current`). `bin/current`
names a whole release at every step, and a failed step undoes the applied swaps in reverse and returns the candidate to
its stage. The release that leaves both slots is freed only after the receipt commits and `bin/boot` is re-linked. The
peak extra space on `/data` is the staged release itself; setup checks that much plus a 64 MiB margin before staging.
A filesystem without `RENAME_EXCHANGE` is refused before any slot moves.

After that, still inside the committed update or rollback, the installer removes `bin/codex-app-server` when none of
`bin/current`, `bin/previous` and `bin/boot` may need it. A slot keeps no manifest, so each release is judged by its own
bytes: a release that carries a bridge-only marker never starts the Codex child. The marker is
`PORTOS_ECHO_A2_BRIDGE_ONLY_RELEASE_V1` from this installer on, or the manifest refusal
`install manifest lists a retired member` that #461 added, which update 5 carries. A release with neither (update 4
and earlier), or one the installer cannot open as a trusted release, counts as needing the asset, so it stays for a
pre-B1 rollback slot or supervisor. The freed bytes are recorded as `codex-app-server=BYTES` in
`bin/.install/retired-assets`; the receipt is unchanged, because an older `bin/boot` runs rollback and uninstall and
refuses unknown receipt fields. A crash or failure before the removal keeps the asset, and the next update or rollback
frees it; uninstall removes it as before. On the Echo after update 5 (`current` bridge-only, `previous` = `boot` =
update 4) the asset stays; the next update retains update 5 as `previous` and `boot`, and frees it.

Last, a committed update or rollback restarts the running A2 init services while the supervisor is parked, the
firewall writer first. Init starts them only at boot, so without this they keep running the files `bin/boot`
named then. The restarted writer runs the rules of `bin/current`
([ADR 0039](0039-a2-boot-supervision.md#writer-follows-current-amendment-2026-12-04)). The restart comes after
an update's `[codex.exec]` config write, so the restarted supervisor reads the updated `bridge.toml`. A failed
restart keeps the running services and does not undo the rotation.

Manual rollback promotes a verified previous slot when available. On a first takeover it restores the
fork hook and hands back the latest private state and home data if the fork copy still matches its
takeover preimage. The original fork configuration and launcher are retained. Uninstall leaves private
and home data, and the device role's `device-state/` ([ADR 0039](0039-a2-boot-supervision.md)), in place
unless asked to purge the A2 copy. Retirement restores the on-device policy and boot effects, reboots, verifies
the hook, policy and service state, restores the boot effects again (a boot
between the halves that still ran A2 repeats its takeover, which disables the fork's HOME app), then completes
cleanup. After cancelled first sign-in, retirement can reuse the acknowledged onboarding park once account work
has stopped. A pending or corrupt receipt stops native operations and preserves the recovery record for
inspection. One exception: native `echo-setup` repeating the `rollback` or `uninstall [--purge]` that left a
retirement waiting for its reboot resumes it. It reads only the operation and purge flag of the pending receipt,
then runs `finish-retirement`, which verifies the whole record, and reboots once more if that boot still ran A2.
Any other pending receipt keeps `a2_owner_unverified`.

On the device, `echo-bridge install --update --stage ABSOLUTE_PATH`, `echo-bridge install --rollback`, and
`echo-bridge install --uninstall [--purge]` require Android root and request a reboot after a mutation unless
given `--no-reboot`. A rollback to the fork or an uninstall first reports pending with exit 1. Reboot manually
if using `--no-reboot`, then repeat the same command from a retained release executable. Exit 0 confirms that
restoration was verified and cleanup finished. Native `echo-setup` performs the reboot and confirmation as part
of its command.

`echo-bridge install --repair --stage ABSOLUTE_PATH --host-stage --no-reboot` replaces, in place, an A2
release that never ran: its init hook is one listed in `echo_contracts::a2::REPAIRABLE_HOOK_SHA256`, it kept
no previous release, and no supervisor holds the boot lock. The result matches a fresh install of the staged
release. Native `echo-setup install` uses it only in that state, then reboots; every other state goes
through the installed `bin/boot`.

## Echo Show 5 (2nd gen) addendum (2026-12-15)

A2 also installs on the Echo Show 5 2nd gen (`cronos`). The device installer accepts only these
(`ro.product.device`, build) pairs and refuses anything else as `unsupported Echo model or firmware`:

| Model | Build property | Accepted values | Policy owner |
| --- | --- | --- | --- |
| `athena` (Echo Show 8 2nd gen, Android 9) | `ro.build.display.id` | `PS75751.7809N`, `PS75741.7080N` | vendor |
| `cronos` (Echo Show 5 2nd gen, Android 7.1) | `ro.build.version.incremental` | `0013759593604` (NS65751), `0013222532484` (NS65741, 8149) | boot image |

### Prerequisite: the root boot image

cronos is neither A/B nor Treble. It has no `/vendor/etc/selinux/precompiled_sepolicy`, and its policy is
`/sepolicy` in the boot ramdisk. Root it first with part 1 of the
[fork's](https://github.com/portpowered/echo-dot-assist) `scripts/install-boot.sh`, which builds a root boot image
from the device's own `boot.img`. That image runs a root adbd, drops `verify` from the fstab (so `/system` mounts
without dm-verity and can be remounted read-write), and patches the ramdisk policy. The patch applies
`devices/cronos/sepolicy.rules`, then `scripts/system/sepolicy-hassmic.rules`, then the su mirror from
`scripts/system/sepolicy-mirror.sh`. A2 never builds, flashes or edits a boot image, and it does not need the
fork's `/system` install of hassmic.

### Policy in the boot image

When the boot image owns the policy, A2 writes no policy file, creates no `/vendor` backup directory and never
remounts `/vendor`. Before any effect, it runs the verified magiskpolicy with
`--load /sys/fs/selinux/policy --print-rules`. It then requires the live policy to have:

- `type hassmic`
- `allow init su process` granting `transition`
- `allow su hassmic process` granting `transition` and `dyntransition`
- no `permissive hassmic`
- no `allow hassmic … property_service`
- no hassmic `process` grant of `dyntransition`, `setcurrent`, `setexec` or `ptrace`

If anything is missing, the install stops with
`live SELinux policy lacks the hassmic domain; flash the root boot image built with the hassmic policy`.

The receipt records `"policy":"boot_image"`, placed before `fork` so echo-setup's retirement probe still matches
the receipt's tail. Vendor receipts omit the field, so athena receipts keep their exact bytes. An older
`bin/boot` refuses unknown receipt fields, but no older release accepts cronos, so every installer that can meet
a cronos receipt can read it.

The receipt keeps the same `policy` step on both models. On cronos, install and undo do no policy work at that
step. Update and rollback rotations already leave the policy alone. Retirement records no policy preimage, makes
no policy switch and leaves `/vendor` alone. `finish-retirement` verifies the hook and services as on athena, but
not a policy preimage. A receipt whose policy owner differs from the running model's is refused.

### Decision: the fork's hassmic domain stands in for `DOMAIN_RULES`

The fork's hassmic domain meets the intent of A2's `DOMAIN_RULES`, so A2 does not reapply them on cronos:

- `scripts/system/sepolicy-hassmic.rules` is textually A2's `DOMAIN_RULES`. A2 derived its rules from the pinned
  fork (7e0c758).
- `sepolicy-mirror.sh` does what A2's inbound rules do:
  - gives hassmic su's attributes; the live `type hassmic { mlstrustedsubject netdomain appdomain domain }` is
    that mirror
  - copies each `allow X su` to `allow X hassmic`
  - copies su's domain transitions, skipping permissive targets and names that are not plain identifiers
- `devices/cronos/sepolicy.rules` plays the role of athena's `MODEL_RULES`. On cronos, su is permissive in the
  stock policy.

A2 checks the outcome rather than the text. The live check above holds the properties `confined()` holds after
A2's own patch on athena.

### /system and boot effects on 7.1

`/system` is its own mount on cronos rather than `/`. With verity off it sits on the raw partition, so the
existing remount, including the block read-only mark handling, applies unchanged. The boot role is unchanged:
`wlan0`, iptables with the xtables lock (`-w`) and `-restore --noflush`, and the resolver properties match the fork's
cronos lockdown.

### Device shell on 7.1

cronos has no awk, and mksh arithmetic is 32-bit. The A2 disk preflight (`install-free`, `install-capacity`) and the
wake-confirmation trace projection run with sh, sed and toybox only. Byte sums stay exact in nine-digit parts, with
the same 2^53 limit and frames as before, so athena sees no change.

cronos also has no `sha256sum`, and its `head` takes only `-n`. A2 never falls back to `sha1sum` or `md5sum`. Where
the device lacks `sha256sum`, A2 hashes with its own binary: `echo-bridge install --sha256` prints the line
`sha256sum` prints for stdin. Each device script defines a `sha256sum` function only when the command is missing, so
athena runs its scripts as before.

- **Staging.** The stage `mkdir` also reports `no-sha256sum`. The staged binary can hash only after it is itself
  checked, so the host first pulls it back from the root-only stage and compares that copy with its own SHA-256
  record. `VERIFY` then runs with `sha256sum` defined as the candidate: it hashes itself again, then the frame, and
  then a staged config. If the copy differs, nothing on the device runs. On athena the staging command, its stdin
  records and the frame are byte for byte what they were.
- **An installed release.** The repair probe, `--force` config staging and the trace projection hash with the
  installed `bin/boot`, behind the guard `echo-setup` already uses to run it. A `bin/boot` without the operation
  hashes nothing. The repair probe then reports `installed`, config staging fails, and the projection is
  unavailable. No release older than the operation accepts cronos.
- **`head -c`.** The trace projection uses `head -c` where it works and otherwise reads the regular file with
  toolbox `dd`: whole 4 KiB blocks, then single bytes. It reads the prefix's last byte with `dd skip`, not
  `tail -c 1`, because the host's uutils `tail` can print more than one byte from a pipe fed in parts.

No frame, receipt, cursor or `--host` operation changed. An installed athena `bin/boot` validates nothing new.

Open, cronos only:

- The Alexa takeover list is athena's (`echo_boot::alexa::PACKAGES`). cronos adds packages, rotation settings and
  a net-bounce broadcast. Fire OS persistent apps on 7.1 ignore `pm disable`, which is why the fork moves app
  folders off `/system`. Since 2026-12-19 the takeover leaves a persistent `amazon.speech.sim` enabled and
  returns a journaled one to its saved state (ADR 0039): disabled, it crashed every few minutes on cronos.
- Since 2026-12-19 the takeover also closes every other Amazon app one rule lets go, on both models
  (`echo_boot::apps`, ADR 0039): persistent apps, the WebView, library providers, framework and vendor apps and
  the download provider stay. It reaches an installed Echo one update after the release that ships it, since
  `bin/boot` runs the takeover. A kept persistent app can crash without a closed one; a crash is fixed by widening
  the keep rules, which hands the app back. On cronos the kept SpeechUi needed `amazon.speech.davs.davcservice`
  (`GenericDavsService UnAvailable` in `logcat -b crash`), which the takeover keeps beside it since 2026-12-22.
  Sidewalk and Android's Settings crashed without `com.amazon.device.messaging` and `com.amazon.device.settings`,
  kept by name since 2026-12-23. Settings kept crashing, because its Alexa locale sync reads a config bundle
  that was never downloaded on cronos; since 2026-12-23 the takeover also disables that one service,
  `com.android.settings/com.amazon.settings.device.SettingsInitializationHelperService`, journaled, and hands it
  back on uninstall (`echo_boot::alexa::CLOSED_COMPONENTS`, ADR 0039).
- Since 2026-12-23 a hand-back or restore forgets its journal entry only once Android has written the state to
  `package-restrictions.xml` or the `settings_*.xml` files, about 10 s after the change on cronos; a reboot sooner
  had brought ADM and the remote settings back disabled with no entry left (ADR 0039).
- Making the fixed list per-model changes the journal contract that an athena `bin/boot` validates.
- `echo-setup wifi` tries the Android 9 `IWifiManager` signatures first, then 7.1's (ADR 0034). `wifi status`
  works on a cronos device once the device role runs (2026-12-18); `wifi join` is unproven there.
- The echo-lab residue check in `install-capacity` still reads with `head -c`. It runs only when lab residue is
  present. On cronos it then reports the residue as unverified, and the install stops.

### First install without Wi-Fi (2026-12-18)

The first cronos install ran on an Echo that had never joined Wi-Fi. ChatGPT sign-in failed with
`setup_account_failed`, and the install stayed parked: the pre-reboot park left `private/run/stop`, and the account
error returned before setup removed it. Every role stayed parked, including the device role that serves
`echo-setup wifi`, so Wi-Fi reported `wifi-unsupported` and nothing on the Echo could recover. The fix:

- **Egress check.** Before step 3, A2 setup reads the parked `doctor`'s `egress` verdict, up to three times. On
  `failed` it hands the bridge back (below), waits up to 60 s for the device role's Wi-Fi listener and stops with
  `setup_wifi_required` (exit 1). The Echo then shows **Set up your Echo** with its Wi-Fi row, and
  `echo-setup wifi join` works. An unknown verdict lets setup continue. Running `install` again resumes.
- **Sign-in on the Echo screen.** By default, step 3 hands the bridge back and waits until the running core is
  signed in: the operator taps **Sign in** on the Echo screen. With `--host-signin`, `install` and `update` keep
  the parked sign-in from the PC, for an Echo whose screen cannot be operated. API-key mode stays parked for its
  check.
- **Hand-back.** It runs `stop` (park), `recarry` and `start`, all existing `--host` operations. `recarry` keeps the
  fork's newer credentials, as the parked sign-in did. A failed host, API-key or Port OS link account step now runs
  `start` before it reports, unless the account lock is unsettled; cancellation follows the addendum below. A link
  that fails or is cut off is settled by the authored `stop`; before this, a link after an on-screen sign-in left the
  core stopped.
- **Port OS code page.** Port OS returns `verification_uri` as `https://portoperatingsystem.com/oauth/device/verify`.
  Setup accepts that page, `/oauth/device`, and the earlier `https://auth.portoperatingsystem.com/device`, each with
  or without one trailing slash. It still refuses other hosts, userinfo, ports, queries and fragments.
- **Account children.** A host sign-in child sets `PR_SET_PDEATHSIG` to `SIGKILL` after it drops to the core
  identity, then checks that its parent is still the host operation. When the adb session ends, for example on
  Ctrl+C, the child dies, so it cannot outlive the host operation and keep `bin/.install/account.lock` held.
- **No previous slot.** The supervisor retries `current` instead of exiting when the third failed try finds no
  `bin/previous` ([ADR 0039](0039-a2-boot-supervision.md)).

No frame, receipt, cursor or journal format changed, and no `--host` operation was added. `install`'s journey on
an Echo that is online is the same until step 3.

### Ctrl+C during setup (2026-12-19)

On a cronos `update` the operator pressed Ctrl+C at the voice step ("Waiting for a played reply"). Setup exited with
`setup_cancelled`, but `private/run/stop` was present afterwards and the supervisor stayed parked; only
`bin/boot install --host start` brought the core back. A setup timeout at the same step left the core running.

The marker is written only by `--host stop`, `request-park`, `reclaim-caches` and the update and rollback
transactions. Several setup steps run while the supervisor is parked: the onboarding park after reboot, the
`--force` or API-key config write, `--reclaim-caches`, screen preparation, the egress probes, and the host or
API-key account steps. Before this addendum, Ctrl+C in any of those windows returned at once and left the park
behind. The voice step itself runs no parking operation.

- **Cancellation resumes.** In `install` (after step 2) and in a committed `update`, `setup_cancelled` now ends
  with one bounded `start` (20 s), the same existing operation the hand-back uses. `start` removes the marker
  and does nothing to a running supervisor, so the Echo keeps running after Ctrl+C at any step, as after a
  timeout. If `start` fails, setup reports `start_failed`.
- **Account work in flight keeps the park.** When Ctrl+C drops a sign-in, Port OS link or API-key check that had
  already started on the Echo, setup settles it with the authored `stop` and keeps that park, as before. It
  reports `setup_account_cancelled` (exit 1). The fix text tells the operator to run `install` again (or the same
  quickstart command); the resumed install hands the bridge over and starts it. An unsettled account lock still
  reports `setup_account_unsettled` and keeps the park; running `install` again settles it once the dropped command
  has exited. A cancellation before an account command started on the Echo is treated like any other step.

No `--host` operation, frame or receipt changed.

### Try accounting at update (2026-12-23)

An update retains `current` when it is stable: boot's proven record (`bin/.boot/proven.sha256`,
[ADR 0039](0039-a2-boot-supervision.md)) names it, or the journal shows no attempt open and no failed tries. Otherwise
it retains an existing `previous` slot, whether or not boot selected it, since only an update that trusted a release
puts it there. With neither, as on a first install whose release never stabilized, it replaces `current` and retains
nothing; `bin/boot` then stays the replaced release's supervisor, which already ran, so the candidate never judges
itself. The update no longer refuses with `no stable A2 release to retain`. That refusal held within 60 s of every
core start, since supervisors before 2026-12-23 open an attempt at each start, and for good on a first install that
never stabilized, which is exactly when an update is needed.

The update reads the journal before it parks the supervisor. Parking cancels the attempt, and the journal of an older
supervisor cannot then tell a stable release that just restarted from a new release on its first try; trusting the
second would retain a release that never proved itself. Until a supervisor that writes the record is `bin/boot`, an
update within a minute of a core start therefore retains `previous`, or nothing, in place of a stable `current`.
Status reads the same stability. No receipt, journal or frame format changed: the record is a separate file that older
releases ignore.

## Deferred

- Slot-specific auxiliary assets require changes to the boot role and its fallback contract. A2 updates
  preserve the installed shared assets.
- The shared A1 wake model and selection stay available to the fork after rollback or uninstall.
- B2 and C1 own tool parity and the complete quickstart doctor verdict.
- The coordinator's A2 T5 owns physical USB, reboot, SELinux, Wi-Fi and acoustic wake on a rooted Echo.
- Fork retirement follows A2 T5. The legacy installer stays available during the rollout.
