use super::*;
use crate::bridge_cloud::Cloud;
use echo_codex_embed::{
    CloudEnvironment, CloudError, CloudFuture, CloudTaskDetail, CloudTaskRow, CloudTasks, CreatedCloudTask, DiffCounts,
};
use std::{collections::VecDeque, sync::Mutex};

pub(in super::super) enum Status {
    Read(&'static str),
    WrongId,
    Error,
    Pending,
}

pub(in super::super) struct Reader {
    statuses: Mutex<VecDeque<Status>>,
    pub(in super::super) reads: Mutex<Vec<String>>,
}

impl Reader {
    fn unexpected<T: Send + 'static>(&self) -> CloudFuture<'_, T> {
        self.reads.lock().unwrap().push("unexpected operation".into());
        Box::pin(std::future::ready(Err(CloudError::Unavailable)))
    }
}

impl CloudTasks for Reader {
    fn environments(&self) -> CloudFuture<'_, Vec<CloudEnvironment>> {
        self.unexpected()
    }

    fn start<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> CloudFuture<'a, CreatedCloudTask> {
        self.unexpected()
    }

    fn tasks<'a>(&'a self, _: Option<&'a str>, _: u8) -> CloudFuture<'a, Vec<CloudTaskRow>> {
        self.unexpected()
    }

    fn task<'a>(&'a self, id: &'a str) -> CloudFuture<'a, CloudTaskDetail> {
        self.reads.lock().unwrap().push(id.into());
        match self.statuses.lock().unwrap().pop_front().unwrap() {
            Status::Pending => Box::pin(std::future::pending()),
            Status::Error => Box::pin(std::future::ready(Err(CloudError::NotFound))),
            outcome => Box::pin(std::future::ready(Ok(CloudTaskDetail {
                id: if matches!(outcome, Status::WrongId) {
                    "other_task"
                } else {
                    id
                }
                .into(),
                status: match outcome {
                    Status::Read(status) => status,
                    _ => "ready",
                },
                title: String::new(),
                attempt_status: "pending",
                messages: vec![],
                diff: DiffCounts::default(),
                url: String::new(),
            }))),
        }
    }
}

pub(in super::super) fn reader(outcomes: impl IntoIterator<Item = Status>) -> (Conditions, Arc<Reader>) {
    let fake = Arc::new(Reader {
        statuses: Mutex::new(outcomes.into_iter().collect()),
        reads: Mutex::default(),
    });
    (
        Conditions {
            home: None,
            cloud: Some(Cloud::new(fake.clone(), None)),
            workspace: None,
        },
        fake,
    )
}

#[tokio::test(start_paused = true)]
async fn loop_cloud_waits_for_terminal_task_and_recovers_from_read_errors() {
    let (conditions, fake) = reader([Status::Error, Status::Read("unknown"), Status::Read("ready")]);
    let stops = fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                conditional(&timers, Some(&port), &json!({"source":"cloud_task","task_id":"task_1"})).await["id"],
                "w_1"
            );
            assert_eq!(read_conditions(&timers, &voice, 14).await, 0);
            for (seconds, reads) in [(1, 1), (15, 2)] {
                assert_eq!(read_conditions(&timers, &voice, seconds).await, 1);
                assert!(
                    !inbox
                        .take()
                        .unwrap()
                        .wake
                        .params
                        .as_ref()
                        .is_some_and(|params| params.contains_key("fired"))
                );
                assert_eq!(fake.reads.lock().unwrap().len(), reads);
            }
            advance(Duration::from_secs(15)).await;
            let (id, reading) = timers.start_conditions().pop().unwrap().await.unwrap();
            timers.condition_read(&voice, &id, reading);
            let final_tick = inbox.take().unwrap();
            assert_eq!(final_tick.wake.loop_id.as_ref().unwrap().0, "w_1");
            assert_eq!(
                final_tick.wake.params.as_ref().unwrap()["fired"],
                json!({"taskId":"task_1","status":"ready"})
            );
            final_tick.settle(Settlement::Delivered);
            timers.poll(&voice);
            assert_eq!(port.loop_hold(), None);
            assert_eq!(read_conditions(&timers, &voice, 5).await, 0);
            assert!(!inbox.pending());
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 3]);
    assert_eq!(stops, [("w_1".into(), "condition".into())]);
}

#[tokio::test(start_paused = true)]
async fn loop_condition_in_flight_cannot_outlive_cap() {
    let (conditions, fake) = reader([Status::Pending, Status::Pending]);
    let stops = fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                conditional(&timers, Some(&port), &json!({"source":"cloud_task","task_id":"task_1"})).await["id"],
                "w_1"
            );
            advance(Duration::from_secs(15)).await;
            let mut read = timers.start_conditions().pop().unwrap();
            assert!(futures_util::poll!(&mut read).is_pending());
            advance(Duration::from_secs(14)).await;
            assert!(timers.start_conditions().is_empty());
            advance(Duration::from_secs(1)).await;
            let (id, timed_out) = read.await.unwrap();
            timers.condition_read(&voice, &id, timed_out);
            assert!(!inbox.pending());
            assert!(port.loop_hold().is_some());
            advance(Duration::from_secs(20)).await;
            let mut read = timers.start_conditions().pop().unwrap();
            assert!(futures_util::poll!(&mut read).is_pending());
            advance(Duration::from_secs(10)).await;
            timers.poll(&voice);
            assert_eq!(port.loop_hold(), None);
            assert!(read.await.is_none());
            assert!(timers.start_conditions().is_empty());
            assert!(!inbox.pending());
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 2]);
    assert_eq!(stops, [("w_1".into(), "cap".into())]);
}
