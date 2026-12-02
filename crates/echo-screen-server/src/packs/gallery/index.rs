use super::{Fault, fetch::tag_asset};
use crate::packs::{download, manifest};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u8,
    packs: Vec<Entry>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    name: String,
    version: String,
    asset_url: String,
    sha256: String,
    preview_url: String,
    license: String,
}

#[derive(Serialize)]
pub(super) struct Card<'a> {
    id: &'a str,
    name: &'a str,
    version: &'a str,
    license: &'a str,
}

#[derive(PartialEq, Eq)]
pub(super) struct Release {
    packs: BTreeMap<String, Entry>,
}

impl Release {
    pub fn parse(bytes: &[u8], observed_tag: Option<&str>) -> Result<Self, Fault> {
        let index: Index = serde_json::from_slice(bytes).map_err(|_| Fault::Invalid)?;
        if index.version != 1 || index.packs.len() > 32 {
            return Err(Fault::Invalid);
        }
        let mut packs = BTreeMap::new();
        let mut tag = observed_tag.map(str::to_owned);
        for entry in index.packs {
            entry.validate(&mut tag)?;
            let id = format!("{}@{}", entry.name, entry.version);
            if packs.insert(id, entry).is_some() {
                return Err(Fault::Invalid);
            }
        }
        Ok(Self { packs })
    }

    pub fn cards(&self) -> Vec<Card<'_>> {
        self.packs
            .iter()
            .map(|(id, entry)| Card {
                id,
                name: &entry.name,
                version: &entry.version,
                license: &entry.license,
            })
            .collect()
    }

    pub fn preview(&self, id: &str) -> Option<Url> {
        download::url(&self.packs.get(id)?.preview_url).ok()
    }

    pub fn archive(&self, id: &str) -> Option<(Url, String)> {
        let entry = self.packs.get(id)?;
        Some((download::url(&entry.asset_url).ok()?, entry.sha256.clone()))
    }
}

impl Entry {
    fn validate(&self, release: &mut Option<String>) -> Result<(), Fault> {
        if !manifest::name(&self.name)
            || !manifest::version(&self.version)
            || self.version.len() > 96
            || self.sha256.len() != 64
            || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || self.license.trim().is_empty()
            || self.license.len() > 128
            || self.license.chars().any(char::is_control)
        {
            return Err(Fault::Invalid);
        }
        let stem = format!("{}-{}", self.name, self.version);
        for (raw, suffix) in [
            (&self.asset_url, ".screenpack.tar.gz"),
            (&self.preview_url, ".preview.png"),
        ] {
            let url = download::url(raw).map_err(|_| Fault::Invalid)?;
            let (tag, file) = tag_asset(&url).ok_or(Fault::Invalid)?;
            if raw != url.as_str()
                || file != format!("{stem}{suffix}")
                || release.as_ref().is_some_and(|prior| prior != tag)
            {
                return Err(Fault::Invalid);
            }
            if release.is_none() {
                *release = Some(tag.to_owned());
            }
        }
        Ok(())
    }
}
