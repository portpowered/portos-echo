//! The generation's settings-facing owners: Port OS grant, Muse link and tools.
use super::{RuntimeOptions, View};
use crate::bridge_endpoint::SettingsService;
use crate::bridge_settings::{openai_account::Account, portos_permissions::PortosPermissions};
use crate::{Error, bridge_health::Health, bridge_trace::Trace};
use echo_config::LiveProtocol;
use echo_screen_contract::settings_v1::LinkStatusV1;
use std::sync::Arc;
use tokio::sync::OnceCell;

pub(super) struct SettingsLink<'a> {
    pub(super) health: &'a Health,
    portos: bool,
    permissions: Option<PortosPermissions>,
    muse_access: Option<crate::bridge_muse::Access>,
    muse: Option<Arc<crate::bridge_muse::Muse>>,
    pub(super) account: Option<Account>,
    retained: OnceCell<Option<crate::bridge_mcp::Runtime>>,
    own_camera: Option<crate::bridge_endpoint::OwnCamera>,
}

impl<'a> SettingsLink<'a> {
    pub(super) fn new(
        config: Option<&echo_config::BridgeConfig>,
        health: &'a Health,
        service: Option<&SettingsService>,
        account: Option<Account>,
        muse: Option<Arc<crate::bridge_muse::Muse>>,
    ) -> Self {
        let portos = config.is_some_and(|config| {
            config
                .mcp
                .server
                .first()
                .is_some_and(|server| server.auth == echo_config::McpAuth::PortosDeviceCode)
        });
        if portos {
            health.state.send_modify(|state| state.mcp = "unlinked");
        }
        Self {
            health,
            portos,
            permissions: service.map(SettingsService::permissions),
            muse_access: service.map(SettingsService::muse_access),
            muse,
            account,
            retained: OnceCell::new(),
            own_camera: service.and_then(SettingsService::own_camera),
        }
    }

    pub(super) fn tools(&self, options: &RuntimeOptions<'_>) -> Option<super::super::voice_tools::Tools> {
        options.delegation.map(|config| {
            if let Some(home) = &config.home {
                let _ = crate::bridge_speaker::alarm::prepare(&home.dir);
            }
            // The Realtime API (v2) takes image items, and the Live API's video
            // models a video track; a GPT-Live call never streams the camera, and
            // its prompt never mentions the camera view.
            let vision_allowed = match config.live.protocol {
                LiveProtocol::Realtime => true,
                LiveProtocol::Live => false,
                LiveProtocol::LiveApi => config.live.video_uplink(config.vision.stream),
            };
            let own_camera = self
                .own_camera
                .clone()
                .map(|own| own.with_vision(&config.vision, vision_allowed));
            super::super::voice_tools::Tools::new(config, options.utc_day.clone())
                .with_muse(self.muse.clone())
                .with_muse_access(self.muse_access.clone())
                .with_portos_permissions(self.permissions.clone())
                .with_own_camera(own_camera)
                .with_runner_skills(options.runner_skills)
        })
    }

    /// Release the generation's retained Port OS runtime and Muse link.
    pub(super) async fn close(&mut self) {
        if let Some(Some(mut portos)) = self.retained.take() {
            portos.close().await;
        }
        if let Some(muse) = self.muse.take() {
            // An unpair that could not remove its pairing is already traced as `muse.link`.
            let _ = muse.stop().await;
        }
    }

    pub(super) async fn retain_portos(
        &self,
        view: &mut View<'_>,
        options: &RuntimeOptions<'_>,
    ) -> Result<Option<std::sync::Arc<crate::bridge_mcp::Grant>>, Error> {
        let Some(config) = options.delegation.filter(|_| self.portos && self.account.is_some()) else {
            return Ok(None);
        };
        let runtime = self
            .retained
            .get_or_try_init(|| view.open_portos(config, options.mcp_epoch, self.account.clone()))
            .await?;
        let grant = runtime.as_ref().map(|runtime| runtime.grant.clone());
        self.health.set_mcp(grant.clone())?;
        Ok(grant)
    }

    pub(super) async fn open_tools(
        &self,
        view: &mut View<'_>,
        options: &RuntimeOptions<'_>,
        tools: &mut Option<super::super::voice_tools::Tools>,
    ) -> Result<(), Error> {
        if let (Some(config), Some(tools)) = (options.delegation, tools) {
            if let Some(grant) = self.retain_portos(view, options).await? {
                tools.share_grant(grant);
            }
            view.open_tools(tools, config, options.mcp_epoch).await?;
            self.health.set_mcp(tools.grant())?;
        }
        Ok(())
    }

    pub(super) fn release_unretained(&self) -> Result<(), Error> {
        if self.retained.get().is_none() {
            self.health.set_mcp(None)?;
        }
        Ok(())
    }

    pub(super) fn status(&self) -> LinkStatusV1 {
        if self.portos {
            self.health
                .mcp_grant()
                .map_or(LinkStatusV1::LinkRequired, |grant| grant.link_status())
        } else {
            LinkStatusV1::Unconfigured
        }
    }
}

/// One Muse link per generation; simulation routes never trust the system roots.
pub(super) fn open_muse(options: &RuntimeOptions<'_>, trace: &Trace) -> Option<Arc<crate::bridge_muse::Muse>> {
    let local = options.host.routes.is_some();
    options
        .delegation
        .and_then(|config| crate::bridge_muse::Muse::open(config, Some(trace.clone()), local))
        .map(Arc::new)
}
