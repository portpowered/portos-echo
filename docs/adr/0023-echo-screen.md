---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 19
status: accepted
---

# Maintained WebView screen client

Following S3, `org.portos.echoscreen` is an ordinary Java Activity hosting the
bridge's existing page. It runs from API 25 (Android 7.1, the Echo Show 5
2nd gen) and targets API 28, with JavaScript and DOM storage, immersive
display and keep-awake. Private preferences
retain the last valid page URL; backup is disabled. No JavaScript bridge,
credential export, page protocol change or third-party dependency is added.

Pure Java policies own URL selection, constant redacted diagnostics and initial
load recovery. Initial main-frame failures show a native waiting surface and
retry at 1, 2, 4, 8, 16, 30, 30... seconds. Success resets backoff and leaves later
transport recovery to the page. Replacing configuration or destroying the
Activity cancels stale work. The server supplies a secret-wrapped URL with
nested same-origin event/action endpoints; the app does not construct it.

For A2, the same guarded Activity also declares HOME and Direct Boot. It shows
the native wait before accessing credential-protected storage and bounds each
initial attempt to four seconds. The explicit `screen_home` launch remains
available while the coordinator prepares cutover.

The Activity keeps its 16/10 physical-pixel insets while legacy HOME is
available or panel occupancy is uncertain. With legacy HOME disabled and
the window filling the physical panel, it removes its own padding and marks
only the trusted current document. The marked page draws the grip and the
five default band patterns from existing UI states. It shares the build check's
document GET to detect a silent outage within five seconds. A valid paired
frame clears the wait, including a replay of the frame already displayed.

## HOME alias amendment (2026-12-19)

On the Echo Show 5 (2nd gen), Amazon's launcher `com.amazon.paladin` starts the HOME intent while it is
enabled. The DUMP guard on MainActivity refused it with a `SecurityException`, and the launcher crashed in its
own startup every few minutes. The guard exists because an explicit launch carries the paired page URL in the
`url` extra. MainActivity keeps the guard and loses its intent filters. The MAIN/HOME/DEFAULT and MAIN/LAUNCHER
filters move to the activity alias `.Home`, which has no permission. MainActivity reads `url` only when the
intent names `org.portos.echoscreen.MainActivity`, so an alias launch restores the saved URL whatever extras it
carries. The alias takes the target's launch mode and Direct Boot flag. `tests/verify_echo_screen_apk.py` checks
both components in the built APK.

## Deferred

The fork's drawer, words layer and configurable light designs are outside the
five stock patterns. Listening uses a fixed neutral width because the paired
state stream carries no microphone level. The coordinator owns legacy chrome
shutdown, persistent OS overscan cleanup and physical A2 T5. Wi-Fi settings
and offline setup are a separate A2 lane. APK embedding and the optional
native renderer remain C1 and C2 work.

Build with preinstalled SDK build-tools 35.0.0, platform android-34 and a JDK,
without Gradle or SDK installation. Compile platform 34 does not raise the
min API 25, target API 28 contract. The renderer-gone recovery needs API 26;
on API 25 the WebView renders in the app process, so a renderer crash ends
the app. CI uses an ignored build-directory signing key;
durable installations need an operator keystore outside the repository.

The existing unconditional `build-host` job and matching Make target build,
test and verify the APK, preserving the 15-job CI parity contract. Host policy
and URL tests prove controlled behavior; aapt2/apksigner inspect the actual
package. Installer tests execute the real CLI with the prebuilt fake adb and
exact private argv ledgers. URL shell quoting and fixed error output protect
pairing secrets; no failed step proceeds to a later device command.

The coordinator alone installs on hardware. The installer writes hassmic's
existing one-line home selection and starts the Activity; uninstall removes
the selection and package. Failure may leave partial setup and never promises
rollback of an unknown prior app. Android runtime, boot, physical overlays,
touch, memory and LAN/TLS remain device gates. Browser component
evidence cannot establish those device properties.
