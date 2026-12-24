//! The one-time page on the callback front: `/key/<random id>`, where the phone
//! types a key or an app's id and secret, or pastes the address a loopback-only
//! sign-in ended on. The front serves it only while its card waits. It takes one
//! accepted submit; the owner decides what is accepted and answers through
//! [`Submission`].
use crate::Error;
use axum::{
    body::{Body, to_bytes},
    extract::{Form, FromRequest as _, Request},
    http::{Method, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use echo_contracts::secret::Secret;
use rustls::crypto::ring::default_provider;
use std::{
    fmt::Write as _,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

/// Page loads and submits one page answers.
const REQUEST_CAP: u32 = 24;
/// Room for a percent-encoded app id and secret at their limits.
const BODY_BYTES: usize = 16 * 1024;
const POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// What the page asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    Key,
    App,
    /// The address the phone ended on after signing in.
    Address,
}

/// What the phone typed. No `Debug`: every field may be a secret.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Fields {
    pub(crate) key: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) address: String,
}

pub(crate) enum Answer {
    /// Accepted; the page takes nothing more.
    Done(&'static str),
    /// Refused with a reason; the form is shown again.
    Again(&'static str),
}

/// One submit, waiting for the owner's answer.
pub(crate) struct Submission {
    pub(crate) fields: Fields,
    pub(crate) answer: oneshot::Sender<Answer>,
}

/// The owner's end of the page.
pub(crate) struct OneTime {
    submissions: mpsc::Receiver<Submission>,
    page: Page,
}

/// The front's end of the page.
#[derive(Clone)]
pub(crate) struct Page(Arc<Served>);

struct Served {
    path: String,
    ask: Ask,
    service: String,
    /// Where the user makes the key or the app; for an address, the service's
    /// sign-in page, once Codex has started the login.
    link: OnceLock<Secret<String>>,
    /// The redirect address the user has to register in their own app.
    redirect: OnceLock<String>,
    taken: AtomicBool,
    requests: AtomicU32,
    submissions: mpsc::Sender<Submission>,
}

impl OneTime {
    pub(crate) fn new(ask: Ask, service: &str) -> Result<Self, Error> {
        let mut id = [0_u8; 16];
        let random = default_provider().secure_random;
        random.fill(&mut id).map_err(|_| Error::Unavailable)?;
        let mut path = String::from("/key/");
        for byte in id {
            let _ = write!(path, "{byte:02x}");
        }
        let (sender, submissions) = mpsc::channel(1);
        let page = Page(Arc::new(Served {
            path,
            ask,
            service: service.to_owned(),
            link: OnceLock::new(),
            redirect: OnceLock::new(),
            taken: AtomicBool::new(false),
            requests: AtomicU32::new(0),
            submissions: sender,
        }));
        Ok(Self { submissions, page })
    }

    pub(crate) fn page(&self) -> Page {
        self.page.clone()
    }

    pub(crate) fn asks(&self, ask: Ask) -> bool {
        self.page.0.ask == ask
    }

    pub(crate) fn path(&self) -> &str {
        &self.page.0.path
    }

    pub(crate) fn link(&self, url: &str) {
        let _ = self.page.0.link.set(Secret::new(url.to_owned()));
    }

    /// Show the address the user's own app must list, exactly as it is sent.
    pub(crate) fn register(&self, redirect: String) {
        let _ = self.page.0.redirect.set(redirect);
    }

    /// The next submit. Cancellation safe.
    pub(crate) async fn next(&mut self) -> Submission {
        match self.submissions.recv().await {
            Some(submission) => submission,
            None => std::future::pending().await,
        }
    }
}

impl Page {
    pub(crate) fn owns(&self, path: &str) -> bool {
        path == self.0.path
    }

    pub(crate) async fn answer(&self, request: Request) -> Response {
        let page = &self.0;
        if page.requests.fetch_add(1, Ordering::SeqCst) >= REQUEST_CAP {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        let taken = || html(StatusCode::GONE, "<p>This page was already used.</p>");
        if *request.method() == Method::GET {
            return if page.taken.load(Ordering::SeqCst) {
                taken()
            } else {
                self.form(StatusCode::OK, None)
            };
        }
        if *request.method() != Method::POST {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let Some(fields) = fields(request).await else {
            return self.form(StatusCode::BAD_REQUEST, Some("That could not be read. Try again."));
        };
        if page.taken.swap(true, Ordering::SeqCst) {
            return taken();
        }
        let (answer, answered) = oneshot::channel();
        let sent = page.submissions.send(Submission { fields, answer }).await;
        match (sent, answered.await) {
            (Ok(()), Ok(Answer::Done(text))) => html(StatusCode::OK, &format!("<p>{text}</p>")),
            (Ok(()), Ok(Answer::Again(text))) => {
                page.taken.store(false, Ordering::SeqCst);
                self.form(StatusCode::UNPROCESSABLE_ENTITY, Some(text))
            }
            _ => html(
                StatusCode::GONE,
                "<p>This page is closed. Start again on your Echo.</p>",
            ),
        }
    }

    fn form(&self, status: StatusCode, message: Option<&str>) -> Response {
        let service = escaped(&self.0.service);
        let link = self.0.link.get().map(|url| escaped(url.expose()));
        let make = link
            .as_ref()
            .filter(|_| self.0.ask != Ask::Address)
            .map_or_default(|url| {
                format!(
                    "<p>None yet? <a href=\"{url}\" target=\"_blank\" rel=\"noreferrer\">Make one at {service}</a>.</p>"
                )
            });
        let redirect = self.0.redirect.get().map_or_default(|url| {
            format!(
                "<p>Add this redirect address to your {service} app, exactly as it is:</p><p><code>{}</code></p>",
                escaped(url)
            )
        });
        let mut body = message.map_or_else(String::new, |text| format!("<p role=\"alert\"><b>{text}</b></p>"));
        let secret = "type=\"password\" autocomplete=\"off\" maxlength=\"4096\" required";
        let _ = match self.0.ask {
            Ask::Key => write!(
                body,
                "<p>Paste your {service} key.</p>{make}{FORM}<input name=\"key\" {secret}>"
            ),
            Ask::App => write!(
                body,
                "<p>Paste the client id and secret of your own {service} app.</p>{make}{redirect}{FORM}<label>Client id<input \
                 name=\"client_id\" autocomplete=\"off\" maxlength=\"512\" required></label><label>Client \
                 secret<input name=\"client_secret\" {secret}></label>"
            ),
            Ask::Address => write!(
                body,
                "<p>1. <a href=\"{}\" target=\"_blank\" rel=\"noreferrer\">Sign in to {service}</a>. It ends on a page \
                 that cannot be opened.</p><p>2. Copy that page's whole address, come back here and paste \
                 it.</p>{FORM}<input name=\"address\" autocomplete=\"off\" maxlength=\"4096\" required>",
                link.unwrap_or_default()
            ),
        };
        body.push_str("<button>Send to your Echo</button></form>");
        html(status, &body)
    }
}

const FORM: &str = "<form method=\"post\">";

async fn fields(request: Request) -> Option<Fields> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, BODY_BYTES).await.ok()?;
    let request = Request::from_parts(parts, Body::from(bytes));
    Form::from_request(request, &()).await.ok().map(|Form(fields)| fields)
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html(status: StatusCode, body: &str) -> Response {
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>Echo</title><style>body{{font:18px sans-serif;margin:24px;max-width:30em}}\
         input,button{{display:block;font:inherit;width:100%;box-sizing:border-box;margin:12px 0;padding:10px}}code{{overflow-wrap:anywhere}}\
         </style>{body}"
    );
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, POLICY),
    ];
    (status, headers, page).into_response()
}
