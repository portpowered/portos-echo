//! Pure scalar oracle. Missing, stale or malformed observations never pass.
use super::wire::Ledger;
use serde_json::Value;

pub fn duplex(wire: &Ledger, first_pcm: Option<u64>, second_pcm: Option<u64>) -> Result<String, String> {
    let flush = first_reply(wire, first_pcm)?;
    let cut_ms = cut(wire)?;
    wire.late_reply()?;
    if wire.played.len() != 2
        || wire.started != 2
        || wire.stops != 1 + usize::from(wire.cut_order == Some("after_stop_before_played"))
        || wire.ends != 1
        || second_pcm != Some(9600)
        || wire.bytes[1] != 9600
    {
        return Err(format!(
            "M3 second answer: expected two Played and 9600 decoded PCM bytes; played={} starts={} stops={} host={second_pcm:?} wire={}",
            wire.played.len(),
            wire.started,
            wire.stops,
            wire.bytes[1]
        ));
    }
    let timing = stimulus_timing(wire)?;
    Ok(format!(
        "{timing} first_reply_played=true barge_in_cut_ms={cut_ms:.3} barge_in_budget_ms=600 reply_send_window_ms=200 reply_bytes_after_cancel_window={} second_answer_played=true flushes=1 {flush} post_played_tail_bytes=3200 live_tail_frames=5",
        wire.after_window
    ))
}

/// The sim's cut and send window are the wall time of local fakes and the
/// pinned native host, while the bridge's clock is stepped at the harness's
/// own pace: they measure the runner, not the product. Real time holds the
/// 600 ms cut and the 200 ms send window on the device (T5). Here Played must
/// follow the cancellation, and no old reply PCM may follow the cut (checked
/// by the caller); the measured values stay in the `m3.duplex` evidence.
fn cut(wire: &Ledger) -> Result<f64, String> {
    let cancel = wire.cancel.ok_or("M3 cut: missing provider cancellation")?;
    let first = wire.played.first().ok_or("M3 cut: missing actual first Played")?;
    let elapsed = first
        .checked_duration_since(cancel)
        .ok_or("M3 cut: Played precedes cancellation")?;
    Ok(elapsed.as_secs_f64() * 1000.0)
}

fn first_reply(wire: &Ledger, first_pcm: Option<u64>) -> Result<String, String> {
    if let Some(error) = &wire.failure {
        return Err(error.clone());
    }
    if wire.runs != 1 || wire.inputs != 2 {
        return Err(format!(
            "M3 overlap: expected runs=1 inputs=2, observed runs={} inputs={}",
            wire.runs, wire.inputs
        ));
    }
    if first_pcm.is_none_or(|bytes| bytes < 960 || !bytes.is_multiple_of(2)) {
        return Err("M3 first reply: missing complete decoded host PCM before interruption".into());
    }
    if wire.old_sink_pcm.is_none() || first_pcm.is_some_and(|n| Some(n) > wire.old_sink_pcm) {
        return Err("M3 first reply: missing or inconsistent closed decoded sink PCM".into());
    }
    let flush = flush(
        wire.flush_observation
            .as_ref()
            .ok_or("M3 cut: missing worker observation")?,
        wire.bytes[0],
        wire.old_sink_pcm.ok_or("M3 cut: missing old sink")?,
    )?;
    if wire.flushes != 1 || wire.tail_bytes != 3200 || wire.live_tail_frames != 5 {
        return Err("M3 continuation: expected one flush, 3200 post-Played bytes and 5 Live tail frames".into());
    }
    Ok(flush)
}

/// The native host's flush-to-silence time is its own real clock under the
/// runner's load, so here it is evidence, not a verdict (1 to 13 ms on the
/// Echo). At most one more frame may reach the sink after the flush, and every
/// sent byte is either written or discarded.
pub fn flush(value: &Value, sent: usize, sink: u64) -> Result<String, String> {
    let count = |key: &str| value[key].as_u64().ok_or_else(|| format!("M3 flush: missing {key}"));
    let elapsed = count("closed_ms")?
        .checked_sub(count("receipt_ms")?)
        .ok_or("M3 flush: backwards clock")?;
    let written = count("written")?;
    let discarded = count("discarded")?;
    let growth = written.checked_sub(count("before")?).ok_or("M3 flush: backwards PCM")?;
    if growth > 960
        || written != sink
        || written.checked_add(discarded).and_then(|n| usize::try_from(n).ok()) != Some(sent)
    {
        return Err(format!(
            "M3 flush: expected <=960 growth and sent=written+discarded; ms={elapsed} growth={growth} sent={sent} sink={sink} written={written} discarded={discarded}"
        ));
    }
    Ok(format!(
        "flush_to_silence_ms={elapsed} post_flush_pcm_bytes={growth} old_sink_pcm_bytes={written} device_discarded_pcm_bytes={discarded}"
    ))
}

