use echo_config::BridgeConfig;
use std::path::Path;

const EXAMPLE: &str = include_str!("../../../examples/bridge.example.toml");
const MUSE: &str = "\n[muse]\nstate_dir='/synthetic/muse'\n";
const RETIRED: &str = "retired and ignored; pair with echo-bridge import-muse";

fn selected(backend: &str) -> String {
    EXAMPLE.replace("[agent]", &format!("[agent]\nbackend={backend}"))
}

fn error(input: &str, expected: &str) {
    let result = BridgeConfig::from_toml_str(input);
    assert!(result.is_err());
    if let Err(err) = result {
        assert_eq!(err.to_string(), expected);
        assert!(!format!("{err:?}").contains("SYNTHETIC_VALUE"));
        assert!(std::error::Error::source(&err).is_none());
    }
}

#[cfg(test)]
fn warnings(input: &str) -> Vec<String> {
    let (_, warnings) = BridgeConfig::from_toml_str_with_warnings(input).unwrap();
    warnings.iter().map(ToString::to_string).collect()
}

#[test]
fn muse_is_off_by_default_and_on_with_a_state_dir() {
    let default = BridgeConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(default.muse, None);
    let config = BridgeConfig::from_toml_str(&format!("{EXAMPLE}{MUSE}")).unwrap();
    assert_eq!(config.agent, default.agent);
    let muse = config.muse.unwrap();
    assert_eq!(muse.state_dir, Path::new("/synthetic/muse"));
    assert_eq!(muse.ca_file, None);
    assert_eq!(warnings(&format!("{EXAMPLE}{MUSE}")), Vec::<String>::new());
    let roots = format!("{EXAMPLE}{MUSE}ca_file='absent/roots.pem'\n");
    let muse = BridgeConfig::from_toml_str(&roots).unwrap().muse.unwrap();
    assert_eq!(muse.ca_file.as_deref(), Some(Path::new("absent/roots.pem")));
}

#[test]
fn daemon_era_keys_load_with_one_warning_each_and_leave_muse_off() {
    let legacy = format!(
        "{EXAMPLE}\n[muse]\nurl='https://127.0.0.1:7448'\nca_file='absent/ca.der'\ncredential_file='~/absent/muse'\n"
    );
    assert_eq!(BridgeConfig::from_toml_str(&legacy).unwrap().muse, None);
    assert_eq!(
        warnings(&legacy),
        [
            format!("muse.url: {RETIRED}"),
            format!("muse.credential_file: {RETIRED}"),
            "muse.state_dir: missing; Muse stays off".into(),
        ]
    );
    let both = format!("{EXAMPLE}{MUSE}url='https://127.0.0.1:7448'\n");
    assert!(BridgeConfig::from_toml_str(&both).unwrap().muse.is_some());
    assert_eq!(warnings(&both), [format!("muse.url: {RETIRED}")]);
}

#[test]
fn retired_backend_has_one_migration_diagnostic() {
    for value in [
        "'client'",
        "'muse'",
        "'SYNTHETIC_VALUE'",
        "true",
        "12",
        "[]",
        "{token='SYNTHETIC_VALUE'}",
    ] {
        error(&selected(value), "agent.backend: removed; configure Muse with [muse]");
    }
}

#[test]
fn muse_fields_have_safe_exact_type_path_and_unknown_diagnostics() {
    for value in ["''", "'relative/muse'", "'~/muse'"] {
        error(
            &format!("{EXAMPLE}\n[muse]\nstate_dir={value}\n"),
            "muse.state_dir: expected absolute path",
        );
    }
    error(
        &format!("{EXAMPLE}\n[muse]\nstate_dir=false\n"),
        "muse.state_dir: invalid type or value",
    );
    for value in ["''", "'   '"] {
        error(
            &format!("{EXAMPLE}{MUSE}ca_file={value}\n"),
            "muse.ca_file: expected nonempty path",
        );
    }
    error(&format!("{EXAMPLE}{MUSE}SYNTHETIC_VALUE=true\n"), "muse: unknown field");
    error(&format!("{EXAMPLE}{MUSE}enabled=false\n"), "muse: unknown field");
    error(&format!("{EXAMPLE}muse=false\n"), "audit: unknown field");
    error(&format!("muse=false\n{EXAMPLE}"), "muse: expected table");
}

#[test]
fn muse_inline_secrets_are_rejected_before_decoding() {
    for key in ["token", "secret", "password", "api_key"] {
        error(
            &format!("{EXAMPLE}{MUSE}{key}='SYNTHETIC_VALUE'\n"),
            &format!("muse.{key}: secrets go in files, not config"),
        );
    }
}
