use echo_agent_api::ToolError;
use echo_contracts::secret::Secret;
use reqwest::{
    Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) struct Request {
    pub path: String,
    pub url: Url,
    pub raw_url: String,
    pub headers: HeaderMap,
    pub field: String,
}

impl Request {
    pub(super) fn parse(args: &Value) -> Result<Secret<Self>, ToolError> {
        let args = args
            .as_object()
            .filter(|args| {
                args.keys()
                    .all(|key| matches!(key.as_str(), "path" | "upload_url" | "headers" | "field"))
            })
            .ok_or(ToolError::Denied)?;
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .ok_or(ToolError::Denied)?;
        let raw_url = args
            .get("upload_url")
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("https://"))
            .ok_or(ToolError::Denied)?;
        let url = Url::parse(raw_url).map_err(|_| ToolError::Denied)?;
        if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
            return Err(ToolError::Denied);
        }
        let field = args
            .get("field")
            .map_or(Some("file"), Value::as_str)
            .filter(|field| !field.is_empty() && !field.chars().any(char::is_control))
            .ok_or(ToolError::Denied)?;
        Ok(Secret::new(Self {
            path: path.into(),
            url,
            raw_url: raw_url.into(),
            headers: headers(args.get("headers"))?,
            field: field.into(),
        }))
    }

    pub(super) fn reflections(&self) -> Secret<Vec<String>> {
        let mut secrets = BTreeSet::new();
        let mut add = |text: &str| {
            if !text.is_empty() {
                secrets.insert(text.to_owned());
                if let Ok(quoted) = serde_json::to_string(text) {
                    secrets.insert(quoted[1..quoted.len() - 1].to_owned());
                }
            }
        };
        add(&self.raw_url);
        add(self.url.as_str());
        if self.url.path() != "/" {
            add(self.url.path());
        }
        if let Some(query) = self.url.query() {
            add(query);
            for (name, value) in self.url.query_pairs() {
                add(if value.is_empty() { &name } else { &value });
            }
        }
        for value in self.headers.values() {
            if let Ok(text) = std::str::from_utf8(value.as_bytes()) {
                add(text);
                add(text.trim());
            }
        }
        Secret::new(secrets.into_iter().collect())
    }
}

fn headers(value: Option<&Value>) -> Result<HeaderMap, ToolError> {
    let mut headers = HeaderMap::new();
    let Some(value) = value else { return Ok(headers) };
    for (name, value) in value.as_object().ok_or(ToolError::Denied)? {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| ToolError::Denied)?;
        // The URL owns routing, and the client owns multipart framing.
        if matches!(
            name.as_str(),
            "host"
                | "content-type"
                | "content-length"
                | "transfer-encoding"
                | "trailer"
                | "connection"
                | "upgrade"
                | "expect"
                | "proxy-authorization"
                | "proxy-connection"
                | "te"
        ) || headers.contains_key(&name)
        {
            return Err(ToolError::Denied);
        }
        let mut value =
            HeaderValue::from_str(value.as_str().ok_or(ToolError::Denied)?).map_err(|_| ToolError::Denied)?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Ok(headers)
}
