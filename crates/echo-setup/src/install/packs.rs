//! The screen packs a release bundle carries (`screenpacks/`) reach the Echo
//! over this host's adb forward, as uploads to the screen server's pack
//! endpoint. A first boot then shows the default character with no network
//! and no published release; packs added later still download from a URL.
use crate::{
    Cancellation, Failure, Result,
    adb::Adb,
    integrity::{self, OfflineBundle},
    setup::InstalledConnection,
};
use echo_contracts::secret::Secret;
use reqwest::{Client, StatusCode, Url, header::CONTENT_TYPE};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::Instant;

/// How long to wait before asking a screen that is still starting again.
const RETRY: Duration = Duration::from_millis(500);
/// The pack catalog the jobs are read from is a few KiB.
const CATALOG_LIMIT: usize = 1024 * 1024;

/// Every pack the bundle carries, in name order. The bundle's integrity check
/// already matched each against the release manifest.
pub(super) fn bundled(root: &Path) -> Result<Vec<PathBuf>> {
    let directory = root.join(integrity::SCREEN_PACKS);
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Failure("invalid_bundle")),
    };
    let mut packs = Vec::new();
    for entry in entries {
        let name = entry.map_err(|_| Failure("invalid_bundle"))?.file_name();
        let name = name.to_str().ok_or(Failure("unsafe_bundle_member"))?;
        if !integrity::screen_pack(&format!("{}{name}", integrity::SCREEN_PACKS)) {
            return Err(Failure("unsafe_bundle_member"));
        }
        packs.push(directory.join(name));
    }
    packs.sort();
    Ok(packs)
}

/// Install the bundle's packs on the running bridge. An archive the Echo
/// already has installs again unchanged, so a repeated install is harmless.
/// # Errors
/// Fixed bundle, connection, refusal, failure or deadline categories.
/// No bundle (an install resumed without one) carries no packs.
pub(super) async fn seed(
    adb: &Adb,
    bundle: Option<&OfflineBundle>,
    deadline: Instant,
    cancelled: &Cancellation,
) -> Result<()> {
    let Some(bundle) = bundle else { return Ok(()) };
    let packs = bundled(&bundle.root)?;
    if packs.is_empty() {
        return Ok(());
    }
    let connection = InstalledConnection::selected(adb.clone(), deadline, None, None).await?;
    let forward = connection.forward().await?;
    let result = cancelled
        .until(async {
            // The bridge writes the pairing once its screen is up.
            let pairing = loop {
                match connection.pairing().await {
                    Err(Failure("setup_private_unavailable" | "setup_pairing_invalid")) => {
                        tokio::time::sleep(RETRY).await;
                    }
                    pairing => break pairing?,
                }
            };
            let screen = Http::new(forward.screen_port(), &pairing)?;
            for pack in &packs {
                let archive = fs::read(pack).map_err(|_| Failure("invalid_bundle"))?;
                install(&screen, &archive, deadline).await?;
            }
            Ok(())
        })
        .await;
    forward.close().await.and(result)
}

/// What became of an uploaded archive's job.
#[derive(Debug, PartialEq, Eq)]
enum Job {
    Pending,
    Installed,
    Failed,
    /// The bridge restarted and forgot it.
    Missing,
}

trait Screen {
    /// The job installing `archive`, or `None` while the screen is starting.
    fn upload(&self, archive: &[u8], sha256: &str) -> impl Future<Output = Result<Option<String>>>;
    fn job(&self, id: &str) -> impl Future<Output = Result<Job>>;
}

async fn install(screen: &impl Screen, archive: &[u8], deadline: Instant) -> Result<()> {
    let sha256 = integrity::digest(archive);
    tokio::time::timeout_at(deadline, async {
        loop {
            let Some(id) = screen.upload(archive, &sha256).await? else {
                tokio::time::sleep(RETRY).await;
                continue;
            };
            loop {
                match screen.job(&id).await? {
                    Job::Installed => return Ok(()),
                    Job::Failed => return Err(Failure("screen_packs_failed")),
                    Job::Missing => break,
                    Job::Pending => tokio::time::sleep(RETRY).await,
                }
            }
        }
    })
    .await
    .map_err(|_| Failure("screen_packs_timeout"))?
}

/// The screen server on this host's end of the forward.
struct Http<'a> {
    client: Client,
    port: u16,
    pairing: &'a Secret<String>,
}

#[derive(Deserialize)]
struct Accepted {
    version: u8,
    job: String,
}

#[derive(Deserialize)]
struct Catalog {
    jobs: Vec<JobView>,
}

