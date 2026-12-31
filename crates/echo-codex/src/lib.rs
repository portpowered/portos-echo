//! Echo's Codex app-server client. The code lives in portos-rs (ADR 0046):
//! `portos-jsonrpc`, in its Codex dialect, and `portos-codex`. These modules
//! keep Echo's import paths. Only Echo's exec environment id is defined here.
pub use portos_codex::{DynamicTool, ThreadSettings, direct_namespaces, external_sandbox_policy, use_external_sandbox};

/// The id the exec role's environment is registered under in the core. Echo
/// passes it to [`ThreadSettings::with_exec_environment`].
pub const EXEC_ENVIRONMENT_ID: &str = "echo";

/// Bounded JSONL framing.
pub mod codex_codec {
    pub use portos_jsonrpc::encode;

    /// The incremental line decoder, in the Codex dialect.
    pub type Decoder = portos_jsonrpc::Decoder<portos_jsonrpc::Codex>;
}

/// Request admission, correlation and the payload-free error.
pub mod codex_rpc {
    pub use portos_jsonrpc::{Error as RpcError, Limits, RemoteError, ReplyError};

    /// Request bookkeeping, in the Codex dialect.
    pub type RpcState = portos_jsonrpc::RpcState<portos_jsonrpc::Codex>;
}

/// Caller-driven stream and in-process IO.
pub mod codex_io {
    pub use portos_jsonrpc::{LocalFuture, LocalProgress, LocalTransport};

    /// Typed IO over a stream or an in-process transport, in the Codex dialect.
    pub type RpcIo<R, W> = portos_jsonrpc::RpcIo<R, W, portos_jsonrpc::Codex>;
}

/// Selected app-server wire types and Codex-dialect envelope decoding.
pub mod codex_protocol {
    use super::codex_rpc::RpcError;
    pub use portos_codex::protocol::*;
    pub use portos_jsonrpc::{Message, RequestId};

    /// How long a `live_api` call hears no speech before it drops to standby.
    const LIVE_IDLE_SECONDS: u8 = 30;

    /// `thread/realtime/start` parameters for the public Live API (patch 0006), API-key
    /// accounts only. `liveApi` selects that route and holds session fields in the API's own
    /// names. The caller may add `prompt` and `initialItems`, as on a GPT-Live start.
    /// `handoff_image` is the absolute path of an image each hand-off carries while fresh.
    #[must_use]
    pub fn live_api_start(
        thread_id: &str,
        sdp: &str,
        model: &str,
        voice: &str,
        speech_eagerness: &str,
        handoff_image: Option<&str>,
    ) -> serde_json::Value {
        let mut start = serde_json::json!({
            "threadId": thread_id,
            "outputModality": "audio",
            "transport": {"type": "webrtc", "sdp": sdp},
            "version": "v3",
            "model": model,
            "liveApi": {
                "audio": {"output": {"voice": voice}},
                "speech_eagerness": speech_eagerness,
                "wake_policy": {"type": "speech"},
                "idle_timeout_s": LIVE_IDLE_SECONDS,
            },
            "includeStartupContext": false,
            "clientManagedHandoffs": false,
        });
        if let Some(path) = handoff_image {
            start["handoffImagePath"] = path.into();
        }
        start
    }

    /// Decode one serialized Codex envelope.
    ///
    /// # Errors
    /// Returns a payload-free error for malformed or ambiguous envelopes.
    pub fn decode(bytes: &[u8]) -> Result<Message, RpcError> {
        portos_jsonrpc::decode::<portos_jsonrpc::Codex>(bytes)
    }

    /// Project an in-memory Codex envelope into the same request and event types.
    ///
    /// # Errors
    /// Returns a payload-free error for malformed or ambiguous envelopes.
    pub fn decode_value(value: serde_json::Value) -> Result<Message, RpcError> {
        portos_jsonrpc::decode_value::<portos_jsonrpc::Codex>(value)
    }
}

/// MCP connection and `ChatGPT` connector entries and their namespaces.
pub mod codex_connections {
    pub use portos_codex::connections::*;
}

/// One private Codex home and its in-process generations.
pub mod codex_supervisor {
    pub use portos_codex::{
        ExecEnvironment, HomeMode, LocalGeneration, LocalHome, LocalIo, LocalLauncher, ProcessError, Supervisor,
        SupervisorConfig,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_exec_environment_is_registered_as_echo() -> Result<(), serde_json::Error> {
        let settings = ThreadSettings::new(vec![]).with_exec_environment(EXEC_ENVIRONMENT_ID, Some("/home/workspace"));
        assert_eq!(
            serde_json::to_value(settings)?["environments"],
            json!([{"environmentId": "echo", "cwd": "/home/workspace"}])
        );
        Ok(())
    }

    #[test]
    fn a_live_api_start_selects_the_platform_route_and_keeps_the_gpt_live_shape() -> Result<(), serde_json::Error> {
        let start = codex_protocol::live_api_start("thread-local", "v=0\r\n", "gpt-live-1.2", "marin", "medium", None);
        let mut expected = serde_json::to_value(codex_protocol::RealtimeStart::new("thread-local", "v=0\r\n"))?;
        expected["model"] = json!("gpt-live-1.2");
        expected["liveApi"] = json!({
            "audio": {"output": {"voice": "marin"}}, "speech_eagerness": "medium",
            "wake_policy": {"type": "speech"}, "idle_timeout_s": 30
        });
        assert_eq!(start, expected);
        let image = Some("/data/private/vision/latest.jpg");
        let start = codex_protocol::live_api_start("t", "v=0\r\n", "m", "v", "low", image);
        assert_eq!(start["handoffImagePath"], "/data/private/vision/latest.jpg");
        Ok(())
    }

    #[test]
    fn envelopes_are_in_the_codex_dialect() -> Result<(), codex_rpc::RpcError> {
        let reply = codex_protocol::decode(br#"{"id":1,"result":null}"#)?;
        assert!(matches!(reply, codex_protocol::Message::Response { .. }));
        assert_eq!(
            codex_protocol::decode(br#"{"jsonrpc":"2.0","id":1,"result":null}"#).err(),
            Some(codex_rpc::RpcError::Malformed)
        );
        assert_eq!(
            codex_codec::encode(&json!({"id": 1, "method": "initialized"}), 64)?,
            b"{\"id\":1,\"method\":\"initialized\"}\n"
        );
        Ok(())
    }
}
