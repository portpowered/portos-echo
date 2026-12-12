use crate::media::MediaFiles;
use echo_codex::codex_protocol::RequestId;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};
use tokio::io::{AsyncRead, AsyncWrite};

pub(in crate::bridge_codex) struct Images {
    root: PathBuf,
    files: MediaFiles,
    pub(in crate::bridge_codex) turn: Option<String>,
    notes: VecDeque<RequestId>,
}

impl Images {
    pub(in crate::bridge_codex) fn configured(config: &echo_config::BridgeConfig) -> Option<Self> {
        (config.live.mode == echo_config::LiveMode::Chatgpt).then_some(())?;
        Some(Self {
            root: config.codex.home.clone()?,
            files: MediaFiles::new(&config.home.as_ref()?.dir),
            turn: None,
            notes: VecDeque::new(),
        })
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> super::Call<'_, R, W> {
    pub(super) fn generated_image(&mut self, params: &Value) {
        if self.phase != super::Phase::Active || self.interrupted.is_some() {
            return;
        }
        let Some(images) = &mut self.images else { return };
        let item = &params["item"];
        if images.turn.is_none()
            || images.turn.as_deref() != params["turnId"].as_str()
            || item["type"] != "imageGeneration"
            || item["status"] != "completed"
        {
            return;
        }
        let Some(source) = item["savedPath"]
            .as_str()
            .filter(|path| !path.is_empty())
            .map(Path::new)
        else {
            return;
        };
        let saved = images.files.save_image(&images.root, source);
        let fields = if saved.is_ok() {
            json!({"kind":"image"})
        } else {
            json!({"kind":"image","outcome":"refused"})
        };
        if let Some(trace) = &mut self.setup_trace {
            let _ = trace.record("media.saved", None, fields);
        }
        if let Ok(saved) = saved {
            let note = format!(
                "Edited image saved: {}, show it with Image url {}",
                saved.file.display(),
                saved.url
            );
            let request = self.io.begin_request(
                "thread/inject_items",
                &json!({"threadId":self.thread,"items":[{
                    "type":"message","role":"developer","content":[{"type":"input_text","text":note}]
                }]}),
            );
            if let Ok(id) = request {
                images.notes.push_back(id);
            }
        }
    }

    pub(in crate::bridge_codex) async fn settle_image_note(&mut self) {
        let Some(images) = &mut self.images else { return };
        // A cancelled poll keeps the request ID. A burst of completions still
        // uses the transport's existing request bound.
        while let Some(id) = images.notes.front() {
            let _ = Box::pin(self.io.wait_reply(id)).await;
            images.notes.pop_front();
        }
    }

    pub(in crate::bridge_codex) fn cancel_image_notes(&mut self) {
        if let Some(images) = &mut self.images {
            for id in images.notes.drain(..) {
                self.io.cancel(&id);
            }
        }
    }
}
