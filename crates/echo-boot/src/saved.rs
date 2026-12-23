//! What Android has written to disk of user 0's package and settings state.
//!
//! On Android 7.1 a `pm enable`, `disable`, `disable-user` or `default-state` takes effect in memory at once,
//! so `dumpsys package` shows it, but `PackageManagerService` writes it to `package-restrictions.xml` only about
//! 10 s later (`scheduleWritePackageRestrictionsLocked`). A reboot in that window drops the change: on an Echo
//! Show 5 two packages a takeover had handed back came back disabled, with their journal entries gone
//! (2026-12-23). `SettingsProvider` batches its writes of a `settings put` or `delete` the same way, for about
//! 2 s. A journal entry is therefore forgotten only once these files hold the restored state.

use crate::apps::ComponentState;

/// User 0's package and component states, in Android's user 0 system directory.
pub const PACKAGE_RESTRICTIONS: &str = "package-restrictions.xml";

/// The `settings_*.xml` file of a settings namespace, in the same directory.
#[must_use]
pub fn settings_file(namespace: &str) -> Option<&'static str> {
    match namespace {
        "global" => Some("settings_global.xml"),
        "secure" => Some("settings_secure.xml"),
        "system" => Some("settings_system.xml"),
        _ => None,
    }
}

/// A complete `package-restrictions.xml`: one `<pkg>` per installed package, with an `enabled` attribute unless
/// its state is the default, and its `<disabled-components>` and `<enabled-components>` `<item>`s.
pub struct PackageRestrictions<'a>(Vec<(&'a str, &'a str)>);

impl<'a> PackageRestrictions<'a> {
    /// None unless the document is whole: Android renames the old file away while it writes a new one, and a
    /// file cut short could read as default states.
    #[must_use]
    pub fn parse(xml: &'a str) -> Option<Self> {
        complete(xml, "</package-restrictions>").then(|| Self(elements(xml, "pkg")))
    }

    /// The attributes and content of `name`'s `<pkg>` element.
    fn package(&self, name: &str) -> Option<(&'a str, &'a str)> {
        self.0
            .iter()
            .find(|(attributes, _)| attribute(attributes, "name").as_deref() == Some(name))
            .copied()
    }

    /// The saved state of `name`: 0 default, 1 enabled, 2 disabled, 3 disabled by the user, 4 until used. A
    /// package without an element, which is not installed, has the default state; an unreadable one has none.
    #[must_use]
    pub fn state(&self, name: &str) -> Option<u8> {
        let Some((attributes, _)) = self.package(name) else {
            return Some(0);
        };
        attribute(attributes, "enabled").map_or(Some(0), |value| value.parse().ok())
    }

    /// The saved state of `package`'s component `class`; one in neither list has its default state.
    #[must_use]
    pub fn component(&self, package: &str, class: &str) -> ComponentState {
        let body = self.package(package).map_or("", |(_, body)| body);
        let listed = |list: &str| {
            elements(body, list).iter().any(|&(_, items)| {
                elements(items, "item")
                    .iter()
                    .any(|(item, _)| attribute(item, "name").as_deref() == Some(class))
            })
        };
        if listed("disabled-components") {
            ComponentState::Disabled
        } else if listed("enabled-components") {
            ComponentState::Enabled
        } else {
            ComponentState::Default
        }
    }
}

/// A complete `settings_*.xml`: one `<setting>` row per setting with a value; a deleted setting has none.
pub struct SavedSettings<'a>(Vec<(&'a str, &'a str)>);

impl<'a> SavedSettings<'a> {
    #[must_use]
    pub fn parse(xml: &'a str) -> Option<Self> {
        complete(xml, "</settings>").then(|| Self(elements(xml, "setting")))
    }

    /// Whether the file holds `value` for `key`, or no row when `value` is none. A row Android stored as
    /// `valueBase64` never matches.
    #[must_use]
    pub fn holds(&self, key: &str, value: Option<&str>) -> bool {
        let row = self
            .0
            .iter()
            .find(|(attributes, _)| attribute(attributes, "name").as_deref() == Some(key));
        match (row, value) {
            (None, None) => true,
            (Some(&(attributes, _)), Some(value)) => attribute(attributes, "value").as_deref() == Some(value),
            _ => false,
        }
    }
}

fn complete(xml: &str, end: &str) -> bool {
    xml.trim_end().ends_with(end)
}

