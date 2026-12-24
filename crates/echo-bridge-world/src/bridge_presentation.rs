//! A grant prompt overlays activity, then restores the latest run state.
//! A `show_emotion` face holds over ordinary activity until its deadline;
//! what outranks it ends it (owner, 2026-12-04: "not seeing the angry face").
use crate::Error;
use echo_screen_contract::{Step, UiState};
use std::sync::{Arc, Mutex};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

pub const RELINK: &str = "Run echo-bridge link with your config to relink Port OS MCP.";

#[derive(Clone)]
pub struct Presentation {
    clock: Option<crate::clock_receipt::Context>,
    states: Option<mpsc::Sender<UiState>>,
    current: Arc<Mutex<Projection>>,
    emotion_changed: Arc<tokio::sync::Notify>,
    pub grant_changed: Arc<tokio::sync::Notify>,
    face: Arc<watch::Sender<Face>>,
    /// The connect attempt the screen asked to cancel (`bridge_connections`).
    connect_cancels: Arc<watch::Sender<Option<String>>>,
    /// Counts her spoken words (`Spoken`), for faces that follow her voice.
    voice: Arc<watch::Sender<u64>>,
}

/// Whether the screen shows the face, for captions drawn over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Shown,
    Muted,
    /// A link code, sign-in, error or approval covers it.
    Hidden,
}

impl Face {
    fn of(state: &UiState) -> Self {
        match state {
            UiState::Muted => Self::Muted,
            UiState::Setup { .. }
            | UiState::LinkCode { .. }
            | UiState::Approval { .. }
            | UiState::Error { .. }
            | UiState::OpenAiRelink { .. }
            | UiState::OpenAiSignin { .. }
            | UiState::Connect { .. }
            | UiState::ConnectDone { .. } => Self::Hidden,
            _ => Self::Shown,
        }
    }
}

struct Projection {
    activity: Activity,
    settings_warning: Option<String>,
    /// The screen dismissed a failure; retries of it stay hidden until a wake.
    dismissed: bool,
    setup: Option<UiState>,
    overlay: Option<UiState>,
    openai: Option<UiState>,
    muted: bool,
    emotion: Option<(UiState, Instant)>,
    /// The face was picked from her words, not asked for (`faces::transcript`).
    emotion_auto: bool,
    /// A connection's QR code, or its outcome until the instant.
    connect: Option<(UiState, Option<Instant>)>,
}

#[derive(PartialEq)]
enum Activity {
    State(UiState),
    Ready,
}

impl Projection {
    fn covering(&self) -> Option<UiState> {
        if let Some(recovery) = self
            .openai
            .as_ref()
            .filter(|state| self.setup.is_none() || !matches!(state, UiState::OpenAiRelink { starting: false, .. }))
        {
            let mut state = recovery.clone();
            match &mut state {
                UiState::OpenAiRelink { muted, .. } | UiState::OpenAiSignin { muted, .. } => *muted = self.muted,
                _ => (),
            }
            Some(state)
        } else if let Some((connect, _)) = &self.connect {
            let mut state = connect.clone();
            if let UiState::Connect { muted, .. } | UiState::ConnectDone { muted, .. } = &mut state {
                *muted = self.muted;
            }
            Some(state)
        } else if let Some(UiState::Setup {
            wifi, chatgpt, portos, ..
        }) = &self.setup
        {
            if let Some(overlay) = &self.overlay {
                return Some(overlay.clone());
            }
            let idle = match self.run_state() {
                UiState::Ready { .. } | UiState::Muted | UiState::Connecting | UiState::Connected => true,
                // Without Wi-Fi a conversation cannot start: the card says why.
                UiState::Error { relink: false, .. } => *wifi == Step::Todo,
                UiState::Listening | UiState::Thinking | UiState::Speaking => self.muted,
                _ => false,
            };
            idle.then_some(UiState::Setup {
                wifi: *wifi,
                chatgpt: *chatgpt,
                portos: *portos,
                muted: self.muted,
            })
        } else if self.muted {
            Some(UiState::Muted)
        } else if let Some(overlay) = &self.overlay {
            Some(overlay.clone())
        } else if Face::of(&self.run_state()) != Face::Shown {
            // Error, approval and setup activity outrank a face.
            None
        } else {
            self.emotion.as_ref().map(|(emotion, _)| emotion.clone())
        }
    }

