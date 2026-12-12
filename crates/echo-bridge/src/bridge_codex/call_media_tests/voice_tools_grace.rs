//! T1: the app-server reply and next dispatch do not wait for expired work.
use super::*;
use crate::{
    bridge_codex::{
        MuseTool, SessionWiring,
        call_tools::{HeldMuse, MUSE_BACKEND},
    },
    bridge_muse::Muse,
    bridge_trace::Trace,
    bridge_voice::VoicePort,
    bridge_world::Controller,
};
use std::{path::Path, task::Poll, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, DuplexStream, ReadHalf, WriteHalf},
    sync::{mpsc, watch},
    time::Instant,
};

type Session<'p, 'a> = ToolSession<'p, 'a, ReadHalf<DuplexStream>, WriteHalf<DuplexStream>, Controlled, Host>;

#[tokio::test(start_paused = true)]
async fn cancelled_tool_call_is_answered_once_after_grace_with_no_settle() {
    for mouth_wake in [false, true] {
        cancelled_tool_call_grace(mouth_wake, None).await;
    }
    let muse = Arc::new(HeldMuse::default());
    MUSE_BACKEND
        .scope(muse.clone(), cancelled_tool_call_grace(false, Some(&muse)))
        .await;
}

async fn cancelled_tool_call_grace(mouth_wake: bool, muse: Option<&HeldMuse>) {
    let (mut io, mut server) = fixture();
    let (peer, _, _tx) = peer(true, None);
    let mut call = MediaCall::new(&mut io, peer);
    let options = options();
    let catalog = catalog_with_local(muse.map(|_| crate::bridge_muse::tool_spec()).into_iter().collect());
    let (started, _) = tokio::join!(
        call.start(&options, catalog.tools().to_vec(), deadline()),
        start(&mut server)
    );
    started.unwrap();
    let state = Arc::new(HostState::default());
    let host = Host {
        state: state.clone(),
        stalled: false,
        error: false,
    };
    let budget = budget();
    let mouth_world = mouth_wake.then(|| budget.world());
    let mut session = ToolSession::new(&mut call, host, catalog, budget).unwrap();
    let root = tempfile::tempdir().unwrap();
    if muse.is_some() {
        session = wire_muse(session, root.path());
    }
    start_slow_tool(&mut session, &mut server, &state, muse).await;
    turn(&mut server, "turn/completed", "turn-1").await;
    assert_other(&mut session).await;
    drive_deadline(&mut session, &mut server, mouth_world).await;
    assert_grace_reply(&mut session, &mut server).await;
    assert_slot_reusable(&mut session, &mut server, &state, muse).await;
    drop(session);
    let (closed, ()) = tokio::join!(call.close(deadline()), stop(&mut server));
    closed.unwrap();
}

fn wire_muse<'p, 'a>(session: Session<'p, 'a>, root: &Path) -> Session<'p, 'a> {
    let trace = Trace::open(&root.join("trace"), "api_key").unwrap();
    trace.tool_run(Some("run-1")).unwrap();
    let backend = Arc::new(Muse::start(root, None, None));
    let mut session = session.wired(SessionWiring {
        requests: mpsc::channel(1).1,
        run: watch::channel(None).0,
        skills_enabled: false,
        muse: Some(MuseTool::new(backend, trace, None)),
        screen: None,
        connections: None,
    });
    session
        .start_muse_run(Instant::now() + Duration::from_secs(60))
        .unwrap();
    session
}

async fn start_slow_tool(
    session: &mut Session<'_, '_>,
    server: &mut Server,
    state: &HostState,
    muse: Option<&HeldMuse>,
) {
    turn(server, "turn/started", "turn-1").await;
    assert!(matches!(
        session.next().await.unwrap().control_event(),
        Some(Event::TurnStarted { .. })
    ));
    let (tool, arguments) = if muse.is_some() {
        handoff(session, server).await;
        (crate::bridge_muse::TOOL, json!({"request":"synthetic request"}))
    } else {
        ("test_echo", json!({"text":"stall"}))
    };
    write(
        server,
        json!({"id":"slow","method":"item/tool/call","params":{
            "threadId":"thread-1","turnId":"turn-1","callId":"call-1","tool":tool,"arguments":arguments
        }}),
    )
    .await;
    assert_other(session).await;
    assert!(poll_once(session.next()).await.is_pending());
    if let Some(muse) = muse {
        assert_muse_submission(muse);
    } else {
        assert_eq!(state.calls.lock().unwrap().len(), 1);
        session.hold_work_for_fixture();
    }
}

