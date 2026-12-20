//! Wire-ordered privacy measurements, including chunks received without a run.
use crate::{Error, bridge_trace::Trace};
use echo_link::LinkEvent;
use echo_screen_contract::UiState;
use serde_json::json;
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct Mute {
    pub muted: bool,
    windows: u64,
    received: u64,
    /// The same mute for the camera, which some boards' mute cuts (`bridge_camera::Mute`).
    changes: watch::Sender<bool>,
}

impl Mute {
    pub fn event<R>(&mut self, event: &LinkEvent<R>, trace: &mut Trace) -> Result<bool, Error> {
        if let LinkEvent::MicrophoneDropped(count) = event
            && self.muted
        {
            self.received += count;
        }
        if let LinkEvent::Mute(muted) = event
            && *muted != self.muted
        {
            self.transition(*muted, trace)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn transition(&mut self, muted: bool, trace: &mut Trace) -> Result<(), Error> {
        if muted {
            self.windows += 1;
            self.received = 0;
        } else {
            // Nothing forwards microphone audio while muted; trace readers keep the zero.
            trace.record(
                "mic.mute_window",
                None,
                json!({"window_id":format!("mute-{}", self.windows),
                    "received_frames":self.received,"forwarded_frames":0}),
            )?;
        }
        self.muted = muted;
        self.changes.send_replace(muted);
        Ok(())
    }

    pub fn project(&self, state: UiState) -> UiState {
        if self.muted { UiState::Muted } else { state }
    }
}

impl super::Screen {
    /// The mute the screen shows (`frame=muted`), as it changes.
    ///
    /// # Errors
    /// The mute state's lock is poisoned.
    pub fn mute_changes(&self) -> Result<watch::Receiver<bool>, Error> {
        Ok(self.mute.lock().map_err(|_| Error::Screen)?.changes.subscribe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_mute_windows_ignore_duplicates_and_guard_all_activity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut mute = Mute::default();
        let camera = mute.changes.subscribe();
        for state in [true, false, true, false] {
            let event = LinkEvent::<()>::Mute(state);
            assert!(mute.event(&event, &mut trace).unwrap());
            assert!(!mute.event(&event, &mut trace).unwrap());
            assert_eq!(*camera.borrow(), state);
            assert_eq!(
                mute.project(UiState::Listening),
                if state { UiState::Muted } else { UiState::Listening }
            );
        }
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        for (n, row) in rows.iter().enumerate() {
            assert_eq!(row["window_id"], format!("mute-{}", n + 1));
            assert_eq!(row["received_frames"], 0);
            assert_eq!(row["forwarded_frames"], 0);
        }
    }
    #[test]
    fn ordered_drop_counts_are_counted_once_only_inside_the_mute_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut mute = Mute::default();
        for event in [
            LinkEvent::<()>::MicrophoneDropped(7),
            LinkEvent::Mute(true),
            LinkEvent::MicrophoneDropped(3),
            LinkEvent::MicrophoneDropped(2),
            LinkEvent::Mute(false),
            LinkEvent::MicrophoneDropped(9),
        ] {
            mute.event(&event, &mut trace).unwrap();
        }
        let row: serde_json::Value = serde_json::from_str(std::fs::read_to_string(path).unwrap().trim()).unwrap();
        assert_eq!(row["received_frames"], 5);
        assert_eq!(row["forwarded_frames"], 0);
    }
}
