//! A Settings page's sign-in with no call open. Codex's login needs an app
//! server, so the voice hands its Codex home over at its settled boundary, as it
//! does for the page's `ChatGPT` sign-in, and this runs the queued sign-in on it.
use super::{
    super::owner::{AppServer, Connections, until},
    attempt::Event,
    board::ConnectionBoard,
};
use crate::{Error, bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_codex::{codex_protocol::Message, codex_supervisor::LocalIo};
use serde_json::Value;

/// Run the queued sign-in to its end: Codex's completion, the deadline, or a
/// cancel on the page. `stop` ends it early, when the voice must go on.
pub async fn sign_in(
    board: &ConnectionBoard,
    (presentation, trace): (Presentation, Trace),
    io: &mut LocalIo,
    stop: impl Future<Output = ()>,
) {
    if let Some(owner) = board.owner() {
        let owner = owner.with_screen(Some(presentation), Some(trace));
        drive(owner, &mut Standalone(io), stop).await;
    }
}

/// An app server whose finished logins the sign-in reads itself.
pub(crate) trait Completions: AppServer {
    /// Codex's next finished login, as (name, success); `None` when its app
    /// server is gone. Cancellation safe.
    async fn completed(&mut self) -> Option<(String, bool)>;
}

pub(crate) async fn drive(mut owner: Connections, app: &mut impl Completions, stop: impl Future<Output = ()>) {
    let Some(entry) = owner.board.take_queued() else {
        return;
    };
    let result = Box::pin(owner.connect_entry(app, entry)).await;
    if result.is_error {
        owner.board.say(result.content["text"].as_str().map(String::from));
    }
    let mut stop = std::pin::pin!(stop);
    while owner.waiting() {
        let deadline = owner.deadline();
        let next = tokio::select! {
            biased;
            () = &mut stop => Next::Stop,
            event = owner.event() => Next::Event(event),
            () = until(deadline) => Next::Expire,
            completed = app.completed() => completed.map_or(Next::Stop, |(name, success)| Next::Done(name, success)),
        };
        next.follow(&mut owner, app).await;
    }
}

enum Next {
    Stop,
    Event(Event),
    Expire,
    Done(String, bool),
}

impl Next {
    async fn follow(self, owner: &mut Connections, app: &mut impl Completions) {
        match self {
            Self::Stop => Box::pin(owner.end(app)).await,
            Self::Event(event) => Box::pin(owner.act(app, event)).await,
            Self::Expire => Box::pin(owner.expire(app)).await,
            Self::Done(name, success) => {
                Box::pin(owner.login_completed(app, &name, success)).await;
                let _ = owner.observe(app).await;
            }
        }
    }
}

/// An app server with no conversation to tell.
struct Standalone<'a>(&'a mut LocalIo);

impl AppServer for Standalone<'_> {
    fn thread(&self) -> &'static str {
        ""
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let id = self.0.begin_request(method, &params).map_err(|_| Error::Unavailable)?;
        self.0.wait_reply(&id).await.map_err(|_| Error::Unavailable)
    }

    /// Completions are read from the IO's events.
    fn await_login(&mut self, _name: Option<&str>) {}
}

impl Completions for Standalone<'_> {
    async fn completed(&mut self) -> Option<(String, bool)> {
        loop {
            if let Message::Notification { method, params, .. } = self.0.next_event().await.ok()?
                && method == "mcpServer/oauthLogin/completed"
                && let Some(name) = params["name"].as_str()
            {
                return Some((name.to_owned(), params["success"] == true));
            }
        }
    }
}
