//! Authenticate once before handing the single embedded generation to voice work.
use crate::{
    Error,
    bridge_operator::{HostOptions, codex_host},
};
use echo_codex::codex_supervisor::{LocalIo, Supervisor};
use echo_config::{CodexConfig, LiveMode};
use echo_contracts::secret::Secret;
use echo_signin::signin_codex::{self, AccountError};
use tokio::time::{Instant, timeout_at};
mod connections;
pub(super) use connections::thread_settings;

pub(super) fn declare_imagegen(params: &mut serde_json::Value, config: Option<&echo_config::BridgeConfig>) {
    if config.is_some_and(|config| config.live.mode == LiveMode::Chatgpt)
        && let Some(names) = params["config"]["features.code_mode.direct_only_tool_namespaces"].as_array_mut()
        && !names.iter().any(|name| name == "image_gen")
    {
        names.push("image_gen".into());
    }
}

#[cfg(all(test, target_os = "linux"))]
tokio::task_local! {
    pub(crate) static TEST_LAUNCHER: Box<
        dyn Fn(echo_codex::codex_supervisor::SupervisorConfig) -> Result<Supervisor, echo_codex::codex_supervisor::ProcessError>
            + Send
            + Sync,
    >;
}

/// The generation launch for `HostOptions`: the bridge's own tests start the fake
/// `TEST_LAUNCHER` scopes; everything else starts the embedded Codex.
#[cfg_attr(
    all(test, target_os = "linux"),
    expect(clippy::unnecessary_wraps, reason = "production builds answer None")
)]
pub(crate) fn launch() -> Option<codex_host::Launch> {
    #[cfg(all(test, target_os = "linux"))]
    {
        Some(|config| TEST_LAUNCHER.try_with(|launch| launch(config)).ok())
    }
    #[cfg(not(all(test, target_os = "linux")))]
    {
        None
    }
}

/// Run one authenticated session with exclusive initialized process IO.
/// The caller owns screen/readiness publication, calls and media cleanup inside
/// `session`. It must not publish Connected merely because account admission
/// succeeded. No legacy credential discovery, HTTP call or automatic restart.
///
/// # Errors
/// Admission failures never invoke `session`. Cancellation, callback failure
/// and normal completion all await shutdown before releasing the home.
/// The absolute deadline covers initialization and authentication, not the
/// admitted session's lifetime. A nominated key is used only in API-key mode.
pub async fn with_host<T>(
    config: &CodexConfig,
    mode: LiveMode,
    api_key: Option<&Secret<String>>,
    deadline: Instant,
    cancelled: impl std::future::Future<Output = ()>,
    session: impl AsyncFnOnce(&mut LocalIo) -> Result<T, Error>,
) -> Result<T, Error> {
    with_host_options(
        HostOptions {
            config,
            mode,
            credential_source: None,
            api_key,
            routes: None,
            deadline,
            launch: launch(),
        },
        cancelled,
        session,
    )
    .await
}

/// Authenticate with optional process-local fake routing.
/// # Errors
/// The same admission, session and cleanup errors as `with_host`.
pub async fn with_host_options<T>(
    options: HostOptions<'_>,
    cancelled: impl std::future::Future<Output = ()>,
    session: impl AsyncFnOnce(&mut LocalIo) -> Result<T, Error>,
) -> Result<T, Error> {
    let HostOptions {
        config,
        mode,
        credential_source,
        api_key,
        routes,
        deadline,
        launch,
    } = options;
    tokio::pin!(cancelled);
    let supervisor = tokio::select! {
        biased;
        () = &mut cancelled => return Err(Error::Control),
        result = timeout_at(deadline, async {
            if Instant::now() >= deadline { return Err(Error::Deadline); }
            codex_host::routed_supervisor(config, mode, credential_source, routes, launch)
        }) => {
            result.map_err(|_| Error::Deadline)??
        },
    };
    with_supervisor(supervisor, mode, api_key, deadline, cancelled, session).await
}

async fn with_supervisor<T>(
    supervisor: Supervisor,
    mode: LiveMode,
    api_key: Option<&Secret<String>>,
    deadline: Instant,
    cancelled: impl std::future::Future<Output = ()>,
    session: impl AsyncFnOnce(&mut LocalIo) -> Result<T, Error>,
) -> Result<T, Error> {
    codex_host::run(supervisor, cancelled, deadline, async |supervisor| {
        let account = admit(supervisor, mode, api_key, deadline).await?;
        crate::bridge_settings::openai_account::observed(account);
        account.map_err(account_error)?;
        crate::bridge_state::admitted();
        session(supervisor.io().map_err(codex_host::process_error)?).await
    })
    .await
}

