//! Controlled duplex Wyoming peer using the existing M4 wire observer.
use crate::lab_run::sim::m4::wire::{Timing, frame};
use echo_contracts::wyoming::{Event, Header, WyomingEvent, encode};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

type Input = ((bool, Option<Vec<u8>>), oneshot::Sender<Result<(), String>>);

pub(in crate::lab_run::sim::session) struct Satellite {
    pub address: SocketAddr,
    pub observed: watch::Receiver<Timing>,
    capture_requests: Arc<AtomicUsize>,
    /// Count `hassmic-start-run` but open no run, as the Echo did on dev.58.
    deaf: Arc<AtomicBool>,
    /// Requested runs the bridge ended with `hassmic-end`.
    released: Arc<AtomicUsize>,
    inputs: mpsc::Sender<Input>,
    task: JoinHandle<Result<(), String>>,
}

impl Satellite {
    pub async fn bind() -> Result<Self, String> {
        Self::open(false).await
    }

    pub async fn open(audio: bool) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| "duplex: Wyoming bind failed")?;
        let address = listener.local_addr().map_err(|_| "duplex: missing Wyoming address")?;
        let (observe, observed) = watch::channel(Timing::default());
        let (inputs, receive) = mpsc::channel(1);
        let capture_requests = Arc::new(AtomicUsize::new(0));
        let deaf = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicUsize::new(0));
        let requests = (capture_requests.clone(), deaf.clone(), released.clone());
        let task = tokio::spawn(async move {
            let (peer, _) = listener.accept().await.map_err(|_| "duplex: Wyoming accept failed")?;
            serve(peer, receive, observe, audio, requests).await
        });
        Ok(Self {
            address,
            observed,
            capture_requests,
            deaf,
            released,
            inputs,
            task,
        })
    }

    pub async fn speak(&self, wake: bool) -> Result<(), String> {
        self.input(wake, Some(crate::lab_run::sim::m3::fixture())).await
    }

    pub async fn speak_in_capture(&self, pcm: &[u8]) -> Result<(), String> {
        self.input(false, Some(pcm.to_vec())).await
    }

    pub async fn wake(&self) -> Result<(), String> {
        self.input(true, None).await
    }

    /// From now on, answer no capture request.
    pub fn ignore_capture_requests(&self) {
        self.deaf.store(true, Ordering::Relaxed);
    }

    pub fn capture_requests(&self) -> usize {
        self.capture_requests.load(Ordering::Relaxed)
    }

    pub fn released(&self) -> usize {
        self.released.load(Ordering::Relaxed)
    }

    async fn input(&self, wake: bool, pcm: Option<Vec<u8>>) -> Result<(), String> {
        let (sent, received) = oneshot::channel();
        self.inputs
            .send(((wake, pcm), sent))
            .await
            .map_err(|_| "duplex: Wyoming peer ended")?;
        received.await.map_err(|_| "duplex: missing capture receipt")?
    }

    /// Wait until this peer has read `ends` explicit run ends. The bridge
    /// traces `wyoming.run_ended` once it writes the frame, but this peer reads
    /// it on its own task: a trace row alone does not make the wire counts current.
    pub async fn ended(&self, ends: usize) -> Result<(), String> {
        wire_ended(self.observed.clone(), ends).await
    }

    pub async fn close(&mut self) -> Result<(), String> {
        self.task.abort();
        match (&mut self.task).await {
            Ok(result) => result,
            Err(error) if error.is_cancelled() => Ok(()),
            Err(_) => Err("duplex: Wyoming peer failed".into()),
        }
    }
}

