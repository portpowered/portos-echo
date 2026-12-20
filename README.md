# Port OS Echo

Run ChatGPT Live on your Echo Show.

Port OS Echo is part of [Port OS](https://portoperatingsystem.com/). It controls your lights, speakers and other devices
through the [Port OS smart home MCP server](https://portoperatingsystem.com/smart-home-mcp/). The
[Port OS Echo page](https://portoperatingsystem.com/products/echo/) shows it at work, and
[ChatGPT on Alexa](https://portoperatingsystem.com/blog/chatgpt-on-alexa/) walks through the setup.

<!-- TODO: add banner image -->

## How to install

> [!CAUTION]
> Rooting wipes the Echo, unlocks its bootloader and can brick it.

### 0. Check that you have a compatible Echo Show

See the [compatibility matrix](#compatibility-matrix).

### 1. Install TWRP and root your Echo Show

- **Echo Show 8 (2nd gen, `athena`):** follow the
  [XDA thread](https://xdaforums.com/t/unlock-root-twrp-unbrick-amazon-echo-show-8-2nd-gen-2021-athena.4804958/).
  Run the unlock by hand as its first post says, and stop when TWRP shows on the Echo's screen. Download the root
  zip, `boot-root.zip`, from the same post.
- **Echo Show 5 (2nd gen, `cronos`):** follow the [cronos device guide][cronos] up to its root boot image. The
  fork's `scripts/install-boot.sh` builds it from your Echo's own `boot.img` and flashes it in fastboot; its SELinux
  policy must carry the hassmic domain the installer checks. The fork's hassmic install is not needed.

### 2. Install fastboot

Install [Android platform-tools](https://developer.android.com/tools/releases/platform-tools), which has `adb` and
`fastboot`, and connect the Echo over USB. On the Echo Show 5 (2nd gen), the root boot image replaces the sideload
below: go on to step 3.

1. Enable sideload on your TWRP page:
   1. Go to the **Advanced** page.
   2. Go to the **ADB Sideload** page and swipe to start it.
2. From the folder that holds the zip, run:

   ```sh
   adb sideload boot-root.zip
   ```

3. Tap **Reboot > System**. Then `adb devices` lists exactly one device and `adb shell id -u` prints `0`.

### 3. Install Port OS Echo

Keep the rooted Echo connected over USB, with root adb, and run one command on your PC.

Windows PowerShell:

```powershell
irm https://github.com/portpowered/portos-echo/releases/latest/download/quickstart.ps1 | iex
```

Linux:

```sh
curl -fsSLO https://github.com/portpowered/portos-echo/releases/latest/download/install.sh
sh install.sh
```

The script downloads `echo-setup`, checks it against the release's `SHA256SUMS`, installs the release and reboots
the Echo. If it stops or a code expires, run it again; it resumes.

### 4. Install internet

On the device: when the Echo shows **Set up your Echo**, tap **Connect** beside **Wi-Fi**, pick your network, enter
its password and tap **Join**. On Windows, `quickstart.ps1` may ask for the network name and password in the
terminal instead. Then let the installer resume: answer yes to `Run install again with the same options to resume?`
on Windows, or run `sh install.sh` again on Linux. An Echo already on Wi-Fi skips this step.

<!-- TODO: add image -->

### 5. Log in to ChatGPT

You need to enable device code login first: turn it on in your ChatGPT security settings
([Codex authentication](https://developers.openai.com/codex/auth)). Use a ChatGPT account with access to Codex and
the ChatGPT Live preview.

On the Echo, tap **Sign in** beside **ChatGPT**. Open the URL it shows (or scan its QR code) on your phone or PC,
sign in and enter the code.

<!-- TODO: add image -->

### 6. Log in to Port OS

On the Echo, tap **Link** beside **Port OS**. Open the URL (or scan its QR code), sign in to
[Port OS](https://portoperatingsystem.com/), review the
permissions and approve them. When setup asks, say **"Computer"** near the Echo.

<!-- TODO: add image -->

Done.

The [guide](docs/guide.md) has the details: character packs, Port OS, the OpenAI API key route, updates and
troubleshooting. The [quickstart](docs/quickstart.md) covers every installer option.

[cronos]: https://github.com/portpowered/echo-dot-assist/blob/main/devices/cronos/README.md

## Compatibility matrix

| Model | Compatible | Tested |
| --- | --- | --- |
| Echo Show 8 (2nd gen, 2021, `athena`) | Yes | Yes |
| Echo Show 5 (2nd gen, 2021, `cronos`) | Yes, since v0.3.0 | Yes |
| Echo Show 5 (1st gen, 2019, `checkers`) | Untested / best effort: only with `--untested-board` | No |
| Echo Show 8 (1st gen, 2019, `crown`) | Untested / best effort: only with `--untested-board` | No |
| Echo Show 5 (3rd gen, 2023, `hypnos`) | No: no known root | No |
| Echo Show 8 (3rd gen, 2023, `rhodes`) | No: no known root | No |

The installer refuses every other model, and accepts only the firmware builds listed in
[Supported hardware](docs/quickstart.md#supported-hardware). The 1st gen Shows are MediaTek MT8163 on Android 7.1,
like cronos, and upstream hassmic runs on both. Port OS Echo has a satellite board for each, but nobody has
installed it on one yet, so the installer takes them only with `echo-setup install --untested-board`.
[Other Echo Show models](docs/devices.md) has what is known, with sources and confidence.

## Features

| Feature | What it does |
| --- | --- |
| Audio duplex | Can have multiple people talking |
| Vision | Can see and hear at the same time |
| Computer use | Runs a computer on the Echo |
| AI waifu | Can modify the character however you want |
| MCP | Has access to all your ChatGPT MCPs |
| Remote computer | Runs against your remote computer use agents on ChatGPT |

### TODO

- Grok voice support
- OpenAI key based support
- Easier installation of custom droids
- Increased compatibility
- Gaze detection and eye following
- Skydive based support

## FAQ

### How does this compare to other Echo Show projects?

ChatGPT vs Home Assistant.
Others are typically Home Assistant. Port OS Echo is based on ChatGPT and supports full duplex and all your
ChatGPT MCPs.

### Is there an installer guide?

Sorry, quick start only.

### Does Port OS collect your data?

Yes. Turn it off in the Settings page: untick **Connect this Echo to Port OS** under **Settings > Port OS**, or
**Remove** the Port OS link under **Settings > Accounts**.

### Does this work with Grok voice?

Not yet.

### Is there any warranty?

No.

## License

Apache License 2.0. See [LICENSE](LICENSE).
