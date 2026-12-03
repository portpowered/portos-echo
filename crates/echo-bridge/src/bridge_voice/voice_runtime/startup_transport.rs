use super::*;
use echo_codex::{
    codex_io::LocalProgress,
    codex_protocol::{Message, decode_value},
    codex_rpc::RpcError,
};

pub(super) const CODE: &str = "TEST-CODE";
pub(super) const VERIFY: &str = "https://example.invalid/verify"; // lint-rules: allow-literal fake sign-in URI is displayed only

pub(super) struct Transport {
    backend: Arc<Backend>,
    response: Option<Message>,
    login: Option<Login>,
}

enum Login {
    ForeignCompletion,
    Waiting,
}

impl Transport {
    pub(super) fn new(backend: Arc<Backend>) -> Self {
        Self {
            backend,
            response: None,
            login: None,
        }
    }

    async fn receive(&mut self, request: &Value) -> Result<(), RpcError> {
        let id = &request["id"];
        let response = match request["method"].as_str().unwrap() {
            "account/read" => {
                assert_eq!(request["params"], json!({"refreshToken":false}));
                self.backend.read(id).await
            }
            "thread/realtime/listVoices" => {
                self.backend.voice_catalogs.fetch_add(1, Ordering::SeqCst);
                Some(json!({"id":id,"result":{"voices":{"v3":["maple"]}}}))
            }
            "account/login/start" => {
                assert!(matches!(
                    *self.backend.reply.lock().unwrap(),
                    Reply::SignInWithoutAccount
                ));
                assert_eq!(request["params"], json!({"type":"chatgptDeviceCode"}));
                self.backend.login_requests.fetch_add(1, Ordering::SeqCst);
                self.login = Some(Login::ForeignCompletion);
                Some(
                    json!({"id":id,"result":{"type":"chatgptDeviceCode","loginId":"local-login",
                    "userCode":CODE,"verificationUrl":VERIFY}}),
                )
            }
            method => panic!("unexpected startup method {method}"),
        };
        self.response = response.map(decode_value).transpose()?;
        Ok(())
    }

    async fn completion(&mut self) -> Result<LocalProgress, RpcError> {
        let id = match self.login {
            Some(Login::ForeignCompletion) => {
                self.login = Some(Login::Waiting);
                "foreign-login"
            }
            Some(Login::Waiting) => {
                self.backend.complete_login.notified().await;
                self.login = None;
                "local-login"
            }
            None => return std::future::pending().await,
        };
        let completion = decode_value(json!({"method":"account/login/completed","params":{
            "loginId":id,"success":true
        }}))?;
        Ok(LocalProgress::Received(completion))
    }
}

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                self.receive(request).await?;
                Ok(LocalProgress::Sent)
            } else if let Some(reply) = self.response.take() {
                Ok(LocalProgress::Received(reply))
            } else {
                self.completion().await
            }
        })
    }
}
