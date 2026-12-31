//! Typed transactions for the bridge's single settings owner. No task or exec here.
use super::{PromptKind, SettingsError, SettingsStore, portos_permissions::PortosPermissions};
use crate::bridge_mcp::Grant;
#[path = "settings_host/openai_api_key.rs"]
mod openai_api_key;
#[path = "settings_host/settings_muse.rs"]
mod settings_muse;
#[path = "settings_host/settings_v2.rs"]
pub(crate) mod settings_v2;
use echo_config::{BridgeConfig, SettingsOverlay};
use echo_mcp_auth::GrantStatus;
use echo_screen_contract::settings_v1::{
    AgentValuesV1, CodexPatchV1, DailyCapV1, LinkStatusV1, PromptTextsV1, SaveResultV1, SettingsErrorV1,
    SettingsFieldsV1, SettingsSnapshotV1, SettingsValuesV1, SettingsVersionV1, VoiceValuesV1,
};
use echo_screen_server::{SettingsOperation, SettingsReply};
use settings_v2::error_reply_v2;

/// Serialized by the runtime's inbox. Construct with the original validated base,
/// accepted startup overlay and admitted prompt texts, never the effective base.
pub struct SettingsHost {
    store: SettingsStore,
    prompts: PromptTextsV1,
    warnings: Vec<String>,
    restart_pending: bool,
    launch_scopes: Vec<String>,
    permissions: PortosPermissions,
    muse: settings_muse::MuseSettings,
    /// Boot removed a stored `codex.voice`; traced once by the service.
    voice_removed: bool,
}

/// The only voice Settings reports or accepts. The wire still carries
/// `codex.voice` and `allowed_voices`; the call speaks with the signed-in
/// account's own voice (owner, 2026-12-04), so there is nothing to choose.
const ACCOUNT_VOICE: &str = "default";

impl SettingsHost {
    #[must_use]
    pub fn effective(&self) -> &BridgeConfig {
        self.store.effective()
    }

    #[must_use]
    pub fn prompts(&self) -> PromptTextsV1 {
        self.prompts.clone()
    }

    /// Retain pending edits and report a failed replacement without retrying it.
    pub fn replacement_failed(&mut self) {
        if !self.warnings.iter().any(|warning| warning == super::RESTART_FAILED) {
            self.warnings.push(super::RESTART_FAILED.into());
        }
    }

    /// # Errors
    /// Refuses unavailable home, invalid overlay or inadmissible prompt cache.
    pub fn open(
        base: BridgeConfig,
        overlay: SettingsOverlay,
        prompts: PromptTextsV1,
        warnings: Vec<String>,
    ) -> Result<Self, SettingsError> {
        PromptKind::Voice.validate(&prompts.voice)?;
        PromptKind::Runner.validate(&prompts.runner)?;
        let mut store = SettingsStore::open(base, overlay)?;
        // A failed removal keeps the file; the next boot tries again.
        let voice_removed = store.drop_stored_voice().unwrap_or(false);
        let launch_scopes = store.effective().mcp.scopes.clone();
        let permissions = PortosPermissions::new(store.effective(), store.overlay.manages_portos());
        Ok(Self {
            store,
            launch_scopes,
            permissions,
            muse: settings_muse::MuseSettings::default(),
            prompts,
            warnings,
            restart_pending: false,
            voice_removed,
        })
    }

    /// Whether boot removed a stored `codex.voice`, reported only once.
    pub fn take_voice_removed(&mut self) -> bool {
        std::mem::take(&mut self.voice_removed)
    }

    /// An older screen may still send its voice; only `default`, a no-op, is accepted.
    ///
    /// # Errors
    /// Any voice other than `default`.
    pub fn check_voice(voice: Option<&str>) -> Result<(), SettingsError> {
        match voice {
            Some(voice) if voice != ACCOUNT_VOICE => Err(SettingsError::Prompt(
                "codex.voice: the ChatGPT account's voice applies; only default is accepted",
            )),
            _ => Ok(()),
        }
    }