    fn visible(&self) -> UiState {
        self.covering().unwrap_or_else(|| self.run_state())
    }

    fn run_state(&self) -> UiState {
        match &self.activity {
            Activity::State(state) => state.clone(),
            Activity::Ready => self
                .settings_warning
                .as_ref()
                .map_or_else(live_ready, |message| UiState::Error {
                    message: message.clone(),
                    relink: false,
                }),
        }
    }

    /// Whether the screen draws the shown face now.
    fn face_shown(&self) -> bool {
        self.emotion.is_some() && matches!(self.covering(), Some(UiState::Emotion { .. }))
    }
}

fn live_ready() -> UiState {
    UiState::Ready {
        message: "Echo Live ready".into(),
    }
}

impl Presentation {
    #[must_use]
    pub fn new(states: Option<mpsc::Sender<UiState>>) -> Self {
        Self {
            clock: crate::clock_receipt::Context::current(),
            states,
            emotion_changed: Arc::default(),
            grant_changed: Arc::default(),
            face: Arc::new(watch::channel(Face::Shown).0),
            connect_cancels: Arc::new(watch::channel(None).0),
            voice: Arc::new(watch::channel(0).0),
            current: Arc::new(Mutex::new(Projection {
                activity: Activity::State(UiState::Ready {
                    message: "Ready".into(),
                }),
                settings_warning: None,
                dismissed: false,
                setup: None,
                overlay: None,
                openai: None,
                muted: false,
                emotion: None,
                emotion_auto: false,
                connect: None,
            })),
        }
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn publish(&self, state: UiState) -> Result<(), Error> {
        self.publish_activity(Activity::State(state))
    }

    /// She starts a word: her mouth opens after a pause.
    pub fn spoke(&self) {
        self.voice.send_modify(|words| *words = words.wrapping_add(1));
    }

    /// Changes each time she starts a word.
    #[must_use]
    pub fn voice(&self) -> watch::Receiver<u64> {
        self.voice.subscribe()
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn settings_warning(&self, warning: Option<&str>) -> Result<(), Error> {
        self.current.lock().map_err(|_| Error::Screen)?.settings_warning = warning.map(String::from);
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn ready(&self) -> Result<(), Error> {
        self.publish_activity(Activity::Ready)
    }

    /// Dismiss acknowledges the visible failure or settings warning. Retries
    /// of a dismissed failure stay hidden until the next wake.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn dismiss(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.covering().is_some() {
            return Ok(());
        }
        match &current.activity {
            Activity::State(UiState::Error { relink: false, .. }) => {
                current.activity = Activity::Ready;
                current.dismissed = true;
            }
            Activity::Ready if current.settings_warning.is_some() => current.settings_warning = None,
            _ => return Ok(()),
        }
        self.show(&mut current)
    }

    /// Ordinary activity waits under a shown face and is revealed when the
    /// face ends; activity that outranks the face ends it at once.
    fn publish_activity(&self, activity: Activity) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.dismissed && matches!(activity, Activity::State(UiState::Error { relink: false, .. })) {
            return Ok(());
        }
        let held = current.face_shown();
        current.activity = activity;
        if held && current.face_shown() {
            return Ok(());
        }
        self.show(&mut current)
    }

    /// A fresh wake: the face ends and the screen listens at once.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn wake(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.activity = Activity::State(UiState::Listening);
        current.emotion = None;
        current.dismissed = false;
        self.show(&mut current)
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn thinking(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.muted || current.activity == Activity::State(UiState::Thinking) {
            return Ok(());
        }
        current.activity = Activity::State(UiState::Thinking);
        if current.covering().is_none() {
            self.send(UiState::Thinking)?;
        }
        Ok(())
    }

