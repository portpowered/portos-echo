//! The checklist samples the same account, grant and device status as Settings.
use super::settings_link::SettingsLink;
use crate::{Error, bridge_presentation::Presentation, bridge_state::store_io};
use echo_screen_contract::{Step, UiState, settings_v1::LinkStatusV1};
use std::{path::PathBuf, time::Duration};

struct Checklist {
    marker: Option<PathBuf>,
    complete: bool,
}

impl Checklist {
    fn open(private: Option<PathBuf>) -> Result<Self, Error> {
        let marker = private.map(|dir| dir.join("setup_complete"));
        let complete = match &marker {
            Some(path) => store_io::read_file(path).map_err(|_| Error::Screen)?.as_deref() == Some(b"1"),
            None => false,
        };
        Ok(Self { marker, complete })
    }

    fn steps(&mut self, wifi: Step, signed_in: bool, link: LinkStatusV1) -> Result<Option<UiState>, Error> {
        let chatgpt = if signed_in { Step::Done } else { Step::Todo };
        let portos = if link == LinkStatusV1::LinkRequired {
            Step::Todo
        } else {
            Step::Done
        };
        if !self.complete && ![wifi, chatgpt, portos].contains(&Step::Todo) {
            if let Some(path) = &self.marker {
                store_io::write_atomic(path, b"1", 0o600).map_err(|_| Error::Screen)?;
            }
            self.complete = true;
        }
        // After setup only a lost network brings the card back: the dead face
        // and the Wi-Fi row (owner 2026-12-08).
        Ok((!self.complete || wifi == Step::Todo).then_some(UiState::Setup {
            wifi,
            chatgpt,
            portos,
            muted: false,
        }))
    }
}

pub(super) async fn monitor(link: &SettingsLink<'_>, screen: &Presentation, enabled: bool, local: bool) -> Error {
    let Some(account) = link.account.as_ref().filter(|_| enabled) else {
        return std::future::pending().await;
    };
    let Ok(mut checklist) = Checklist::open(crate::bridge_state::private_dir()) else {
        return Error::Screen;
    };
    let socket = crate::device_wifi::screen_socket(local);
    if socket.is_none() && checklist.complete {
        return std::future::pending().await;
    }
    let mut wifi = wifi_step(socket.as_deref(), None).await;
    let period = Duration::from_secs(2);
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let signed_in = account.setup_signed_in();
        if (signed_in.is_some() || wifi == Step::Todo || checklist.complete)
            && checklist
                .steps(wifi, signed_in.unwrap_or(false), link.status())
                .and_then(|state| screen.setup(state))
                .is_err()
        {
            return Error::Screen;
        }
        if checklist.complete && socket.is_none() {
            return std::future::pending().await;
        }
        tokio::select! {
            () = account.setup_changed(signed_in) => (),
            () = screen.grant_changed.notified() => (),
            _ = ticks.tick() => wifi = wifi_step(socket.as_deref(), Some(wifi)).await,
        }
    }
}

/// A route out answers without the Wi-Fi helper: on the Echo each helper read
/// starts an ART VM (about 1.4 s on the Echo Show 5) and a read that meets
/// another one fails at once, so the helper runs only while the route is gone.
/// A helper read that gives no answer keeps the `last` step: only the device's
/// own reading moves the Wi-Fi row between Done and Connect.
async fn wifi_step(socket: Option<&std::path::Path>, last: Option<Step>) -> Step {
    if socket.is_some() && crate::device_wifi::wifi_ipv4().is_ok() {
        return Step::Done;
    }
    settle(crate::device_wifi::setup_step(socket).await, last)
}

/// Before any answer the row offers Connect.
fn settle(read: Option<Step>, last: Option<Step>) -> Step {
    read.or(last).unwrap_or(Step::Todo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_without_an_answer_keeps_the_last_wifi_step() {
        let mut last = None;
        let mut shown = Vec::new();
        for read in [
            None,
            Some(Step::Done),
            None,
            None,
            Some(Step::Todo),
            None,
            Some(Step::Unavailable),
            None,
        ] {
            let step = settle(read, last);
            last = Some(step);
            shown.push(step);
        }
        assert_eq!(
            shown,
            [
                Step::Todo,
                Step::Done,
                Step::Done,
                Step::Done,
                Step::Todo,
                Step::Todo,
                Step::Unavailable,
                Step::Unavailable
            ]
        );
    }

    #[test]
    fn completion_survives_restart_and_a_lost_network_returns_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Checklist::open(Some(dir.path().to_owned())).unwrap();
        let mut setup = open();
        for (wifi, signed_in, link, chatgpt, portos) in [
            (Step::Todo, true, LinkStatusV1::Unconfigured, Step::Done, Step::Done),
            (Step::Unavailable, false, LinkStatusV1::Linked, Step::Todo, Step::Done),
            (Step::Done, true, LinkStatusV1::LinkRequired, Step::Done, Step::Todo),
        ] {
            assert_eq!(
                setup.steps(wifi, signed_in, link).unwrap(),
                Some(UiState::Setup {
                    wifi,
                    chatgpt,
                    portos,
                    muted: false
                })
            );
        }
        assert_eq!(
            setup
                .steps(Step::Unavailable, true, LinkStatusV1::Unconfigured)
                .unwrap(),
            None
        );
        // Completion survives a restart; only a lost network shows the card again.
        assert_eq!(
            open().steps(Step::Done, false, LinkStatusV1::LinkRequired).unwrap(),
            None
        );
        assert_eq!(
            open().steps(Step::Todo, false, LinkStatusV1::LinkRequired).unwrap(),
            Some(UiState::Setup {
                wifi: Step::Todo,
                chatgpt: Step::Todo,
                portos: Step::Todo,
                muted: false
            })
        );
    }
}
