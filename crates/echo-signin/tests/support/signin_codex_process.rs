//! Public account adapter with a typed generation and a real private home.
use echo_codex::{
    codex_io::{LocalFuture, LocalProgress, LocalTransport},
    codex_protocol::{Message, decode_value},
    codex_rpc::RpcError,
    codex_supervisor::{LocalGeneration, LocalHome, LocalLauncher, ProcessError, Supervisor, SupervisorConfig},
};
use echo_config::LiveMode;
use echo_signin::{OperatorCommand, signin_codex::execute};
use serde_json::{Value, json};
use std::{collections::VecDeque, error::Error, fs, path::PathBuf, time::Duration};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const AUTH: &[u8] = b"{\"synthetic\":\"local-only\"}\n";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Result<Self> {
        let parent = std::env::temp_dir().join(format!("echo-account-process-{}", std::process::id()));
        fs::create_dir(&parent)?;
        let fixture = Self(parent);
        Ok(fixture)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct AccountLauncher;

impl LocalLauncher for AccountLauncher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        Box::new(AccountGeneration(home))
    }
}

struct AccountGeneration(LocalHome);

impl LocalGeneration for AccountGeneration {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async {
            Ok(Box::new(AccountPeer {
                auth: self.0.path().join("auth.json"),
                messages: VecDeque::new(),
            }) as Box<dyn LocalTransport>)
        })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(std::future::ready(Ok(())))
    }
}

struct AccountPeer {
    auth: PathBuf,
    messages: VecDeque<Message>,
}

impl AccountPeer {
    fn handle(&mut self, request: &Value) -> std::result::Result<(), RpcError> {
        let result = match request["method"].as_str() {
            Some("account/login/start") => {
                assert_eq!(request["params"], json!({"type":"chatgptDeviceCode"}));
                fs::write(&self.auth, AUTH).map_err(|_| RpcError::Disconnected)?;
                json!({"type":"chatgptDeviceCode","loginId":"synthetic-login",
                    "verificationUrl":"http://127.0.0.1:12345/verify","userCode":"TEST-CODE"})
            }
            Some("account/read") => {
                assert_eq!(request["params"], json!({"refreshToken":false}));
                assert_eq!(fs::read(&self.auth).unwrap(), AUTH);
                json!({"account":{"type":"chatgpt","planType":"synthetic"},"requiresOpenaiAuth":true})
            }
            other => panic!("unexpected account method: {other:?}"),
        };
        self.messages
            .push_back(decode_value(json!({"id":request["id"], "result":result}))?);
        if request["method"] == "account/login/start" {
            self.messages.push_back(decode_value(json!({
                "method":"account/login/completed","params":{"loginId":"synthetic-login","success":true}
            }))?);
        }
        Ok(())
    }
}

impl LocalTransport for AccountPeer {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                self.handle(request)?;
                Ok(LocalProgress::Sent)
            } else if let Some(message) = self.messages.pop_front() {
                Ok(LocalProgress::Received(message))
            } else {
                std::future::pending().await
            }
        })
    }
}

#[tokio::test(start_paused = true)]
async fn codex_signin_shutdown_reopen_status_preserves_synthetic_auth() -> Result {
    let fixture = Fixture::new()?;
    let home = fixture.0.join("home");
    let owner = || Supervisor::new_local(SupervisorConfig::new(PathBuf::new(), home.clone()), AccountLauncher);
    let mut supervisor = owner()?;
    supervisor.start().await?;
    let mut output = Vec::new();
    let mut screen = String::new();
    let result = execute(
        supervisor.io()?,
        LiveMode::Chatgpt,
        OperatorCommand::Signin { browser: false },
        &mut output,
        |prompt| {
            screen = prompt.message();
            Ok(())
        },
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await;
    supervisor.shutdown().await?;
    assert!(matches!(supervisor.io(), Err(ProcessError::Unavailable)));
    assert_eq!(result, Ok(()));
    assert_eq!(screen, "code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n");
    assert_eq!(output, format!("{screen}signed in\n").as_bytes());
    assert!(matches!(owner(), Err(ProcessError::PrivateHome)));
    drop(supervisor);
    let before = fs::read(home.join("auth.json"))?;
    let mut reopened = owner()?;
    reopened.start().await?;
    let mut status = Vec::new();
    let result = execute(
        reopened.io()?,
        LiveMode::Chatgpt,
        OperatorCommand::Status,
        &mut status,
        |_| Ok(()),
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await;
    reopened.shutdown().await?;
    assert!(matches!(reopened.io(), Err(ProcessError::Unavailable)));
    assert_eq!(result, Ok(()));
    assert_eq!(status, b"mode: chatgpt\naccount: ****\nexpires: n/a\n");
    assert_eq!(fs::read(home.join("auth.json"))?, before);
    assert_eq!(before, AUTH);
    Ok(())
}
