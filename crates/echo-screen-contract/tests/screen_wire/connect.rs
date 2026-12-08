use super::*;

const URL: &str = "https://example.test/oauth/authorize?state=demo"; // lint-rules: allow-literal wire serialization fixture

fn connect() -> UiState {
    UiState::Connect {
        attempt_id: "attempt-1".into(),
        service: "Notion".into(),
        authorization_url: URL.into(),
        expires_at_unix: 1_800_000_300,
        muted: false,
    }
}

#[test]
fn connect_round_trips() -> Result<(), Box<dyn Error>> {
    let connect_wire = r#"{"state":"connect","attempt_id":"attempt-1","service":"Notion","authorization_url":"https://example.test/oauth/authorize?state=demo","expires_at_unix":1800000300,"muted":false}"#; // lint-rules: allow-literal wire serialization fixture
    let cases = [
        (connect(), connect_wire),
        (
            UiState::ConnectDone {
                service: "Notion".into(),
                connected: true,
                muted: false,
            },
            r#"{"state":"connect_done","service":"Notion","connected":true,"muted":false}"#,
        ),
        (
            UiState::ConnectDone {
                service: "Notion".into(),
                connected: false,
                muted: true,
            },
            r#"{"state":"connect_done","service":"Notion","connected":false,"muted":true}"#,
        ),
    ];
    for (state, wire) in cases {
        round_trip(&state, wire)?;
        round_trip(&screen::shown(7, state), &format!(r#"{{"seq":7,"state":{wire}}}"#))?;
    }
    for expires_at_unix in [0, u64::MAX] {
        preserved(&UiState::Connect {
            attempt_id: String::new(),
            service: String::new(),
            authorization_url: String::new(),
            expires_at_unix,
            muted: true,
        })?;
    }
    Ok(())
}

fn rejects<T: DeserializeOwned + Debug>(wire: &str, fragments: &[&str]) {
    let error = serde_json::from_str::<T>(wire)
        .err()
        .unwrap_or_else(|| unreachable!("invalid input decoded successfully: {wire}"));
    assert_eq!(error.classify(), serde_json::error::Category::Data);
    let diagnostic = error.to_string();
    for fragment in fragments {
        assert!(diagnostic.contains(fragment), "{diagnostic:?} missing {fragment:?}");
    }
}

#[test]
fn connect_rejects_missing_fields() {
    let full = [
        ("attempt_id", r#""attempt-1""#),
        ("service", r#""Notion""#),
        ("authorization_url", r#""https://example.test/a""#), // lint-rules: allow-literal wire serialization fixture
        ("expires_at_unix", "1800000300"),
        ("muted", "false"),
    ];
    for (missing, _) in full {
        let fields: Vec<String> = full
            .iter()
            .filter(|(name, _)| *name != missing)
            .map(|(name, value)| format!(r#""{name}":{value}"#))
            .collect();
        let wire = format!(r#"{{"state":"connect",{}}}"#, fields.join(","));
        rejects::<UiState>(&wire, &["missing field", missing]);
    }
    for (wire, field) in [
        (r#"{"state":"connect_done","connected":true,"muted":false}"#, "service"),
        (
            r#"{"state":"connect_done","service":"Notion","muted":false}"#,
            "connected",
        ),
        (
            r#"{"state":"connect_done","service":"Notion","connected":true}"#,
            "muted",
        ),
    ] {
        rejects::<UiState>(wire, &["missing field", field]);
    }
    for value in ["-1", "0.5", r#""1""#, "18446744073709551616", "null"] {
        rejects::<UiState>(
            &format!(
                r#"{{"state":"connect","attempt_id":"a","service":"s","authorization_url":"u","expires_at_unix":{value},"muted":false}}"#
            ),
            &["invalid", "u64"],
        );
    }
    rejects::<UiAction>(r#"{"action":"cancel_connect"}"#, &["missing field", "attempt_id"]);
}

#[test]
fn cancel_connect_action_round_trips() -> Result<(), Box<dyn Error>> {
    round_trip(
        &UiAction::CancelConnect {
            attempt_id: "attempt-1".into(),
        },
        r#"{"action":"cancel_connect","attempt_id":"attempt-1"}"#,
    )
}

/// The Port OS link code carries the issuer's complete address only when the
/// issuer sent one; without it the wire is exactly what it was.
#[test]
fn link_code_round_trips_with_and_without_complete_uri() -> Result<(), Box<dyn Error>> {
    let link = |complete: Option<&str>| UiState::LinkCode {
        attempt_id: None,
        user_code: "DEMO-CODE".into(),
        verification_uri: "https://example.invalid/verify".into(), // lint-rules: allow-literal wire serialization fixture
        verification_uri_complete: complete.map(String::from),
        expires_at_unix: 1_700_000_000,
    };
    round_trip(
        &link(None),
        r#"{"state":"link_code","user_code":"DEMO-CODE","verification_uri":"https://example.invalid/verify","expires_at_unix":1700000000}"#, // lint-rules: allow-literal wire serialization fixture
    )?;
    round_trip(
        &link(Some("https://example.invalid/verify?user_code=DEMO-CODE")), // lint-rules: allow-literal wire serialization fixture
        r#"{"state":"link_code","user_code":"DEMO-CODE","verification_uri":"https://example.invalid/verify","verification_uri_complete":"https://example.invalid/verify?user_code=DEMO-CODE","expires_at_unix":1700000000}"#, // lint-rules: allow-literal wire serialization fixture
    )?;
    // Text and integer boundaries, with and without the complete address.
    for text in ["", "\u{e9}cho \u{1f308} \"quoted\"\nline"] {
        for (n, complete) in [(0, None), (u64::MAX, Some(String::from(text)))] {
            preserved(&UiState::LinkCode {
                attempt_id: None,
                user_code: text.into(),
                verification_uri: text.into(),
                verification_uri_complete: complete,
                expires_at_unix: n,
            })?;
        }
    }
    rejects::<UiState>(
        r#"{"state":"link_code","user_code":"x","verification_uri":"x","verification_uri_complete":1,"expires_at_unix":1}"#,
        &["invalid type"],
    );
    rejects::<UiState>(
        r#"{"state":"link_code","user_code":"x","verification_uri_complete":"x","expires_at_unix":1}"#,
        &["missing field", "verification_uri"],
    );
    Ok(())
}

#[test]
fn setup_steps_and_link_cancellation_round_trip() -> Result<(), Box<dyn Error>> {
    use echo_screen_contract::Step;
    let setup = UiState::Setup {
        wifi: Step::Unavailable,
        chatgpt: Step::Done,
        portos: Step::Todo,
        muted: false,
    };
    round_trip(
        &setup,
        r#"{"state":"setup","wifi":"unavailable","chatgpt":"done","portos":"todo"}"#,
    )?;
    preserved(&screen::shown(7, setup))?;
    round_trip(
        &UiAction::CancelPortosLink {
            attempt_id: "attempt".into(),
        },
        r#"{"action":"cancel_portos_link","attempt_id":"attempt"}"#,
    )
}
