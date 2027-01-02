//! Port OS and local voice controls share a player and the same admission checks.
//! The URL goes to the local player, never into a reply, error or trace.
use super::{A2ui, tools::Refusal};
use echo_contracts::endpoint::{
    Reply,
    media::{self, Command, PlayUri, Playback, SourceType, State},
};
use echo_screen_server::playback::{Player, valid_uri};
use serde_json::{Value, json};
use tokio::sync::watch;

impl A2ui {
    /// The same player handles instructions from the assistant and the device route.
    #[must_use]
    pub fn with_player(self, player: Player) -> Self {
        let _ = self.inner.player.set(player);
        self
    }

    pub(crate) fn has_player(&self) -> bool {
        self.inner.player.get().is_some()
    }

    pub(crate) fn playback(&self) -> Option<watch::Receiver<Playback>> {
        self.inner.player.get().map(Player::subscribe)
    }

    pub(crate) async fn audio_command(&self, name: &str, body: Value) -> Result<Playback, Reply> {
        let command = parse(name, body)?;
        let player = self.inner.player.get().ok_or_else(|| Reply::refused("NOT_READY"))?;
        if matches!(command, Command::PlayUri { .. }) {
            self.close_media().await;
        }
        player.command(command).await.map_err(Reply::refused)
    }

    pub(super) fn active_audio(&self) -> Option<&'static str> {
        match self.playback()?.borrow().state {
            State::Playing => Some("playing"),
            State::Paused => Some("paused"),
            State::Loading => Some("loading"),
            State::Stopped | State::Error => None,
        }
    }

    /// A requested URI starts new audio. Bare playback controls operate on
    /// the current player, even with a non-media card on the screen.
    pub(super) async fn control_audio(&self, action: &str, args: &Value) -> Option<Result<Value, Refusal>> {
        let (name, body) = if action == "play_uri" {
            let mut body = args.as_object()?.clone();
            body.remove("action");
            (media::PLAY_URI, Value::Object(body))
        } else {
            self.active_audio()?;
            let name = match action {
                "pause" => media::PAUSE,
                "play" => media::PLAY,
                "stop" => media::STOP,
                "close" if !self.surface_open() => media::STOP,
                _ => return None,
            };
            (name, json!({}))
        };
        let result = self
            .audio_command(name, body)
            .await
            .map(|observed| json!({"component":"Audio","media":observed.state,"positionMs":observed.position_ms}))
            .map_err(|error| {
                Refusal::new(
                    error.code(),
                    "screen_control",
                    "The audio player could not complete this request.",
                )
            });
        Some(result)
    }
}

fn parse(name: &str, body: Value) -> Result<Command, Reply> {
    if name == media::PLAY_URI {
        return play_uri(body);
    }
    if !body.as_object().is_some_and(serde_json::Map::is_empty) {
        return Err(Reply::invalid(None));
    }
    match name {
        media::PLAY => Ok(Command::Play),
        media::PAUSE => Ok(Command::Pause),
        media::STOP => Ok(Command::Stop),
        _ => Err(Reply::refused("UNSUPPORTED_COMMAND")),
    }
}

fn play_uri(body: Value) -> Result<Command, Reply> {
    if !body.is_object() {
        return Err(Reply::invalid(None));
    }
    if ["drm", "drmConfiguration", "keySystem", "licenseUrl"]
        .iter()
        .any(|key| body.get(key).is_some())
    {
        return Err(Reply::refused("NOT_SUPPORTED"));
    }
    if body.get("title").is_some_and(|title| !title.is_string()) {
        return Err(Reply::invalid(Some("/title".into())));
    }
    let request: PlayUri = serde_json::from_value(body).map_err(|_| Reply::invalid(None))?;
    // Same admission as the relay, which also checks resolved addresses,
    // redirects and every playlist child at fetch time.
    if !valid_uri(&request.uri) {
        return Err(Reply::invalid(Some("/uri".into())));
    }
    if request.title.as_ref().is_some_and(|title| {
        title.trim().is_empty()
            || title.chars().count() > 256
            || title.chars().any(char::is_control)
            || title.contains("://")
    }) {
        return Err(Reply::invalid(Some("/title".into())));
    }
    // A native seek uses a signed millisecond position. A live stream has
    // no stable origin to seek from.
    if i32::try_from(request.offset_in_milliseconds).is_err()
        || (request.source_type == SourceType::LiveStream && request.offset_in_milliseconds != 0)
    {
        return Err(Reply::invalid(Some("/offsetInMilliseconds".into())));
    }
    Ok(request.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use media::{PAUSE, PLAY, PLAY_URI, STOP};
    const TRACK: &str = "https://media.example.com/track.mp3?signature=verbatim"; // lint-rules: allow-literal inert URI parser fixture

    #[test]
    fn the_player_receives_the_exact_query_source_and_offset() {
        let file = parse(PLAY_URI, json!({"uri":TRACK})).unwrap();
        assert_eq!(
            file,
            Command::PlayUri {
                uri: TRACK.into(),
                title: None,
                source_type: SourceType::File,
                offset_in_milliseconds: 0
            }
        );
        let radio = TRACK.replace("track.mp3", "live.m3u8");
        let live = parse(
            PLAY_URI,
            json!({"uri":radio,"sourceType":"LIVE_STREAM","title":"Station"}),
        )
        .unwrap();
        assert_eq!(
            live,
            Command::PlayUri {
                uri: radio,
                title: Some("Station".into()),
                source_type: SourceType::LiveStream,
                offset_in_milliseconds: 0
            }
        );
        for (name, expected) in [(PLAY, Command::Play), (PAUSE, Command::Pause), (STOP, Command::Stop)] {
            assert_eq!(parse(name, json!({})).unwrap(), expected);
            for body in [json!(null), json!([]), json!({"uri":TRACK})] {
                assert_eq!(parse(name, body).unwrap_err().code(), "INVALID_REQUEST");
            }
        }
    }
}