    #[must_use]
    pub fn permissions(&self) -> PortosPermissions {
        self.permissions.clone()
    }

    #[must_use]
    pub fn restart_allowed(&self) -> bool {
        self.store.restart_allowed
    }

    pub fn disable_restart(&mut self) {
        self.store.restart_allowed = false;
    }

    #[must_use]
    pub fn muse_access(&self) -> crate::bridge_muse::Access {
        self.muse.access.clone()
    }

    pub fn attach_muse(&mut self, muse: Option<std::sync::Arc<crate::bridge_muse::Muse>>) {
        self.muse.link = muse;
    }

    /// Call only inside `SettingsRequest::commit`; no detached work or retries.
    /// The returned pending flag records a request, not proof of an actual exec.
    pub fn transaction(&mut self, operation: SettingsOperation, link: LinkStatusV1) -> SettingsReply {
        self.transaction_with_grant(operation, link, GrantStatus::default(), None)
    }

    pub fn transaction_with_grant(
        &mut self,
        operation: SettingsOperation,
        link: LinkStatusV1,
        grant: GrantStatus,
        owner: Option<&Grant>,
    ) -> SettingsReply {
        let result = match operation {
            SettingsOperation::PackCatalog(catalog) | SettingsOperation::PackWatch(catalog, _) => Ok(
                SettingsReply::Packs(catalog.with_selection(self.store.overlay.screen_pack())),
            ),
            SettingsOperation::PackRefresh(catalog, snapshot) => self.refresh_pack(catalog, &snapshot),
            SettingsOperation::PackSelection(catalog, selection) => self.select_pack(catalog, &selection, false),
            SettingsOperation::PackActivation(catalog, selection, _) => self.select_pack(catalog, &selection, true),
            SettingsOperation::Snapshot => self.snapshot(link).map(SettingsReply::Snapshot),
            SettingsOperation::SnapshotV2 { include_muse } => {
                return self.snapshot_v2(link, grant, include_muse).map_or_else(
                    |error| error_reply_v2(&error),
                    |snapshot| SettingsReply::SnapshotV2(Box::new(snapshot)),
                );
            }
            SettingsOperation::SaveV2(patch) => {
                if patch.settings.portos.is_some() && owner.is_some_and(Grant::screen_operation_active) {
                    return settings_v2::portos_busy();
                }
                return self
                    .save_v2(patch.settings)
                    .unwrap_or_else(|error| error_reply_v2(&error));
            }
            SettingsOperation::PortosV2(request) => return self.portos_operation(request, owner),
            SettingsOperation::OpenAiApiKey(request) => {
                return self.save_openai_api_key(request).map_or_else(
                    |error| error_reply_v2(&error),
                    |restart_pending| {
                        SettingsReply::SavedV2(echo_screen_contract::settings_v2::SaveResultV2 {
                            version: echo_screen_contract::settings_v2::SettingsVersionV2,
                            restart_pending,
                        })
                    },
                );
            }
            SettingsOperation::OpenAiSnapshot
            | SettingsOperation::OpenAiOperation(_)
            | SettingsOperation::Connections(_)
            | SettingsOperation::MuseProbe => {
                return SettingsReply::Unavailable;
            }
            SettingsOperation::Save(patch) => self.save(patch.settings).map(saved),
            SettingsOperation::Prompt(kind, prompt) => {
                let kind = match kind {
                    echo_screen_server::PromptKind::Voice => PromptKind::Voice,
                    echo_screen_server::PromptKind::Runner => PromptKind::Runner,
                };
                self.store.save_prompt(kind, &prompt.text).map(|()| {
                    match kind {
                        PromptKind::Voice => self.prompts.voice = prompt.text,
                        PromptKind::Runner => self.prompts.runner = prompt.text,
                    }
                    saved(false)
                })
            }
        };
        result.unwrap_or_else(|error| error_reply(&error))
    }

