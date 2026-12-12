//! The `show_emotion` face the presentation holds over ordinary activity
//! until its deadline, and the deadline that reaps it.
use super::{Face, Presentation};
use crate::Error;
use echo_screen_contract::UiState;
use tokio::{sync::watch, time::Instant};

impl Presentation {
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn emotion(&self, state: UiState, deadline: Instant) -> Result<(), Error> {
        self.show_emotion(state, deadline).map(|_| ())
    }

    /// [`Self::emotion`], saying whether the face went up: a screen that
    /// something outranking a face covers skips it.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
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
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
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

    /// End the face now (`facial-expression` `NEUTRAL`); the screen returns to the live state.
    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn clear_emotion(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        if current.emotion.take().is_some() {
            self.send(current.visible())?;
        }
        Ok(())
    }

    /// # Errors
    /// `Error::Screen` when the presentation's state is poisoned or the screen's state channel is full or closed.
    pub fn expire_emotion(&self) -> Result<(), Error> {
        let mut current = self.current.lock().map_err(|_| Error::Screen)?;
        let now = Instant::now();
        let emotion = current.emotion.take_if(|(_, deadline)| *deadline <= now).is_some();
        let connect = current
            .connect
            .take_if(|(_, until)| until.is_some_and(|until| until <= now))
            .is_some();
        if emotion || connect {
            self.send(current.visible())?;
        }
        Ok(())
    }

    pub async fn emotion_deadline(&self) {
        let deadline = self.current.lock().ok().and_then(|current| {
            let emotion = current.emotion.as_ref().map(|(_, deadline)| *deadline);
            let connect = current.connect.as_ref().and_then(|(_, until)| *until);
            emotion.into_iter().chain(connect).min()
        });
        let Some(deadline) = deadline else {
            return std::future::pending().await;
        };
        match &self.clock {
            // A guarded sim clock moves only on controls. Once the last one has
            // arrived, cleanup runs on host time: the face is reaped, never expired.
            Some(clock) => tokio::select! {
                biased;
                () = clock.ended() => std::future::pending().await,
                () = tokio::time::sleep_until(deadline) => (),
            },
            None => tokio::time::sleep_until(deadline).await,
        }
    }

    /// What the screen last showed, as far as the face goes.
    #[must_use]
    pub fn faces(&self) -> watch::Receiver<Face> {
        self.face.subscribe()
    }
}
