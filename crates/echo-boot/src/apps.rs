//! Which Amazon apps the takeover closes beyond the fixed Alexa list (owner, 2026-12-19: "we should default to
//! closing all the apps").
//!
//! The rule follows what echo-dot-assist (MIT) proved on Fire OS 7.1 and 9 by moving every Amazon app folder of
//! `/system/app` and `/system/priv-app` off the partition: the Echo booted and ran with only Android's own apps,
//! the shared-library providers, the web view, the download provider and vendor apps left
//! (`docs/re-checkers.md`, `docs/re-crown.md`, `devices/*/device.conf` `STOCK_APPS_OUT` there). We disable
//! instead of moving, so we also leave alone what `pm disable` cannot control: Android keeps a `PERSISTENT` app
//! running whatever its enabled state, and disabled it crash-loops ([`crate::alexa::KEPT_WHEN_PERSISTENT`]).
//! The takeover also leaves alone what such a kept app needs ([`crate::alexa::NEEDED_WHEN_KEPT`]), and what apps
//! it does not or cannot close need ([`KEPT`]).

use crate::alexa::PACKAGES;

/// Amazon's package name prefixes. `android.amazon.perm` (Amazon's permission definitions) has neither.
const PREFIXES: [&str; 2] = ["com.amazon.", "amazon."];

/// Kept by name on every board; harmless where a package does not exist. A journal entry an earlier takeover
/// left for one is handed back.
pub const KEPT: &[&str] = &[
    // The system web view provider. `org.portos.echoscreen` renders in it, and without it Android has no web view
    // at all (`No WebView installed`, echo-dot-assist on crown, 2026-10-14).
    "com.amazon.webview",
    "com.amazon.webview.chromium",
    // Amazon Device Messaging. With it closed, Sidewalk's `com.ring.halo.messaging` (`/system/app`, not Amazon's
    // name, not persistent) threw a null `CloudMessagingClient` in `SidewalkDeviceService.onStartCommand` about 2
    // minutes into every boot, with a "has stopped" dialog, on the Echo Show 5 (2026-12-23). Closing Sidewalk too
    // does not hold: Fire OS enabled it again at the next boot.
    "com.amazon.device.messaging",
    // Fire OS's remote settings, kept since `SettingsInitializationHelperService` in Android's own
    // `com.android.settings` threw `FileNotFoundException: null/preference-settings.json` on every boot (Echo
    // Show 5, 2026-12-23). Keeping it did not stop that crash: its config bundle was never downloaded, and the
    // takeover now closes that one service ([`crate::alexa::CLOSED_COMPONENTS`]).
    "com.amazon.device.settings",
];

/// Kept by APK folder, as echo-dot-assist names them: Fire OS's download provider, which Android's
/// `com.android.providers.downloads` loads its library from (`docs/re-crown.md` there).
pub const KEPT_FOLDERS: &[&str] = &["FireOSDownloadProvider", "FireOSDownloadProviderUi"];

/// Where a closable app's code lives: the folders echo-dot-assist emptied, and `/data/app` for the newer copy of
/// an updated system app. Anything elsewhere stays: framework resources such as `amazon.fireos`
/// (`/system/framework/fireos-res.apk`) that every app and `system_server` load, and vendor apps such as the
/// vendor Wi-Fi profile manager.
const CLOSABLE_DIRS: [&str; 3] = ["/system/app/", "/system/priv-app/", "/data/app/"];

/// What one `dumpsys package NAME` says about the package.
#[derive(Debug, Eq, PartialEq)]
pub struct PackageDump {
    /// User 0's enabled state: 0 default, 1 enabled, 2 disabled, 3 disabled by the user, 4 until used.
    pub state: u8,
    pub persistent: bool,
    system: bool,
    library: bool,
    code_path: Option<String>,
    /// User 0's `disabledComponents:` and `enabledComponents:` class names.
    disabled: Vec<String>,
    enabled: Vec<String>,
}

/// A component's own enabled state for user 0, as `pm default-state`, `enable` and `disable` set it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentState {
    Default,
    Enabled,
    Disabled,
}

impl PackageDump {
    /// Reads the first `User 0:` state and the component lists under it, any `PERSISTENT` or `SYSTEM` in
    /// `pkgFlags`, the first `codePath=`, and whether the package declares a shared or static library
    /// (`libraries:`, `static library:`).
    #[must_use]
    pub fn parse(dump: &str) -> Option<Self> {
        let lines = || dump.lines().map(str::trim_start);
        let (disabled, enabled) = user_components(dump);
        let state = lines()
            .find_map(|line| line.strip_prefix("User 0:"))?
            .split_ascii_whitespace()
            .find_map(|part| part.strip_prefix("enabled="))
            .and_then(|value| value.parse().ok())
            .filter(|state| *state <= 4)?;
        let flag = |name: &str| {
            lines()
                .filter_map(|line| line.strip_prefix("pkgFlags=["))
                .any(|flags| flags.split_ascii_whitespace().any(|flag| flag == name))
        };
        Some(Self {
            state,
            persistent: flag("PERSISTENT"),
            system: flag("SYSTEM"),
            library: lines().any(|line| matches!(line.trim_end(), "libraries:" | "static library:")),
            code_path: lines()
                .find_map(|line| line.strip_prefix("codePath="))
                .map(str::to_owned),
            disabled,
            enabled,
        })
    }

