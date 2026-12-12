//! T1: the tool session's UTC-day budget across generations, and the lifecycle the tool tests observe.
use super::*;

#[tokio::test(start_paused = true)]
async fn tools_daily_budget_survives_generations_interrupts_without_effect_and_resumes_next_day() {
    static DAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(10);
    let budget = ToolBudget::new(1, || Ok(DAY.load(Ordering::SeqCst)));
    let state = Arc::new(HostState::default());
    for (day, early_tool, admitted, calls) in [
        (10, false, true, 1),
        (10, false, false, 1),
        (10, true, false, 1),
        (11, false, true, 2),
        (12, true, true, 3),
    ] {
        DAY.store(day, Ordering::SeqCst);
        assert_eq!(
            budget.check_call(),
            if admitted { Ok(()) } else { Err(Error::Unavailable) }
        );
        let (mut io, mut server) = fixture();
        let (peer, media, _tx) = peer(true, None);
        let client = async {
            let mut call = MediaCall::new(&mut io, peer);
            call.start(&options(), catalog().tools().to_vec(), deadline())
                .await
                .unwrap();
            let host = Host {
                state: state.clone(),
                stalled: false,
                error: false,
            };
            let mut session = ToolSession::new(&mut call, host, catalog(), budget.clone()).unwrap();
            finish(&mut session).await;
            drop(session);
            call.close(deadline()).await.unwrap();
        };
        let remote = daily_turn(&mut server, early_tool, admitted);
        tokio::join!(client, remote);
        assert_eq!(media.closes.load(Ordering::SeqCst), 1);
        assert_eq!(state.calls.lock().unwrap().len(), calls);
    }
}

async fn daily_turn(server: &mut Server, early_tool: bool, admitted: bool) {
    start(server).await;
    if !early_tool {
        turn(server, "turn/started", "turn-1").await;
        if !admitted {
            acknowledge_interrupt(server).await;
        }
    }
    tool(server, json!("daily"), "turn-1", "call-1").await;
    if early_tool {
        if !admitted {
            acknowledge_interrupt(server).await;
        }
        // The late matching notification must not consume admission twice.
        turn(server, "turn/started", "turn-1").await;
    }
    daily_result(server, admitted).await;
    turn(server, "turn/completed", "turn-1").await;
    done(server).await;
    stop(server).await;
}

async fn daily_result(server: &mut Server, admitted: bool) {
    let text = if admitted {
        "{\"text\":\"echo\"}"
    } else {
        "stale or duplicate tool request"
    };
    assert_eq!(
        read(server).await,
        json!({"id":"daily","result":{
            "contentItems":[{"type":"inputText","text":text}],"success":admitted
        }})
    );
    tool(server, json!("repeat"), "turn-1", "call-1").await;
    assert_eq!(
        read(server).await,
        json!({"id":"repeat","result":{
            "contentItems":[{"type":"inputText","text":"stale or duplicate tool request"}],"success":false
        }})
    );
}

// Observe lifecycle after pending work is settled, through the voice boundary.
pub(super) async fn lifecycle<R, W, P, H>(session: &mut ToolSession<'_, '_, R, W, P, H>) -> Vec<(bool, String)>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: MediaPeer,
    H: ToolHost + 'static,
{
    let mut events = Vec::new();
    loop {
        match session.next().await.unwrap().into_parts().0 {
            Some(Event::TurnStarted { thread, turn }) => {
                assert_eq!(thread, "thread-1");
                events.push((true, turn));
            }
            Some(Event::TurnCompleted { thread, turn, .. }) => {
                assert_eq!(thread, "thread-1");
                events.push((false, turn));
            }
            Some(Event::ReplyDone { text }) => {
                assert_eq!(text, "done");
                return events;
            }
            Some(Event::Other) => (),
            _ => unreachable!("unexpected lifecycle event"),
        }
    }
}