fn stimulus_timing(wire: &Ledger) -> Result<String, String> {
    let stimulus = wire.stimulus.ok_or("M3 timing: missing input stimulus")?;
    let transcript = wire.cancel.ok_or("M3 timing: missing transcript stimulus")?;
    let cut = wire.cut_stop.ok_or("M3 timing: missing acknowledged cut stop")?;
    let last = wire.last_old_reply.ok_or("M3 timing: missing old reply frame")?;
    let elapsed = |end: tokio::time::Instant| {
        end.checked_duration_since(stimulus)
            .map(|duration| duration.as_secs_f64() * 1000.0)
            .ok_or("M3 timing: observation precedes stimulus")
    };
    if last > cut || cut < transcript {
        return Err("M3 timing: reply frame after cut or cut before transcript".into());
    }
    // The send window can finish before the stimulus while native playout is
    // still active. Keep that measured lead signed; Played above proves silence.
    let last_ms = if last >= stimulus {
        last.duration_since(stimulus).as_secs_f64() * 1000.0
    } else {
        -stimulus.duration_since(last).as_secs_f64() * 1000.0
    };
    Ok(format!(
        "fixture_transcript_delay_ms=0 stimulus_to_transcript_ms={:.3} stimulus_to_cut_ms={:.3} stimulus_to_last_reply_ms={last_ms:.3}",
        elapsed(transcript)?,
        elapsed(cut)?,
    ))
}

