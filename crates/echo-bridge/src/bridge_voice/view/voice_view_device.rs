//! Device link facts the trace keeps: a run's microphone counts, and a link
//! that dropped under the session, by fixed names only.
use super::{Stats, View};
use crate::Error;
use serde_json::json;

impl View<'_> {
    pub(super) fn microphone_completed(&mut self, stats: &Stats) -> Result<(), Error> {
        let id = self.run.as_deref().ok_or(Error::Unavailable)?;
        self.trace
            .record("wyoming.mic_frames", Some(id), json!({"count":stats.received_chunks}))?;
        self.trace.record(
            "mic.completed",
            Some(id),
            json!({
                "count":stats.microphone_frames, "received_chunks":stats.received_chunks,
                "dropped_chunks":stats.dropped_chunks, "tail_samples":stats.microphone_tail,
                "uncaptured_chunks":stats.uncaptured_chunks
            }),
        )?;
        if stats.uplink_dropped > 0 {
            // Speech that never reached the call is a named loss, never silent.
            self.trace.record(
                "mic.uplink_dropped",
                Some(id),
                json!({"count":stats.uplink_dropped, "reason":"backlog_full"}),
            )?;
        }
        Ok(())
    }

    pub(super) fn link_dropped(&mut self, drop: echo_link::LinkDrop) -> Result<(), Error> {
        let fields = json!({"frame": drop.frame, "error": drop.error, "played_lost": drop.played_lost});
        self.trace.record("link.dropped", self.run.as_deref(), fields)
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[tokio::test(start_paused = true)]
    async fn a_dropped_device_link_is_traced_by_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace");
        let mut trace = Trace::open(&path, "chatgpt").unwrap();
        let (health, screen) = (Health::offline(), Screen::bind(None).await.unwrap());
        let mut view = View::new(&screen, &health, &mut trace);
        let mut drop = echo_link::LinkDrop::default();
        (drop.frame, drop.error, drop.played_lost) = ("run-pipeline", "protocol", true);
        view.observe(ServeNotice::Device(echo_link::LinkEvent::Dropped(drop)))
            .unwrap();
        let rows = std::fs::read_to_string(&path).unwrap();
        let mut rows = rows
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap());
        let row = rows.find(|row| row["event"] == "link.dropped").unwrap();
        assert!(row["frame"] == "run-pipeline" && row["error"] == "protocol" && row["played_lost"] == true);
    }
}
