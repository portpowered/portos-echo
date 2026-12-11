//! Checks a server message beyond its shape, before the bridge sends it: the
//! catalog of every component, the functions it calls, and the URLs it loads.

use super::basic::IconName;
use super::component::{Catalog, Component, Kind};
use super::echo::{CAMERA_ENDPOINT_MAX, FUNCTIONS as ECHO_FUNCTIONS, GALLERY_MAX_IMAGES};
use super::messages::ServerMessage;
use super::page::{PLACEMENT, PREFIX as PAGE_PREFIX, Placement};
use super::values::{Action, Dynamic, DynamicString};
use std::collections::BTreeSet;
use std::fmt;

/// The basic catalog's functions the page registers. `openUrl` is not one:
/// the screen has no browser and its top frame never navigates.
pub const BASIC_FUNCTIONS: [&str; 13] = [
    "required",
    "regex",
    "length",
    "numeric",
    "email",
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
    "and",
    "or",
    "not",
];

/// The basic catalog's icon names.
pub const ICON_NAMES: [&str; 59] = [
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "attachFile",
    "calendarToday",
    "call",
    "camera",
    "check",
    "close",
    "delete",
    "download",
    "edit",
    "event",
    "error",
    "fastForward",
    "favorite",
    "favoriteOff",
    "folder",
    "help",
    "home",
    "info",
    "locationOn",
    "lock",
    "lockOpen",
    "mail",
    "menu",
    "moreVert",
    "moreHoriz",
    "notificationsOff",
    "notifications",
    "pause",
    "payment",
    "person",
    "phone",
    "photo",
    "play",
    "print",
    "refresh",
    "rewind",
    "search",
    "send",
    "settings",
    "share",
    "shoppingCart",
    "skipNext",
    "skipPrevious",
    "star",
    "starHalf",
    "starOff",
    "stop",
    "upload",
    "visibility",
    "visibilityOff",
    "volumeDown",
    "volumeMute",
    "volumeOff",
    "volumeUp",
    "warning",
];

/// What the bridge offers this time: without a Maps key there is no `Map`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub map: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    UnknownCatalog,
    WrongCatalog,
    NotOffered,
    DuplicateId,
    NoComponents,
    Function,
    Url,
    Value,
    ReservedAction,
}

impl Code {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownCatalog => "unknown_catalog",
            Self::WrongCatalog => "wrong_catalog",
            Self::NotOffered => "not_offered",
            Self::DuplicateId => "duplicate_id",
            Self::NoComponents => "no_components",
            Self::Function => "function",
            Self::Url => "url",
            Self::Value => "value",
            Self::ReservedAction => "reserved_action",
        }
    }
}

/// Why a message was refused. `at` names the component id or function, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub code: Code,
    pub at: String,
    pub detail: &'static str,
}

impl fmt::Display for Invalid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} at `{}`: {}", self.code.as_str(), self.at, self.detail)
    }
}

impl std::error::Error for Invalid {}

fn refuse(code: Code, at: &str, detail: &'static str) -> Result<(), Invalid> {
    Err(Invalid {
        code,
        at: at.into(),
        detail,
    })
}

/// Checks `message`. `surface_catalog` is the default catalog of the surface it
/// updates, as its `createSurface` named it; a `createSurface` names its own.
///
/// # Errors
///
/// The first check the message fails, naming the component id or function.
pub fn check(message: &ServerMessage, surface_catalog: Option<&str>, offer: Offer) -> Result<(), Invalid> {
    match message {
        ServerMessage::CreateSurface(create) => {
            let default = default_catalog(create.catalog_id.as_deref())?;
            if let Err(detail) = Placement::of(create) {
                return refuse(Code::Value, PLACEMENT, detail);
            }
            components(create.components.as_deref().unwrap_or_default(), default, offer)?;
        }
        ServerMessage::UpdateComponents(update) => {
            if update.components.is_empty() {
                return refuse(
                    Code::NoComponents,
                    &update.surface_id,
                    "updateComponents needs a component",
                );
            }
            components(&update.components, default_catalog(surface_catalog)?, offer)?;
        }
        ServerMessage::UpdateDataModel(update) => {
            if update
                .path
                .as_deref()
                .is_some_and(|path| !path.is_empty() && !path.starts_with('/'))
            {
                return refuse(Code::Value, &update.surface_id, "a data model path is a JSON Pointer");
            }
        }
        ServerMessage::DeleteSurface(_) => {}
        ServerMessage::CallRendererFunction(call) => {
            if call.call_function.catalog_id.is_none() {
                return refuse(
                    Code::Function,
                    &call.call_function.call,
                    "callRendererFunction names its catalogId",
                );
            }
        }
    }
    functions(message)
}

fn default_catalog(id: Option<&str>) -> Result<Catalog, Invalid> {
    match id {
        None => Ok(Catalog::Basic),
        Some(id) => super::catalog(id).ok_or(Invalid {
            code: Code::UnknownCatalog,
            at: id.into(),
            detail: "the page registers only the basic catalog and ours",
        }),
    }
}

