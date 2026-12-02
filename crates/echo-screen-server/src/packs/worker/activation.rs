//! Select a verified release identity through the existing settings writer.
use super::{Transfer, Worker};
use crate::{
    SettingsOperation,
    packs::{Error, archive, view},
    screen_settings::SettingsDispatch,
};
use axum::http::StatusCode;
use std::sync::atomic::AtomicBool;

impl Worker {
    pub(super) async fn execute_gallery(&self, job: &str, id: String, url: reqwest::Url, digest: &str) {
        self.files.jobs.lock().await.update(job, "downloading", None);
        let result = match self.prepare_gallery(&id, url, digest).await {
            Ok(prepared) => self.activate(id, prepared).await,
            Err(Error::Digest) => Err("checksum_mismatch"),
            Err(_) => Err("install_failed"),
        };
        self.files.jobs.lock().await.finish_gallery(job, result);
    }

    async fn prepare_gallery(&self, id: &str, url: reqwest::Url, digest: &str) -> Result<archive::Prepared, Error> {
        let gallery = self.files.gallery.get().ok_or(Error::Cancelled)?;
        let revoked = {
            let core = self.core.lock().await;
            if !core.accepting() {
                return Err(Error::Cancelled);
            }
            core.revocation()
        };
        let prepared = self
            .prepare(digest, Some(revoked), Transfer::Gallery(gallery, url))
            .await?;
        if prepared.identity() != id {
            return Err(Error::Manifest);
        }
        Ok(prepared)
    }

    async fn activate(&self, id: String, prepared: archive::Prepared) -> Result<String, &'static str> {
        // A new Default could otherwise be picked by a catalog reader while
        // its settings transaction is pending or after a precommit refusal.
        let _tree = self.files.tree.write().await;
        let published = {
            let core = self.core.lock().await;
            if !core.accepting() || *self.stop.borrow() || self.drain.borrow().is_some() {
                return Err("selection_failed");
            }
            prepared
                .publish(&self.root, &AtomicBool::new(false))
                .map_err(|_| "install_failed")?
                .1
        };
        let status = self.select(&id, published).await;
        if status == StatusCode::OK {
            return Ok(id);
        }
        // An unconfirmed replacement can already reference this tree. Keep
        // the verified pack in that case and report that selection failed.
        if published && status != StatusCode::CONFLICT {
            let root = self.root.clone();
            let _ = tokio::task::spawn_blocking(move || archive::discard(&root, &id)).await;
        }
        Err("selection_failed")
    }

    async fn select(&self, id: &str, published: bool) -> StatusCode {
        let root = self.root.clone();
        let Ok(Ok(catalog)) = tokio::task::spawn_blocking(move || view::scan(&root)).await else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        let host = self
            .files
            .settings
            .get()
            .and_then(tokio::sync::mpsc::WeakSender::upgrade);
        SettingsDispatch {
            core: self.core.clone(),
            stop: self.stop.clone(),
            drain: self.drain.clone(),
            host,
        }
        .activate(SettingsOperation::PackActivation(catalog, id.to_owned(), published))
        .await
    }
}
