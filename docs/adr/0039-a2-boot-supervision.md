---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: accepted for the A2 boot role
---

# ADR 0039 A2 boot supervision

`echo-bridge boot run` is a selectable Android root role. It keeps the existing
device and core entry points and uses the [A2 installation layout](../design/2026-11-22-single-binary-plan.md#6-installer).
The I/O-free `echo-boot` crate owns slot selection, the stop handshake and
restart timing. The bridge supplies the clock, filesystem and children through
`HostOps`. Journal encoding uses the workspace's existing serde dependencies.
The launcher uses rustix's locked process, filesystem and thread APIs in a
single-threaded re-exec before dropping credentials.

The supervisor records a current-slot attempt before launching core and
reconciles an unfinished attempt at startup. The journal uses a SHA-256 digest
of `bin/current` as its generation. Core must emit the existing
`{"event":"bridge.ready"}` line on its own stdout and reach 60 s of uptime to
clear failed tries. The reset needs a live observation at or after the deadline,
or a known exit time at or after it. Android's process observation reports exit
status without an exit timestamp. If the first observation at or after the
deadline finds the child already exited, the attempt spends a try. The third
failed try prevents further current starts.
After reaping the old pair, the supervisor validates `bin/previous`, records
its selection and logs the two digests. Promotion remains an installer action.
When there is no `bin/previous`, as after a first install, the third failed try
cannot fall back. The supervisor then keeps `current`, records it at two failed
tries with no attempt and logs `no previous release`. The next start is still on
trial, so it never reads as stable, and a release that later runs with a
previous slot falls back as before. It never exits, so init does not
crash-loop on a journal it cannot satisfy (2026-12-18).
A root-only journal is atomically replaced and synced in `bin/.boot`.

Proven releases (2026-12-23): only a release that has never proven itself is
on trial. The first time the current slot's core meets the 60 s rule, boot
writes that release's digest to `bin/.boot/proven.sha256`. While that record
names `bin/current`, a core start opens no attempt, and an attempt a resume
finds open is cancelled, not charged. An unplug, an OOM kill or a start that
misses the 60 s rule on a loaded Echo Show 5 (about 1 GB RAM, cold boot
about 60 s) therefore restarts a proven core on the usual backoff without a
try. Before, every core start opened an attempt, three such interruptions in a
row moved the selection to `previous` until the next install, and nothing told
the user. A release still on trial keeps the rules above: an interrupted
attempt, including a reboot or power loss, spends a try, since the release
itself may have caused it. A previous release that reports ready after a
fallback proves nothing about `current` and writes no record. The record is
best effort and read leniently: a failed write leaves the release on trial at
the next boot, and a missing, unsafe or malformed record reads as none. Every
update changes `bin/current`, so a new release is on trial until it proves
itself, and a rollback's restored release proves itself again. The 60 s rule
still stops a proven core that is not ready, but only on its backoff.
`selection.json` is unchanged. `Selection` denies unknown fields, and both an
older `bin/boot` and an older installer must read what a newer `bin/boot`
writes, which a new field would break. Older supervisors ignore the separate
file and keep charging every start, so the fix applies once a release that
has it becomes `bin/boot`, one update after it ships. The installer reads the
record too (ADR 0041, try accounting at update).

Device runs the A1 satellite with `device -P wyoming -D -E` and the existing
Android Unix socket. It uses uid 1000, real gid 3990, effective and saved gid
1000, supplementary groups 1000, 1005, 3003, 1004, 1002 and
`u:r:hassmic:s0`. Core runs in its own session as uid 9999, gid 3990 and
supplementary groups 3990, 3003, 1004, using `private/bridge.toml`,
`private/bridge.trace` and `home/`. The device launcher requests its exec
context through the fixed Android shell entry point. The launcher pauses before
the selected role starts so the parent can verify session and credentials
and, for device, the SELinux domain. Failed setup stops the affected launch.

The device role keeps the satellite's state (volumes, wake word, pairing keys, screen home, arbitration) in
`device-state/`, which the launcher names in `HASSMIC_STATE`. The satellite's built-in default,
`/data/local/hassmic/state`, is the fork's and A2 does not own it. As root, before dropping to uid 1000, the
launcher creates `device-state/` owned by 1000:1000 with mode 0700. When it is absent, or empty while the fork's
state exists, the launcher copies the fork's state in once, with its modes: only directories and singly linked
regular files uid 1000 owns, from a fork directory owned by uid 1000 or root that others cannot write, without
links or dot names, within 16 MiB a file and 64 MiB in all. The copy is staged as `.device-state.migrating` and
renamed into place, so an interrupted copy starts over and existing A2 state is never overwritten. The fork's
directory stays for a rollback to the fork. If the directory is unsafe or cannot be made, the launcher logs it
and that launch keeps the fork's path. The launcher is `bin/boot`'s, so an update that brings this behaviour
applies it once that release becomes `bin/boot`.

Stable children restart after 3 s. Successive quick exits double the delay up
to 300 s. Core keeps its stdin pipe until shutdown, when closing it lets the
existing shutdown path run. A stop marker at `private/run/stop` cancels the
attempt and parks both roles. The supervisor reaps the child groups before
writing `private/run/finished` as nobody. Removing the stop marker clears
the acknowledgement and resumes supervision. The supervisor lock admits one
supervisor. It is close-on-exec, so no role holds it: a role orphaned with an
inherited lock once kept every later supervisor out until a reboot. Each child
instead dies with the supervisor that started it. Roles other than the device
role set the parent-death signal after their last credential change. The
device role's exec into its SELinux domain clears it, so the satellite sets it
again from `ECHO_BOOT_SUPERVISOR` after that exec.

Launch deadline and orphaned satellites (2026-12-19): the launcher must reach
its pause within 30 s, not 2 s. On the Echo Show 5 (slow eMMC, ~1 GB RAM, CPU
busy with Amazon's apps) a cold launch after an update missed 2 s three times
in a minute and boot fell back; once cached, the same release started. A launch
that fails setup or misses the deadline is stopped and retried on that role's
backoff, as an exit is, while the other roles keep running. A core launch
spends one try, journaled before anything could restart boot, so the next
supervisor does not charge it again. Only a launch whose process cannot be
reaped still ends boot. `bin/boot` trails `bin/current` by one release, so the
update that brings the longer deadline still runs the old one. After a
committed rotation, before anything resumes the supervisor, the installer
therefore reads `bin/boot` and then `bin/current` once into the page cache,
for at most 20 s, and never fails on it. The Alexa takeover also runs from
`bin/boot`, so the persistent SpeechUi hand-back below applies from the update
after the one that ships it.
The satellite's switch to group 3990 around binding its sockets changes its
effective group, which clears the death signal again; a killed supervisor left
the satellite running with its Wyoming socket lease, and the next device role
failed with `Wyoming socket already owned`. The satellite now sets the signal
again after that switch, and sends it to itself if the supervisor exited
meanwhile. The second process with the satellite's command line is its log
reader, forked before the sockets exist, so it holds no lease. The supervisor
adopts it as subreaper, and it ends when the satellite's log pipe closes.

The timing, group choices and stop mechanism follow the fork's MIT-licensed
[satellite supervisor](https://github.com/portpowered/echo-dot-assist/blob/7e0c758/scripts/system/main.sh)
and [bridge supervisor](https://github.com/portpowered/echo-dot-assist/blob/c3b6c6c/scripts/device/bridge.sh).

Start `echo-bridge boot firewall` as a separate init service before
`boot run`. A root-only lock in `bin/.boot` admits one firewall writer.
The writer checks the live filter every 5 s and repairs drift with one
`-w --noflush` restore per changed family. It puts `echo_out` first in
OUTPUT, preserves stock chains and restores the required Wi-Fi transport rules
for DHCP and outbound connections. The fixed IPv4 and IPv6 rules follow the
fork's MIT-licensed [lockdown policy](https://github.com/portpowered/echo-dot-assist/blob/7e0c758/scripts/device/lockdown.sh).
The writer restricts TCP/5555 to root-local traffic and configures adbd
for USB only. If ip6tables is absent, it verifies IPv6 is disabled on all
interfaces and by default. A failed installed tool or an unconfirmed apply
produces an unhealthy log and is retried on the watch cadence. The supervisor
checks the live protections before startup and resume. A resolver read failure
still applies the baseline lock with no resolver exceptions.

The supervisor starts the device role while Android startup services run in a
separate child group. Alexa takeover disables only enabled packages from the
[Athena package list](https://github.com/portpowered/echo-dot-assist/blob/7e0c758/devices/athena/device.conf)
plus the fork's HOME app `org.hassmic.home`, so `org.portos.echoscreen` is the
only HOME, and saves the original package states and Android settings in
`bin/.boot/alexa.json`. Each original is synced before its mutation. The
installer can stop the supervisor and invoke the trusted boot image as root
with `__boot-launch restore-alexa`, when retirement starts and again before
`finish-retirement` deletes the journal. Restore returns explicit enables to
`enabled`, default enables to `default`, and absent settings to absence.
Verified restores remove their journal entries once Android has saved them
(below). Failed restores keep their entries for retry. The journal records `wifi_diagnostics_restore_pending`
before the Athena Wi-Fi diagnostics disable broadcast. Restore enables
diagnostics after packages and settings have been restored, then clears the
flag after a successful broadcast. A missing journal or completed restore
issues no Android commands. Older journals with saved packages or settings
are treated as pending. The package and settings data come from the MIT fork
whose notice ships with the existing `echo-bridge notices` output.

Saved before forgotten (2026-12-23): on Android 7.1 a `pm enable`, `disable`,
`disable-user` or `default-state` takes effect in memory at once, so `dumpsys
package` shows it, but `PackageManagerService` writes it to
`/data/system/users/0/package-restrictions.xml` only about 10 s later
(`scheduleWritePackageRestrictionsLocked`). A reboot or power loss inside that
window drops the change. On the Echo Show 5 a takeover handed back
`com.amazon.device.messaging` and `com.amazon.device.settings`, saw state 0 in
`dumpsys` and removed their entries; the Echo rebooted within seconds, both
came back disabled-user with no entry left, and no later takeover handed them
back. `SettingsProvider` batches a `settings put` or `delete` the same way, for
about 2 s, into `settings_global.xml`, `settings_secure.xml` and
`settings_system.xml` there. A journal entry is therefore removed only once
those files hold the restored state:
[`echo_boot::saved`](../../crates/echo-boot/src/saved.rs) reads a package's
`enabled` attribute (absent is the default), a component's place in the
package's `<disabled-components>` or `<enabled-components>` (in neither is the
default), and a setting's row (a deleted setting has none), and reads nothing
from a document cut short while Android writes it. Boot runs as root, so it
reads these `system:system` 0660 files. The wait reads every 500 ms for at
most 15 s. The boot takeover hands packages back as before but does not delay
the screen: it waits once at the end of the device preparation, after closing
the other apps, then removes the entries Android saved. Restore removes, after
each entry, those already saved, so a restore cut short keeps its progress,
then waits once for the rest. An entry not saved in time stays, with the fixed
log line `Android has not saved restored state`, and the next takeover or
restore does it again; the actions are idempotent. Restore then fails, and
finishing a retirement stops before cleanup deletes the journal, so the same
command runs it again. An entry added before a disable needs no wait: a lost disable leaves the
package enabled and listed, so the next takeover disables it again. The journal
format is unchanged.

A `pm` killed at its bound (2026-12-23): at load 10 to 15 on the Echo Show 5 a
`pm` JVM reached the 10 s bound and was killed, possibly after
`system_server` had taken the change. A component still in its journaled state
right after `pm disable` therefore keeps its entry: the device preparation drops
it at its end only while `dumpsys` and the saved file both still show that
state, and keeps it with no wait when `dumpsys` shows it disabled after all, so
restore turns it back on. Each `pm`, `dumpsys` and `settings` run is now bounded
at 30 s instead of 10 s.

The installer's restore (2026-12-23): since the takeover closes the other
Amazon apps the journal holds about 100 entries, each a `pm` and a `dumpsys`,
which one fixed 30 s deadline for `restore-alexa` could not fit. Killed, the
first half of a retirement left the receipt in flight at its boot effects step,
which every later command refuses. The deadline is now 45 s plus 5 s per
journal entry, and the first half checkpoints the retire step before its
restore, which becomes best effort: finishing runs the restore again before
cleanup deletes the journal and fails until it is done, so a restore cut short
leaves a retirement the same command finishes after the reboot.

Persistent SpeechUi (2026-12-19): the takeover does not disable a package in
`echo_boot::alexa::KEPT_WHEN_PERSISTENT`, today only `amazon.speech.sim`, when
`dumpsys package` lists `PERSISTENT` in its `pkgFlags`. Android keeps a
persistent app running whatever its enabled state. On the Echo Show 5 the
disabled SpeechUi could not find its own services and crashed every 1–3
minutes with a "has stopped" dialog. In its default state it stopped crashing
and recorded nothing. A journal entry from an earlier takeover is restored
(`default-state` or `enable`, as journaled), then removed once saved, so restore and
uninstall have nothing left to do for it. The journal format is unchanged.
Other persistent packages, such as `com.amazon.bishop` and `com.amazon.whad`,
stay disabled; they do not crash. A non-persistent `amazon.speech.sim` is
still disabled.

What the kept SpeechUi needs (2026-12-22): closing the other Amazon apps
(below) closed `amazon.speech.davs.davcservice`, and the kept SpeechUi crashed
again in bursts about every 5 minutes: `InCoreService.onCreate` threw
`GenericDavsService UnAvailable`, then `com.android.systemui` threw
`SimClient was never got created`. While the takeover keeps a persistent
package, the rule leaves the packages
`echo_boot::alexa::NEEDED_WHEN_KEPT` pairs with it alone, and hands back a
journaled one exactly as above. If the kept package's state cannot be read,
they stay too. Where SpeechUi is not persistent, both are closed.

What apps the takeover leaves running need (2026-12-23): on the Echo Show 5
two crashes repeated about 2 minutes into every boot. Sidewalk's
`com.ring.halo.messaging`, a `/system/app` package without an Amazon name,
threw a null `CloudMessagingClient` with a "has stopped" dialog: Amazon Device
Messaging, `com.amazon.device.messaging`, was closed. Disabling Sidewalk by
hand did not hold; Fire OS enabled it again at the next boot. Android's own
`com.android.settings` threw `FileNotFoundException:
null/preference-settings.json` from Amazon code whose config directory comes
from `com.amazon.device.settings`, which was closed too. Both were enabled and
quiet before the rule below. `echo_boot::apps::KEPT` now keeps both by name on
every board, harmless where they do not exist, and the next takeover hands back
their journal entries as above. The journal format is unchanged.

One service of Android's Settings (2026-12-23): keeping
`com.amazon.device.settings` did not stop the Settings crash. Amazon's
`SettingsInitializationHelperService` in `com.android.settings`
(`KnightSettings`) syncs Alexa's requested locales once setup completes, from a
config bundle downloaded from Amazon's cloud (DAVS) into the app's files and
located by a secure setting. On the Echo Show 5 that bundle was never
downloaded: both bundle directories were empty since setup, before the
takeover closed any app, and the setting was unset. About 30 s into every boot
the service threw `FileNotFoundException: null/preference-settings.json` with a
"Settings has stopped" dialog. Alexa's locales mean nothing under the takeover.
Disabled by hand with `pm disable`, it stayed quiet across a reboot, and the
state held; it is not exported, and Settings starts it with `startService`,
which a disabled component answers with nothing. The takeover now closes the
components in `echo_boot::alexa::CLOSED_COMPONENTS`, today only this service,
and no other component or package-level state of `com.android.settings`. It
reads user 0's state from the `disabledComponents:` and `enabledComponents:`
lists of `dumpsys package`, journals `default` or `enabled` in a new
`components` map of `alexa.json` first, runs `pm disable --user 0
PACKAGE/CLASS` (Android 7.1 drops `disable-user` for a component, and refuses
any component change from the shell uid; boot runs as root), and checks the
result. A missing package is skipped. A component already disabled and not
journaled is someone else's and stays as it is. Where the class does not
exist, `pm` fails without a change, and the entry is dropped without a log
line once the device preparation ends with the component unchanged in memory
and on disk (below). Restore and uninstall return a journaled component with
`pm default-state` or `pm enable` (both take `PACKAGE/CLASS` on Android 7.1),
or drop it without a `pm` run when it is already in that state. The
`components` map is left out while empty, so a journal without one is byte for
byte the earlier format; a `bin/boot` older than this release rejects a
journal that holds one, as with the package names below, and a rollback
re-links `bin/boot` to a release no older than the one that wrote it. A
one-package dump of Settings lists hundreds of intent filters, so `dumpsys
package` output may now reach 1 MiB. Like the rest of the takeover this runs
from `bin/boot`, so an installed Echo closes the service from the update after
the one that ships it.

Closing the other Amazon apps (2026-12-19): the owner asked that every Amazon
app we do not need is closed by default. On the Echo Show 5 the voice call
lagged with 26 MB free, swap full, a load of about 15 and 110 Amazon packages
enabled, of which the fixed list above disables about 20. After the screen
starts, the first takeover of each supervisor start lists the enabled packages
and closes every `com.amazon.*` or `amazon.*` one that
[`echo_boot::apps::closes`](../../crates/echo-boot/src/apps.rs) lets go:
`pm disable-user --user 0`, journaled in `alexa.json` first exactly as the
fixed list, so restore and uninstall return each to `default` or `enabled`.
Disabling a whole package also stops it: ActivityManager kills its processes
on the `PACKAGE_CHANGED` that carries no `DONT_KILL_APP`. The screen goes
first because a hundred `pm` runs on a loaded Echo take minutes. The rule keeps:

- a package with `PERSISTENT` in `pkgFlags`: Android keeps it running whatever
  its enabled state, and disabled it crash-loops (SpeechUi above). Packages of
  the fixed list keep their behaviour above;
- what a kept persistent package needs: `amazon.speech.davs.davcservice`
  beside a persistent SpeechUi (above);
- `com.amazon.webview` and `com.amazon.webview.chromium`, the system WebView
  our screen renders in;
- `com.amazon.device.messaging` and `com.amazon.device.settings`, which
  Sidewalk and Android's own Settings need (above);
- a package that declares a shared or static library (`libraries:` or
  `static library:` in `dumpsys package`), or whose APK a `<library file=…>`
  entry in `/system/etc/permissions` names: others load them, and with them
  gone echo-dot-assist saw `system_server` restart in a loop;
- a package that is not a system app, or whose code is outside `/system/app`,
  `/system/priv-app` and `/data/app` (an updated system app's copy): framework
  resources such as `amazon.fireos` in `/system/framework`, and vendor apps
  such as the vendor Wi-Fi profile manager;
- the APK folders `FireOSDownloadProvider` and `FireOSDownloadProviderUi`,
  which Android's download provider loads its library from.

The rule is the echo-dot-assist install's, which moved every other Amazon app
folder of `/system/app` and `/system/priv-app` off the partition on Fire OS 7.1
and 9 and ran without them, minus what it moved that `pm disable` cannot
control. Our screen needs no Amazon input method (the page brings its
keyboard), and Wi-Fi goes through Android's `IWifiManager`, so neither is
kept. A journaled package the rule now keeps is handed back and dropped from
the journal once saved, so widening the keep rules in a release repairs a device. The
journal now holds any Amazon package name and its limit is 64 KiB; a `bin/boot`
older than this release rejects a journal with such names, which only a
takeover run by hand from a newer `bin/current` can write. The takeover runs
from `bin/boot`, so an installed Echo closes the apps from the update after the
one that ships this; a fresh install closes them at once.

Startup compares the SHA-256 of `bin/echo-screen.apk` with the installed base
APK. It runs `pm install -r` for a changed or missing installation and launches
the fixed screen activity, including the prior installation if an update fails.
Command failures log the affected stage. The staged file belongs to the
root-owned install layout.

The Wi-Fi observer reads link and resolver state and leaves reconnection to
Android. When the link and resolvers are already usable at admission, the
core can start immediately. A new resolver set settles for 5 s, allowing
the firewall watcher to pick it up. The first core start waits at most 10 s
even when Wi-Fi is offline. The trusted running boot image runs the existing
clock sync as uid 0 with gid 3990 after network admission and then every 6 h
after a success while connected. Link loss or a 40 s deadline cancels a pending
sync: one cold exec of the release (`echo_boot::COLD_EXEC`, 30 s) plus the
command's 5 s SNTP bound and 5 s of headroom. A sync cancelled by link loss runs
again once the network is back; a failed, refused or timed-out one is retried
after 30 s, then 1, 2, 4, 8 and 16 minutes, then every 30 minutes until one
succeeds (2026-12-23: the firewall blocks Android's own NTP, so one miss at
cold boot used to leave the clock unset for 6 h). Only a successful adjustment
writes the UTC RTC. Android keeps its existing time zone. A stop
acknowledgement follows cleanup of the startup and clock jobs as well as both
product roles. The installer waits 50 s for it (`PARK_ACK`): a role launch in
progress, a stop of each role and job, and the acknowledgement helper's exec,
counting one cold exec.

## Firewall release overlap (2026-12-03)

Init restarts the firewall writer and the supervisor from whichever `bin/boot` is installed. Across an
update or a rollback, either release's writer can therefore meet the other release's check. A check that
rejects the other writer's table holds both product roles down until that writer is replaced, at the latest
on reboot. A release keeps one previous slot, so only adjacent releases meet.

The [A2UI screen](../design/2026-12-02-a2ui-screen.md#45-network-and-the-firewall) opens egress. Its
writer removes `echo_out` and puts the root-only adb drop
`-A OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP` at the head of OUTPUT. Earlier
checks accept only the full `echo_out` lock, hooked as the first OUTPUT rule and ending in `-j DROP`, so no
table they accept leaves egress open. The open writer cannot satisfy them.

This release's check accepts two tables: the locked table its writer installs, and the open-egress table
with every inbound guard, no `echo_out` and the adb drop above first in OUTPUT. The writer is unchanged and
still installs and repairs the locked table.

Two-step rule: a writer that installs the open table ships only in a release whose previous slot can hold
nothing older than a release whose check accepts the open table, such as this one. This release must reach
the device before the open writer does. T3 tests pair this release's writer and check with the da44354a
release's in both directions, and run this release's check on the open table.

## Firewall egress amendment (2026-12-03)

Egress opens for the [A2UI screen](../design/2026-12-02-a2ui-screen.md#45-network-and-the-firewall). The
owner asked for internet access, with firewalls only where they are necessary
([decisions](../program/decisions.md), 2026-12-02). The writer no longer installs `echo_out`, the chain
that dropped all output except loopback, the LAN, DNS and gid 3990. The screen's WebView, the exec role and
Android's own clock reach the internet. Gid 3990 stays in the role identities for the device socket and
files; it no longer opens the firewall.

Every inbound guard stays: the INPUT drop policy with its loopback, established and DHCP accepts, the
TCP/5555 drop from off-device, USB-only adbd, and IPv6 disabled when ip6tables is missing. The legacy
fork's `hassmic_in` has no A2 twin: the device role serves Wyoming on its Unix socket, and the INPUT
policy admits nothing new from Wi-Fi. The root-local adb rule, formerly the first `echo_out` rule, moves to
the head of OUTPUT and is limited to loopback (`-o lo`, TCP/5555, any uid but 0, drop). It keeps local
unprivileged processes, now including internet content in the WebView, off root adbd. It is the only
OUTPUT drop the writer installs, besides its 5037 twin (amendment below).

The writer treats a leftover `echo_out` as drift. The restore is `--noflush` and replaces only what it
names, so the repair transaction for each family flushes `echo_out`, deletes each OUTPUT jump to it and
deletes the chain before it puts the adb guards at the heads. With no resolver exceptions left, the watcher
no longer reads the resolvers, and a failed read no longer marks the firewall unhealthy. The check before
startup and resume still reads them once, because Android keeps that read as the first Wi-Fi sample. This
replaces the text above on `echo_out` placement and the resolver baseline.

Overlap: by the two-step rule in the firewall release overlap section, this release replaces only a release
whose check accepts its open table, the first being #436. This release's check accepts both tables in turn:
its own, and the locked table with every inbound guard, `echo_out` hooked first in OUTPUT and the root-only
adb drop as its first rule. Only the writer insists on the open table. The da44354a check rejects the open
table, because it requires the full `echo_out` lock ending in `-j DROP` as the first OUTPUT rule. The
two-step rule excludes that pairing; it is documented, not supported. A T3 test runs all four writer and
check pairings with #436 and records the da44354a rejection.

## Loopback adbd 5037 amendment (2026-12-04)

On the Echo, root adbd also listens on loopback TCP 5037, and `ro.adb.secure=0` means no adb key is asked.
The 5555 drop alone left 5037 open to every uid, including the B2 exec role
([ADR 0049](0049-b2-exec-role.md)), which could reach adbd for a root shell. The writer now heads OUTPUT
with two root-only loopback drops, in this order:
`-A OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP` and the same rule for
`--dport 5037`, in both families. The off-device guard and the INPUT policy are unchanged; the policy already
admits nothing new to 5037 from Wi-Fi.

Overlap: 5555 stays the first OUTPUT rule, so the #436 check and the release before this one still accept
this writer's table. This release's check also accepts the table of the release before it (the 5555 drop
first, no 5037 drop), so a rollback that pairs this check with that writer keeps the product roles up. Only
the writer insists on both drops, and repairs a table without the 5037 drop on its next tick.

The risk is a Fire OS update that undoes the root. Alexa takeover disables the OTA packages
`com.amazon.device.software.ota` and `com.amazon.device.software.ota.override`; that is the guard against
it. The T5 egress check ([design section 6.4](../design/2026-12-02-a2ui-screen.md#64-the-device-recipe-t5))
confirms no Amazon update host is contacted. If one is, the answer is a drop for that one uid, not the old
lock.

## Writer follows current amendment (2026-12-04)

Init starts the firewall writer once per boot, from `bin/boot`, and an update re-links `bin/boot` to the
retained release ([ADR 0041](0041-a2-rooted-install.md)), so `bin/boot` trails `bin/current` by one release.
The 5037 drop therefore reached the Echo only after a second update and a manual
`setprop ctl.restart portos_echo_fw`; until then the writer ran a file an earlier update had freed.

`boot firewall` now hands the writer to `bin/current` whenever that passes the slot checks and is another file
than the running executable. It runs `bin/current boot firewall` as a child and waits; the child takes the
writer lock as before. When the child ends for any reason other than this process's own shutdown, as a writer
that crashes does, this process takes the lock and writes with its own rules, the retained release's, until it
is restarted. The init hook is unchanged.

After a committed update or rollback the installer restarts each A2 service init reports running, while the
supervisor is still parked: `portos_echo_fw` first, then `portos_echo`, each with `ctl.restart`. The writer
then hands over to the new `bin/current`, and the supervisor runs the release `bin/boot` now links, so the
check before the roles start is the retained release's. Writer and check are adjacent releases, the pairing
the two-step rule above already requires, and never a supervisor left from an older boot. A failed or
unknown restart keeps the processes that were running; the rotation stays committed. An installer that holds
the boot lock because no supervisor was running does not restart the supervisor.

What this keeps: the supervisor that judges an update is still the release that already ran. What it changes:
a new release's writer runs before that release has proved itself. A writer that ends hands back as above. A
writer that hangs, or installs a table the retained check rejects, holds the roles down until a rollback, which
restarts the writer from the restored release. The two-step rule and its T3 pairings guard against shipping
the second. The hand-over is code in `bin/boot`, so it starts once this release is `bin/boot`, after the next
update. Until then the installer's restart runs the retained release's writer: a fresh process, but its rules.

## Connection callback port amendment (2026-12-04)

[Connections](../design/2026-12-02-mcp-connections.md) sign in from the user's phone, which returns to the
bridge's TLS front on the Echo's Wi-Fi address. The IPv4 writer therefore appends one fixed rule after the
established accepts: `-A INPUT -i wlan0 -p tcp -m tcp --dport 8765 -j ACCEPT` (`CONNECT_CALLBACK_PORT`). It is a
constant because the root role cannot read `bridge.toml`. The bridge listens on 8765 only while a sign-in waits,
so the port is closed otherwise. IPv6 gains nothing, the INPUT policy stays DROP, and Codex's own callback
listener (`[connections] codex_callback_port`, 8766 by default) stays loopback-only with no rule. The writer
keeps exactly one copy and deletes duplicates.

Overlap: the earlier checks accept this table, since they look for their rules and allow extra accepts. This
release's check accepts the earlier table without the rule, as it does the table before 5037. Only the writer
insists on the rule, and adds it on its next tick.

## Sign-in name port amendment (2026-12-24)

Some services accept only a return address that never changes, so the bridge answers the name `portos-echo.local`
over multicast DNS while such a sign-in waits. The owner approved opening UDP 5353 for that time (2026-12-24). The
IPv4 writer adds `-A INPUT -d 224.0.0.251/32 -i wlan0 -p udp -m udp --dport 5353 -j ACCEPT` while the bridge holds
the port, and deletes it otherwise. The rule names the multicast group because the bridge binds the group's address
and needs nothing else. IPv6 gains nothing.

The root writer decides by itself, on each 5 s tick, from the kernel's socket list: `/proc/net/udp` must show a
socket on local port 5353 owned by the core role's uid (9999). There is no signal file and no message from the
bridge. A bridge that dies loses its socket, so the rule goes at the next tick. Android's own `mdnsd` uses the same
port under another uid and never opens the rule. While the bridge holds the port, though, the kernel hands the same
packets to `mdnsd` too: it is in the same group, and INPUT cannot match a socket's owner. So for that time Android's
responder also hears the Wi-Fi. When the list cannot be read, the port stays closed and the firewall still counts as
healthy.

Consequences:

- The rule follows the socket by up to 5 s, in both directions. The bridge therefore binds when the sign-in starts,
  before the QR code is on the screen, and announces the name unasked at 0, 1, 3 and 7 s. Those packets leave
  through OUTPUT, so they need no rule.
- The supervisor's check accepts the table with and without the rule, so a tick that has not come yet never stops
  the roles. The earlier checks accept it too, as an extra accept.
- A writer of an earlier release does not know the rule. After a rollback while a sign-in waits, the rule stays
  until the Echo restarts, and `mdnsd` hears the port for that long.

## Deferred

- The bounded first-start wait replaces the fork's indefinite wait for a
  resolver so the local screen can start offline. The hassmic Home Assistant
  clock and zone feed, other models' Wi-Fi helpers, standby Kiosk updater,
  hassmic OTA and mDNS remain in the legacy chain.
- Native init-service and Bluetooth HAL teardown, wake locks, adaptive
  brightness and overscan from the fork remain part of the installer and
  physical integration assessment. This lane applies Athena's reversible
  package, settings and Wi-Fi diagnostics controls.
- Screen APK embedding belongs to C1. Screen HOME and band behavior
  belong to `sb-a2-screen-home`, and Wi-Fi scan and join belong to
  `sb-a2-wifi-settings`.
- The installer owns the stable init entry, SELinux policy, root-owned layout,
  slot promotion while parked and legacy restore. A2 T5 verifies that Fire OS
  permits the fixed shell entry and enforces the resulting domain, socket access,
  process cleanup, firewall enforcement and rollback with the installed init services.
- The installer provisions the A1 device's existing wake model and state
  locations on a bare rooted Echo. The launch keeps the A1 asset lookup.
