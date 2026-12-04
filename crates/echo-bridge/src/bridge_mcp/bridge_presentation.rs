//! A grant prompt overlays activity, then restores the latest run state.
//! A `show_emotion` face holds over ordinary activity until its deadline;
//! what outranks it ends it (owner, 2026-12-04: "not seeing the angry face").
use crate::Error;
use echo_screen_contract::UiState;
use std::sync::{Arc, Mutex};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

pub(crate) const RELINK: &str = "Run echo-bridge link with your config to relink Port OS MCP.";

#[derive(Clone)]
pub(crate) struct Presentation {
    clock: Option<super::bridge_clock::receipt::Context>,
    states: Option<mpsc::Sender<UiState>>,
    current: Arc<Mutex<Projection>>,
    emotion_changed: Arc<tokio::sync::Notify>,
    face: Arc<watch::Sender<Face>>,
}

/// Whether the screen shows the face, for captions drawn over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Face {
    Shown,
    Muted,
    /// A link code, sign-in, error or approval covers it.
    Hidden,
}

impl Face {
    fn of(state: &UiState) -> Self {
        match state {
            UiState::Muted => Self::Muted,
            UiState::LinkCode { .. }
            | UiState::Approval { .. }
            | UiState::Error { .. }
            | UiState::OpenAiRelink { .. }
            | UiState::OpenAiSignin { .. } => Self::Hidden,
            _ => Self::Shown,
        }
    }
}

struct Projection {
    activity: Activity,
    settings_warning: Option<String>,
    overlay: Option<UiState>,
    openai: Option<UiState>,
    muted: bool,
    emotion: Option<(UiState, Instant)>,
}

#[derive(PartialEq)]
enum Activity {
    State(UiState),
    Ready,
}

impl Projection {
    fn covering(&self) -> Option<UiState> {
        if let Some(recovery) = &self.openai {
            let mut state = recovery.clone();
            match &mut state {
                UiState::OpenAiRelink { muted, .. } | UiState::OpenAiSignin { muted, .. } => *muted = self.muted,
                _ => (),
            }
            Some(state)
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
    pub fn new(states: Option<mpsc::Sender<UiState>>) -> Self {
        Self {
            clock: super::bridge_clock::receipt::Context::current(),
            states,
            emotion_changed: Arc::default(),
            face: Arc::new(watch::channel(Face::Shown).0),
            current: Arc::new(Mutex::new(Projection {
                activity: Activity::State(UiState::Ready {
                    message: "Ready".into(),
                }),
                settings_warning: None,
                overlay: None,
                openai: None,
                muted: false,
                emotion: None,
            })),
        }
    }

    pub fn publish(&self, state: UiState) -> Result<(), Error> {
        self.publish_activity(Activity::State(state))
    }

    pub(crate) fn settings_warning(&self, warning: Option<&str>) -> Result<(), Error> {
        self.current.lock().map_err(|_| Error::Screen)?.settings_warning = warning.map(String::from);
        Ok(())
    }

    pub(crate) fn ready(&self) -> Result<(), Error> {
        self.publish_activity(Activity::Ready)
    }

    pub(crate) fn dismiss_settings_warning(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.activity == Activity::Ready && current.covering().is_none() && current.settings_warning.is_some() {
            self.send(live_ready())?;
            current.settings_warning = None;
        }
        Ok(())
    }

    /// Ordinary activity waits under a shown face and is revealed when the
    /// face ends; activity that outranks the face ends it at once.
    fn publish_activity(&self, activity: Activity) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        let held = current.face_shown();
        current.activity = activity;
        if held && current.face_shown() {
            return Ok(());
        }
        self.show(&mut current)
    }

    /// A fresh wake: the face ends and the screen listens at once.
    pub fn wake(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.activity = Activity::State(UiState::Listening);
        current.emotion = None;
        self.show(&mut current)
    }

    pub fn thinking(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.muted || current.activity == Activity::State(UiState::Thinking) {
            return Ok(());
        }
        current.activity = Activity::State(UiState::Thinking);
        if current.openai.is_none() && current.overlay.is_none() && current.emotion.is_none() {
            self.send(UiState::Thinking)?;
        }
        Ok(())
    }

    /// Drop closed-run activity before a recovery or kill overlay can clear.
    /// The view owns the next visible publication.
    pub fn clear_thinking(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.activity == Activity::State(UiState::Thinking) {
            current.activity = Activity::State(live_ready());
        }
        Ok(())
    }

    pub fn overlay(&self, state: Option<UiState>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.overlay = state;
        self.show(&mut current)
    }

    pub(crate) fn openai(&self, state: Option<UiState>) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.openai == state {
            return Ok(());
        }
        current.openai = state;
        self.show(&mut current)
    }

