//! T1: the view's newest frame on disk follows its sends, written whole, and
//! goes when the stream stops: at a run's end and at the call's.
use super::{
    vision_tests::{Channel, Source, config},
    *,
};
use tokio::time::sleep_until;

#[tokio::test(start_paused = true)]
async fn t1_vision_keeps_the_newest_sent_frame_on_disk_until_the_stream_stops() {
    let directory = tempfile::tempdir().unwrap();
    let path = latest::at(directory.path());
    assert_eq!(path, directory.path().join("vision").join("latest.jpg"));
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let (look, seen) = watch::channel(Look::Listening);
    let (begun, ms) = (Instant::now(), Duration::from_millis);
    source.push(1);
    let view = spawn_saving(
        source.clone(),
        config(),
        (channel.clone(), seen),
        None,
        Some(path.clone()),
    );
    sleep_until(begun + ms(1)).await;
    assert_eq!(channel.sent().len(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), 1_u64.to_be_bytes());
    source.push(2);
    sleep_until(begun + config().interval + ms(1)).await;
    assert_eq!(channel.sent().len(), 2);
    assert_eq!(std::fs::read(&path).unwrap(), 2_u64.to_be_bytes());
    let names = |dir: &std::path::Path| std::fs::read_dir(dir).unwrap().count();
    assert_eq!(names(&directory.path().join("vision")), 1, "no temporary file stays");
    // The run ends: the stream stops and its frame goes.
    look.send_replace(Look::Idle);
    sleep_until(begun + config().interval + ms(2)).await;
    assert!(!path.exists());
    // The next run sends anew; the call's end removes it again.
    look.send_replace(Look::Listening);
    sleep_until(begun + config().interval + ms(3)).await;
    assert_eq!(std::fs::read(&path).unwrap(), 2_u64.to_be_bytes());
    view.finish().await;
    assert!(!path.exists());
}
