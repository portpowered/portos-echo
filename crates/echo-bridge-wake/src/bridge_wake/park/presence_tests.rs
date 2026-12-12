use super::*;
use crate::bridge_camera::{
    presence_fixture::{FakeCamera, Input},
    stream::{FrameBus, FrameRequest},
};

const PERIOD: Duration = Duration::from_millis(500);

async fn open(park_camera: bool) -> (Fixture, SessionPort, Arc<FakeCamera>, FrameBus) {
    let camera = FakeCamera::new();
    camera.apply(Input::Open).unwrap();
    let bus = super::super::presence::bus(&camera.clone().own()).unwrap();
    let (fixture, run) = Fixture::open_with(|state| {
        state.presence_camera = Some(bus.clone());
        state.wakes.park_presence_camera = park_camera;
    })
    .await;
    (fixture, run, camera, bus)
}

fn condition(state: &str) -> Value {
    json!({"source":"presence","state":state,"min_absent_seconds":0})
}

async fn watch(fixture: &Fixture, run: &SessionPort, on: Value, timeout_seconds: u32) -> Value {
    fixture
        .tool(
            "watch",
            json!({
                "label":"Return","prompt":"Tell me I am back.","on":on,"timeout_seconds":timeout_seconds
            }),
            Some(run),
        )
        .await
}

async fn start_loop(fixture: &Fixture, run: &SessionPort, until: Value) -> Value {
    fixture
        .tool(
            "start_loop",
            json!({
                "label":"Wait","prompt":"Keep waiting.","every_seconds":15,"until":until
            }),
            Some(run),
        )
        .await
}

async fn tick(fixture: &Fixture) {
    advance(PERIOD).await;
    fixture.timers.poll(&fixture.voice);
}

async fn frame(fixture: &Fixture, camera: &FakeCamera, bus: &FrameBus, input: Input) {
    let mut updates = bus.frame_updates().unwrap();
    let previous = bus.newest(Duration::MAX);
    camera.apply(input).unwrap();
    while bus
        .newest(Duration::MAX)
        .is_none_or(|frame| previous.as_ref().is_some_and(|old| Arc::ptr_eq(old, &frame)))
    {
        updates.changed().await.unwrap();
    }
    tick(fixture).await;
}

async fn absent(fixture: &Fixture, camera: &FakeCamera, bus: &FrameBus) {
    for _ in 0..21 {
        frame(fixture, camera, bus, Input::Flat).await;
    }
}

#[tokio::test(start_paused = true)]
async fn motion_sampler_reads_the_frame_bus() {
    let (fixture, run, camera, bus) = open(true).await;
    assert_eq!(
        watch(&fixture, &run, condition("arrived"), 30).await,
        json!({"id":"w_1","label":"Return","state":"armed"})
    );
    assert_eq!(bus.reader_count(), 1);
    let requests = camera.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].interval, PERIOD);
    assert!(requests[0].frames);
    absent(&fixture, &camera, &bus).await;
    assert_eq!(fixture.rows("watch.fired").len(), 0);
    frame(&fixture, &camera, &bus, Input::Shifted).await;
    assert_eq!(fixture.rows("watch.fired").len(), 0);
    frame(&fixture, &camera, &bus, Input::Flat).await;
    assert_eq!(fixture.rows("watch.fired")[0]["method"], "motion");
    assert_eq!(bus.reader_count(), 0);
    assert!(!camera.streaming());
}