    fn select_pack(
        &mut self,
        catalog: echo_screen_server::PackCatalog,
        selection: &str,
        activation: bool,
    ) -> Result<SettingsReply, SettingsError> {
        if !catalog.accepts(selection) {
            return Ok(SettingsReply::InvalidPackSelection);
        }
        let catalog = catalog.with_selection(self.store.overlay.screen_pack());
        let changed = catalog.selection_changes(selection);
        let patch = SettingsOverlay::from_toml_str(&format!("screen_pack='{selection}'"))?;
        if activation {
            if self.store.uncertain {
                return Err(SettingsError::Unavailable);
            }
            match self.persist_with(&patch, SettingsStore::save_confirmed) {
                Err(SettingsError::Durability) => return Ok(SettingsReply::PackActivationUncertain),
                result => {
                    result?;
                }
            }
        } else {
            self.persist(&patch)?;
        }
        Ok(SettingsReply::PackSaved(
            save_result(self.restart_pending),
            catalog.with_selection(Some(selection)),
            changed,
        ))
    }

    fn refresh_pack(
        &mut self,
        catalog: echo_screen_server::PackCatalog,
        snapshot: &echo_screen_server::PackSettings,
    ) -> Result<SettingsReply, SettingsError> {
        let overlay = SettingsOverlay::from_toml_str(snapshot.text())?;
        let effective = overlay.apply_to(&self.store.base)?;
        if !snapshot.is_current(&self.store.home) {
            return Err(SettingsError::Unavailable);
        }
        let catalog = catalog.with_selection(self.store.overlay.screen_pack());
        let changed = catalog.selection_changes(overlay.screen_pack().unwrap_or(echo_screen_server::DEFAULT_PACK));
        // Adopt pending editable values without changing the running config,
        // writing settings, requesting exec or clearing durability uncertainty.
        if overlay.manages_portos() {
            self.permissions.narrow(&effective);
        }
        self.store.overlay = overlay;
        self.store.effective = effective;
        Ok(SettingsReply::PackRefreshed(
            catalog.with_selection(self.store.overlay.screen_pack()),
            changed,
        ))
    }

    fn save(&mut self, fields: SettingsFieldsV1) -> Result<bool, SettingsError> {
        if !fields.is_nonempty() {
            return Err(SettingsError::Prompt("settings: expected an editable field"));
        }
        let voice = fields.voice.unwrap_or_default();
        let agent = fields.agent.unwrap_or_default();
        Self::check_voice(fields.codex.as_ref().map(|codex| codex.voice.as_str()))?;
        let daily_cap = agent
            .daily_request_cap
            .map(|value| value.as_str().parse::<u64>())
            .transpose()
            .map_err(|_| SettingsError::Prompt("agent.daily_request_cap: must fit a TOML integer"))?;
        let patch = SettingsOverlay::from_leaves(
            voice.session_listen_enabled,
            voice.session_listen_seconds,
            daily_cap,
            agent.max_tool_calls,
        );
        self.restart_pending |= self.persist(&patch)?;
        Ok(self.restart_pending)
    }

    fn persist(&mut self, patch: &SettingsOverlay) -> Result<bool, SettingsError> {
        self.persist_with(patch, SettingsStore::save)
    }

    fn persist_with(
        &mut self,
        patch: &SettingsOverlay,
        write: impl FnOnce(&mut SettingsStore, &SettingsOverlay) -> Result<bool, SettingsError>,
    ) -> Result<bool, SettingsError> {
        let saved = write(&mut self.store, patch);
        if matches!(saved, Err(SettingsError::Durability)) {
            self.permissions.fail_closed();
        } else if saved.is_ok() && patch.manages_portos() {
            self.permissions.narrow(self.store.effective());
        }
        saved
    }

