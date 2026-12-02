//! The start-up fallback checks a candidate overlay file before restoring it.
use super::*;

#[test]
fn check_overlay_accepts_valid_and_missing_files_and_matches_the_effective_warning() {
    let directory = Directory::new().unwrap();
    let (path, input) = home_config(&directory);
    let base = BridgeConfig::from_toml_str(&input).unwrap();
    let live = directory.0.join("settings.toml");
    let candidate = directory.0.join("candidate.toml");
    assert_eq!(base.check_overlay(&live), Ok(()));
    std::fs::write(&candidate, "[agent]\nmax_tool_calls=2\n").unwrap();
    assert_eq!(base.check_overlay(&candidate), Ok(()));
    std::fs::write(&live, "invalid [").unwrap();
    let error = base.check_overlay(&live).unwrap_err();
    assert_eq!(error.to_string(), "settings.toml: invalid TOML syntax");
    let effective = BridgeConfig::load_effective(&path).unwrap();
    assert_eq!(
        effective.warning.unwrap().to_string(),
        format!("settings.toml: ignored overlay: {error}")
    );
    std::fs::write(&candidate, "[voice]\nsession_listen_seconds='SYNTHETIC_VALUE'\n").unwrap();
    let error = base.check_overlay(&candidate).unwrap_err();
    assert!(!error.to_string().contains("SYNTHETIC_VALUE"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), input);
}
