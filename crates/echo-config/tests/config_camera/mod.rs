use super::MINIMAL;
use echo_config::BridgeConfig;

#[test]
fn camera_base_config_defaults_and_applies_documented_overrides() {
    let parse = |table| BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{table}"));
    let omitted = parse("").unwrap().camera;
    assert_eq!(omitted.enabled, cfg!(target_os = "android"));
    assert_eq!(omitted.id, "0");
    let selected = parse("[camera]\nenabled = true\nid = 'rear camera'").unwrap().camera;
    assert!(selected.enabled);
    assert_eq!(selected.id, "rear camera");
    let disabled = parse("[camera]\nenabled = false").unwrap().camera;
    assert!(!disabled.enabled);
    assert_eq!(disabled.id, "0");
}

#[test]
fn camera_base_config_errors_do_not_expose_rejected_values_or_keys() {
    for (table, message) in [
        (
            "[camera]\nenabled = 'untrusted'",
            "camera.enabled: invalid type or value",
        ),
        ("[camera]\nid = 10", "camera.id: invalid type or value"),
        (
            "[camera]\nid = '  '",
            "camera.id: expected a nonblank camera ID without controls",
        ),
        (
            r#"[camera]
id = "untrusted\nvalue""#,
            "camera.id: expected a nonblank camera ID without controls",
        ),
        ("[camera]\nuntrusted = 'value'", "camera: unknown field"),
    ] {
        assert_eq!(
            BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{table}"))
                .unwrap_err()
                .to_string(),
            message,
        );
    }
}

#[test]
fn vision_config_defaults_off_and_reads_one_rate_as_an_interval() {
    use std::time::Duration;
    let parse = |table| BridgeConfig::from_toml_str_with_warnings(&format!("{MINIMAL}\n{table}"));
    let (omitted, warnings) = parse("").unwrap();
    let omitted = omitted.vision;
    assert_eq!(omitted, echo_config::VisionConfig::default());
    assert!(!omitted.stream && warnings.is_empty());
    // Owner, 2026-12-08: one frame a second, whatever the user's speech.
    assert_eq!(omitted.interval, Duration::from_secs(1));
    assert_eq!((omitted.keep_frames, omitted.max_frame_bytes), (3, 61_440));
    let (set, warnings) =
        parse("[vision]\nstream = true\nfps = 2.0\nkeep_frames = 2\nmax_frame_bytes = 32768").unwrap();
    assert!(set.vision.stream && warnings.is_empty());
    assert_eq!(set.vision.interval, Duration::from_millis(500));
    assert_eq!((set.vision.keep_frames, set.vision.max_frame_bytes), (2, 32_768));
    // An older file with the retired speech rates still loads; they change nothing.
    let (old, warnings) = parse("[vision]\nstream = true\nfps_speaking = 2.0\nfps_idle = 0.33").unwrap();
    assert_eq!(old.vision.interval, Duration::from_secs(1));
    let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
    assert_eq!(
        warnings,
        [
            "vision.fps_speaking: deprecated and ignored; vision.fps sets the one rate",
            "vision.fps_idle: deprecated and ignored; vision.fps sets the one rate",
        ]
    );
}

#[test]
fn vision_config_refuses_out_of_range_values_without_echoing_them() {
    for (table, message) in [
        (
            "[vision]\nfps = 11.0",
            "vision.fps: expected frames per second from 1/60 to 10",
        ),
        (
            "[vision]\nfps = 0.0",
            "vision.fps: expected frames per second from 1/60 to 10",
        ),
        ("[vision]\nfps = 'fast'", "vision.fps: invalid type or value"),
        (
            "[vision]\nkeep_frames = 0",
            "vision.keep_frames: expected 1 to 10 frames",
        ),
        (
            "[vision]\nmax_frame_bytes = 1024",
            "vision.max_frame_bytes: expected 4096 to 262144 bytes",
        ),
        ("[vision]\nuntrusted = 'value'", "vision: unknown field"),
    ] {
        assert_eq!(
            BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{table}"))
                .unwrap_err()
                .to_string(),
            message,
        );
    }
}