/// Each `<tag ...>` element's attribute text and its content up to `</tag>`, empty for one that closes itself.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find('>') else {
            break;
        };
        let head = &after[..end];
        rest = &after[end + 1..];
        if !(head.is_empty() || head.starts_with(char::is_whitespace) || head == "/") {
            continue; // A longer name, such as `<settings` for `<setting`.
        }
        if let Some(attributes) = head.strip_suffix('/') {
            found.push((attributes, ""));
            continue;
        }
        let body = rest.find(&close).unwrap_or(rest.len());
        found.push((head, &rest[..body]));
        rest = &rest[body..];
    }
    found
}

/// The unescaped value of attribute `name`, or none if it is missing or malformed.
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        let (key, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
        let (value, tail) = after.get(1..)?.split_once(quote)?;
        if key.trim() == name {
            return unescape(value);
        }
        rest = tail;
    }
}

/// XML's five named entities and numeric character references, which Android's serializer writes.
fn unescape(value: &str) -> Option<String> {
    let mut text = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        let (entity, tail) = rest[start + 1..].split_once(';')?;
        let decoded = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = entity.strip_prefix('#')?;
                let code = match number.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(code)?
            }
        };
        text.push(decoded);
        rest = tail;
    }
    text.push_str(rest);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The shape an Echo Show 5 (Android 7.1.2) wrote, with synthetic inodes.
    const RESTRICTIONS: &str = concat!(
        "<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<package-restrictions>\n",
        r#"    <pkg name="com.amazon.knight.hds" ceDataInode="1" enabled="3" enabledCaller="shell:0" />"#, // lint-rules: allow-literal inert Android caller id, parsed only
        r#"
    <pkg name="com.amazon.bishop" ceDataInode="2" enabled="1" />
    <pkg name="com.android.settings" ceDataInode="3">
        <disabled-components>
            <item name="com.amazon.settings.device.SettingsInitializationHelperService" />
        </disabled-components>
        <enabled-components>
            <item name="com.android.settings.On" />
        </enabled-components>
    </pkg>
    <pkg name="com.amazon.device.messaging" ceDataInode="4" />
    <preferred-activities />
</package-restrictions>
"#
    );

    #[test]
    fn package_restrictions_read_package_and_component_states() {
        let saved = PackageRestrictions::parse(RESTRICTIONS).unwrap();
        let states = [
            "com.amazon.knight.hds",
            "com.amazon.bishop",
            "com.amazon.device.messaging",
            "com.x.absent",
        ]
        .map(|name| saved.state(name));
        assert_eq!(states, [Some(3), Some(1), Some(0), Some(0)]);
        let settings = "com.android.settings";
        let classes = [
            "com.amazon.settings.device.SettingsInitializationHelperService",
            "com.android.settings.On",
        ];
        let read = classes.map(|class| saved.component(settings, class));
        assert_eq!(read, [ComponentState::Disabled, ComponentState::Enabled]);
        assert_eq!(
            saved.component(settings, "com.android.settings.Other"),
            ComponentState::Default
        );
        assert_eq!(
            saved.component("com.amazon.bishop", classes[0]),
            ComponentState::Default
        );
        // Cut short while Android writes it: nothing is read, so nothing reads as default.
        let cut = &RESTRICTIONS[..RESTRICTIONS.find("<pkg name=\"com.amazon.bishop\"").unwrap()];
        assert!(PackageRestrictions::parse(cut).is_none());
        assert!(PackageRestrictions::parse("").is_none());
    }

    #[test]
    fn saved_settings_match_values_rows_and_deletions() {
        let xml = r#"<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<settings version="131">
  <setting id="22" name="wifi_display_on" value="0" package="android" />
  <setting id="23" name="quoted" value="a &amp; &quot;b&quot; &#10;c" package="android" />
  <setting id="24" name="binary" valueBase64="AAE=" package="android" />
</settings>"#;
        let saved = SavedSettings::parse(xml).unwrap();
        assert!(saved.holds("wifi_display_on", Some("0")));
        assert!(!saved.holds("wifi_display_on", Some("1")));
        assert!(!saved.holds("wifi_display_on", None));
        assert!(saved.holds("quoted", Some("a & \"b\" \nc")));
        assert!(saved.holds("deleted", None));
        assert!(!saved.holds("deleted", Some("0")));
        assert!(!saved.holds("binary", Some("AAE=")));
        assert!(SavedSettings::parse(&xml[..xml.len() - 3]).is_none());
        assert_eq!(settings_file("secure"), Some("settings_secure.xml"));
        assert_eq!(settings_file("other"), None);
    }
}
