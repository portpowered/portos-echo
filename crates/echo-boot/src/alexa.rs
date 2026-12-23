//! Reversible Athena settings and package state, from echo-dot-assist (MIT). The fixed list below is the
//! Alexa stack; every other Amazon app the rule in [`crate::apps`] lets go is closed after it and journaled here
//! too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Result;

pub const PACKAGES: &[&str] = &[
    "amazon.speech.sim",
    "com.amazon.bishop",
    "com.amazon.device.echoaudioservice",
    "com.amazon.afe.app",
    "com.amazon.alexa.awaservice",
    "com.amazon.ambienthome",
    "com.amazon.alexa.ms.kinex",
    "com.amazon.alexadirectivebrokerservice",
    "com.amazon.alexa.datastore.app",
    "com.amazon.NativeAccessorProxyServices",
    "com.amazon.paladin",
    "com.amazon.whad",
    "com.amazon.d3",
    "com.amazon.a4b.mcc",
    "com.amazon.csm.htmlruntime",
    "com.amazon.device.software.ota",
    "com.amazon.device.software.ota.override",
    "com.amazon.amasetup.service",
    "com.amazon.kindle.otter.oobe",
    // The fork's HOME app. Off under our boot so org.portos.echoscreen is the
    // only HOME; handback re-enables it with the rest of this list.
    LEGACY_HOME,
];

/// The echo-dot-assist HOME app that our screen replaces.
pub const LEGACY_HOME: &str = "org.hassmic.home";

/// Listed packages the takeover leaves in their own state when `dumpsys package` gives them the
/// `PERSISTENT` flag. Android keeps a persistent app running whatever its enabled state; the Echo
/// Show 5's speech UI then cannot find its own disabled services and crashes every few minutes
/// with a "has stopped" dialog. Enabled, it records nothing (2026-12-19). A journal entry left by
/// an earlier takeover is restored and dropped. Other persistent packages stay disabled.
pub const KEPT_WHEN_PERSISTENT: &[&str] = &["amazon.speech.sim"];

/// `(kept, needed)`: while the takeover keeps persistent `kept`, the rule in [`crate::apps`] leaves `needed`
/// alone, and hands it back if an earlier takeover closed it. The Echo Show 5's kept speech UI starts the DAVS
/// service; with it closed, `InCoreService.onCreate` threw `GenericDavsService UnAvailable` in bursts about
/// every 5 minutes, and `com.android.systemui` then `SimClient was never got created` (2026-12-22). Where
/// the speech UI is not persistent both are closed.
pub const NEEDED_WHEN_KEPT: &[(&str, &str)] = &[("amazon.speech.sim", "amazon.speech.davs.davcservice")];

/// `(package, class)`: single components the takeover disables with `pm disable`, journaled first as packages are,
/// in packages it otherwise leaves alone. A missing package or class is skipped, and a component someone else
/// already disabled stays as it is and is not journaled.
///
/// Amazon's `SettingsInitializationHelperService` in Android's own `com.android.settings` (`KnightSettings`)
/// syncs Alexa's requested locales when setup completes. It reads its config from a bundle downloaded from Amazon's
/// cloud (DAVS) into the app's files, located by a secure setting. On the Echo Show 5 that bundle was never
/// downloaded: both bundle directories were empty since setup, before the takeover closed any app, and the
/// setting was unset. About 30 s into every boot the service threw `FileNotFoundException:
/// null/preference-settings.json` with a "Settings has stopped" dialog; keeping `com.amazon.device.settings`
/// did not help. Alexa's locales mean nothing under the takeover. Disabled by hand it stayed quiet across a
/// reboot (2026-12-23): it is not exported, and Settings starts it with `startService`, which a disabled
/// component answers with nothing.
///
/// An entry is removed only with a hand-back: a journal naming a component outside this list is rejected.
pub const CLOSED_COMPONENTS: &[(&str, &str)] = &[(
    "com.android.settings",
    "com.amazon.settings.device.SettingsInitializationHelperService",
)];

/// The `package/class` name `pm` takes and the journal keys a component by.
#[must_use]
pub fn component_name(package: &str, class: &str) -> String {
    format!("{package}/{class}")
}

pub const SETTINGS: &[(&str, &str, &str)] = &[
    ("global", "device_provisioned", "1"),
    ("secure", "user_setup_complete", "1"),
    ("system", "screen_off_timeout", "300000"),
    ("global", "bluetooth_on", "0"),
    ("system", "smartconn_status", "enabled"),
];

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageState {
    Default,
    Enabled,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSetting {
    pub namespace: String,
    pub key: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub previous: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    version: u8,
    pub packages: BTreeMap<String, PackageState>,
    pub settings: Vec<SavedSetting>,
    pub wifi_diagnostics_restore_pending: Option<bool>,
    /// Components of [`CLOSED_COMPONENTS`] by [`component_name`]. Left out while empty, so a journal without one
    /// still reads in a `bin/boot` from before components.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, PackageState>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            version: 1,
            packages: BTreeMap::new(),
            settings: Vec::new(),
            wifi_diagnostics_restore_pending: Some(false),
            components: BTreeMap::new(),
        }
    }
}

