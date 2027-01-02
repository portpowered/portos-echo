//! Port OS media-player 1.0. Only public, clear audio goes to the paired player.
//! The command's URI is never present in a report, a trace or a declaration.
use super::capability::{Configuration, RouteInterface};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};

pub const INTERFACE: &str = "media-player";
pub const PLAY_URI: &str = "play-uri";
pub const PLAY: &str = "play";
pub const PAUSE: &str = "pause";
pub const STOP: &str = "stop";
pub const COMMANDS: [&str; 4] = [PLAY_URI, PLAY, PAUSE, STOP];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SourceType {
    #[default]
    File,
    LiveStream,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum State {
    Playing,
    Paused,
    #[default]
    Stopped,
    Loading,
    Error,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlayUri {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub source_type: SourceType,
    #[serde(default)]
    pub offset_in_milliseconds: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    PlayUri {
        uri: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        source_type: SourceType,
        offset_in_milliseconds: u64,
    },
    Play,
    Pause,
    Stop,
}

impl From<PlayUri> for Command {
    fn from(request: PlayUri) -> Self {
        Self::PlayUri {
            uri: request.uri,
            title: request.title,
            source_type: request.source_type,
            offset_in_milliseconds: request.offset_in_milliseconds,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Playback {
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_ms: Option<u64>,
}

impl Playback {
    pub(super) fn now_playing(&self) -> Value {
        if matches!(self.state, State::Stopped | State::Error) {
            return json!({"active":false});
        }
        let mut item = json!({"active":true});
        if let Some(title) = &self.title {
            item["name"] = json!(title);
        }
        if let Some(position) = self.position_ms {
            item["positionMs"] = json!(position);
        }
        item
    }
}

/// Fixed format list. This route has URI playback, no catalog or DRM provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerConfiguration;

impl Serialize for PlayerConfiguration {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        json!({
            "supportsPlayURI":true,
            "supportedURISourceTypes":[SourceType::File,SourceType::LiveStream],
            "supportedMediaTypes":["AUDIO"],
            "supportedFormats":["MP3","HLS"],
            "supportedPlaybackStates":[State::Playing,State::Paused,State::Stopped,State::Loading,State::Error]
        })
        .serialize(serializer)
    }
}

#[must_use]
pub fn interface() -> RouteInterface {
    RouteInterface::new(INTERFACE, Some(Configuration::MediaPlayer(PlayerConfiguration)))
}
