//! One bounded HTTPS receipt for a descriptor-backed multipart upload.
mod arguments;
mod file;

use self::arguments::Request;
use crate::bridge_trace::Trace;
use echo_agent_api::{ToolError, ToolResult, ToolSpec};
use reqwest::{Client, Response, multipart::Form};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

pub(crate) const NAME: &str = "upload_file";
pub(crate) const DEADLINE: Duration = Duration::from_secs(60);
const BODY_LIMIT: usize = 16 * 1024;

pub(crate) fn spec() -> ToolSpec {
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
pub(crate) struct Upload {
    home: PathBuf,
    trace: Option<Trace>,
    #[cfg(test)]
    ca: Option<reqwest::Certificate>,
}

impl Upload {
    pub(crate) fn new(home: PathBuf, trace: Option<Trace>) -> Self {
        Self {
            home,
            trace,
            #[cfg(test)]
            ca: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_ca(mut self, ca: reqwest::Certificate) -> Self {
        self.ca = Some(ca);
        self
    }

    pub(crate) async fn call(&self, args: &Value) -> Result<ToolResult, ToolError> {
        let request = Request::parse(args)?;
        let request = request.expose();
        let (home, path) = (self.home.clone(), request.path.clone());
        let (part, bytes) = tokio::task::spawn_blocking(move || file::part(&home, &path))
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
        #[cfg(test)]
        let builder = match &self.ca {
            Some(ca) => builder.add_root_certificate(ca.clone()),
            None => builder,
        };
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
        let body = receipt_body(&mut response, secrets.expose()).await?;
        if let Some(mut trace) = self.trace.clone()
            && let Ok(run) = trace.current_run()
        {
            let _ = trace.record(
                "media.uploaded",
                run.as_deref(),
                json!({
                    "host":request.url.host_str(), "bytes":bytes, "status":status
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

async fn receipt_body(response: &mut Response, secrets: &[String]) -> Result<String, ToolError> {
    // Read enough past the return boundary to catch a reflected value spanning it.
    let limit = BODY_LIMIT + secrets.iter().map(String::len).max().unwrap_or_default();
    let mut body = Vec::new();
    while body.len() < limit {
        let Some(chunk) = response.chunk().await.map_err(|error| http_error(&error))? else {
            break;
        };
        body.extend_from_slice(&chunk[..chunk.len().min(limit - body.len())]);
    }
    Ok(redact_prefix(&body, secrets))
}

fn redact_prefix(body: &[u8], secrets: &[String]) -> String {
    let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&body[..error.valid_up_to()]).unwrap_or_default(),
    };
    let end = text.floor_char_boundary(BODY_LIMIT.min(text.len()));
    let mut hidden = vec![false; end];
    for secret in secrets {
        for (start, _) in text.match_indices(secret).take_while(|(start, _)| *start < end) {
            hidden[start..end.min(start + secret.len())].fill(true);
        }
    }
    text[..end]
        .char_indices()
        .filter_map(|(index, ch)| (!hidden[index]).then_some(ch))
        .collect()
}

#[cfg(test)]
#[test]
fn upload_file_arguments_and_body() {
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
    let secrets = ["fixture-secret".into()];
    let exact = "x".repeat(BODY_LIMIT);
    assert_eq!(redact_prefix(exact.as_bytes(), &secrets), exact);
    let prefix = "x".repeat(BODY_LIMIT - 5);
    assert_eq!(
        redact_prefix(format!("{prefix}fixture-secret").as_bytes(), &secrets),
        prefix
    );
    assert_eq!(
        redact_prefix(format!("{prefix}日本").as_bytes(), &[]),
        format!("{prefix}日")
    );
}