    pub(crate) fn clear_approval(&self, id: &str) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if matches!(&current.overlay, Some(UiState::Approval { id: active, .. }) if active == id) {
            current.overlay = None;
            self.send(current.visible())?;
        }
        Ok(())
    }

    pub(crate) fn approval(&self, state: UiState) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.muted || current.openai.is_some() || current.overlay.is_some() {
            return Err(Error::Screen);
        }
        current.overlay = Some(state);
        self.show(&mut current)
    }

    pub fn muted(&self, muted: bool) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.muted = muted;
        if !muted {
            // Muting ends the run; restore idle before exposing activity again.
            current.activity = Activity::State(live_ready());
        }
        self.show(&mut current)
    }

    pub fn emotion(&self, state: UiState, deadline: Instant) -> Result<(), Error> {
        self.show_emotion(state, deadline).map(|_| ())
    }

    /// [`Self::emotion`], saying whether the face went up: a screen that
    /// something outranking a face covers skips it.
    pub fn show_emotion(&self, state: UiState, deadline: Instant) -> Result<bool, Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        current.emotion = Some((state, deadline));
        if !current.face_shown() {
            current.emotion = None;
            return Ok(false);
        }
        self.emotion_changed.notify_one();
        self.send(current.visible()).map(|()| true)
    }

    /// The screen owner polls this beside actions; no independent task owns it.
    pub async fn advance_emotion(&self) -> Result<(), Error> {
        loop {
            let changed = self.emotion_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            tokio::select! {
                () = &mut changed => (),
                () = self.emotion_deadline() => return self.expire_emotion(),
            }
        }
    }

    #[cfg(test)]
    pub fn clear_emotion(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.emotion.take().is_some() {
            self.send(current.visible())?;
        }
        Ok(())
    }

    pub fn expire_emotion(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current
            .emotion
            .as_ref()
            .is_some_and(|(_, deadline)| *deadline <= Instant::now())
        {
            current.emotion = None;
            self.send(current.visible())?;
        }
        Ok(())
    }

    pub async fn emotion_deadline(&self) {
        let deadline = self
            .current
            .lock()
            .ok()
            .and_then(|current| current.emotion.as_ref().map(|(_, deadline)| *deadline));
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending().await,
        }
    }

    /// What the screen last showed, as far as the face goes.
    pub(crate) fn faces(&self) -> watch::Receiver<Face> {
        self.face.subscribe()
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
            let projected = self
                .clock
                .as_ref()
                .and_then(|_| (!matches!(state, UiState::OpenAiSignin { .. })).then(|| state.clone()));
            states.try_send(state).map_err(|_| Error::Screen)?;
            if let (Some(clock), Some(projected)) = (&self.clock, projected) {
                clock.projected(&projected)?;
            }
        }
        Ok(())
    }

    pub fn rejected(&self, message: &str) -> Result<(), Error> {
        self.overlay(Some(UiState::Error {
            message: message.into(),
            relink: true,
        }))
    }

    pub fn refresh(&self) -> Result<(), Error> {
        let current = self.current.lock().map_err(|_| Error::Screen)?;
        self.send(current.visible())
    }
}

#[cfg(test)]
#[path = "bridge_presentation/tests.rs"]
mod tests;
