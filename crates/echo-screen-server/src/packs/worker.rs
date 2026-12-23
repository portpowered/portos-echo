mod activation;
mod active;
pub(crate) mod jobs;
mod notification;
pub(crate) mod settings;
use super::{Error, archive, download};
use crate::screen_core::Core;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, mpsc, watch};

/// Hashing, gunzip and extraction of a fetched archive, timed apart from the
/// download. A 48 MiB model on the slowest board (idle load 10-15) needs far
/// more than the old shared minute.
const EXTRACT_BUDGET: Duration = Duration::from_mins(5);

pub(crate) struct Downloads {
    pub home: PathBuf,
    pub ca: Option<PathBuf>,
    pub pins: Vec<(String, String)>,
}

// A dropped controller future also cancels its synchronous preparation. The
// owned worker always awaits that task before returning from shutdown.
struct Cancellation(Arc<AtomicBool>);
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Worker {
    root: PathBuf,
    client: Result<reqwest::Client, Error>,
    core: Arc<Mutex<Core>>,
    stop: watch::Receiver<bool>,
    drain: watch::Receiver<Option<tokio::time::Instant>>,
    files: Arc<super::Files>,
}

pub(crate) async fn start(
    downloads: Downloads,
    core: Arc<Mutex<Core>>,
    stop: watch::Receiver<bool>,
    drain: watch::Receiver<Option<tokio::time::Instant>>,
    results: mpsc::Sender<crate::PackInstallResult>,
    files: Arc<super::Files>,
    requests: mpsc::Receiver<jobs::Request>,
) {
    let root = downloads.home.join("screens");
    // A core killed mid-install leaves its stage and download behind.
    let swept = root.clone();
    let _ = tokio::task::spawn_blocking(move || archive::sweep(&swept)).await;
    let worker = Worker {
        root,
        client: download::client(downloads.ca.as_deref()).await,
        core,
        stop,
        drain,
        files,
    };
    tokio::join!(
        async {
            worker.configured(downloads.pins, results).await;
            worker.interactive(requests).await;
        },
        worker.watch_settings(),
        worker.watch_active(),
    );
}

impl Worker {
    async fn configured(&self, pins: Vec<(String, String)>, results: mpsc::Sender<crate::PackInstallResult>) {
        for (url, digest) in pins {
            let Some(id) = self.files.jobs.lock().await.configured() else {
                break;
            };
            let result = self.execute_url(&id, &url, &digest).await;
            tokio::select! {
                biased;
                () = crate::cancelled(self.stop.clone()) => return,
                () = crate::draining(self.drain.clone()) => return,
                sent = results.send(result) => if sent.is_err() { break; },
            }
        }
    }

    async fn interactive(&self, mut requests: mpsc::Receiver<jobs::Request>) {
        loop {
            let request = tokio::select! {
                biased;
                () = crate::cancelled(self.stop.clone()) => break,
                () = crate::draining(self.drain.clone()) => break,
                request = requests.recv() => match request { Some(request) => request, None => break },
            };
            match request.source {
                jobs::Source::Url(url) => {
                    let _ = self.execute_url(&request.id, &url, &request.digest).await;
                }
                jobs::Source::Gallery { id, url } => {
                    self.execute_gallery(&request.id, id, url, &request.digest).await;
                }
                jobs::Source::Upload(bytes) => {
                    let _ = self
                        .execute(&request.id, &request.digest, Ok(Transfer::Bytes(bytes)))
                        .await;
                }
            }
        }
    }

    async fn execute_url(&self, job: &str, url: &str, digest: &str) -> crate::PackInstallResult {
        let transfer = match &self.client {
            Ok(client) => download::url(url).map(|_| Transfer::Url(client, url)),
            Err(error) => Err(*error),
        };
        self.execute(job, digest, transfer).await
    }

    async fn execute(
        &self,
        job: &str,
        digest: &str,
        transfer: Result<Transfer<'_>, Error>,
    ) -> crate::PackInstallResult {
        self.files.jobs.lock().await.update(job, "downloading", None);
        let result = if *self.stop.borrow() || self.drain.borrow().is_some() || !self.core.lock().await.accepting() {
            Err(Error::Cancelled)
        } else {
            match transfer {
                Ok(transfer) => self.install(digest, transfer).await,
                Err(error) => Err(error),
            }
        };
        if matches!(&result, Ok((_, true))) {
            self.notify().await;
        }
        self.finish(job, result).await
    }