#[derive(Deserialize)]
struct JobView {
    id: String,
    status: String,
}

impl<'a> Http<'a> {
    fn new(port: u16, pairing: &'a Secret<String>) -> Result<Self> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| Failure("screen_packs_unavailable"))?;
        Ok(Self { client, port, pairing })
    }

    fn url(&self, path: &str) -> Result<Url> {
        if self.port == 0 {
            return Err(Failure("setup_forward_failed"));
        }
        let mut url = Url::parse("http://127.0.0.1").map_err(|_| Failure("setup_forward_failed"))?;
        url.set_port(Some(self.port))
            .map_err(|()| Failure("setup_forward_failed"))?;
        url.set_path(path);
        url.query_pairs_mut().append_pair("token", self.pairing.expose());
        Ok(url)
    }
}

impl Screen for Http<'_> {
    async fn upload(&self, archive: &[u8], sha256: &str) -> Result<Option<String>> {
        let mut url = self.url("/screen-packs/v1/archive")?;
        url.query_pairs_mut().append_pair("sha256", sha256);
        let sent = self
            .client
            .post(url)
            .header(CONTENT_TYPE, "application/gzip")
            .body(archive.to_vec())
            .send()
            .await;
        // A listener still starting refuses the connection or answers 503.
        let Ok(response) = sent else { return Ok(None) };
        match response.status() {
            StatusCode::ACCEPTED => {}
            StatusCode::SERVICE_UNAVAILABLE => return Ok(None),
            _ => return Err(Failure("screen_packs_refused")),
        }
        let accepted: Accepted = read(response).await?;
        if accepted.version != 1 {
            return Err(Failure("screen_packs_invalid"));
        }
        Ok(Some(accepted.job))
    }

    async fn job(&self, id: &str) -> Result<Job> {
        let Ok(response) = self.client.get(self.url("/screen-packs/v1")?).send().await else {
            return Ok(Job::Pending);
        };
        if response.status() != StatusCode::OK {
            return Ok(Job::Pending);
        }
        let catalog: Catalog = read(response).await?;
        Ok(match catalog.jobs.iter().find(|job| job.id == id) {
            None => Job::Missing,
            Some(job) if job.status == "installed" => Job::Installed,
            Some(job) if job.status == "failed" => Job::Failed,
            Some(_) => Job::Pending,
        })
    }
}