impl Drop for Satellite {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The wall-clock bound is only the stage liveness guard; the end is a
/// condition on the observed wire, never a fixed wait.
async fn wire_ended(mut observed: watch::Receiver<Timing>, ends: usize) -> Result<(), String> {
    tokio::time::timeout(
        crate::lab_run::sim::STAGE_LIVENESS,
        observed.wait_for(|timing| timing.explicit_ends() >= ends),
    )
    .await
    .map_err(|_| format!("duplex: Wyoming peer did not record {ends} run ends"))?
    .map(|_| ())
    .map_err(|_| "duplex: Wyoming peer ended before the run end".into())
}

async fn serve(
    peer: TcpStream,
    mut inputs: mpsc::Receiver<Input>,
    observed: watch::Sender<Timing>,
    audio: bool,
    (requests, deaf, released): (Arc<AtomicUsize>, Arc<AtomicBool>, Arc<AtomicUsize>),
) -> Result<(), String> {
    let (mut read, mut write) = peer.into_split();
    let mut timing = Timing::default();
    if audio {
        timing.allow_idle_audio();
    }
    let mut playing = false;
    // hassmic under -D: a run stays open until `hassmic-end`, and while one is
    // open it refuses `hassmic-start-run` (echo-device `start_run`).
    let mut run: Option<bool> = None;
    let started = Instant::now();
    loop {
        let next = frame(&mut read);
        tokio::pin!(next);
        let event = loop {
            tokio::select! {
                result = &mut next => break result?,
                input = inputs.recv() => {
                    let Some((utterance, sent)) = input else { return Ok(()); };
                    if utterance.0 {
                        run = Some(false);
                    }
                    let result = capture(&mut write, &mut timing, started, utterance).await;
                    observed.send_replace(timing.clone());
                    let _ = sent.send(result.clone());
                    result?;
                }
            }
        };
        let Some((_, event)) = event else {
            return Ok(());
        };
        timing.playback(&event, started.elapsed())?;
        match event.header.r#type.as_str() {
            "describe" => {
                send(&mut write, "info", json!({"satellite":{"name":"synthetic"}}), vec![]).await?;
            }
            "audio-start" if playing => return Err("duplex: concurrent speaker streams".into()),
            "audio-start" => playing = true,
            "audio-stop" | "hassmic-flush" if playing => {
                let played = send(&mut write, "played", json!({}), vec![]).await?;
                timing.capture(&played, usize::MAX, started.elapsed())?;
                playing = false;
            }
            "hassmic-end" => {
                if run.take() == Some(true) {
                    released.fetch_add(1, Ordering::Relaxed);
                }
                send(&mut write, "audio-stop", json!({}), vec![]).await?;
            }
            "hassmic-start-run" => {
                if !deaf.load(Ordering::Relaxed) && run.is_none() {
                    open_remote(&mut write, &mut timing, started, &event).await?;
                    run = Some(true);
                }
                requests.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        observed.send_replace(timing.clone());
    }
}

async fn open_remote(
    write: &mut (impl AsyncWrite + Unpin),
    timing: &mut Timing,
    started: Instant,
    event: &Event,
) -> Result<(), String> {
    let Ok(WyomingEvent::Other(_, data)) = event.typed() else {
        return Err("duplex: malformed capture request".into());
    };
    let request = data["requestId"]
        .as_str()
        .ok_or("duplex: missing capture reservation")?;
    let opened = send(
        write,
        "run-pipeline",
        // hassmic's own payload for a requested run: no `wake_word_name`
        // (echo-device `a_client_run_echoes_its_request_id_once`).
        json!({"start_stage":"asr","end_stage":"tts","restart_on_end":false,"requestId":request}),
        vec![],
    )
    .await?;
    timing.capture(&opened, usize::MAX, started.elapsed())?;
    send(
        write,
        "audio-start",
        json!({"rate":16000,"width":2,"channels":1}),
        vec![],
    )
    .await?;
    Ok(())
}

async fn capture(
    write: &mut (impl AsyncWrite + Unpin),
    timing: &mut Timing,
    started: Instant,
    (wake, pcm): (bool, Option<Vec<u8>>),
) -> Result<(), String> {
    let format = json!({"rate":16000,"width":2,"channels":1});
    if wake {
        let event = send(
            write,
            "run-pipeline",
            json!({
                "start_stage":"asr","end_stage":"tts","restart_on_end":false,"wake_word_name":"alexa"
            }),
            vec![],
        )
        .await?;
        timing.capture(&event, usize::MAX, started.elapsed())?;
        send(write, "audio-start", format.clone(), vec![]).await?;
    }
    if let Some(pcm) = pcm {
        for bytes in pcm.chunks(640) {
            let event = send(write, "audio-chunk", format.clone(), bytes.to_vec()).await?;
            timing.capture(&event, usize::MAX, started.elapsed())?;
        }
    }
    Ok(())
}

async fn send(
    write: &mut (impl AsyncWrite + Unpin),
    kind: &str,
    data: Value,
    payload: Vec<u8>,
) -> Result<Event, String> {
    let event = Event {
        header: Header {
            r#type: kind.into(),
            data: Some(data),
            data_length: 0,
            payload_length: payload.len(),
        },
        data: None,
        payload,
    };
    write
        .write_all(&encode(&event))
        .await
        .map_err(|_| "duplex: Wyoming write failed")?;
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn end() -> Event {
        Event {
            header: Header {
                r#type: "hassmic-end".into(),
                data: Some(json!({})),
                data_length: 0,
                payload_length: 0,
            },
            data: None,
            payload: vec![],
        }
    }

    /// The bridge has traced `wyoming.run_ended`; the peer reads the frame later.
    #[tokio::test(start_paused = true)]
    async fn wire_end_waits_for_the_peer_to_record_the_frame() {
        let (observe, observed) = watch::channel(Timing::default());
        let waiter = tokio::spawn(wire_ended(observed, 1));
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        let mut timing = Timing::default();
        timing.playback(&end(), Duration::from_millis(3)).unwrap();
        observe.send_replace(timing);
        assert_eq!(waiter.await.unwrap(), Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn wire_end_names_a_missing_end_at_the_stage_bound() {
        let (_observe, observed) = watch::channel(Timing::default());
        assert_eq!(
            wire_ended(observed, 1).await,
            Err("duplex: Wyoming peer did not record 1 run ends".into())
        );
    }
}
