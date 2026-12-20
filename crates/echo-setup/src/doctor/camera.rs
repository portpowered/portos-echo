//! The doctor's camera check. The running bridge takes one still and a short
//! stream under the snapshot's rules and answers the shutter state, the camera
//! the app opened, sizes and timings; the images never leave the Echo. A closed
//! shutter is the user's choice, so it warns instead of failing; so does mute
//! on a model whose mute button also cuts the camera (docs/devices.md).
use super::Verdict;
use crate::{Failure, adb::Adb, setup::InstalledConnection};
use serde_json::{Value, json};
use tokio::time::Instant;

pub(super) const FIX: &str = "Check the Echo's camera, then run doctor again.";
const SHUTTERED: &str =
    "The camera shutter is closed: snapshots are refused until it is opened. Slide it open to check the camera.";
const MUTED: &str = "Unmute the Echo (mute cuts the camera on this model), then run doctor again.";
const NO_BRIDGE: &str = "Start the installed bridge and its screen: the camera check runs through them.";
const NO_CHECK: &str = "This bridge has no camera check: update the bridge, or check that this Echo has a camera.";

/// Ask the running bridge for its self-check over a forward to the screen.
pub(super) async fn read(adb: &Adb, deadline: Instant) -> crate::Result<Value> {
    let connection = InstalledConnection::selected(adb.clone(), deadline, None, None).await?;
    let forward = connection.forward().await?;
    let result = async {
        let pairing = connection.pairing().await?;
        crate::setup::camera_check(forward.screen_port(), &pairing, deadline).await
    }
    .await;
    forward.close().await.and(result)
}

/// The verdict, its fix and a short line of what was measured.
pub(super) fn judge(read: Result<&Value, &Failure>) -> (Verdict, Option<&'static str>, Option<String>) {
    let report = match read {
        Ok(report) if report["version"] == 1 => report,
        Ok(_) | Err(Failure("setup_camera_check_missing")) => return (Verdict::Failed, Some(NO_CHECK), None),
        Err(_) => return (Verdict::Failed, Some(NO_BRIDGE), None),
    };
    let detail = Some(detail(report));
    match (report["verdict"].as_str(), report["reason"].as_str()) {
        (Some("ok"), _) => (Verdict::Passed, None, detail),
        (Some("shuttered"), _) => (Verdict::Warned, Some(SHUTTERED), detail),
        (Some("muted"), _) => (Verdict::Warned, Some(MUTED), detail),
        (_, reason) => (Verdict::Failed, Some(fix(reason)), detail),
    }
}

fn fix(reason: Option<&str>) -> &'static str {
    match reason {
        Some("no_camera") => "The bridge found no camera: start the Echo screen app, which owns the camera.",
        Some("shutter_unreadable") => {
            "The bridge cannot read the camera shutter switch, so it refuses the camera: check the bridge's input group."
        }
        Some("camera_busy") => "The camera is busy or the bridge is parked: end any call and run doctor again.",
        Some("still_timeout" | "stream_timeout") => {
            "The camera did not deliver a picture in time: restart the Echo screen app and run doctor again."
        }
        Some("still_failed" | "stream_failed") => {
            "The camera refused the capture: restart the Echo screen app and run doctor again."
        }
        _ => FIX,
    }
}

/// `shutter open; camera 0 front legacy; still 1440x1080 118 KB in 2200 ms; stream 2 frames 640x480, first in 900 ms`.
fn detail(report: &Value) -> String {
    let word = |value: &Value| value.as_str().unwrap_or("unknown").to_owned();
    let number = |value: &Value| {
        value
            .as_u64()
            .map_or_else(|| "?".to_owned(), |number| number.to_string())
    };
    let mut parts = vec![format!("shutter {}", word(&report["shutter"]))];
    let camera = &report["camera"];
    if camera.is_object() {
        parts.push(format!(
            "camera {} {} {}",
            word(&camera["camera_id"]),
            word(&camera["facing"]),
            word(&camera["level"])
        ));
    }
    let still = &report["still"];
    parts.push(match still["code"].as_str() {
        Some("OK") => format!(
            "still {}x{} {} B in {} ms",
            number(&still["width"]),
            number(&still["height"]),
            number(&still["jpeg_bytes"]),
            number(&still["ms"])
        ),
        code => format!("still {}", code.unwrap_or("unknown")),
    });
    let stream = &report["stream"];
    parts.push(match stream["first_frame_ms"].as_u64() {
        Some(first) => format!(
            "stream {} frames {}x{}, first in {first} ms",
            number(&stream["frames"]),
            number(&stream["width"]),
            number(&stream["height"])
        ),
        None => format!("stream {}", word(&stream["code"])),
    });
    parts.join("; ")
}