async fn read<T: serde::de::DeserializeOwned>(mut response: reqwest::Response) -> Result<T> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Failure("screen_packs_unavailable"))?
    {
        if chunk.len() > CATALOG_LIMIT.saturating_sub(bytes.len()) {
            return Err(Failure("screen_packs_invalid"));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure("screen_packs_invalid"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn bundled_packs_are_the_screenpacks_members_in_name_order() -> Result<()> {
        let scratch = super::super::Scratch::create()?;
        assert_eq!(bundled(&scratch.0)?, Vec::<PathBuf>::new());
        let directory = scratch.0.join("screenpacks");
        fs::create_dir_all(&directory).map_err(|_| Failure("fixture"))?;
        for name in ["default-0.3.0.screenpack.tar.gz", "claudia-0.1.0.screenpack.tar.gz"] {
            fs::write(directory.join(name), b"pack").map_err(|_| Failure("fixture"))?;
        }
        let names: Vec<_> = bundled(&scratch.0)?
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        assert_eq!(
            names,
            ["claudia-0.1.0.screenpack.tar.gz", "default-0.3.0.screenpack.tar.gz"]
        );
        fs::write(directory.join("notes.txt"), b"x").map_err(|_| Failure("fixture"))?;
        assert_eq!(bundled(&scratch.0), Err(Failure("unsafe_bundle_member")));
        Ok(())
    }

    /// A screen answering from a script: `None` uploads while it starts, then
    /// each job read in turn.
    struct Scripted {
        starting: RefCell<u32>,
        jobs: RefCell<Vec<Job>>,
        calls: RefCell<Vec<String>>,
    }

    impl Scripted {
        fn new(starting: u32, jobs: Vec<Job>) -> Self {
            Self {
                starting: RefCell::new(starting),
                jobs: RefCell::new(jobs),
                calls: RefCell::default(),
            }
        }
    }

    impl Screen for Scripted {
        fn upload(&self, archive: &[u8], sha256: &str) -> impl Future<Output = Result<Option<String>>> {
            assert_eq!(sha256, integrity::digest(archive));
            self.calls.borrow_mut().push("upload".into());
            let mut starting = self.starting.borrow_mut();
            let id = if *starting > 0 {
                *starting -= 1;
                None
            } else {
                Some("7".into())
            };
            std::future::ready(Ok(id))
        }

        fn job(&self, id: &str) -> impl Future<Output = Result<Job>> {
            self.calls.borrow_mut().push(format!("job {id}"));
            let mut jobs = self.jobs.borrow_mut();
            std::future::ready(Ok(if jobs.is_empty() { Job::Pending } else { jobs.remove(0) }))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_archive_waits_for_the_screen_and_uploads_again_after_a_restart() -> Result<()> {
        let start = Instant::now();
        let screen = Scripted::new(2, vec![Job::Pending, Job::Missing, Job::Installed]);
        install(&screen, b"pack", start + Duration::from_secs(60)).await?;
        assert_eq!(
            *screen.calls.borrow(),
            ["upload", "upload", "upload", "job 7", "job 7", "upload", "job 7"]
        );
        // Two refusals and one pending read waited a retry each.
        assert_eq!(start.elapsed(), RETRY * 3);
        let failed = Scripted::new(0, vec![Job::Failed]);
        assert_eq!(
            install(&failed, b"pack", start + Duration::from_secs(60)).await,
            Err(Failure("screen_packs_failed"))
        );
        let never = Scripted::new(u32::MAX, Vec::new());
        let deadline = Instant::now() + Duration::from_secs(2);
        assert_eq!(
            install(&never, b"pack", deadline).await,
            Err(Failure("screen_packs_timeout"))
        );
        assert_eq!(Instant::now(), deadline);
        Ok(())
    }

    /// One HTTP exchange on `listener`: the request's head and body, then
    /// `status` with `body`.
    async fn answer(listener: &tokio::net::TcpListener, status: &str, body: &str) -> (String, Vec<u8>) {
        let Ok((mut socket, _)) = listener.accept().await else {
            return (String::new(), Vec::new());
        };
        let mut request = Vec::new();
        let mut buffer = [0; 4096];
        let head = loop {
            let Ok(count) = socket.read(&mut buffer).await else {
                break 0;
            };
            request.extend_from_slice(&buffer[..count]);
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break end + 4;
            }
            if count == 0 {
                break request.len();
            }
        };
        let text = String::from_utf8_lossy(&request[..head]).to_ascii_lowercase();
        let length = text
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while request.len() < head + length {
            let Ok(count) = socket.read(&mut buffer).await else {
                break;
            };
            if count == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..count]);
        }
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        (
            String::from_utf8_lossy(&request[..head]).into_owned(),
            request[head..].to_vec(),
        )
    }

    #[tokio::test]
    async fn the_upload_posts_the_archive_with_its_digest_and_reads_the_job() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| Failure("fixture"))?;
        let port = listener.local_addr().map_err(|_| Failure("fixture"))?.port();
        let pairing = Secret::new("test-pair".to_owned());
        let screen = Http::new(port, &pairing)?;
        let sha256 = integrity::digest(b"pack");
        let (served, uploaded) = tokio::join!(
            async {
                let first = answer(&listener, "202 Accepted", r#"{"version":1,"job":"7"}"#).await;
                let second = answer(&listener, "503 Service Unavailable", "").await;
                let third = answer(
                    &listener,
                    "200 OK",
                    r#"{"version":1,"jobs":[{"id":"7","status":"installed","reason":null}]}"#,
                )
                .await;
                let fourth = answer(&listener, "200 OK", r#"{"version":1,"jobs":[]}"#).await;
                (first, second, third, fourth)
            },
            async {
                let job = screen.upload(b"pack", &sha256).await;
                let busy = screen.upload(b"pack", &sha256).await;
                (job, busy, screen.job("7").await, screen.job("7").await)
            }
        );
        let (job, busy, installed, missing) = uploaded;
        assert_eq!(job?, Some("7".to_owned()));
        assert_eq!(busy?, None);
        assert_eq!(installed?, Job::Installed);
        assert_eq!(missing?, Job::Missing);
        let ((head, body), _, (catalog, _), _) = served;
        assert!(head.starts_with(&format!(
            "POST /screen-packs/v1/archive?token=test-pair&sha256={sha256} HTTP/1.1\r\n"
        )));
        assert!(head.to_ascii_lowercase().contains("content-type: application/gzip\r\n"));
        assert_eq!(body, b"pack");
        assert!(catalog.starts_with("GET /screen-packs/v1?token=test-pair HTTP/1.1\r\n"));
        Ok(())
    }
}
