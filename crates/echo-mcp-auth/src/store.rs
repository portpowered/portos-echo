use crate::{
    AuthError, AuthOptions, LinkClient,
    proof::{self, PrivateJwk},
};
use echo_contracts::secret::Secret;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub version: u8,
    pub issuer: String,
    pub resource: String,
    pub client_id: Option<String>,
    #[serde(default)]
    pub registration: Option<Registration>,
    #[serde(deserialize_with = "load_key")]
    pub private_key_jwk: Arc<Secret<PrivateJwk>>,
    #[serde(deserialize_with = "load_grant")]
    pub grant: Option<Secret<Grant>>,
    #[serde(default, deserialize_with = "load_generation")]
    pub grant_generation: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registration {
    pub name: String,
    pub scope: String,
}

fn load_key<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Arc<Secret<PrivateJwk>>, D::Error> {
    Secret::deserialize(input).map(Arc::new)
}

fn load_generation<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<u64>, D::Error> {
    u64::deserialize(input).map(Some)
}

fn load_grant<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Secret<Grant>>, D::Error> {
    Option::deserialize(input)
}

/// Non-secret facts for comparing a private grant record offline.
pub struct GrantRecord {
    pub resource: String,
    pub client_id: String,
    pub generation: Option<u64>,
    pub linked: bool,
    /// The sign-in a linked grant came from, as [`crate::AuthClient::pairing`] names it.
    pub pairing: Option<String>,
}

impl GrantRecord {
    /// Read the private v1 format without contacting the issuer.
    /// # Errors
    /// Returns a storage or protocol error for damaged records.
    pub fn read(bytes: &[u8]) -> Result<Self, AuthError> {
        let record = decode(bytes)?;
        Ok(Self {
            resource: record.resource,
            client_id: record.client_id.ok_or(AuthError::Storage)?,
            generation: record.grant_generation,
            linked: record.grant.is_some(),
            pairing: record
                .grant
                .as_ref()
                .map(|_| proof::public_id(record.private_key_jwk.expose())),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_unix: u64,
    pub scope: String,
    /// The RFC 8707 resources the owner approved when the sign-in named more
    /// than one. Empty for a grant approved for the MCP resource alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
}

pub(crate) struct Store {
    path: PathBuf,
}

impl Store {
    pub fn open(options: &AuthOptions<LinkClient>, issuer: &str) -> Result<(Self, Record), AuthError> {
        fs::create_dir_all(&options.storage_dir).map_err(|_| AuthError::Storage)?;
        restrict_directory(&options.storage_dir)?;
        let store = Self {
            path: options.storage_dir.join("grant.json"),
        };
        match fs::read(&store.path) {
            Ok(bytes) => {
                let record = decode(&bytes)?;
                validate_binding(&record, options, issuer)?;
                Ok((store, record))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let record = Record {
                    version: 1,
                    issuer: issuer.into(),
                    resource: options.resource_url.clone(),
                    client_id: match &options.client_id {
                        LinkClient::Explicit(id) => Some(id.clone()),
                        LinkClient::Automatic { .. } => None,
                    },
                    registration: None,
                    private_key_jwk: Arc::new(proof::generate()),
                    grant: None,
                    grant_generation: None,
                };
                if record.client_id.is_some() {
                    store.save(&record)?;
                }
                Ok((store, record))
            }
            Err(_) => Err(AuthError::Storage),
        }
    }

    pub fn read_bytes(&self) -> Option<Secret<Vec<u8>>> {
        fs::read(&self.path).ok().map(Secret::new)
    }

    pub fn save(&self, record: &Record) -> Result<Secret<Vec<u8>>, AuthError> {
        #[derive(Serialize)]
        struct Stored<'a> {
            version: u8,
            issuer: &'a str,
            resource: &'a str,
            client_id: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            registration: Option<&'a Registration>,
            private_key_jwk: &'a PrivateJwk,
            grant: Option<&'a Grant>,
            #[serde(skip_serializing_if = "Option::is_none")]
            grant_generation: Option<u64>,
        }
        let value = Stored {
            version: record.version,
            issuer: &record.issuer,
            resource: &record.resource,
            client_id: record.client_id.as_deref().ok_or(AuthError::Storage)?,
            registration: record.registration.as_ref(),
            private_key_jwk: record.private_key_jwk.expose(),
            grant: record.grant.as_ref().map(Secret::expose),
            grant_generation: record.grant_generation,
        };
        let bytes = Secret::new(serde_json::to_vec(&value).map_err(|_| AuthError::Storage)?);
        atomic_write(&self.path, bytes.expose())?;
        Ok(bytes)
    }
}

fn decode(bytes: &[u8]) -> Result<Record, AuthError> {
    let record: Record = serde_json::from_slice(bytes).map_err(|_| AuthError::Storage)?;
    if record.version != 1 {
        return Err(AuthError::Storage);
    }
    proof::signing_key(record.private_key_jwk.expose())?;
    if !record.client_id.as_deref().is_some_and(crate::valid_text)
        || record
            .grant
            .as_ref()
            .is_some_and(|g| g.expose().access_token.is_empty() || g.expose().refresh_token.is_empty())
    {
        return Err(AuthError::Storage);
    }
    Ok(record)
}

fn validate_binding(record: &Record, options: &AuthOptions<LinkClient>, issuer: &str) -> Result<(), AuthError> {
    if record.issuer != issuer
        || record.resource != options.resource_url
        || matches!(&options.client_id, LinkClient::Explicit(id) if Some(id) != record.client_id.as_ref())
    {
        return Err(AuthError::RelinkRequired);
    }
    Ok(())
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), AuthError> {
    let parent = path.parent().ok_or(AuthError::Storage)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| AuthError::Storage)?;
    // NamedTempFile starts with mode 0600. Replacement never opens/truncates the old file.
    temp.write_all(bytes).map_err(|_| AuthError::Storage)?;
    temp.as_file().sync_all().map_err(|_| AuthError::Storage)?;
    temp.persist(path).map_err(|_| AuthError::Storage)?;
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| AuthError::Storage)?;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn restrict_directory(path: &Path) -> Result<(), AuthError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|_| AuthError::Storage)
}
