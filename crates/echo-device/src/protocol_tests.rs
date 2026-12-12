use super::*;
use std::cell::{Cell, RefCell};

#[derive(Debug, PartialEq, Eq)]
enum Observation {
    Core(String),
    Frame(Vec<u8>, Vec<u8>, Vec<u8>),
}

struct Fake {
    observations: RefCell<Vec<Observation>>,
    duplex: bool,
    local_wake: bool,
    muted: bool,
    output_muted: Cell<bool>,
    behind: Cell<bool>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            observations: RefCell::default(),
            duplex: true,
            local_wake: true,
            muted: false,
            output_muted: Cell::new(false),
            behind: Cell::new(false),
        }
    }
}

impl Satellite for Fake {
    fn apply(&self, action: Action<'_>) {
        self.record(Observation::Core(format!("{action:?}")));
        if let Action::SetOutputMute(muted) = action {
            self.output_muted.set(muted);
        }
    }

    fn send(&self, kind: &CStr, data: Option<&CStr>, payload: &[u8]) {
        self.record(frame(kind.to_bytes(), data.unwrap_or(c"").to_bytes(), payload));
    }

    fn offer(&self, kind: &CStr, data: Option<&CStr>, payload: &[u8], wait: Duration) -> bool {
        self.record(Observation::Core(format!("Offer({wait:?})")));
        if self.behind.get() {
            return false;
        }
        self.send(kind, data, payload);
        true
    }

    fn hang_up(&self) {
        self.record(Observation::Core("HangUp".into()));
    }

    fn duplex(&self) -> bool {
        self.duplex
    }
    fn local_wake(&self) -> bool {
        self.local_wake
    }
    fn name(&self) -> &CStr {
        c"Lab-Sat"
    }
    fn model(&self) -> &CStr {
        c"Echo Show 8"
    }
    fn wake_word(&self) -> Vec<u8> {
        b"computer en-US".to_vec()
    }
    fn listening(&self) -> bool {
        true
    }
    fn continue_reply(&self) -> bool {
        self.record(Observation::Core("Continue".into()));
        false
    }
    /// The core's refusal stands in as mute; a run it starts calls the
    /// start hook before returning, as `pipeline_start` does.
    fn start_run(&self) -> bool {
        self.record(Observation::Core("StartRun".into()));
        if !self.muted {
            start(self);
        }
        !self.muted
    }
    fn muted(&self) -> bool {
        self.muted
    }
    fn volume(&self) -> i32 {
        40
    }
    fn output_muted(&self) -> bool {
        self.output_muted.get()
    }
}

impl Fake {
    fn record(&self, observation: Observation) {
        self.observations.borrow_mut().push(observation);
    }

    fn accept(&self, kind: &CStr, json: &CStr, payload: &[u8]) {
        handle(self, &Event { kind, json, payload });
    }

    fn assert_actions_raw(&self, expected: &[&str]) {
        let expected: Vec<_> = expected.iter().map(|core| Observation::Core((*core).into())).collect();
        assert_eq!(self.observations.take(), expected);
    }