    fn snapshot(&self, link_status: LinkStatusV1) -> Result<SettingsSnapshotV1, SettingsError> {
        let config = self.store.effective();
        let daily_request_cap = DailyCapV1::try_from(config.agent.daily_request_cap.to_string())
            .map_err(|_| SettingsError::Prompt("agent.daily_request_cap: cannot represent value"))?;
        Ok(SettingsSnapshotV1 {
            version: SettingsVersionV1,
            settings: SettingsValuesV1 {
                voice: VoiceValuesV1 {
                    session_listen_enabled: config.voice.session_listen_enabled,
                    session_listen_seconds: config.voice.session_listen_seconds,
                },
                codex: CodexPatchV1 {
                    voice: ACCOUNT_VOICE.into(),
                },
                agent: AgentValuesV1 {
                    daily_request_cap,
                    max_tool_calls: self.store.overlay.legacy_tool_cap().unwrap_or(8),
                },
            },
            allowed_voices: vec![ACCOUNT_VOICE.into()],
            prompts: self.prompts.clone(),
            link_status,
            bridge_version: env!("CARGO_PKG_VERSION").into(),
            restart_pending: self.restart_pending,
            warnings: self.warnings.clone(),
        })
    }
}

fn saved(restart_pending: bool) -> SettingsReply {
    SettingsReply::Saved(save_result(restart_pending))
}

fn save_result(restart_pending: bool) -> SaveResultV1 {
    SaveResultV1 {
        version: SettingsVersionV1,
        restart_pending,
    }
}

