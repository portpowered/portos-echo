//! What a call changes on the Echo while it is open, `[audio]`
//! `call_reply_volume` and `call_asp_volume_index`, and puts back when it
//! closes. Unset, a call changes neither. A bridge that stops mid-call leaves
//! them as the call set them.
use crate::bridge_trace::Trace;
use echo_config::{AudioConfig, BridgeConfig};
use echo_link::{EchoLink, SpeakerRequest, SpeakerState};
use serde_json::{Value, json};
use std::time::Duration;

/// What [`apply`] changed, for [`restore`].
#[derive(Debug, Default, PartialEq, Eq)]
struct Applied {
    /// The volume before the call and the call's.
    volume: Option<(u8, u8)>,
    asp_index: bool,
}

/// Runs `call` with `[audio]`'s call settings on the Echo: set before it
/// starts, put back after it ends however it ends.
pub(super) async fn around<T>(
    link: &impl EchoLink,
    config: Option<&BridgeConfig>,
    mut trace: Option<Trace>,
    call: impl Future<Output = T>,
) -> T {
    let audio = config.map_or_else(AudioConfig::default, |config| config.audio.clone());
    let applied = apply(link, &audio, &mut trace).await;
    let result = call.await;
    restore(link, applied, &mut trace).await;
    result
}

/// The volume the device last reported, without waiting for one.
async fn volume(link: &impl EchoLink) -> Option<u8> {
    // Timeout polls the report once before its zero deadline.
    tokio::time::timeout(Duration::ZERO, link.speaker_changed(SpeakerState::default()))
        .await
        .ok()
        .and_then(|speaker| speaker.volume)
}

/// Sets the call's volume and ASP volume index and records `call.audio_set`
/// with what took effect. A device that refuses keeps its own, and the call
/// goes on; so does a call whose row could not be written.
async fn apply(link: &impl EchoLink, audio: &AudioConfig, trace: &mut Option<Trace>) -> Applied {
    let mut applied = Applied::default();
    let mut volume_field = Value::Null;
    if let Some(want) = audio.call_reply_volume {
        volume_field = match volume(link).await {
            None => json!({"to":want,"result":"volume_unknown"}),
            Some(before) if before == want => json!({"from":before,"to":want,"result":"unchanged"}),
            Some(before) => {
                let sent = link.request_speaker(SpeakerRequest::Volume(want)).await.is_ok();
                if sent {
                    applied.volume = Some((before, want));
                }
                json!({"from":before,"to":want,"result":if sent { "set" } else { "not_sent" }})
            }
        };
    }
    let mut index_field = Value::Null;
    if let Some(index) = audio.call_asp_volume_index {
        applied.asp_index = link
            .request_speaker(SpeakerRequest::AspVolumeIndex(index))
            .await
            .is_ok();
        index_field = json!({"to":index,"result":if applied.asp_index { "set" } else { "not_sent" }});
    }
    if let Some(trace) = trace {
        let _ = trace.record(
            "call.audio_set",
            None,
            json!({"reply_volume":volume_field,"asp_volume_index":index_field}),
        );
    }
    applied
}

/// Puts back what [`apply`] set: the volume from before the call unless the
/// user moved it during the call, and the device's own ASP volume index.
/// Records `call.audio_restored` when there was anything to put back.
async fn restore(link: &impl EchoLink, applied: Applied, trace: &mut Option<Trace>) {
    if applied == Applied::default() {
        return;
    }
    let mut volume_field = Value::Null;
    if let Some((before, set)) = applied.volume {
        let now = volume(link).await;
        volume_field = if now == Some(set) {
            let sent = link.request_speaker(SpeakerRequest::Volume(before)).await.is_ok();
            json!({"to":before,"result":if sent { "set" } else { "not_sent" }})
        } else {
            json!({"now":now,"result":"kept"})
        };
    }
    let mut index_field = Value::Null;
    if applied.asp_index {
        let sent = link.request_speaker(SpeakerRequest::AspVolumeIndex(0)).await.is_ok();
        index_field = json!({"to":"device","result":if sent { "set" } else { "not_sent" }});
    }
    if let Some(trace) = trace {
        let _ = trace.record(
            "call.audio_restored",
            None,
            json!({"reply_volume":volume_field,"asp_volume_index":index_field}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_link::{
        LinkConnector,
        fake::{Command, FakeConnector, Observer},
    };

    fn speaker_commands(observer: &Observer) -> Vec<SpeakerRequest> {
        observer
            .commands()
            .into_iter()
            .filter_map(|command| match command {
                Command::Speaker(request) => Some(request),
                _ => None,
            })
            .collect()
    }

    fn reported(volume: u8) -> SpeakerState {
        SpeakerState {
            volume: Some(volume),
            muted: Some(false),
        }
    }

    fn audio(volume: Option<u8>, index: Option<u8>) -> AudioConfig {
        AudioConfig {
            call_reply_volume: volume,
            call_asp_volume_index: index,
            ..AudioConfig::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_defaults_change_nothing_on_the_device() {
        let observer = Observer::default();
        observer.report_speaker(reported(60));
        let link = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let applied = apply(&link, &AudioConfig::default(), &mut None).await;
        restore(&link, applied, &mut None).await;
        assert_eq!(speaker_commands(&observer), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_sets_both_and_puts_them_back() {
        let observer = Observer::default();
        observer.report_speaker(reported(60));
        let link = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let applied = apply(&link, &audio(Some(40), Some(50)), &mut None).await;
        observer.report_speaker(reported(40));
        restore(&link, applied, &mut None).await;
        assert_eq!(
            speaker_commands(&observer),
            [
                SpeakerRequest::Volume(40),
                SpeakerRequest::AspVolumeIndex(50),
                SpeakerRequest::Volume(60),
                SpeakerRequest::AspVolumeIndex(0),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_volume_the_user_moved_during_the_call_stays() {
        let observer = Observer::default();
        observer.report_speaker(reported(60));
        let link = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let applied = apply(&link, &audio(Some(40), None), &mut None).await;
        observer.report_speaker(reported(70));
        restore(&link, applied, &mut None).await;
        assert_eq!(speaker_commands(&observer), [SpeakerRequest::Volume(40)]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unknown_or_equal_volume_is_left_alone() {
        for speaker in [SpeakerState::default(), reported(40)] {
            let observer = Observer::default();
            observer.report_speaker(speaker);
            let link = FakeConnector::new(observer.clone()).connect().await.unwrap();
            let applied = apply(&link, &audio(Some(40), None), &mut None).await;
            assert_eq!(applied, Applied::default());
            restore(&link, applied, &mut None).await;
            assert_eq!(speaker_commands(&observer), []);
        }
    }
}