    fn assert_actions(&self, expected: &[Action<'_>]) {
        let expected: Vec<_> = expected
            .iter()
            .map(|action| Observation::Core(format!("{action:?}")))
            .collect();
        assert_eq!(self.observations.take(), expected);
    }
}

fn frame(kind: &[u8], data: &[u8], payload: &[u8]) -> Observation {
    Observation::Frame(kind.to_vec(), data.to_vec(), payload.to_vec())
}

#[test]
fn connection_and_callbacks_preserve_mute_order_and_speaker_values() {
    let core = Fake {
        muted: true,
        ..Fake::default()
    };
    connected(&core);
    mute(&core, false);
    core.accept(c"hassmic-set-output-mute", c"{\"data\":{\"mute\":true}}", &[]);
    speaker(&core, 77);
    assert_eq!(
        core.observations.take(),
        [
            Observation::Core("Connected".into()),
            Observation::Core("Failsafe(30)".into()),
            Observation::Core("Link(true, false)".into()),
            frame(b"hassmic-mute", br#"{"muted":true}"#, b""),
            frame(b"hassmic-speaker", br#"{"volume":40,"muted":false}"#, b""),
            frame(b"hassmic-mute", br#"{"muted":false}"#, b""),
            Observation::Core("SetOutputMute(true)".into()),
            frame(b"hassmic-speaker", br#"{"volume":40,"muted":true}"#, b""),
            frame(b"hassmic-speaker", br#"{"volume":77,"muted":true}"#, b""),
        ]
    );
}

#[test]
fn capture_info_and_pong_keep_the_fixed_wire_values() {
    let core = Fake::default();
    core.accept(c"describe", c"{}", &[]);
    start(&core);
    audio(&core, b"\x13\x00", 1234, &Behind::new());
    core.accept(c"ping", c"{}", &[]);
    let info = format!(
        concat!(
            r#"{{"asr":[],"tts":[],"handle":[],"intent":[],"wake":[],"mic":[],"snd":[],"satellite":{{"name":"Lab-Sat","#,
            r#""attribution":{{"name":"hassmic","url":""}},"installed":true,"description":"Echo Show 8 with Amazon audio front end","#,
            r#""version":"{}","area":null,"has_vad":false,"active_wake_words":["computer_en-US"],"max_active_wake_words":1,"supports_trigger":true}}}}"#
        ),
        VERSION
    );
    assert_eq!(
        core.observations.take(),
        [
            frame(b"info", info.as_bytes(), b""),
            frame(
                b"run-pipeline",
                br#"{"start_stage":"asr","end_stage":"tts","restart_on_end":false,"wake_word_name":"computer_en-US"}"#,
                b""
            ),
            Observation::Core("Offer(250ms)".into()),
            frame(
                b"audio-chunk",
                br#"{"rate":16000,"width":2,"channels":1,"timestamp":1234}"#,
                b"\x13\x00"
            ),
            frame(b"pong", b"", b""),
        ]
    );
    let remote = Fake {
        local_wake: false,
        ..Fake::default()
    };
    start(&remote);
    assert_eq!(
        remote.observations.take(),
        [frame(
            b"run-pipeline",
            br#"{"start_stage":"wake","end_stage":"tts","restart_on_end":false}"#,
            b""
        ),]
    );
}

/// T1: the client's own run listens at once and its `run-pipeline` carries
/// the id back; a refused or malformed request starts nothing and leaves no
/// id for the next wake word's run.
#[test]
fn a_client_run_echoes_its_request_id_once() {
    let core = Fake::default();
    core.accept(c"hassmic-start-run", c"{\"requestId\":\"run-7\"}", &[]);
    start(&core);
    assert_eq!(
        core.observations.take(),
        [
            Observation::Core("StartRun".into()),
            frame(
                b"run-pipeline",
                br#"{"start_stage":"asr","end_stage":"tts","restart_on_end":false,"requestId":"run-7"}"#,
                b""
            ),
            frame(
                b"run-pipeline",
                br#"{"start_stage":"asr","end_stage":"tts","restart_on_end":false,"wake_word_name":"computer_en-US"}"#,
                b""
            ),
        ]
    );
    let muted = Fake {
        muted: true,
        ..Fake::default()
    };
    muted.accept(c"hassmic-start-run", c"{\"requestId\":\"run-8\"}", &[]);
    muted.accept(c"hassmic-start-run", c"{\"requestId\":\"a\\\"b\"}", &[]);
    muted.accept(c"hassmic-start-run", c"{}", &[]);
    assert_eq!(muted.observations.take(), [Observation::Core("StartRun".into())]);
    let legacy = Fake {
        duplex: false,
        ..Fake::default()
    };
    legacy.accept(c"hassmic-start-run", c"{\"requestId\":\"run-9\"}", &[]);
    assert_eq!(legacy.observations.take(), []);
}

/// T1: the bridge reads the client's own run as hassmic sends it, without a
/// `wake_word_name`, through the decode echo-wyoming's router applies to every
/// control frame. Until the bridge took it, the frame failed that decode and
/// the bridge dropped its link to the device, and with it the run (dev.59 to
/// dev.62).
#[test]
fn the_bridge_reads_a_client_run_as_sent() {
    use echo_contracts::wyoming::{Event, Header, WyomingEvent};
    let core = Fake::default();
    core.accept(c"hassmic-start-run", c"{\"requestId\":\"run-7\"}", &[]);
    let sent = core
        .observations
        .take()
        .into_iter()
        .find_map(|observation| match observation {
            Observation::Frame(kind, data, _) if kind == b"run-pipeline" => Some(data),
            _ => None,
        });
    let header = Header {
        r#type: "run-pipeline".into(),
        data: Some(serde_json::from_slice(&sent.unwrap()).unwrap()),
        data_length: 0,
        payload_length: 0,
    };
    let event = Event {
        header,
        data: None,
        payload: Vec::new(),
    };
    let read = match event.typed() {
        Ok(WyomingEvent::RunPipeline(run)) => Some((run.extra.get("requestId").cloned(), run.wake_word_name)),
        _ => None,
    };
    assert_eq!(read, Some((Some("run-7".into()), String::new())));
}

#[test]
fn controls_validate_existing_placements_and_preserve_run_order() {
    let core = Fake::default();
    core.accept(c"run-satellite", c"{}", &[]);
    core.accept(c"run-satellite", c"{\"data\":{\"hassmic_failsafe_seconds\":2.0}}", &[]);
    core.accept(c"run-satellite", c"{}\n{\"hassmic_failsafe_seconds\":15}", &[]);
    core.accept(c"hassmic-set-volume", c"{}\n{\"volume\":100}", &[]);
    core.accept(c"hassmic-set-volume", c"{\"data\":{\"volume\":101}}", &[]);
    core.accept(c"hassmic-set-output-mute", c"{}\n{\"mute\":1}", &[]);
    core.accept(c"hassmic-set-asp-volume", c"{}\n{\"index\":40}", &[]);
    core.accept(c"hassmic-set-asp-volume", c"{\"data\":{\"index\":0}}", &[]);
    core.accept(c"hassmic-set-asp-volume", c"{}\n{\"index\":101}", &[]);
    core.accept(c"pause-satellite", c"{}", &[]);
    core.accept(c"detection", c"{}", &[]);
    core.accept(c"hassmic-flush", c"{}", &[]);
    core.accept(c"hassmic-end", c"{}", &[]);
    core.assert_actions(&[
        Action::Failsafe(30),
        Action::Link(true, true),
        Action::Link(true, true),
        Action::Failsafe(15),
        Action::Link(true, true),
        Action::SetVolume(100),
        Action::AspIndex(40),
        Action::AspIndex(0),
        Action::Pause,
        Action::Detection,
        Action::Flush,
        Action::End,
    ]);
}

#[test]
fn reply_progress_defaults_and_error_actions_match_the_core_contract() {
    let core = Fake {
        duplex: false,
        ..Fake::default()
    };
    core.accept(c"voice-stopped", c"{}", &[]);
    core.accept(c"transcript", c"{\"text\":\"inline\"}\n{\"text\":\"heard\"}", &[]);
    core.accept(c"synthesize", c"{}", &[]);
    core.accept(c"audio-start", c"{}", &[]);
    core.accept(c"audio-start", c"{}\n{\"rate\":16000,\"channels\":2,\"width\":1}", &[]);
    core.accept(c"audio-chunk", c"{}", b"\x13\x00");
    core.accept(c"audio-stop", c"{}", &[]);
    core.accept(c"error", c"{}\n{\"code\":\"stt-no-text-recognized\"}", &[]);
    core.accept(c"error", c"{\"data\":{\"code\":\"tts-failed\"}}", &[]);
    core.assert_actions(&[
        Action::Progress,
        Action::Thinking,
        Action::Progress,
        Action::Heard(c"heard"),
        Action::MicOff,
        Action::Thinking,
        Action::AudioBegin(22050, 1),
        Action::AudioBegin(16000, 2),
        Action::Progress,
        Action::AudioData(b"\x13\x00"),
        Action::Progress,
        Action::AudioEnd,
        Action::NoSpeech,
        Action::Error,
    ]);
    core.accept(c"hassmic-continue", c"{}", &[]);
    assert_eq!(core.observations.take(), [Observation::Core("Continue".into())]);
}

#[test]
fn microphone_audio_is_dropped_while_the_client_is_behind() {
    let (core, behind) = (Fake::default(), Behind::new());
    core.behind.set(true);
    audio(&core, b"\x01\x00", 100, &behind);
    audio(&core, b"\x02\x00", 150, &behind);
    // The first chunk waits out a burst; while the client stays behind, none waits.
    core.assert_actions_raw(&["Offer(250ms)", "Offer(0ns)"]);
    assert_eq!(
        (
            behind.dropped.load(Ordering::Relaxed),
            behind.since.load(Ordering::Relaxed)
        ),
        (2, 100)
    );
    core.behind.set(false);
    audio(&core, b"\x03\x00", 200, &behind);
    assert_eq!(
        core.observations.take(),
        [
            Observation::Core("Offer(0ns)".into()),
            frame(
                b"audio-chunk",
                br#"{"rate":16000,"width":2,"channels":1,"timestamp":200}"#,
                b"\x03\x00"
            )
        ]
    );
    assert_eq!(behind.dropped.load(Ordering::Relaxed), 0);
}

#[test]
fn a_client_that_reads_nothing_for_five_seconds_is_dropped() {
    let (core, behind) = (Fake::default(), Behind::new());
    core.behind.set(true);
    for timestamp in [1000, 1050, 5999] {
        audio(&core, b"\x01\x00", timestamp, &behind);
    }
    core.assert_actions_raw(&["Offer(250ms)", "Offer(0ns)", "Offer(0ns)"]);
    audio(&core, b"\x01\x00", 6000, &behind);
    core.assert_actions_raw(&["Offer(0ns)", "HangUp"]);
    // Without a client the next chunk has nowhere to go and starts afresh.
    core.behind.set(false);
    audio(&core, b"\x01\x00", 6050, &behind);
    assert_eq!(core.observations.take().len(), 2);
    assert_eq!(behind.dropped.load(Ordering::Relaxed), 0);
}
