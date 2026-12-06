//! Settings reports this generation's Muse link and can unpair it. Pairing itself
//! is an operator step (`echo-bridge import-muse`), never a screen input.
use super::{SettingsError, SettingsHost};
use crate::bridge_muse::{Access, Muse};
use echo_config::SettingsOverlay;
use echo_screen_contract::settings_v2::{
    MusePatchV2, MuseProbeReasonV2 as Reason, MuseProbeResultV2, MuseReachabilityV2 as Reachability, MuseStatusV2,
    SettingsVersionV2,
};
use echo_svc_muse::{ServiceError, ServiceState, Status};
use std::{future::Future, sync::Arc, time::Duration};

const PAIR: SettingsError =
    SettingsError::Prompt("muse: pair on the bridge host with echo-bridge import-muse; Settings can only unpair");
/// A probe waits this long for a connecting link to register or fail.
const PROBE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct MuseSettings {
    pub(super) access: Access,
    pub(super) link: Option<Arc<Muse>>,
}

impl SettingsHost {
    pub(super) fn muse_status(&self) -> MuseStatusV2 {
        let status = self.muse.link.as_ref().map(|link| link.status());
        let (configured, reachability, reason) = match status {
            None => (false, Reachability::Unchecked, None),
            Some((ServiceState::Connecting, _)) => (true, Reachability::Unchecked, None),
            Some(status) => match outcome(status) {
                Ok(()) => (true, Reachability::Reachable, None),
                Err(Reason::Unconfigured) => (false, Reachability::Unchecked, None),
                Err(reason) => (true, Reachability::Unreachable, Some(reason)),
            },
        };
        MuseStatusV2 {
            configured,
            url: None,
            reachability,
            reason,
        }
    }

    pub(in crate::bridge_settings) fn prepare_muse_probe(&self) -> impl Future<Output = Result<(), Reason>> + use<> {
        let link = self.muse.link.clone();
        async move {
            match link {
                Some(link) => outcome(link.settled(PROBE).await),
                None => Err(Reason::Unconfigured),
            }
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "the probe hook shape is shared with the request owner"
    )]
    pub(in crate::bridge_settings) fn finish_muse_probe(&mut self, result: Result<(), Reason>) -> MuseProbeResultV2 {
        MuseProbeResultV2 {
            version: SettingsVersionV2,
            reachable: result.is_ok(),
            reason: result.err(),
        }
    }

    /// `clear` withdraws this generation's tool and removes the pairing. Connection
    /// fields are refused before anything is saved.
    pub(super) fn persist_muse(
        &mut self,
        patch: &SettingsOverlay,
        input: Option<MusePatchV2>,
    ) -> Result<bool, SettingsError> {
        if let Some(input) = input {
            if input.clear != Some(true) {
                return Err(PAIR);
            }
            self.muse.access.withdraw();
            if let Some(link) = &self.muse.link {
                link.unpair();
            }
        }
        self.persist(patch)
    }
}

/// The screen's fixed reasons; the redacted link error never carries remote detail.
fn outcome((state, error): Status) -> Result<(), Reason> {
    match (state, error) {
        (ServiceState::Registered, _) => Ok(()),
        (ServiceState::PairingRemoved, _) | (_, Some(ServiceError::PairingUnavailable)) => Err(Reason::Unconfigured),
        (_, Some(ServiceError::UnsafePairing | ServiceError::TrustUnavailable | ServiceError::Storage)) => {
            Err(Reason::InvalidConfiguration)
        }
        (_, Some(ServiceError::UnknownTask | ServiceError::InvalidDeadline)) => Err(Reason::UnexpectedResponse),
        _ => Err(Reason::Unavailable),
    }
}
