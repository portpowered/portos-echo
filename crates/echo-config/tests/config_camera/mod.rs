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
fn vision_config_defaults_off_and_reads_rates_as_intervals() {
    use std::time::Duration;
    let parse = |table| BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{table}"));
    let omitted = parse("").unwrap().vision;
    assert_eq!(omitted, echo_config::VisionConfig::default());
    assert!(!omitted.stream);
    assert_eq!(omitted.speaking_interval, Duration::from_secs(1));
    assert_eq!(omitted.idle_interval.as_millis(), 3_030);
    assert_eq!((omitted.keep_frames, omitted.max_frame_bytes), (3, 61_440));
    let set =
        parse("[vision]\nstream = true\nfps_speaking = 2.0\nfps_idle = 0.5\nkeep_frames = 2\nmax_frame_bytes = 32768")
            .unwrap()
            .vision;
    assert!(set.stream);
    assert_eq!(set.speaking_interval, Duration::from_millis(500));
    assert_eq!(set.idle_interval, Duration::from_secs(2));
    assert_eq!((set.keep_frames, set.max_frame_bytes), (2, 32_768));
}

#[test]
fn vision_config_refuses_out_of_range_values_without_echoing_them() {
    for (table, message) in [
        (
            "[vision]\nfps_speaking = 11.0",
            "vision.fps_speaking: expected frames per second from 1/60 to 10",
        ),
        (
            "[vision]\nfps_idle = 0.0",
            "vision.fps_idle: expected frames per second from 1/60 to 10",
        ),
        ("[vision]\nfps_idle = 'fast'", "vision.fps_idle: invalid type or value"),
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