fn components(list: &[Component], default: Catalog, offer: Offer) -> Result<(), Invalid> {
    let mut ids = BTreeSet::new();
    for component in list {
        let id = component.common.id.as_str();
        if !ids.insert(id) {
            return refuse(Code::DuplicateId, id, "component ids are unique in a message");
        }
        let catalog = match component.common.catalog_id.as_deref() {
            Some(named) => default_catalog(Some(named))?,
            None => default,
        };
        if catalog != component.kind.catalog() {
            return refuse(Code::WrongCatalog, id, "the component is not in the catalog it names");
        }
        if matches!(component.kind, Kind::Map(_)) && !offer.map {
            return refuse(Code::NotOffered, id, "Map is not offered: no Maps key is configured");
        }
        fields(id, &component.kind)?;
    }
    Ok(())
}

fn https(at: &str, url: Option<&DynamicString>) -> Result<(), Invalid> {
    match url {
        Some(Dynamic::Literal(url)) if !url.starts_with("https://") => refuse(Code::Url, at, "URLs are https"),
        _ => Ok(()),
    }
}

/// Checks the raw URL of a screen-owned image, without decoding or normalizing it.
#[must_use]
pub fn local_media(url: &str) -> bool {
    if url == "/camera/latest.jpg" {
        return true;
    }
    let Some(name) = url
        .strip_prefix("/media/photos/")
        .or_else(|| url.strip_prefix("/media/images/"))
    else {
        return false;
    };
    (1..=128).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn image_url(at: &str, url: &str) -> Result<(), Invalid> {
    if url.starts_with("https://") || local_media(url) {
        Ok(())
    } else {
        refuse(Code::Url, at, "image URLs are https or supported local media paths")
    }
}

fn fields(id: &str, kind: &Kind) -> Result<(), Invalid> {
    match kind {
        Kind::Image(image) => match &image.url {
            Dynamic::Literal(url) => image_url(id, url),
            _ => Ok(()),
        },
        Kind::Video(video) => https(id, Some(&video.url)).and(https(id, video.poster_url.as_ref())),
        Kind::AudioPlayer(audio) => https(id, Some(&audio.url)),
        Kind::Icon(icon) => match &icon.name {
            IconName::Named(name) if !ICON_NAMES.contains(&name.as_str()) => {
                refuse(Code::Value, id, "not a basic catalog icon name")
            }
            _ => Ok(()),
        },
        Kind::Button(button) => match &button.action {
            Action::Event(event) if event.event.name.starts_with(PAGE_PREFIX) => refuse(
                Code::ReservedAction,
                id,
                "action names starting with `echo.` belong to the page",
            ),
            _ => Ok(()),
        },
        Kind::Gallery(gallery) => {
            if gallery.images.is_empty() || gallery.images.len() > GALLERY_MAX_IMAGES {
                return refuse(Code::Value, id, "a Gallery holds 1 to 24 images");
            }
            for image in &gallery.images {
                image_url(id, &image.url)?;
            }
            Ok(())
        }
        Kind::WebVideo(video) => {
            let valid = (1..=32).contains(&video.video_id.len())
                && video
                    .video_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
            if valid {
                Ok(())
            } else {
                refuse(Code::Value, id, "a videoId is 1 to 32 of A-Z a-z 0-9 - _")
            }
        }
        Kind::CameraStream(camera) => {
            let endpoint = camera.endpoint.as_str();
            let valid = (1..=CAMERA_ENDPOINT_MAX).contains(&endpoint.len())
                && !endpoint.chars().any(|c| c.is_whitespace() || c.is_control())
                && !endpoint.to_ascii_lowercase().starts_with("http");
            if valid {
                Ok(())
            } else {
                refuse(
                    Code::Value,
                    id,
                    "an endpoint is a Port OS endpoint reference: 1 to 256 chars, no spaces, not a URL",
                )
            }
        }
        _ => Ok(()),
    }
}

/// Every `@call` anywhere in the message names a registered function.
fn functions(message: &ServerMessage) -> Result<(), Invalid> {
    let value = serde_json::to_value(message).map_err(|_| Invalid {
        code: Code::Value,
        at: message.kind().into(),
        detail: "the message does not serialize",
    })?;
    let mut pending = vec![&value];
    while let Some(value) = pending.pop() {
        match value {
            serde_json::Value::Array(items) => pending.extend(items),
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(name)) = map.get("@call") {
                    allowed(name)?;
                }
                pending.extend(map.values());
            }
            _ => {}
        }
    }
    Ok(())
}

fn allowed(name: &str) -> Result<(), Invalid> {
    if name == "openUrl" {
        return refuse(
            Code::Function,
            name,
            "openUrl is not registered: the screen never navigates",
        );
    }
    let known = name == "@index" || BASIC_FUNCTIONS.contains(&name) || ECHO_FUNCTIONS.contains(&name);
    if known {
        Ok(())
    } else {
        refuse(Code::Function, name, "the function is in neither catalog")
    }
}