/// Read the account once. When `ChatGPT` admission fails with authorization and a
/// last-good `auth.json` differs from the live one, put it back, restart the
/// app server so it reads it, and read the account once more. Only a failed
/// retry falls through to the relink flow.
async fn admit(
    supervisor: &mut Supervisor,
    mode: LiveMode,
    api_key: Option<&Secret<String>>,
    deadline: Instant,
) -> Result<Result<(), AccountError>, Error> {
    let io = supervisor.io().map_err(codex_host::process_error)?;
    let account = timeout_at(deadline, signin_codex::authenticate(io, mode, api_key))
        .await
        .map_err(|_| Error::Deadline)?;
    let rejected = account.is_err_and(|error| account_error(error) == Error::Authorization);
    let Some(attempt) = rejected.then(crate::bridge_state::chatgpt_auth).flatten() else {
        return Ok(account);
    };
    let retried = async {
        timeout_at(deadline, supervisor.restart()).await.ok()?.ok()?;
        let io = supervisor.io().ok()?;
        timeout_at(deadline, signin_codex::authenticate(io, mode, api_key))
            .await
            .ok()
    }
    .await;
    attempt.settle(retried.is_some_and(|retried| retried.is_ok()), None);
    Ok(match retried {
        Some(Ok(())) => Ok(()),
        _ => account,
    })
}