/// The fields doctor's JSON keeps from the bridge's report: numbers and fixed words.
pub(super) fn fields(report: &Value) -> Value {
    json!({
        "verdict": report["verdict"], "reason": report["reason"], "shutter": report["shutter"],
        "camera": report["camera"], "still": report["still"], "stream": report["stream"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(verdict: &str, reason: Option<&str>) -> Value {
        json!({"version":1,"verdict":verdict,"reason":reason,"shutter":"open",
            "camera":{"camera_id":"0","facing":"front","level":"legacy","jpeg_sizes":["1600x1200"]},
            "still":{"code":"OK","width":1440,"height":1080,"jpeg_bytes":120_000,
                "source_width":1600,"source_height":1200,"ms":2200},
            "stream":{"code":"OK","frames":2,"width":640,"height":480,"first_frame_ms":900}})
    }

    #[test]
    fn verdicts_map_to_ok_warn_and_fail_with_fixes() {
        let ok = report("ok", None);
        assert_eq!(
            judge(Ok(&ok)),
            (
                Verdict::Passed,
                None,
                Some(
                    "shutter open; camera 0 front legacy; still 1440x1080 120000 B in 2200 ms; \
                     stream 2 frames 640x480, first in 900 ms"
                        .into()
                )
            )
        );
        let mut closed = report("shuttered", Some("shutter_closed"));
        closed["shutter"] = json!("closed");
        closed["camera"] = Value::Null;
        closed["still"] = json!({"code":"SKIPPED","ms":0});
        closed["stream"] = json!({"code":"SKIPPED","frames":0});
        assert_eq!(
            judge(Ok(&closed)),
            (
                Verdict::Warned,
                Some(SHUTTERED),
                Some("shutter closed; still SKIPPED; stream SKIPPED".into())
            )
        );
        let mut muted = report("muted", Some("muted"));
        muted["camera"] = Value::Null;
        muted["still"] = json!({"code":"CAMERA_MUTED","ms":0});
        muted["stream"] = json!({"code":"SKIPPED","frames":0});
        assert_eq!(
            judge(Ok(&muted)),
            (
                Verdict::Warned,
                Some(MUTED),
                Some("shutter open; still CAMERA_MUTED; stream SKIPPED".into())
            )
        );
        for (verdict, reason) in [
            ("failed", "still_failed"),
            ("timeout", "still_timeout"),
            ("timeout", "stream_timeout"),
            ("failed", "shutter_unreadable"),
            ("failed", "no_camera"),
            ("failed", "camera_busy"),
        ] {
            let (judged, fix_text, _) = judge(Ok(&report(verdict, Some(reason))));
            assert_eq!(
                (judged, fix_text),
                (Verdict::Failed, Some(fix(Some(reason)))),
                "{reason}"
            );
            assert_ne!(fix_text, Some(FIX), "{reason}");
        }
    }

    #[test]
    fn a_bridge_without_the_check_or_unreachable_fails_with_its_own_fix() {
        let missing = Failure("setup_camera_check_missing");
        assert_eq!(judge(Err(&missing)), (Verdict::Failed, Some(NO_CHECK), None));
        let refused = Failure("setup_observation_failed");
        assert_eq!(judge(Err(&refused)), (Verdict::Failed, Some(NO_BRIDGE), None));
        assert_eq!(
            judge(Ok(&json!({"version":2}))),
            (Verdict::Failed, Some(NO_CHECK), None)
        );
    }

    #[test]
    fn doctor_keeps_only_the_report_fields() {
        let mut full = report("ok", None);
        full["extra"] = json!("dropped");
        let kept = fields(&full);
        assert_eq!(kept.as_object().map(serde_json::Map::len), Some(6));
        assert_eq!(kept["still"]["jpeg_bytes"], 120_000);
        assert!(kept.get("extra").is_none());
    }
}
