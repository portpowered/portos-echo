//! One bounded HTTPS receipt for a descriptor-backed multipart upload.
mod arguments;
mod file;
mod receipt;

use self::arguments::Request;
use crate::bridge_trace::Trace;
use echo_agent_api::{ToolError, ToolResult, ToolSpec};
use reqwest::{Client, multipart::Form};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

pub const NAME: &str = crate::bridge_trace::UPLOAD_NAME;
pub const DEADLINE: Duration = Duration::from_secs(60);

#[must_use]
pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: "Send a file from the configured media or workspace root to a presigned HTTPS upload URL.".into(),
        input_schema: json!({"type":"object","properties":{
            "path":{"type":"string"},"upload_url":{"type":"string","format":"uri","pattern":"^https://"},
            "headers":{"type":"object","additionalProperties":{"type":"string"}},
            "field":{"type":"string","default":"file"}},
            "required":["path","upload_url"],"additionalProperties":false}),
    }
}

#[derive(Clone)]
pub struct Upload {
    home: PathBuf,
    trace: Option<Trace>,
    #[cfg(any(test, feature = "fake"))]
    ca: Option<reqwest::Certificate>,
}

impl Upload {
    #[must_use]
    pub fn new(home: PathBuf, trace: Option<Trace>) -> Self {
        Self {
            home,
            trace,
            #[cfg(any(test, feature = "fake"))]
            ca: None,
        }
    }

    /// Trust `ca` as well, for a test's local HTTPS origin.
    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn with_ca(mut self, ca: reqwest::Certificate) -> Self {
        self.ca = Some(ca);
        self
    }

    /// # Errors
    /// The arguments are invalid, the file cannot be read, or the upload failed.
    pub async fn call(&self, args: &Value) -> Result<ToolResult, ToolError> {
        let request = Request::parse(args)?;
        let request = request.expose();
        let (home, path) = (self.home.clone(), request.path.clone());
        let (part, mut source) = tokio::task::spawn_blocking(move || file::part(&home, &path))
            .await
            .map_err(|_| ToolError::Transport)??;
        let builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(DEADLINE);
        #[cfg(any(test, feature = "fake"))]
        let builder = match &self.ca {
            Some(ca) => builder.add_root_certificate(ca.clone()),
            None => builder,
        };
        let deadline = tokio::time::Instant::now() + DEADLINE;
        let mut response = builder
            .build()
            .map_err(|_| ToolError::Transport)?
            .post(request.url.clone())
            .headers(request.headers.clone())
            .multipart(Form::new().part(request.field.clone(), part))
            .send()
            .await
            .map_err(|error| http_error(&error))?;
        let status = response.status().as_u16();
        let secrets = request.reflections();
        let body = tokio::time::timeout_at(deadline, receipt::body(&mut response, secrets.expose(), &mut source))
            .await
            .map_err(|_| ToolError::Timeout)??;
        if let Some(mut trace) = self.trace.clone()
            && let Ok(run) = trace.current_run()
        {
            let _ = trace.record(
                "media.uploaded",
                run.as_deref(),
                json!({
                    "host":request.url.host_str(), "bytes":source.length, "status":status
                }),
            );
        }
        Ok(ToolResult {
            content: json!({"status":status, "body":body}),
            is_error: false,
        })
    }
}

fn http_error(error: &reqwest::Error) -> ToolError {
    if error.is_timeout() {
        ToolError::Timeout
    } else {
        ToolError::Transport
    }
}

#[cfg(test)]
#[test]
fn upload_file_arguments() {
    let url = "https://127.0.0.1/upload";
    for args in [
        json!({"path":""}),
        json!({"path":"file","upload_url":url,"field":""}),
        json!({"path":"file","upload_url":url,"headers":{"bad\nname":"x"}}),
        json!({"path":"file","upload_url":url,"headers":{"content-length":"3"}}),
        json!({"path":"file","upload_url":url,"headers":{"x-fixture":17}}),
        json!({"path":"file","upload_url":url,"extra":true}),
    ] {
        assert_eq!(Request::parse(&args).err(), Some(ToolError::Denied));
    }
}