async fn handoff(session: &mut Session<'_, '_>, server: &mut Server) {
    notification(
        server,
        "thread/realtime/itemAdded",
        json!({
            "threadId":"thread-1","item":{"type":"handoff_request","handoff_id":"handoff-1"}
        }),
    )
    .await;
    assert!(matches!(session.next().await.unwrap().control_event(),
        Some(Event::ReplyHandoff(id)) if id.to_string() == "handoff-1"));
}

fn assert_muse_submission(muse: &HeldMuse) {
    assert_eq!(
        *muse.submissions.lock().unwrap(),
        vec![echo_agent_api::Task {
            delegation_id: echo_contracts::ids::DelegationId::new("handoff-1").unwrap(),
            instructions: "synthetic request".into(),
            context: Value::Null,
            deadline_seconds: 60,
            max_tool_calls: 8,
        }]
    );
}

async fn drive_deadline(session: &mut Session<'_, '_>, server: &mut Server, mouth_world: Option<Arc<Controller>>) {
    let cancelled_at = Instant::now();
    tokio::time::advance(Duration::from_millis(1_999)).await;
    assert!(poll_once(session.next()).await.is_pending());
    assert!(poll_once(server.fill_buf()).await.is_pending());
    tokio::time::advance(Duration::from_millis(1)).await;
    if let Some(world) = mouth_world {
        crate::bridge_world::scope(world, None, async {
            let pacer =
                crate::bridge_world::PacerPort::open(0, false, crate::bridge_world::Controller::for_voice_fixture);
            assert_eq!(pacer.mouth_change(), None);
            session.flush_session_answer().await.unwrap();
        })
        .await;
    } else {
        assert_other(session).await;
    }
    assert_eq!(Instant::now() - cancelled_at, Duration::from_secs(2));
}

async fn assert_other(session: &mut Session<'_, '_>) {
    let event = next_ready(session).await;
    assert!(matches!(event.control_event(), Some(Event::Other)));
}

async fn assert_grace_reply(session: &mut Session<'_, '_>, server: &mut Server) {
    let event = next_ready(session).await;
    assert!(matches!(event.control_event(), Some(Event::TurnCompleted { turn, .. }) if turn == "turn-1"));
    assert!(poll_once(session.next()).await.is_pending());
    assert_eq!(
        read(server).await,
        json!({"id":"slow","result":{"contentItems":[{"type":"inputText","text":"tool request cancelled"}],"success":false}})
    );
    assert!(poll_once(server.fill_buf()).await.is_pending());
}

async fn next_ready(session: &mut Session<'_, '_>) -> MediaEvent {
    match poll_once(session.next()).await {
        Poll::Ready(result) => Some(result),
        Poll::Pending => None,
    }
    .expect("the cancelled tool must let the session advance")
    .unwrap()
}

async fn assert_slot_reusable(
    session: &mut Session<'_, '_>,
    server: &mut Server,
    state: &HostState,
    muse: Option<&HeldMuse>,
) {
    assert_next_result(session, server).await;
    assert_eq!(state.calls.lock().unwrap().len(), 2 - usize::from(muse.is_some()));
    if let Some(muse) = muse {
        assert_muse_cleanup_is_joined(session, muse).await;
        assert!(poll_once(session.next()).await.is_pending());
        assert!(poll_once(server.fill_buf()).await.is_pending());
    }
}

async fn assert_next_result(session: &mut Session<'_, '_>, server: &mut Server) {
    turn(server, "turn/started", "turn-2").await;
    tool(server, json!("next"), "turn-2", "call-2").await;
    let remote = async {
        assert_eq!(
            read(server).await,
            json!({"id":"next","result":{"contentItems":[{"type":"inputText","text":"{\"text\":\"echo\"}"}],"success":true}})
        );
        done(server).await;
    };
    tokio::join!(finish(session), remote);
}

async fn assert_muse_cleanup_is_joined(session: &mut Session<'_, '_>, muse: &HeldMuse) {
    let mut release_run = std::pin::pin!(session.finish_muse_run());
    assert!(poll_once(release_run.as_mut()).await.is_pending());
    assert_eq!(*muse.cancellations.lock().unwrap(), vec![]);
    muse.receipt.notify_one();
    assert!(poll_once(release_run.as_mut()).await.is_pending());
    muse.release.notify_one();
    release_run.await.unwrap();
    assert_eq!(
        *muse.cancellations.lock().unwrap(),
        vec![echo_contracts::ids::TaskId::new("held-task").unwrap()]
    );
}

async fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await
}
