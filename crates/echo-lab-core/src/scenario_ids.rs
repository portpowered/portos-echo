//! Scenario ids that choosing a run's prebuilt bridge reads (ADR 0057). The sim's admission,
//! session and production drivers name them from here.

pub const ADMISSION: &str = "remote-admission-start-end";
pub const AUDIO_CLIP_DUCKED: &str = "audio-clip-ducked";
pub const PHOTO_EDIT_SCREEN: &str = "photo-edit-screen";
pub const WAKE_REMOTE_IDLE: &str = "wake-remote-idle";
pub const WAKE_REMOTE_LIVE: &str = "wake-remote-live";
pub const WAKE_TIMER_DURABLE: &str = "wake-timer-durable";
pub const WAKE_LOOP_CAPPED: &str = "wake-loop-capped";
pub const WAKE_LOOP_ALARM: &str = "wake-loop-alarm";
pub const WAKE_LOOP_HANDBACK: &str = "wake-loop-handback";
pub const WAKE_LOOP_VOICE_STOP: &str = "wake-loop-voice-stop";
pub const WAKE_LOOP_TEXT_LIVE: &str = "wake-loop-text-live";
pub const WAKE_LOOP_TEXT_DEAF: &str = "wake-loop-text-deaf";
pub const WAKE_WATCH_FILE: &str = "wake-watch-file";
pub const WAKE_PARKED_FILE: &str = "wake-parked-file";
pub const WAKE_PRESENCE_BACK: &str = "wake-presence-back";
pub const WIFI_SETTINGS: &str = "a2-wifi-settings";