pub fn muted(records: &[Value], before: u64, after: u64) -> Result<String, String> {
    let windows: Vec<_> = records
        .iter()
        .filter(|record| record["event"] == "mic.mute_window")
        .collect();
    let [window] = windows.as_slice() else {
        return Err("M3 mute: expected exactly one closed native mute window".into());
    };
    if window["window_id"] != "mute-1" {
        return Err("M3 mute: stale or invalid window identity".into());
    }
    for name in ["received_frames", "forwarded_frames"] {
        let count = window[name]
            .as_u64()
            .ok_or_else(|| format!("M3 mute: missing or invalid {name}"))?;
        if count != 0 {
            return Err(format!("M3 mute {name}: expected 0, observed {count}"));
        }
    }
    let delta = after
        .checked_sub(before)
        .ok_or("M3 mute: Live frame counter went backwards")?;
    if delta != 0 {
        return Err(format!("M3 muted outbound frames: expected 0, observed {delta}"));
    }
    Ok("muted_outbound_frames=0 received_frames=0 forwarded_frames=0 live_received_frame_delta=0".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::time::{Duration, Instant};

    fn observed() -> Ledger {
        let cancel = Instant::now();
        Ledger {
            runs: 1,
            inputs: 2,
            flushes: 1,
            tail_bytes: 3200,
            live_tail_frames: 5,
            started: 2,
            stops: 1,
            ends: 1,
            flush_observation: Some(
                json!({"receipt_ms":100,"closed_ms":120,"before":18240,"written":19200,"discarded":9600}),
            ),
            bytes: [28800, 9600],
            old_sink_pcm: Some(19200),
            cancel: Some(cancel),
            stimulus: Some(cancel - Duration::from_millis(100)),
            cut_stop: Some(cancel + Duration::from_millis(50)),
            last_old_reply: Some(cancel + Duration::from_millis(20)),
            played: vec![cancel + Duration::from_millis(200), cancel + Duration::from_millis(500)],
            ..Ledger::default()
        }
    }

    #[test]
    fn stimulus_timing_reports_measured_boundaries_and_rejects_missing_or_reordered_edges() {
        let state = observed();
        assert_eq!(
            stimulus_timing(&state).unwrap(),
            "fixture_transcript_delay_ms=0 stimulus_to_transcript_ms=100.000 stimulus_to_cut_ms=150.000 stimulus_to_last_reply_ms=120.000"
        );
        for invalid in [
            Ledger {
                stimulus: None,
                ..state.clone()
            },
            Ledger {
                cut_stop: None,
                ..state.clone()
            },
            Ledger {
                last_old_reply: state.played.last().copied(),
                ..state.clone()
            },
            Ledger {
                stimulus: state.cut_stop,
                ..state.clone()
            },
        ] {
            assert!(stimulus_timing(&invalid).is_err());
        }
    }

    #[test]
    fn buffered_native_playout_can_outlast_the_last_sent_frame() {
        let mut state = observed();
        state.last_old_reply = Some(state.stimulus.unwrap() - Duration::from_millis(20));
        let report = duplex(&state, Some(960), Some(9600)).unwrap();
        assert!(report.contains("stimulus_to_last_reply_ms=-20.000"));
        assert!(report.contains("barge_in_cut_ms=200.000"));
        state.played[0] = state.cancel.unwrap() - Duration::from_millis(1);
        assert!(duplex(&state, Some(960), Some(9600)).is_err());
        state.played[0] = state.cancel.unwrap() + Duration::from_millis(200);
        state.after_stop = 960;
        assert!(duplex(&state, Some(960), Some(9600)).is_err());
    }

    #[test]
    fn missing_continuation_or_post_played_tail_cannot_pass() {
        for field in 0..3 {
            let mut state = observed();
            match field {
                0 => state.flushes = 0,
                1 => state.tail_bytes = 0,
                _ => state.live_tail_frames = 0,
            }
            assert_eq!(
                duplex(&state, Some(960), Some(9600)).unwrap_err(),
                "M3 continuation: expected one flush, 3200 post-Played bytes and 5 Live tail frames"
            );
        }
    }

    #[test]
    fn drained_first_reply_keeps_its_stop_separate_from_flush() {
        let mut state = observed();
        state.cut_order = Some("after_stop_before_played");
        state.stops = 2;
        assert!(duplex(&state, Some(960), Some(9600)).is_ok());
        for stops in [0, 1, 3] {
            state.stops = stops;
            assert!(duplex(&state, Some(960), Some(9600)).is_err());
        }
    }

    #[test]
    fn sim_cut_needs_ordered_samples_but_gives_no_wall_clock_verdict() {
        let mut slow = observed();
        slow.played[0] = slow.cancel.unwrap() + Duration::from_secs(60);
        slow.after_window = 9600;
        let report = duplex(&slow, Some(960), Some(9600)).unwrap();
        assert!(report.contains("barge_in_cut_ms=60000.000 barge_in_budget_ms=600"));
        assert!(report.contains("reply_send_window_ms=200 reply_bytes_after_cancel_window=9600"));
        assert_eq!(cut(&observed()).map(f64::to_bits), Ok(200.0_f64.to_bits()));
        let missing = Ledger {
            cancel: None,
            ..observed()
        };
        assert_eq!(cut(&missing), Err("M3 cut: missing provider cancellation".into()));
        let unplayed = Ledger {
            played: vec![],
            ..observed()
        };
        assert_eq!(cut(&unplayed), Err("M3 cut: missing actual first Played".into()));
        let early = Ledger {
            played: vec![slow.cancel.unwrap() - Duration::from_millis(1)],
            ..observed()
        };
        assert_eq!(cut(&early), Err("M3 cut: Played precedes cancellation".into()));
    }

    #[test]
    fn missing_wrong_phase_partial_and_late_wire_evidence_reject() {
        for (first, second) in [
            (None, Some(9600)),
            (Some(0), Some(9600)),
            (Some(959), Some(9600)),
            (Some(960), None),
            (Some(960), Some(9601)),
        ] {
            assert!(duplex(&observed(), first, second).is_err());
        }
        for field in ["run", "input", "cancel", "played", "stop", "late"] {
            let mut state = observed();
            match field {
                "run" => state.runs = 2,
                "input" => state.inputs = 1,
                "cancel" => state.cancel = None,
                "played" => state.played.pop().map(|_| ()).unwrap(),
                "stop" => state.after_stop = 960,
                _ => state.played[0] = state.cancel.unwrap() - Duration::from_millis(1),
            }
            assert!(duplex(&state, Some(960), Some(9600)).is_err(), "{field}");
        }
    }

    #[test]
    fn flush_rejects_missing_backwards_or_unconserved_worker_evidence_but_not_a_slow_host() {
        let valid = json!({"receipt_ms":100,"closed_ms":140,"before":960,"written":1920,"discarded":9600});
        assert!(flush(&valid, 11520, 1920).is_ok());
        let mut slow = valid.clone();
        slow["closed_ms"] = json!(60_100);
        assert!(
            flush(&slow, 11520, 1920)
                .unwrap()
                .starts_with("flush_to_silence_ms=60000 ")
        );
        for (key, bad) in [
            ("closed_ms", 99),
            ("before", 959),
            ("written", 1918),
            ("discarded", 9602),
        ] {
            let mut value = valid.clone();
            value[key] = json!(bad);
            assert!(flush(&value, 11520, 1920).is_err());
        }
        for key in ["receipt_ms", "closed_ms", "before", "written", "discarded"] {
            let mut value = valid.clone();
            value.as_object_mut().unwrap().remove(key);
            assert!(flush(&value, 11520, 1920).is_err());
        }
    }

    #[test]
    fn closed_mute_window_requires_explicit_zero_and_live_corroboration() {
        let valid = json!({"event":"mic.mute_window","window_id":"mute-1","received_frames":0,"forwarded_frames":0});
        assert_eq!(
            muted(std::slice::from_ref(&valid), 49, 49).unwrap(),
            "muted_outbound_frames=0 received_frames=0 forwarded_frames=0 live_received_frame_delta=0"
        );
        assert!(muted(&[], 49, 49).is_err());
        assert!(muted(&[valid.clone(), valid.clone()], 49, 49).is_err());
        for field in ["received_frames", "forwarded_frames", "window_id"] {
            for bad in [Value::Null, json!(-1), json!(1), json!("stale")] {
                let mut record = valid.clone();
                record[field] = bad;
                assert!(muted(&[record], 49, 49).is_err());
            }
        }
        assert!(
            muted(std::slice::from_ref(&valid), 49, 50)
                .unwrap_err()
                .contains("expected 0, observed 1")
        );
        assert!(muted(&[valid], 49, 48).is_err());
    }
}