#[tokio::test(start_paused = true)]
async fn shutter_pauses_presence() {
    let (fixture, run, camera, bus) = open(true).await;
    assert_eq!(watch(&fixture, &run, condition("arrived"), 120).await["state"], "armed");
    fixture.park(run);
    let ready = fixture.timers.screen_waiting().unwrap();
    assert_eq!(ready.label, "Waiting: Return");
    absent(&fixture, &camera, &bus).await;
    frame(&fixture, &camera, &bus, Input::Shifted).await;
    for shutter in [Some(Input::Covered), None] {
        if let Some(input) = shutter {
            camera.apply(input).unwrap();
        } else {
            camera.unknown();
        }
        tick(&fixture).await;
        let covered = fixture.timers.screen_waiting().unwrap();
        assert_eq!(covered.label, "Waiting: Return (camera covered)");
        assert_eq!(covered.id.0, ready.id.0);
        assert_eq!(covered.ends_at_ms, ready.ends_at_ms);
        assert_eq!(fixture.listed().await[0]["id"], "w_1");
        assert_eq!(bus.reader_count(), 0);
        assert!(!camera.streaming());
        assert_eq!(fixture.rows("watch.fired"), Vec::<Value>::new());
        camera.apply(Input::Open).unwrap();
        tick(&fixture).await;
        assert_eq!(fixture.timers.screen_waiting().unwrap().label, ready.label);
        for input in [Input::Flat, Input::Shifted, Input::Flat] {
            frame(&fixture, &camera, &bus, input).await;
        }
        assert_eq!(fixture.rows("watch.fired"), Vec::<Value>::new());
    }
    absent(&fixture, &camera, &bus).await;
    frame(&fixture, &camera, &bus, Input::Shifted).await;
    frame(&fixture, &camera, &bus, Input::Flat).await;
    assert_eq!(fixture.rows("watch.fired")[0]["method"], "motion");
    assert!(fixture.timers.take_parked_wake().is_some());
    assert!(fixture.timers.take_parked_wake().is_none());
    assert_eq!(bus.reader_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn camera_released_after_last_watch() {
    let (fixture, run, camera, bus) = open(true).await;
    assert_eq!(watch(&fixture, &run, condition("left"), 30).await["id"], "w_1");
    assert_eq!(start_loop(&fixture, &run, condition("arrived")).await["id"], "w_2");
    let vision = bus.subscribe(Duration::from_secs(1)).unwrap();
    assert_eq!(bus.reader_count(), 2);
    absent(&fixture, &camera, &bus).await;
    assert_eq!(fixture.rows("watch.fired")[0]["id"], "w_1");
    assert_eq!(bus.reader_count(), 2);
    assert_eq!(
        fixture.tool("stop_loop", json!({"id":"w_2"}), Some(&run)).await,
        json!({"stopped":["w_2"]})
    );
    assert_eq!(bus.reader_count(), 1);
    assert_eq!(camera.requests().last().unwrap().interval, Duration::from_secs(1));
    drop(vision);
    assert!(!camera.streaming());
    assert_eq!(watch(&fixture, &run, condition("left"), 30).await["state"], "armed");
    drop(run);
    tick(&fixture).await;
    assert_eq!(bus.reader_count(), 0);
    assert_eq!(fixture.listed().await, Vec::<Value>::new());
    assert_eq!(fixture.rows("watch.fired").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn presence_stops_loop_with_final_facts() {
    let (fixture, run, camera, bus) = open(true).await;
    let mut inbox = CallInbox::new(fixture.voice.live_wakes());
    inbox.bind_run(Some(run.token().clone()));
    assert_eq!(
        start_loop(&fixture, &run, condition("left")).await,
        json!({"id":"w_1","label":"Wait","every":"15 s"})
    );
    absent(&fixture, &camera, &bus).await;
    let wake = inbox.take().unwrap().wake;
    assert_eq!(
        wake.text,
        format!(
            "[Loop w_1 · tick 1 · {}]\nKeep waiting. (tick 1)",
            crate::bridge_wake::cron::TICK_ASK
        )
    );
    assert_eq!(
        wake.params.unwrap()["fired"],
        json!({
            "presence":{"state":"left","method":"motion","absent_seconds":10,"people":null}
        })
    );
    assert_eq!(fixture.rows("loop.stopped")[0]["by"], "condition");
    assert_eq!(bus.reader_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn presence_timeout_ignores_unusable_frames() {
    let (fixture, run, camera, bus) = open(true).await;
    let mut inbox = CallInbox::new(fixture.voice.live_wakes());
    inbox.bind_run(Some(run.token().clone()));
    assert_eq!(watch(&fixture, &run, condition("left"), 15).await["state"], "armed");
    frame(&fixture, &camera, &bus, Input::Flat).await;
    camera.invalid_frame();
    for _ in 0..28 {
        tick(&fixture).await;
        assert_eq!(fixture.rows("watch.fired"), Vec::<Value>::new());
    }
    tick(&fixture).await;
    assert_eq!(
        inbox.take().unwrap().wake.params.unwrap()["fired"],
        json!({"timedOut":true})
    );
    let rows = fixture.rows("watch.fired");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["source"], "presence");
    assert!(rows[0].get("method").is_none());
    assert_eq!(bus.reader_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn presence_parking_respects_camera_policy() {
    let (fixture, run, camera, bus) = open(false).await;
    assert_eq!(watch(&fixture, &run, condition("arrived"), 30).await["state"], "armed");
    assert_eq!(bus.reader_count(), 1);
    fixture.park(run);
    let waiting = fixture.timers.screen_waiting().unwrap();
    assert_eq!(bus.reader_count(), 0);
    assert!(!camera.streaming());
    assert_eq!(fixture.listed().await[0]["id"], "w_1");
    advance(Duration::from_secs(29)).await;
    fixture.timers.poll(&fixture.voice);
    assert_eq!(fixture.timers.screen_waiting().unwrap().ends_at_ms, waiting.ends_at_ms);
    assert_eq!(fixture.rows("watch.fired"), Vec::<Value>::new());
    assert!(fixture.timers.stop_from_screen(&waiting.id));
    assert_eq!(fixture.listed().await, Vec::<Value>::new());
    assert_eq!(camera.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn looking_refused_without_head_model() {
    let (fixture, run, camera, bus) = open(true).await;
    for state in ["looking", "present"] {
        for result in [
            watch(&fixture, &run, condition(state), 120).await,
            start_loop(&fixture, &run, condition(state)).await,
        ] {
            assert_eq!(
                result,
                json!({
                    "error":"unavailable",
                    "reason":"The camera can check arrived and left with motion detection."
                })
            );
        }
    }
    assert_eq!(fixture.listed().await, Vec::<Value>::new());
    assert_eq!(run.loop_hold(), None);
    assert_eq!(bus.reader_count(), 0);
    assert_eq!(camera.requests(), Vec::<FrameRequest>::new());
}

#[tokio::test(start_paused = true)]
async fn presence_argument_and_fixture_validation() {
    let (fixture, run, camera, bus) = open(true).await;
    for value in [Value::Null, json!(-1), json!("30")] {
        let mut on = condition("arrived");
        on["min_absent_seconds"] = value;
        assert_eq!(watch(&fixture, &run, on.clone(), 30).await["error"], "bad_arguments");
        assert_eq!(start_loop(&fixture, &run, on).await["error"], "bad_arguments");
    }
    assert_eq!(fixture.listed().await, Vec::<Value>::new());
    assert_eq!(camera.requests(), Vec::<FrameRequest>::new());
    assert_eq!(bus.reader_count(), 0);
}
