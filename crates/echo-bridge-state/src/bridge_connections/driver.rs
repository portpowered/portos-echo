//! Runs the connections owner inside the call's tool session. The session's
//! `next` is polled inside other selects and may be dropped at any await, so
//! the owner's work is a retained future that never borrows the call: its
//! app-server requests come out here as [`Outgoing`], the session starts them
//! on the call, and the call's reply comes back through [`ConnectionDriver::reply`].
//! Only one piece of work runs at a time; tool calls, the sign-in deadline,
//! the screen's cancel and Codex's completion wait their turn.
use super::{
    owner::{AppServer, Connections, until},
    signin::{BoardWatch, attempt::Event},
    tools::ConnectionRequest,
};
use crate::Error;
use serde_json::Value;
use std::{collections::VecDeque, future::Future, pin::Pin, time::Duration};
use tokio::sync::{mpsc, oneshot, watch};

/// How long the end of a call waits for the owner's cleanup.
const FINISH: Duration = Duration::from_secs(3);

type Work = Pin<Box<dyn Future<Output = Connections>>>;

/// What the call's tool session does for the owner.
pub enum Outgoing {
    /// Start this request on the call; its reply goes to [`ConnectionDriver::reply`].
    Request { method: String, params: Value },
    /// Route this server's login completion to the call; `None` stops.
    Login(Option<String>),
}

enum Sent {
    Request {
        method: String,
        params: Value,
        reply: oneshot::Sender<Result<Value, Error>>,
    },
    Login(Option<String>),
}

/// The owner and its inputs, handed to one call's tool session.
pub struct ConnectionWiring {
    pub owner: Connections,
    pub requests: mpsc::Receiver<ConnectionRequest>,
    /// Attempt ids the screen asked to cancel.
    pub cancels: Option<watch::Receiver<Option<String>>>,
}

pub struct ConnectionDriver {
    owner: Option<Connections>,
    work: Option<Work>,
    requests: Option<mpsc::Receiver<ConnectionRequest>>,
    cancels: Option<watch::Receiver<Option<String>>>,
    /// What the Settings page wants of this call.
    board: BoardWatch,
    sent: mpsc::UnboundedSender<Sent>,
    outgoing: mpsc::UnboundedReceiver<Sent>,
    in_flight: Option<oneshot::Sender<Result<Value, Error>>>,
    completed: VecDeque<(String, bool)>,
    thread: String,
    /// Whether a sign-in waited when the running work started.
    waiting: bool,
}

/// The owner's view of the call: requests leave through the driver.
struct Relay {
    thread: String,
    sent: mpsc::UnboundedSender<Sent>,
}

impl AppServer for Relay {
    fn thread(&self) -> &str {
        &self.thread
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let (reply, answer) = oneshot::channel();
        self.sent
            .send(Sent::Request {
                method: method.into(),
                params,
                reply,
            })
            .map_err(|_| Error::Unavailable)?;
        answer.await.map_err(|_| Error::Unavailable)?
    }

    fn await_login(&mut self, name: Option<&str>) {
        let _ = self.sent.send(Sent::Login(name.map(String::from)));
    }
}

impl ConnectionDriver {
    #[must_use]
    pub fn new(wiring: ConnectionWiring, thread: String) -> Self {
        let (sent, outgoing) = mpsc::unbounded_channel();
        Self {
            waiting: wiring.owner.waiting(),
            board: wiring.owner.board.watch(),
            owner: Some(wiring.owner),
            work: None,
            requests: Some(wiring.requests),
            cancels: wiring.cancels,
            sent,
            outgoing,
            in_flight: None,
            completed: VecDeque::new(),
            thread,
        }
    }

    /// A sign-in waits for the phone, so an idle session stays open.
    pub fn waiting(&self) -> bool {
        self.owner.as_ref().map_or(self.waiting, Connections::waiting)
    }

    /// The call's reply to the request last handed out.
    pub fn reply(&mut self, result: Result<Value, Error>) {
        if let Some(reply) = self.in_flight.take() {
            let _ = reply.send(result);
        }
    }

    /// Codex finished a login the call was routing here.
    pub fn login_completed(&mut self, name: String, success: bool) {
        if self.completed.len() < 8 {
            self.completed.push_back((name, success));
        }
    }

    fn start<F>(&mut self, work: impl FnOnce(Connections, Relay) -> F)
    where
        F: Future<Output = Connections> + 'static,
    {
        if let Some(owner) = self.owner.take() {
            self.waiting = owner.waiting();
            let relay = Relay {
                thread: self.thread.clone(),
                sent: self.sent.clone(),
            };
            self.work = Some(Box::pin(work(owner, relay)));
        }
    }