impl Journal {
    /// # Errors
    /// Rejects invalid, unsupported or non-Athena restore entries.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut journal: Self = serde_json::from_slice(bytes).map_err(|_| "invalid Alexa journal")?;
        journal.validate()?;
        // Older journals only recorded package and setting work.
        journal
            .wifi_diagnostics_restore_pending
            .get_or_insert(!journal.packages.is_empty() || !journal.settings.is_empty());
        Ok(journal)
    }

    fn validate(&self) -> Result<()> {
        let mut keys = Vec::new();
        if self.version != 1
            || self
                .packages
                .keys()
                .any(|name| !PACKAGES.contains(&name.as_str()) && !crate::apps::amazon_name(name))
            || self.components.keys().any(|name| {
                !CLOSED_COMPONENTS
                    .iter()
                    .any(|&(package, class)| name.split_once('/') == Some((package, class)))
            })
            || self.settings.iter().any(|entry| {
                let key = (entry.namespace.as_str(), entry.key.as_str());
                let invalid = keys.contains(&key)
                    || !SETTINGS.iter().any(|&(ns, name, _)| key == (ns, name))
                    || entry.previous.as_ref().is_some_and(|value| value.contains('\0'));
                keys.push(key);
                invalid
            })
        {
            return Err("invalid Alexa journal");
        }
        Ok(())
    }

    /// # Errors
    /// Rejects invalid entries or an encoding failure.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|_| "encode Alexa journal")
    }

    pub fn remember_setting(&mut self, namespace: &str, key: &str, previous: Option<String>) {
        if !self
            .settings
            .iter()
            .any(|entry| entry.namespace == namespace && entry.key == key)
        {
            self.settings.push(SavedSetting {
                namespace: namespace.into(),
                key: key.into(),
                previous,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_preserves_absence_and_rejects_unrelated_settings() {
        let mut journal = Journal::default();
        journal.remember_setting("system", "smartconn_status", None);
        journal.remember_setting("system", "smartconn_status", Some("later".into()));
        let decoded = Journal::decode(&journal.encode().unwrap()).unwrap();
        assert_eq!(decoded.settings[0].previous, None);
        let unrelated =
            br#"{"version":1,"packages":{},"settings":[{"namespace":"global","key":"wifi_on","previous":"1"}]}"#;
        assert!(Journal::decode(unrelated).is_err());
        let missing = br#"{"version":1,"packages":{},"settings":[{"namespace":"system","key":"smartconn_status"}]}"#;
        assert!(Journal::decode(missing).is_err());
    }

    #[test]
    fn journal_restores_the_legacy_home_app() {
        assert!(PACKAGES.contains(&LEGACY_HOME));
        // A kept package's old journal entry must still validate so the takeover can restore it.
        assert!(KEPT_WHEN_PERSISTENT.iter().all(|name| PACKAGES.contains(name)));
        // What a kept package needs is one the rule would close, so the journal may hold it.
        let valid =
            |&(kept, needed): &(&str, &str)| KEPT_WHEN_PERSISTENT.contains(&kept) && crate::apps::candidate(needed);
        assert!(NEEDED_WHEN_KEPT.iter().all(valid));
        let saved = br#"{"version":1,"packages":{"org.hassmic.home":"default"},"settings":[]}"#;
        let journal = Journal::decode(saved).unwrap();
        assert!(journal.packages.get(LEGACY_HOME) == Some(&PackageState::Default));
        assert_eq!(journal.wifi_diagnostics_restore_pending, Some(true));
    }

    #[test]
    fn journal_holds_closed_amazon_apps_but_no_other_names() {
        let closed = br#"{"version":1,"packages":{"com.amazon.knight.hds":"default"},"settings":[]}"#;
        let journal = Journal::decode(closed).unwrap();
        assert!(Journal::decode(&journal.encode().unwrap()).is_ok());
        for name in ["org.example.app", "amazon.-e", "com.amazon.x y"] {
            let bytes = format!(r#"{{"version":1,"packages":{{"{name}":"default"}},"settings":[]}}"#);
            assert!(Journal::decode(bytes.as_bytes()).is_err(), "{name}");
        }
        // Only a listed component, and never a whole package, under components.
        let (package, class) = CLOSED_COMPONENTS[0];
        for (name, valid) in [
            (component_name(package, class), true),
            (component_name(package, "com.android.settings.Settings"), false),
            (package.to_owned(), false),
        ] {
            let bytes = format!(r#"{{"version":1,"packages":{{}},"settings":[],"components":{{"{name}":"enabled"}}}}"#);
            assert_eq!(Journal::decode(bytes.as_bytes()).is_ok(), valid, "{name}");
        }
        assert!(
            !String::from_utf8(Journal::default().encode().unwrap())
                .unwrap()
                .contains("components")
        );
    }

    #[test]
    fn journal_recovers_diagnostics_for_legacy_journals_with_restore_work() {
        for (bytes, pending) in [
            (br#"{"version":1,"packages":{},"settings":[]}"#.as_slice(), false),
            (
                br#"{"version":1,"packages":{"com.amazon.bishop":"enabled"},"settings":[]}"#.as_slice(),
                true,
            ),
        ] {
            let journal = Journal::decode(bytes).unwrap();
            assert_eq!(journal.wifi_diagnostics_restore_pending, Some(pending));
        }
    }
}
