//! T1: the account voice over an in-memory app-server pipe and a paused clock.
//! Owner, 2026-12-04: only an explicit Settings pick writes the voice.
use super::*;
use echo_codex::codex_rpc::Limits;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

type Io = RpcIo<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;
type Server = BufReader<DuplexStream>;

fn pipe() -> (Io, Server) {
    let (client, server) = tokio::io::duplex(65_536);
    let (reader, writer) = tokio::io::split(client);
    (
        RpcIo::new(reader, writer, Limits::default()).unwrap(),
        BufReader::new(server),
    )
}

/// The voice owner between conversations: serve each queued job in turn.
async fn owner(voice: &AccountVoice, io: &mut Io) {
    loop {
        voice.queued().await.serve(io).await;
    }
}

/// Read one app-server request, check it, and answer it.
async fn answer(server: &mut Server, method: &str, params: Value, reply: Value) {
    let mut line = String::new();
    assert_ne!(server.read_line(&mut line).await.unwrap(), 0);
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["method"], method);
    assert_eq!(request["params"], params);
    let mut reply = reply;
    reply["id"] = request["id"].clone();
    let mut bytes = serde_json::to_vec(&reply).unwrap();
    bytes.push(b'\n');
    server.get_mut().write_all(&bytes).await.unwrap();
}

fn listed() -> Value {
    json!({"result":{"selected":"cove","voices":[{"voice":"cove","name":"Cove"},{"voice":"maple","name":"Maple"}]}})
}

fn refused() -> Value {
    json!({"error":{"code":-32600,"message":"synthetic refusal"}})
}

fn rows(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut row: Value = serde_json::from_str(line).unwrap();
            row.as_object_mut().unwrap().remove("elapsed_ms");
            row
        })
        .collect()
}

fn pair(selected: &str, voices: &[&str]) -> (String, Vec<String>) {
    (
        selected.to_owned(),
        voices.iter().map(|&name| name.to_owned()).collect(),
    )
}

/// The trace of the lazy-read journey: two reads and two writes, voice names only.
fn expected_rows() -> Vec<Value> {
    let with = |event: &str, fields: Value| {
        let mut row = json!({"event":event,"provider_auth_mode":"chatgpt"});
        row.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        row
    };
    vec![
        with("voice_settings.read", json!({"outcome":"ok","listed":2})),
        with("voice_settings.write", json!({"outcome":"ok","voice":"maple"})),
        with(
            "voice_settings.write",
            json!({"outcome":"failed","voice":"cove","reason":"refused"}),
        ),
        with("voice_settings.read", json!({"outcome":"failed","reason":"refused"})),
    ]
}

#[tokio::test(start_paused = true)]
async fn t1_account_voice_reads_lazily_and_writes_only_an_explicit_pick() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let voice = AccountVoice::new(Some(Trace::open(&path, "chatgpt").unwrap()));
    let (mut io, mut server) = pipe();
    // Construction queues nothing; a signed-out snapshot reads nothing.
    assert_eq!(voice.values(), pair("default", &["default"]));
    assert!(voice.state.borrow().job.is_none());
    voice.refresh(false).await;
    assert!(voice.state.borrow().job.is_none());
    let journey = async {
        let read = answer(&mut server, "account/voiceSettings/read", Value::Null, listed());
        tokio::join!(voice.refresh(true), read);
        assert_eq!(voice.values(), pair("cove", &["cove", "maple"]));
        // Fresh, the current voice, an older screen's `default`, an unlisted
        // voice: none of them reaches the app server.
        voice.refresh(true).await;
        assert_eq!(voice.pick("cove", true).await, Ok(()));
        assert_eq!(voice.pick(UNAVAILABLE, true).await, Ok(()));
        assert_eq!(voice.pick("ember", true).await, Err(UNLISTED));
        let write = answer(
            &mut server,
            "account/voiceSettings/write",
            json!({"voice":"maple"}),
            json!({"result":{}}),
        );
        assert_eq!(tokio::join!(voice.pick("maple", true), write).0, Ok(()));
        assert_eq!(voice.values(), pair("maple", &["cove", "maple"]));
        let write = answer(
            &mut server,
            "account/voiceSettings/write",
            json!({"voice":"cove"}),
            refused(),
        );
        assert_eq!(tokio::join!(voice.pick("cove", true), write).0, Err(REFUSED));
        assert_eq!(voice.values().0, "maple");
        // Signed out: the voice is unavailable and a pick reads nothing.
        assert_eq!(voice.pick("cove", false).await, Err(UNREADABLE));
        assert_eq!(voice.values(), pair("default", &["default"]));
        let read = answer(&mut server, "account/voiceSettings/read", Value::Null, refused());
        tokio::join!(voice.refresh(true), read);
        assert_eq!(voice.values(), pair("default", &["default"]));
        let mut line = String::new();
        let quiet = tokio::time::timeout(Duration::from_secs(60), server.read_line(&mut line)).await;
        assert!(quiet.is_err(), "unexpected app-server request: {line}");
    };
    tokio::select! {
        () = owner(&voice, &mut io) => unreachable!(),
        () = journey => (),
    }
    assert_eq!(rows(&path), expected_rows());
}

#[tokio::test(start_paused = true)]
async fn t1_account_voice_waits_for_the_owner_between_conversations() {
    let voice = AccountVoice::new(None);
    voice.state.send_modify(|state| {
        state.listed = Some(Listed {
            selected: "cove".into(),
            voices: vec!["cove".into(), "maple".into()],
        });
    });
    // A snapshot's read glances and never ends a retained call; it keeps the
    // last read when the owner is in a conversation.
    let started = Instant::now();
    let glance = tokio::time::timeout(Duration::from_secs(2), voice.interrupts());
    let ((), interrupted) = tokio::join!(voice.refresh(true), glance);
    assert!(interrupted.is_err());
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    assert_eq!(voice.values().0, "cove");
    // A pick ends a retained call, then gives up untaken after `PICKUP`.
    let started = Instant::now();
    let interrupt = tokio::time::timeout(Duration::from_secs(1), voice.interrupts());
    let (picked, interrupted) = tokio::join!(voice.pick("maple", true), interrupt);
    assert_eq!(picked, Err(IN_CONVERSATION));
    assert!(interrupted.is_ok());
    assert_eq!(started.elapsed(), PICKUP);
    // The withdrawn pick never reaches a late owner.
    assert!(voice.take().is_none());
    assert!(voice.state.borrow().job.is_none());
    assert_eq!(voice.values().0, "cove");
}