    /// The state user 0 holds for the package's component `class`.
    #[must_use]
    pub fn component(&self, class: &str) -> ComponentState {
        if self.disabled.iter().any(|name| name == class) {
            ComponentState::Disabled
        } else if self.enabled.iter().any(|name| name == class) {
            ComponentState::Enabled
        } else {
            ComponentState::Default
        }
    }
}

/// The class names listed under `disabledComponents:` and `enabledComponents:` in the block indented under the
/// first `User 0:` line (Android 7.1's `Settings.dumpPackageLPr`); other lists there, such as runtime
/// permissions, end a list.
fn user_components(dump: &str) -> (Vec<String>, Vec<String>) {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let (mut disabled, mut enabled) = (Vec::new(), Vec::new());
    let mut lines = dump
        .lines()
        .skip_while(|line| !line.trim_start().starts_with("User 0:"));
    let Some(user) = lines.next().map(indent) else {
        return (disabled, enabled);
    };
    let mut list: Option<(usize, bool)> = None;
    for line in lines.take_while(|line| line.trim().is_empty() || indent(line) > user) {
        let name = line.trim();
        match list {
            Some((header, is_disabled)) if indent(line) > header && !name.is_empty() => {
                let names = if is_disabled { &mut disabled } else { &mut enabled };
                names.push(name.to_owned());
            }
            _ => {
                list = match name {
                    "disabledComponents:" => Some((indent(line), true)),
                    "enabledComponents:" => Some((indent(line), false)),
                    _ => None,
                };
            }
        }
    }
    (disabled, enabled)
}