fn error_reply(error: &SettingsError) -> SettingsReply {
    if matches!(error, SettingsError::RestartUnavailable) {
        return SettingsReply::Unavailable;
    }
    let persistence = matches!(
        error,
        SettingsError::Persistence | SettingsError::Durability | SettingsError::Unavailable
    );
    let error = SettingsErrorV1 {
        version: SettingsVersionV1,
        message: error.to_string(),
    };
    if persistence {
        SettingsReply::Persistence(error)
    } else {
        SettingsReply::Invalid(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_settings::settings_atomic::Stage;
    use echo_config::{AgentTools, HomeConfig, McpAuth, McpServer};
    use std::io::Write as _;

    /// Owner, 2026-12-04: the call speaks with the `ChatGPT` account's voice.
    #[test]
    fn screen_settings_offer_only_the_account_voice() {
        let root = tempfile::tempdir().unwrap();
        let mut base =
            BridgeConfig::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bridge.echo.toml")).unwrap();
        base.home = Some(HomeConfig {
            dir: root.path().join("home"),
            agent_tools: AgentTools::default(),
        });
        let prompts = PromptTextsV1 {
            voice: "Synthetic voice".into(),
            runner: "Synthetic runner".into(),
        };
        let mut host = SettingsHost::open(base, SettingsOverlay::default(), prompts, Vec::new()).unwrap();
        let snapshot = |host: &SettingsHost| host.snapshot(LinkStatusV1::Unconfigured).unwrap();
        let save = |host: &mut SettingsHost, voice: &str| {
            host.save(SettingsFieldsV1 {
                codex: Some(CodexPatchV1 { voice: voice.into() }),
                ..SettingsFieldsV1::default()
            })
            .map_err(|error| error.to_string())
        };
        assert_eq!(snapshot(&host).allowed_voices, ["default"]);
        assert_eq!(snapshot(&host).settings.codex.voice, "default");
        // An older screen's `default` is a no-op save that needs no restart.
        assert_eq!(save(&mut host, "default"), Ok(false));
        for voice in ["cove", "maple", "alloy"] {
            assert_eq!(
                save(&mut host, voice),
                Err("codex.voice: the ChatGPT account's voice applies; only default is accepted".into()),
                "{voice}"
            );
        }
        assert_eq!(snapshot(&host).settings.codex.voice, "default");
        assert!(!snapshot(&host).restart_pending);
    }

    /// Owner, 2026-12-19: Settings show the endpoint following the Port OS link until
    /// a choice is saved; a saved Off stays off while linked, after a reopen too.
    #[test]
    fn settings_show_the_endpoint_following_the_link_until_off_is_saved() {
        let root = tempfile::tempdir().unwrap();
        let mut base =
            BridgeConfig::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bridge.echo.toml")).unwrap();
        base.home = Some(HomeConfig {
            dir: root.path().join("home"),
            agent_tools: AgentTools::default(),
        });
        let prompts = PromptTextsV1 {
            voice: "Synthetic voice".into(),
            runner: "Synthetic runner".into(),
        };
        let open = |overlay| SettingsHost::open(base.clone(), overlay, prompts.clone(), Vec::new()).unwrap();
        let shown = |host: &mut SettingsHost, link| match host
            .transaction(SettingsOperation::SnapshotV2 { include_muse: false }, link)
        {
            SettingsReply::SnapshotV2(snapshot) => snapshot.portos.endpoint_enabled,
            _ => unreachable!("expected a V2 snapshot"),
        };
        let mut host = open(SettingsOverlay::default());
        assert_eq!(shown(&mut host, LinkStatusV1::LinkRequired), Some(false));
        assert_eq!(shown(&mut host, LinkStatusV1::Linked), Some(true));
        let off = serde_json::json!({"version": 2, "settings": {"portos": {"endpoint_enabled": false}}});
        let saved = host.transaction(
            SettingsOperation::SaveV2(serde_json::from_value(off).unwrap()),
            LinkStatusV1::Linked,
        );
        assert!(matches!(saved, SettingsReply::SavedV2(_)));
        let persisted = std::fs::read_to_string(root.path().join("home/settings.toml")).unwrap();
        assert_eq!(persisted, "[portos_endpoint]\nenabled = false\n");
        assert_eq!(shown(&mut host, LinkStatusV1::Linked), Some(false));
        let mut reopened = open(SettingsOverlay::from_toml_str(&persisted).unwrap());
        assert_eq!(shown(&mut reopened, LinkStatusV1::Linked), Some(false));
    }

    #[test]
    fn screen_settings_store_uncertain_portos_save_denies_pending_effects() {
        let root = tempfile::tempdir().unwrap();
        let mut base =
            BridgeConfig::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bridge.echo.toml")).unwrap();
        base.home = Some(HomeConfig {
            dir: root.path().join("home"),
            agent_tools: AgentTools::default(),
        });
        base.mcp.server[0] = McpServer {
            name: "portos".into(),
            url: "https://127.0.0.1/mcp".into(),
            auth: McpAuth::PortosDeviceCode,
            bearer_file: None,
            allow_tools: vec!["control".into(), "endpoint_query".into()],
        };
        let mut host = SettingsHost::open(
            base,
            SettingsOverlay::default(),
            PromptTextsV1 {
                voice: "Synthetic voice".into(),
                runner: "Synthetic runner".into(),
            },
            Vec::new(),
        )
        .unwrap();
        let grant = ["endpoint:read".into(), "message:send".into()];
        assert!(host.permissions().permits("endpoint_query", Some(&grant)));
        let patch = SettingsOverlay::from_toml_str("[mcp]\nscopes=['endpoint:read']").unwrap();
        let err = host
            .persist_with(&patch, |store, patch| {
                store.save_with(patch, |stage| {
                    if stage == Stage::DirectorySync {
                        Err(std::io::Error::other("injected sync failure"))
                    } else {
                        Ok(())
                    }
                })
            })
            .unwrap_err();
        let SettingsReply::PersistenceV2(body) = error_reply_v2(&err) else {
            unreachable!("expected V2 persistence reply");
        };
        assert_eq!(
            body.message,
            "File replaced but durability is uncertain; reload before saving again"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("home/settings.toml")).unwrap(),
            "[mcp]\nscopes = [\"endpoint:read\"]\n"
        );
        assert!(!host.restart_pending);
        assert!(host.permissions().managed());
        assert!(!host.permissions().permits("endpoint_query", Some(&grant)));
        assert!(!host.permissions().permits("control", Some(&grant)));
        writeln!(
            std::io::stdout().lock(),
            "{}; control and endpoint_query denied",
            body.message
        )
        .unwrap();
    }
}