    /// Drop closed-run activity before a recovery or kill overlay can clear.
    /// The view owns the next visible publication.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn clear_thinking(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.activity == Activity::State(UiState::Thinking) {
            current.activity = Activity::State(live_ready());
        }
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn visible(&self) -> Result<UiState, Error> {
        Ok(self.current.lock().map_err(|_| Error::Screen)?.visible())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn setup(&self, state: Option<UiState>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.setup != state {
            let previous = current.visible();
            current.setup = state;
            if previous != current.visible() {
                self.show(&mut current)?;
            }
        }
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn overlay(&self, state: Option<UiState>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.overlay = state;
        self.show(&mut current)
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn openai(&self, state: Option<UiState>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.openai == state {
            return Ok(());
        }
        current.openai = state;
        self.show(&mut current)
    }

    /// Show a connection's QR code or outcome over the face; an outcome
    /// clears itself at `until`. `None` clears it.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn connect(&self, state: Option<UiState>, until: Option<Instant>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.connect = state.map(|state| (state, until));
        if until.is_some() {
            self.emotion_changed.notify_one();
        }
        self.show(&mut current)
    }

    /// The screen's cancel; only the attempt on screen is passed on.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn cancel_connect(&self, attempt_id: &str) -> Result<(), Error> {
        let current = self.current.lock().map_err(|_| Error::Screen)?;
        if matches!(&current.connect, Some((UiState::Connect { attempt_id: shown, .. }, _)) if shown == attempt_id) {
            self.connect_cancels.send_replace(Some(attempt_id.to_owned()));
        }
        Ok(())
    }

    /// Attempt ids the screen cancelled, for the call's connections owner.
    #[must_use]
    pub fn connect_cancels(&self) -> watch::Receiver<Option<String>> {
        self.connect_cancels.subscribe()
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn clear_approval(&self, id: &str) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if matches!(&current.overlay, Some(UiState::Approval { id: active, .. }) if active == id) {
            current.overlay = None;
            self.send(current.visible())?;
        }
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn approval(&self, state: UiState) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.muted || current.openai.is_some() || current.connect.is_some() || current.overlay.is_some() {
            return Err(Error::Screen);
        }
        current.overlay = Some(state);
        self.show(&mut current)
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn muted(&self, muted: bool) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.muted = muted;
        if !muted {
            // Muting ends the run; restore idle before exposing activity again.
            current.activity = Activity::State(live_ready());
        }
        self.show(&mut current)
    }

    /// Sends what the screen shows now. A face something covers has ended:
    /// it never comes back when the covering goes.
    fn show(&self, current: &mut Projection) -> Result<(), Error> {
        if !current.face_shown() {
            current.emotion = None;
        }
        self.send(current.visible())
    }

    fn send(&self, state: UiState) -> Result<(), Error> {
        let face = Face::of(&state);
        self.face
            .send_if_modified(|current| std::mem::replace(current, face) != face);
        if let Some(states) = &self.states {
            let projected = self.clock.as_ref().and_then(|_| {
                (!matches!(
                    state,
                    UiState::LinkCode { .. } | UiState::OpenAiSignin { .. } | UiState::Connect { .. }
                ))
                .then(|| state.clone())
            });
            states.try_send(state).map_err(|_| Error::Screen)?;
            if let (Some(clock), Some(projected)) = (&self.clock, projected) {
                clock.projected(&projected)?;
            }
        }
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn rejected(&self, message: &str) -> Result<(), Error> {
        self.overlay(Some(UiState::Error {
            message: message.into(),
            relink: true,
        }))
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn refresh(&self) -> Result<(), Error> {
        let current = self.current.lock().map_err(|_| Error::Screen)?;
        self.send(current.visible())
    }
}

/// The failure the screen shows when a conversation cannot start; `relink`
/// when the account must be signed in again.
#[must_use]
pub fn failure_state(relink: bool) -> UiState {
    UiState::Error {
        message: if relink {
            "Run echo-bridge signin with your config, then restart the bridge."
        } else {
            "Conversation unavailable. Try another wake."
        }
        .into(),
        relink,
    }
}

/// `OpenAI` refused a call because the API key's project has no quota or billing left.
pub const QUOTA: Error =
    Error::State("OpenAI refused the call: this API key is out of quota. Check its billing with OpenAI.");

/// The failure the screen shows when a conversation ends with `error`: a
/// refusal only the user can settle says so, any other asks for a new wake.
#[must_use]
pub fn call_failure(error: &Error) -> UiState {
    if *error != QUOTA {
        return failure_state(false);
    }
    UiState::Error {
        message: QUOTA.to_string(),
        relink: false,
    }
}

mod faces;
pub use faces::Auto;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod dismiss_tests;
