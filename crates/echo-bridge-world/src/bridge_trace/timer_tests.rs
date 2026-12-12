use super::*;
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn ticker_fires_a_timers_deadline_with_no_trace_activity() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let world = trace.world();
    let start = Instant::now();
    world.set_timer_deadline(Some(start + Duration::from_secs(60)));
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::timeout(Duration::from_millis(50), world.timer_due.notified())
        .await
        .unwrap();
    assert_eq!(Instant::now() - start, Duration::from_secs(60));
    assert_eq!(world.timer_ticks().ticks, 1);
    assert_eq!(world.timer_ticks().last, Some(Duration::from_secs(60)));
    assert_eq!(std::fs::read(path).unwrap(), b"");
}

#[tokio::test(start_paused = true)]
async fn ticker_takes_an_earlier_deadline_armed_while_sleeping() {
    let directory = tempfile::tempdir().unwrap();
    let trace = Trace::open(&directory.path().join("trace"), "api_key").unwrap();
    let world = trace.world();
    let start = Instant::now();
    world.set_timer_deadline(Some(start + Duration::from_secs(60)));
    tokio::task::yield_now().await;
    world.set_timer_deadline(Some(start + Duration::from_secs(10)));
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(10)).await;
    tokio::time::timeout(Duration::from_millis(50), world.timer_due.notified())
        .await
        .unwrap();
    assert_eq!(Instant::now() - start, Duration::from_secs(10));
    assert_eq!(world.timer_ticks().ticks, 1);
    assert_eq!(world.timer_ticks().last, Some(Duration::from_secs(10)));
    assert_eq!(world.core_deadline(), None);
}