    async fn install(&self, digest: &str, transfer: Transfer<'_>) -> Result<(String, bool), Error> {
        let prepared = self.prepare(digest, None, transfer).await?;
        let core = self.core.lock().await;
        if !core.accepting() || *self.stop.borrow() || self.drain.borrow().is_some() {
            return Err(Error::Cancelled);
        }
        prepared.publish(&self.root, &AtomicBool::new(false))
    }

    async fn finish(&self, job: &str, result: Result<(String, bool), Error>) -> crate::PackInstallResult {
        self.files.jobs.lock().await.update(
            job,
            if result.is_ok() { "installed" } else { "failed" },
            result.as_ref().err().copied(),
        );
        match result {
            Ok((id, _)) => crate::PackInstallResult {
                installed: Some(id),
                reason: None,
            },
            Err(error) => crate::PackInstallResult {
                installed: None,
                reason: Some(error.to_string()),
            },
        }
    }
}

enum Transfer<'a> {
    Url(&'a reqwest::Client, &'a str),
    Gallery(&'a super::gallery::Gallery, reqwest::Url),
    /// An archive echo-setup sent from its release bundle.
    Bytes(axum::body::Bytes),
}

impl Transfer<'_> {
    async fn fetch(self, destination: &std::path::Path, progress: &tokio::sync::Notify) -> Result<(), Error> {
        match self {
            Self::Url(client, url) => download::fetch(client, url, destination, progress).await,
            Self::Gallery(gallery, url) => gallery.download(url, destination, progress).await,
            Self::Bytes(bytes) => tokio::fs::write(destination, bytes).await.map_err(|_| Error::Storage),
        }
    }
}

impl Worker {
    async fn prepare(
        &self,
        digest: &str,
        revoked: Option<watch::Receiver<bool>>,
        transfer: Transfer<'_>,
    ) -> Result<archive::Prepared, Error> {
        let root = &self.root;
        tokio::fs::create_dir_all(root).await.map_err(|_| Error::Storage)?;
        let metadata = tokio::fs::symlink_metadata(root).await.map_err(|_| Error::Storage)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(Error::Storage);
        }
        let compressed = tempfile::Builder::new()
            .prefix(archive::DOWNLOAD)
            .tempfile_in(root)
            .map_err(|_| Error::Storage)?;
        let cancellation = Cancellation(Arc::new(AtomicBool::new(false)));
        let progress = tokio::sync::Notify::new();
        tokio::select! {
            biased;
            () = self.cancelled(revoked.clone()) => return Err(Error::Cancelled),
            result = download::bounded(transfer.fetch(compressed.path(), &progress), &progress) => result?,
        }
        let deadline = tokio::time::Instant::now() + EXTRACT_BUDGET;
        let root_owned = root.to_owned();
        let digest = digest.to_owned();
        let cancelled = cancellation.0.clone();
        let mut task =
            tokio::task::spawn_blocking(move || archive::prepare(&root_owned, compressed.path(), &digest, &cancelled));
        let prepared = tokio::select! {
            biased;
            () = self.cancelled(revoked) => None,
            () = tokio::time::sleep_until(deadline) => None,
            result = &mut task => Some(result.map_err(|_| Error::Storage)??),
        };
        let Some(prepared) = prepared else {
            cancellation.0.store(true, Ordering::Release);
            let _ = task.await;
            return Err(if tokio::time::Instant::now() >= deadline {
                Error::Deadline
            } else {
                Error::Cancelled
            });
        };
        Ok(prepared)
    }

    async fn cancelled(&self, revoked: Option<watch::Receiver<bool>>) {
        let revoked = async {
            match revoked {
                Some(revoked) => crate::cancelled(revoked).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = crate::cancelled(self.stop.clone()) => {},
            () = crate::draining(self.drain.clone()) => {},
            () = revoked => {},
        }
    }
}