    /// Start whatever is due, then wait for the next thing the call must do.
    /// Cancellation safe: the work is retained across dropped polls.
    pub async fn next(&mut self) -> Outgoing {
        loop {
            if let Some(outgoing) = self.step().await {
                return outgoing;
            }
        }
    }

    /// One turn of [`Self::next`]: `None` when work started or finished
    /// instead of something for the call.
    pub(super) async fn step(&mut self) -> Option<Outgoing> {
        if self.work.is_none()
            && let Some((name, success)) = self.completed.pop_front()
        {
            self.start(|mut owner, mut app| async move {
                owner.login_completed(&mut app, &name, success).await;
                owner
            });
            return None;
        }
        let idle = self.work.is_none();
        let deadline = self.owner.as_ref().and_then(Connections::deadline);
        tokio::select! {
            biased;
            sent = self.outgoing.recv() => match sent {
                Some(Sent::Request { method, params, reply }) => {
                    self.in_flight = Some(reply);
                    return Some(Outgoing::Request { method, params });
                }
                Some(Sent::Login(name)) => return Some(Outgoing::Login(name)),
                None => std::future::pending().await,
            },
            owner = finished(&mut self.work) => {
                self.work = None;
                self.owner = Some(owner);
            },
            request = received(&mut self.requests), if idle => match request {
                Some(request) => self.start(|mut owner, mut app| async move {
                    owner.handle(&mut app, request).await;
                    owner
                }),
                None => self.requests = None,
            },
            () = until(deadline), if idle => self.start(|mut owner, mut app| async move {
                owner.expire(&mut app).await;
                owner
            }),
            cancel = cancelled(&mut self.cancels), if idle => match cancel {
                Some(id) => self.start(|mut owner, mut app| async move {
                    owner.cancel_from_screen(&mut app, &id).await;
                    owner
                }),
                None => self.cancels = None,
            },
            event = reported(&mut self.owner) => self.start(|mut owner, mut app| async move {
                owner.act(&mut app, event).await;
                owner
            }),
            render = self.board.wanted(), if idle => self.start(move |owner, mut app| async move {
                owner.catch_up(&mut app, render).await;
                owner
            }),
        }
        None
    }

    /// The call is ending: finish the running work without its IO, then end
    /// any sign-in so nothing waits for a phone after the call.
    pub async fn finish(&mut self) {
        let _ = tokio::time::timeout(FINISH, async {
            self.reply(Err(Error::Unavailable));
            while let Some(work) = &mut self.work {
                tokio::select! {
                    owner = work => {
                        self.work = None;
                        self.owner = Some(owner);
                    },
                    Some(sent) = self.outgoing.recv() => if let Sent::Request { reply, .. } = sent {
                        let _ = reply.send(Err(Error::Unavailable));
                    },
                }
            }
            if let Some(owner) = &mut self.owner {
                let mut refused = Refused(self.thread.clone());
                owner.end(&mut refused).await;
            }
        })
        .await;
    }
}

/// The ended call: every request is refused.
struct Refused(String);

impl AppServer for Refused {
    fn thread(&self) -> &str {
        &self.0
    }

    fn request(&mut self, _method: &str, _params: Value) -> impl Future<Output = Result<Value, Error>> {
        std::future::ready(Err(Error::Unavailable))
    }

    fn await_login(&mut self, _name: Option<&str>) {}
}

async fn finished(work: &mut Option<Work>) -> Connections {
    match work {
        Some(work) => work.await,
        None => std::future::pending().await,
    }
}

async fn received(requests: &mut Option<mpsc::Receiver<ConnectionRequest>>) -> Option<ConnectionRequest> {
    match requests {
        Some(requests) => requests.recv().await,
        None => std::future::pending().await,
    }
}

/// What the waiting sign-in reports; pending while the owner works.
async fn reported(owner: &mut Option<Connections>) -> Event {
    match owner {
        Some(owner) => owner.event().await,
        None => std::future::pending().await,
    }
}

/// The next attempt id the screen cancelled; `None` once the screen is gone.
async fn cancelled(cancels: &mut Option<watch::Receiver<Option<String>>>) -> Option<String> {
    let Some(receiver) = cancels else {
        return std::future::pending().await;
    };
    loop {
        receiver.changed().await.ok()?;
        if let Some(id) = receiver.borrow_and_update().clone() {
            return Some(id);
        }
    }
}