/// Whether `name` is an Amazon package name the journal may hold: an Amazon prefix and Android's package name
/// syntax, so it can never read as a `pm` option.
#[must_use]
pub fn amazon_name(name: &str) -> bool {
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        && name.len() <= 255
        && name.split('.').all(|part| {
            part.starts_with(|first: char| first.is_ascii_alphabetic())
                && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// Whether the rule looks at `name` at all: Amazon's, not in the fixed list, not kept by name.
#[must_use]
pub fn candidate(name: &str) -> bool {
    amazon_name(name) && !PACKAGES.contains(&name) && !KEPT.contains(&name)
}

/// Whether the takeover disables candidate `name`. `library_files` are the `file=` paths of the `<library>`
/// entries in `/system/etc/permissions`: an APK there is a shared library others load (without them
/// `system_server` restarted in a loop, echo-dot-assist on checkers).
#[must_use]
pub fn closes(name: &str, dump: &PackageDump, library_files: &[String]) -> bool {
    let Some(path) = dump.code_path.as_deref() else {
        return false;
    };
    let folder = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".apk");
    let provides = |file: &String| file == path || file.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'));
    candidate(name)
        && dump.system
        && !dump.persistent
        && !dump.library
        && CLOSABLE_DIRS
            .iter()
            .any(|dir| path.strip_prefix(dir).is_some_and(|rest| !rest.is_empty()))
        && !KEPT_FOLDERS.contains(&folder)
        && !library_files.iter().any(provides)
}

/// The `file=` paths of the `<library>` elements in one permissions XML file.
pub fn library_files(xml: &str) -> impl Iterator<Item = &str> {
    xml.split("<library").skip(1).filter_map(|element| {
        let element = element.split('>').next()?;
        if !element.starts_with(char::is_whitespace) {
            return None;
        }
        let value = element
            .split_ascii_whitespace()
            .find_map(|attr| attr.strip_prefix("file="))?;
        let quote = value.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
        value.get(1..)?.split(quote).next()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(name: &str, flags: &str, path: &str, extra: &str) -> PackageDump {
        let text = format!(
            "Packages:\n  Package [{name}] (1a2b):\n    codePath={path}\n    pkgFlags=[ {flags} ]\n{extra}    User 0: ceDataInode=1 installed=true hidden=false stopped=false enabled=0\n"
        );
        PackageDump::parse(&text).unwrap()
    }

    #[test]
    fn parse_reads_state_flags_path_and_library_declarations() {
        let app = dump(
            "com.amazon.venezia",
            "SYSTEM HAS_CODE",
            "/system/priv-app/com.amazon.venezia",
            "",
        );
        assert_eq!(app.state, 0);
        assert!(app.system && !app.persistent && !app.library);
        assert_eq!(app.code_path.as_deref(), Some("/system/priv-app/com.amazon.venezia"));
        let uses = "    usesLibraries:\n      amazon.jackson-19\n    usesLibraryFiles:\n      /system/x.apk\n";
        assert!(!dump("com.amazon.tcomm", "SYSTEM PERSISTENT", "/system/priv-app/t", uses).library);
        assert!(dump("com.amazon.tcomm", "SYSTEM PERSISTENT", "/system/priv-app/t", "").persistent);
        for section in [
            "    libraries:\n      com.amazon.dcp.contracts\n",
            "    static library:\n      x\n",
        ] {
            assert!(dump("com.amazon.dcp.contracts.library", "SYSTEM", "/system/app/c", section).library);
        }
        let first_user =
            "    User 0: installed=true enabled=0\n      runtime permissions:\n        a.B: granted=true\n";
        let lists = "      disabledComponents:\n        a.Off\n      enabledComponents:\n        a.On\n";
        let other = "    User 10: enabled=0\n      disabledComponents:\n        a.On\n";
        let settings = PackageDump::parse(&format!("{first_user}{lists}{other}")).unwrap();
        let states = ["a.Off", "a.On", "a.B: granted=true", "a.Other"].map(|class| settings.component(class));
        let (off, on, default) = (
            ComponentState::Disabled,
            ComponentState::Enabled,
            ComponentState::Default,
        );
        assert_eq!(states, [off, on, default, default]);
        assert_eq!(PackageDump::parse("    codePath=/system/app/x\n"), None);
        assert_eq!(PackageDump::parse("    User 0: installed=true enabled=7\n"), None);
    }

    #[test]
    fn closes_only_unkept_amazon_system_apps_in_the_app_folders() {
        let libraries = ["/system/priv-app/amazon.jackson19/amazon.jackson19.apk".to_owned()];
        let closes = |name, flags, path, extra| closes(name, &dump(name, flags, path, extra), &libraries);
        assert!(closes(
            "com.amazon.knight.hds",
            "SYSTEM",
            "/system/priv-app/KnightHds",
            ""
        ));
        assert!(closes(
            "com.amazon.venezia",
            "SYSTEM UPDATED_SYSTEM_APP",
            "/data/app/com.amazon.venezia-1",
            ""
        ));
        assert!(closes(
            "amazon.speech.davs.davcservice",
            "SYSTEM",
            "/system/app/Davs.apk",
            ""
        ));
        for (name, flags, path, extra) in [
            (
                "com.amazon.imp",
                "SYSTEM PERSISTENT",
                "/system/priv-app/com.amazon.imp",
                "",
            ),
            ("com.amazon.webview.chromium", "SYSTEM", "/system/app/AmazonWebView", ""),
            (
                "com.amazon.c.library",
                "SYSTEM",
                "/system/app/C",
                "    libraries:\n      c\n",
            ),
            ("amazon.jackson19", "SYSTEM", "/system/priv-app/amazon.jackson19", ""),
            ("amazon.fireos", "SYSTEM", "/system/framework/fireos-res.apk", ""),
            ("com.amazon.wifi.profiles", "SYSTEM", "/vendor/app/WifiProfiles", ""),
            (
                "com.amazon.fireos.downloads",
                "SYSTEM",
                "/system/priv-app/FireOSDownloadProvider",
                "",
            ),
            ("com.amazon.store", "HAS_CODE", "/data/app/com.amazon.store-1", ""),
            ("com.amazon.bishop", "SYSTEM", "/system/priv-app/com.amazon.bishop", ""),
            ("android.amazon.perm", "SYSTEM", "/system/app/AmazonPerm", ""),
            (
                "com.android.providers.downloads",
                "SYSTEM",
                "/system/priv-app/DownloadProvider",
                "",
            ),
        ] {
            assert!(!closes(name, flags, path, extra), "{name}");
        }
    }

    #[test]
    fn amazon_names_follow_package_syntax() {
        assert!(amazon_name("com.amazon.NativeAccessorProxyServices"));
        assert!(amazon_name("amazon.jackson19"));
        for name in [
            "com.amazon.",
            "amazon..x",
            "amazon.-e",
            "amazon.x y",
            "com.amazon.1x",
            "org.hassmic.home",
        ] {
            assert!(!amazon_name(name), "{name}");
        }
        assert!(!candidate("com.amazon.paladin") && !candidate("com.amazon.webview"));
        // Never closed, and an earlier takeover's journal entry still validates so it can be handed back.
        assert!(KEPT.iter().all(|name| amazon_name(name) && !candidate(name)));
    }

    #[test]
    fn library_files_reads_file_attributes_of_library_elements_only() {
        let xml = r#"<permissions>
  <library name="amazon.jackson-19" file="/system/priv-app/amazon.jackson19/amazon.jackson19.apk"/>
  <library name='com.amazon.communication'
           file='/system/framework/com.amazon.communication.jar' />
  <libraryx file="/system/nope.apk"/>
  <feature name="com.amazon.feature" />
  <library name="nofile" />
</permissions>"#;
        assert_eq!(
            library_files(xml).collect::<Vec<_>>(),
            [
                "/system/priv-app/amazon.jackson19/amazon.jackson19.apk",
                "/system/framework/com.amazon.communication.jar"
            ]
        );
    }
}
