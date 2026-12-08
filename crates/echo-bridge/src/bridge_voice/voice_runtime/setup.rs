//! The checklist samples the same account, grant and device status as Settings.
use super::settings_link::SettingsLink;
use crate::{Error, bridge_mcp::bridge_presentation::Presentation, bridge_state::store_io};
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
        Ok((!self.complete).then_some(UiState::Setup { wifi, chatgpt, portos }))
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
    let mut ticks = tokio::time::interval(Duration::from_secs(2));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    while !checklist.complete {
        ticks.tick().await;
        let wifi = crate::device_wifi::setup_step(socket.as_deref()).await;
        if let Some(signed_in) = account.setup_signed_in()
            && checklist
                .steps(wifi, signed_in, link.status())
                .and_then(|state| screen.setup(state))
                .is_err()
        {
            return Error::Screen;
        }
    }
    std::future::pending().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_survives_restart_and_wifi_loss() {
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
                Some(UiState::Setup { wifi, chatgpt, portos })
            );
        }
        assert_eq!(
            setup
                .steps(Step::Unavailable, true, LinkStatusV1::Unconfigured)
                .unwrap(),
            None
        );
        assert_eq!(
            open().steps(Step::Todo, false, LinkStatusV1::LinkRequired).unwrap(),
            None
        );
    }
}
