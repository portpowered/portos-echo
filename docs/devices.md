---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: active; unverified research on Echo Show models beyond athena and cronos
---

# Other Echo Show models

Port OS Echo is tested on two models: the Echo Show 8 (2nd gen, `athena`) and the Echo Show 5 (2nd gen, `cronos`).
This page collects what is known about the models next to them. **Nobody has installed Port OS Echo on any model
below.** Everything here is unverified research, collected without a device, with a confidence for each fact.

## Install on an untested model

The Echo Show 5 (1st gen, `checkers`) and Echo Show 8 (1st gen, `crown`) have best-effort support: the satellite
has a board for each, and the installer knows them. It refuses them by default and stops with a message that names
the model and this page. To try one anyway, root it first as its upstream guide says (below), then:

```sh
echo-setup install --untested-board
```

`--untested-board` works only with `install`. The device installer gets the same opt-in and checks the model again.
Update, rollback and uninstall then work without it, because they act on the install you opted into.
The quickstart scripts still refuse these models.

What can go wrong: A2 takes over boot startup (ADR 0041). On these models the installer assumes, without having
seen one, that the root boot image carries the SELinux policy, as on cronos. If the running policy lacks the
hassmic domain, the installer stops before changing anything. If a boot takeover goes wrong anyway, you need the
model's own recovery path (TWRP from the unlock) to get back. Never write a bootloader partition (lk, preloader,
tee): upstream warns that a broken bootloader is a permanent brick on most units.

## Research table

Confidence: **high** means two or more independent sources agree, or upstream ran it on a device. **Medium** means
one good source. **Low** means inferred from a sibling model.

| | Echo Show 5 (1st gen) | Echo Show 8 (1st gen) | Echo Show 5 (3rd gen) | Echo Show 8 (3rd gen) |
| --- | --- | --- | --- | --- |
| Codename | `checkers` (high) | `crown` (high) | `hypnos` (medium) | `rhodes` (medium) |
| Model numbers | H23K37, `ro.product.model` AEOCH (high) | C7H6N3, AEOCW (high) | H97N6S (medium) | R85SD6 (medium) |
| Released | 2019 (high) | 2019 (high) | 2023 (medium) | 2023 (medium) |
| SoC | MediaTek MT8163 (high) | MediaTek MT8163 (high) | MediaTek MT8169B (medium) | unknown |
| OS | Fire OS 6.5.7.x, Android 7.1.2 (high) | Fire OS 6.5.7.x, Android 7.1 (high) | newer Fire OS (low) | newer Fire OS (low) |
| Upstream pinned firmware | Fire OS 6574.1, NS65741 build 8149 (high) | Fire OS 6.5.7.0, NS6570 build 6074 (high) | none | none |
| Display | 5.5", 960 x 480 at 160 dpi (high) | 8", 1280 x 800 landscape, 213 dpi (high) | unknown | unknown |
| RAM | 1 GB (medium) | 2 GB (low to medium) | unknown | unknown |
| Camera | 1 MP OV9734, 720p (medium to high); Camera2 likely LEGACY (low) | 1 MP OV9734 (medium to high); LEGACY (low) | unknown | unknown |
| Camera shutter | `gpio-keys`, `SW_CAMERA_LENS_COVER` on EVT and later boards (medium) | the same as checkers (medium: upstream's board says so) | unknown | unknown |
| Mic mute | `amazon-gating` latch, input device `gating` (high: upstream read it on a device) | the same as checkers (high: upstream read it on a device) | unknown | unknown |
| Mute cuts the camera | probably, as on cronos, the same MT8163 family (low: unverified) | probably, as on cronos (low: unverified) | unknown | unknown |
| Speaker codec | Realtek RT5616 line out (medium) | Realtek RT5616 (high) | unknown | unknown |
| Bluetooth | MT7668 combo, `/dev/stpbt` (medium) | MT7668 combo (high) | unknown | unknown |
| USB | micro-USB (high) | micro-USB (medium) | unknown | unknown |
| Unlock | amonet-checkers, by hand from its XDA thread (high) | amonet-crown, by hand from its XDA thread; Amazon closed it in 6.5.7.5.1 (medium to high) | **no known root** (medium) | **no known root**: locked; any root would need eMMC and UART work (medium) |
| Upstream hassmic | runs on one tester's Echo (high) | runs on one Echo (high) | no | no |
| Port OS Echo | untested; installs only with `--untested-board` | untested; installs only with `--untested-board` | refused | refused |

For comparison, both tested models are also confirmed (high): cronos is AEOCN on Fire OS 6.5.7.x (6574.1 and 6575.1
builds), and athena is MediaTek MT8183 on Android 9.

On cronos the mute button also cuts the camera in the kernel (high: measured on the device, 2026-12-20). While
muted, the sensor driver logs "Mute on will not init sensor" and every camera open fails until unmute. On athena
mute is microphone-only, and the camera follows its shutter alone (high).

## What the code does for each model

- **Satellite board.** `third_party/hassmic/devices/checkers/board.c` and `devices/crown/board.c` are upstream's
  boards from the pinned commit. They are byte for byte as upstream ships them, and are listed in the reviewed
  inventory (`sources.sha256`).
  `crates/echo-device-sys/build/boards.rs` builds them into the one binary, which picks the board from
  `ro.product.device` at start. Any other device, the 3rd gens included, gets no board and is refused.
- **Installer.** `crates/echo-bridge-install/src/install/android/model.rs` lists checkers and crown as untested, on
  any firmware build, with the boot image as the policy owner. A fresh install takes them only with
  `--untested-board`. `echo-setup install` reads `ro.product.device` first and refuses them without the flag.
- **Camera and shutter.** The camera is chosen from what Camera2 reports, not by model. The shutter is found by the
  `gpio-keys` name and the lens-cover switch. If the switch is missing, its state reads as unknown, snapshots are
  refused, and `echo-setup doctor` reports `shutter_unreadable`.
- **Mute and the camera.** `crates/echo-camera/src/board.rs` holds each board's facts: mute cuts the camera on
  cronos, and is taken to on checkers and crown (unverified); athena's mute is microphone-only. Where mute cuts the
  camera, every camera path refuses at once while the Echo is muted, with no capture attempt: the Port OS snapshot
  (`CAMERA_MUTED`), the agent's own snapshot and camera view, the streams and the self-check (`muted`, a warning in
  `echo-setup doctor`). On a model with no fact, a camera failure while muted is reported as `CAMERA_MUTED` too.
