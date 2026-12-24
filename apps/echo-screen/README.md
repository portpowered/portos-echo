# Echo Screen

The single Activity (min API 25, target API 28) opens the bridge's page URL and keeps the display
awake. It is a Direct Boot-aware HOME candidate and remains an explicit launch
target for the existing hassmic path. An explicit launch of `.MainActivity` needs
`android.permission.DUMP`. HOME and LAUNCHER resolve to the `.Home` alias, which
carries no permission so that any launcher can start it. The Activity reads the
`url` extra only from an intent addressed to `.MainActivity`; the alias's extras
are ignored (2026-12-19: the Echo Show 5's Amazon launcher crashed on the guard). While the user is locked it shows
`Waiting for bridge` and opens the saved configuration only after unlock.
JavaScript and DOM storage are enabled. Media may start without a touch, so a
video asked for by voice can play and resume. The top frame stays on the paired
page URL: `shouldOverrideUrlLoading` refuses every other main-frame navigation
(another path or query, `javascript:`, `intent:`, `file:`, `data:`, any other
host) and the page cannot open a second window. Subframes, such as a video
embed, follow the page's own policy. `NavigationGuard` holds this policy and
the JVM test proves it. The URL stays in private preferences;
backup is disabled. The Activity never logs URLs or WebView error descriptions.

Use `make build-echo-screen` with an existing `ANDROID_HOME` containing
`build-tools/35.0.0` and `platforms/android-34/android.jar`. The script uses the
SDK tools and an installed JDK (preferring `JAVA_HOME_17_X64`); it downloads
nothing. The output is `target/echo-screen/echo-screen.apk`. Run
`python tests/verify_echo_screen_apk.py` to check its package, API levels,
INTERNET permission, alignment and signature with the SDK tools.

By default, a build-only signing key is created and reused under the ignored
`target/echo-screen/` directory. For a durable installation identity, set
`ECHO_SCREEN_KEYSTORE` to an existing operator keystore; apksigner prompts for
its password. Keep that key outside the repository. Losing the signing key means
an existing installation cannot be updated with `install -r` using a new key.
Build work directories and private tool logs also stay under `target/echo-screen/`.
A failed build leaves the previously published APK intact.
Build on Linux with the installed Android SDK tools; the SDK inputs and API level match CI.

Launch component `org.portos.echoscreen/.MainActivity` with string extra `url`
containing the entire paired page URL, including nested `events` and `actions`
parameters. The app does not assemble the URL. The server's `page_url` helper
returns it wrapped in `Secret<String>`. An absent extra restores the last valid
URL; an invalid extra shows a fixed error and retains the saved configuration.
Without configuration, the Activity shows `Screen URL is not configured`.

The native view shows `Waiting for bridge` from the start of a configured load.
Each attempt's load budget starts once its WebView is built and doubles per
stalled attempt: 4, 8, 16, 30, 30... seconds, so a board under boot load still
gets the page up. Initial failures retry at 1, 2, 4, 8, 16, 30, 30... seconds; a
shown page resets both. A replacement intent or Activity destruction cancels
pending work. Each native attempt uses a fresh WebView, isolating stale callbacks.

With the legacy HOME enabled or uncertain window bounds, the Activity keeps
its original 16/10 physical-pixel top and bottom padding. Once the coordinator
has stopped hassmic chrome and cleared its persistent overscan, a verified
full-panel window with the legacy HOME disabled can use the page's grip and
band. The Activity gives the trusted current document a fixed DOM marker and
uses zero padding. The band follows the existing paired state stream. The
page shows `Waiting for bridge` on stream loss, browser offline, or a failed
document probe. A valid paired frame restores the band.

## The camera's H.264 stream

The bridge may ask a camera stream for H.264 beside its JPEG frames. The board's
hardware AVC encoder is then the capture session's second output: Constrained
Baseline, a constant bitrate, a keyframe every two seconds with its SPS and PPS
in front, at most the frame rate the bridge gives. The JPEG reader still gives
one frame per interval; its other images are dropped unconverted. While the
stream runs, the bridge can ask for a keyframe or another rate.

Units go to `POST /camera/v1/frames/{id}` as `application/x-echo-h264`, in one
signed batch at a time: a batch leaves when the one before was answered, with
every unit encoded meanwhile. The body repeats, big-endian: length (`u32`), flags
(one byte, 1 for a keyframe), capture time in microseconds since 1970 (`u64`),
then the Annex-B unit. `X-Echo-Camera-Seq` is the number of the batch's first
unit. A unit is at most 256 KiB, a batch 512 KiB and 32 units. After a lost unit
the app sends nothing older than the next keyframe.

Without a hardware encoder, a session with both outputs, or units within 5 s, the
app reports `{"video":"no_encoder"}`, `"session"` or `"encoder"` once and goes on
with JPEG frames alone. An app offers the mode with `X-Echo-Camera-Video: h264`
when it attaches; without it the bridge sends the older stream event unchanged.

`make test-echo-screen-jvm` runs policy tests with a fake scheduler and
preference store, and the camera client's video over a loopback server. `make test-echo-screen-url` checks exact nested encoding
and the page parser's origin rules without opening sockets. These tests do not
prove Android rendering, real preference permissions, touch accuracy, boot or
overlay coexistence. Those remain the coordinator's A2 T5 gate; factory
workers must never install this APK on hardware.

The coordinator uses `sh scripts/echo-screen-install.sh --url "$PAGE_URL"`
after building the APK. It installs with `adb install -r`, writes hassmic's
existing `screen_home` file (package plus LF, system:system, mode 644), and
starts the Activity. Without `--url`, the Activity restores its saved URL.
Only absolute HTTP(S) URLs without credentials or whitespace are accepted.
The URL is quoted for adb's remote shell; adb output is private and removed
after execution. Do not use shell tracing, which would disclose the URL.

`sh scripts/echo-screen-install.sh --uninstall` removes `screen_home` before
uninstalling the package. Each operation stops on the first failure. A failed
home setup or launch can leave a partially configured installation; fix the
cause and rerun, or uninstall. The script does not restore an unknown previous
home app. Use Linux adb with the local APK path supplied literally.

`make test-echo-screen-install` builds the existing fake adb once and exercises
the real installer with isolated per-case PATH, APK, fixture and argv ledger.
These controlled CLI tests never execute an installed adb or contact hardware.
`make check-echo-screen` builds the APK, runs the JVM, URL and installer tests,
then inspects the prebuilt package with aapt2, zipalign and apksigner. The
unconditional `build-host` CI job runs `make check-echo-screen-apk`, the same
target without the URL tests, which `test-unit-rust` runs; missing SDK
inputs fail rather than installing packages or skipping checks.