fn account_error(error: AccountError) -> Error {
    match error {
        AccountError::Deadline => Error::Deadline,
        AccountError::Transport => Error::Unavailable,
        _ => Error::Authorization,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_codex::{
        codex_io::{LocalFuture, LocalProgress, LocalTransport},
        codex_protocol::{Message, decode_value},
        codex_rpc::RpcError,
        codex_supervisor::{HomeMode, LocalGeneration, LocalHome, LocalLauncher, ProcessError, SupervisorConfig},
    };
    use serde_json::{Value, json};
    use std::path::Path;
    use std::{collections::VecDeque, time::Duration};
    use tokio::sync::mpsc;

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Started,
        Request(String),
        Joined,
    }

    #[derive(Clone)]
    struct Launcher {
        account: Option<&'static str>,
        blocked: Option<&'static str>,
        events: mpsc::UnboundedSender<Event>,
    }

    impl LocalLauncher for Launcher {
        fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
            self.events.send(Event::Started).unwrap();
            Box::new(Generation {
                _home: home,
                launcher: self.clone(),
            })
        }
    }

    struct Generation {
        _home: LocalHome,
        launcher: Launcher,
    }

    impl LocalGeneration for Generation {
        fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
            Box::pin(async {
                if self.launcher.blocked == Some("initialize") {
                    std::future::pending::<()>().await;
                }
                Ok(Box::new(Transport {
                    launcher: self.launcher.clone(),
                    replies: VecDeque::new(),
                }) as Box<dyn LocalTransport>)
            })
        }

        fn shutdown(&mut self) -> LocalFuture<'_, ()> {
            Box::pin(async {
                tokio::task::yield_now().await;
                self.launcher.events.send(Event::Joined).unwrap();
                Ok(())
            })
        }
    }

    struct Transport {
        launcher: Launcher,
        replies: VecDeque<Message>,
    }

    impl LocalTransport for Transport {
        fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
            Box::pin(async move {
                let Some(request) = outgoing else {
                    return match self.replies.pop_front() {
                        Some(reply) => Ok(LocalProgress::Received(reply)),
                        None => std::future::pending().await,
                    };
                };
                let method = request["method"].as_str().unwrap();
                self.launcher.events.send(Event::Request(method.into())).unwrap();
                if self.launcher.blocked == Some(method) {
                    return std::future::pending().await;
                }
                if method == "account/read" && self.launcher.account == Some("rejected") {
                    self.replies.push_back(decode_value(json!({
                        "id":request["id"], "error":{"code":-32603,"message":"synthetic account refusal"}
                    }))?);
                    return Ok(LocalProgress::Sent);
                }
                let result = match method {
                    "account/login/start" => {
                        assert_eq!(
                            request["params"],
                            json!({"type":"apiKey","apiKey":"synthetic-nominated-key"})
                        );
                        json!({"type":"apiKey"})
                    }
                    "account/read" => {
                        assert_eq!(request["params"], json!({"refreshToken":false}));
                        let account = self
                            .launcher
                            .account
                            .map(|kind| json!({"type":kind,"planType":"synthetic"}));
                        json!({"account":account,"requiresOpenaiAuth":true})
                    }
                    _ => return Err(RpcError::Disconnected),
                };
                self.replies
                    .push_back(decode_value(json!({"id":request["id"],"result":result}))?);
                Ok(LocalProgress::Sent)
            })
        }
    }

    fn owner_config(home: &Path, mode: LiveMode) -> SupervisorConfig {
        let mut config = SupervisorConfig::new(home.to_path_buf());
        config.home_mode = match mode {
            LiveMode::Chatgpt => HomeMode::Chatgpt,
            LiveMode::ApiKey => HomeMode::ApiKey,
        };
        config
    }

    fn owner(
        home: &Path,
        mode: LiveMode,
        account: Option<&'static str>,
        blocked: Option<&'static str>,
    ) -> (Supervisor, mpsc::UnboundedReceiver<Event>) {
        let (events, observed) = mpsc::unbounded_channel();
        let launcher = Launcher {
            account,
            blocked,
            events,
        };
        (
            Supervisor::new_local(owner_config(home, mode), launcher).unwrap(),
            observed,
        )
    }

    fn request(method: &str) -> Event {
        Event::Request(method.to_owned())
    }

    fn assert_exclusive(home: &Path, mode: LiveMode) {
        assert!(matches!(
            LocalHome::reserve(&owner_config(home, mode)),
            Err(ProcessError::PrivateHome)
        ));
    }

    fn assert_events(observed: &mut mpsc::UnboundedReceiver<Event>, expected: impl IntoIterator<Item = Event>) {
        for event in expected {
            assert_eq!(observed.try_recv().unwrap(), event);
        }
        assert_eq!(observed.try_recv(), Err(mpsc::error::TryRecvError::Disconnected));
    }

    #[tokio::test(start_paused = true)]
    async fn codex_host_admission_uses_only_the_requested_account_mode() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        for (mode, key, account, expected) in [
            (LiveMode::ApiKey, true, Some("apiKey"), Ok(())),
            (LiveMode::ApiKey, false, Some("apiKey"), Err(Error::Authorization)),
            (LiveMode::Chatgpt, false, Some("apiKey"), Err(Error::Authorization)),
            (LiveMode::Chatgpt, false, None, Err(Error::Authorization)),
            (LiveMode::Chatgpt, false, Some("rejected"), Err(Error::Authorization)),
            (LiveMode::Chatgpt, false, Some("chatgpt"), Ok(())),
        ] {
            let (supervisor, mut observed) = owner(&home, mode, account, None);
            let key = key.then(|| Secret::new("synthetic-nominated-key".into()));
            let mut admissions = 0;
            let result = with_supervisor(
                supervisor,
                mode,
                key.as_ref(),
                Instant::now() + Duration::from_secs(5),
                std::future::pending(),
                async |io| {
                    admissions += 1;
                    assert_exclusive(&home, mode);
                    let id = io
                        .begin_request("account/read", &json!({"refreshToken":false}))
                        .unwrap();
                    assert_eq!(io.wait_reply(&id).await.unwrap()["account"]["type"], account.unwrap());
                    Ok(())
                },
            )
            .await;
            assert_eq!(result, expected);
            assert_eq!(admissions, usize::from(expected.is_ok()));
            let mut events = vec![Event::Started];
            if key.is_some() {
                events.push(request("account/login/start"));
            }
            if key.is_some() || mode == LiveMode::Chatgpt {
                events.push(request("account/read"));
            }
            if expected.is_ok() {
                events.push(request("account/read"));
            }
            events.push(Event::Joined);
            assert_events(&mut observed, events);
            drop(LocalHome::reserve(&owner_config(&home, mode)).unwrap());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn codex_host_cancels_startup_and_account_wait_before_releasing_ownership() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let mode = LiveMode::Chatgpt;
        for blocked in ["initialize", "account/read"] {
            let (supervisor, mut observed) = owner(&home, mode, Some("chatgpt"), Some(blocked));
            let (cancel, cancelled) = tokio::sync::oneshot::channel();
            let run = with_supervisor(
                supervisor,
                mode,
                None,
                Instant::now() + Duration::from_secs(5),
                async {
                    cancelled.await.unwrap();
                },
                async |_| -> Result<(), Error> { unreachable!("cancelled startup must not admit voice work") },
            );
            let cancel_after_admission_stalls = async {
                assert_eq!(observed.recv().await, Some(Event::Started));
                if blocked == "account/read" {
                    assert_eq!(observed.recv().await, Some(request(blocked)));
                }
                assert_exclusive(&home, mode);
                cancel.send(()).unwrap();
            };
            let (result, ()) = tokio::join!(run, cancel_after_admission_stalls);
            assert_eq!(result, Err(Error::Control));
            assert_events(&mut observed, [Event::Joined]);
            drop(LocalHome::reserve(&owner_config(&home, mode)).unwrap());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn codex_host_joins_failed_and_cancelled_sessions_before_readmission() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let mode = LiveMode::Chatgpt;
        drop(LocalHome::reserve(&owner_config(&home, mode)).unwrap());
        let auth = b"synthetic unchanged auth bytes\n";
        std::fs::write(home.join("auth.json"), auth).unwrap();
        for (session_result, expected) in [
            (Err(Error::Audio), Err(Error::Audio)),
            (Ok(42), Err(Error::Control)),
            (Ok(42), Ok(42)),
        ] {
            let cancel_session = expected == Err(Error::Control);
            let (supervisor, mut observed) = owner(&home, mode, Some("chatgpt"), None);
            let (entered, entering) = tokio::sync::oneshot::channel();
            let result = with_supervisor(
                supervisor,
                mode,
                None,
                Instant::now() + Duration::from_secs(5),
                async {
                    if cancel_session {
                        entering.await.unwrap();
                    } else {
                        std::future::pending::<()>().await;
                    }
                },
                async |_| {
                    entered.send(()).unwrap();
                    if cancel_session {
                        std::future::pending::<()>().await;
                    }
                    session_result
                },
            )
            .await;
            assert_eq!(result, expected);
            assert_events(&mut observed, [Event::Started, request("account/read"), Event::Joined]);
            assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), auth);
        }
    }
}