- **Snapshot window.** The same file gives each board its snapshot window, from the command's arrival to the end of
  the capture. athena keeps 3 s. cronos's legacy camera returns its still about 2.9 s after the command, so
  cronos gets 6 s, and so do checkers, crown (the same legacy family, unverified) and any model with no fact. Since
  2026-12-23 the reply's upload has its own budget after the capture, until 8 s after the command on every board: a
  loaded cronos once had its still at 3.2 s and missed a 6 s window that also held the upload. Also since
  2026-12-23 the screen app's still may use the whole window (at most 10 s); before, the app gave up after 3 s, and
  a cold capture just after a reboot on cronos ran out.
- **First still after a reboot.** cronos's camera is a Camera1 HAL behind Android 7.1's Camera2 shim (LEGACY). The
  first characteristics read after cameraserver starts makes cameraserver open the HAL as itself to cache the
  Camera1 parameters. It does this once per cameraserver process (AOSP `CameraService::initializeShimMetadata`).
  On a loaded cronos that took 1.75 s and pushed the first snapshot after a reboot past its 6 s window (high:
  measured on the device, 2026-12-23). The screen app now makes that read when it attaches, and only when the
  bridge's attach reply names the camera (`X-Echo-Camera-Warm`); the bridge names none while a mute that may cut
  the camera is on. The app's still now keeps a third of its budget, at least 1 s, after the warm-up, and the
  bridge keeps 500 ms of its deadline for the result's return. athena's camera has a Camera2 HAL and no such read.
- **Screen.** The screen app runs on API 25 (Android 7.1) or later, like cronos. On a 1 GB model the character
  renders in its lean mode (#774).

## What a first install should check

Whoever tries one of these models first should run `echo-setup doctor` after install, and report:

- whether every line passes, including `camera`, with the camera and still sizes it prints;
- whether the wake word, playback and barge-in work;
- whether the mute and the shutter are read;
- whether `doctor` reports the camera as `muted` while the Echo is muted, which confirms that mute cuts its camera.

Report sizes and timings only. Never share camera images, serial numbers or account details.

## Sources

- Upstream hassmic at the pinned commit (`hassmic.pin`): `devices/MODELS.md`, and `devices/checkers/README.md`,
  `devices/crown/README.md` and `devices/crown/unlock.md` in
  [echo-dot-assist](https://github.com/portpowered/echo-dot-assist). These give the codenames, model numbers,
  firmware pins, hardware and unlock paths.
- The XDA unlock threads:
  [checkers](https://xdaforums.com/t/unlock-root-twrp-unbrick-amazon-echo-show-5-1st-gen-2019-checkers.4762900/) and
  [crown](https://xdaforums.com/t/unlock-root-twrp-unbrick-amazon-echo-show-8-1st-gen-2019-crown.4766687/).
- The [Amazon device codenames](https://bitbyte.miraheze.org/wiki/Amazon_device_codenames) wiki, for the 3rd gen
  codenames and model numbers.
- Public firmware dumps of checkers (build properties, display density), for the display and the camera sensor.
