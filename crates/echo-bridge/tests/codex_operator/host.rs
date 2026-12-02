//! T3 process boundary: one controlled child, no provider or hardware access.
use super::*;
use echo_bridge::{Error, bridge_codex::with_host};
use echo_config::{CodexConfig, LiveMode};
use tokio::time::Instant;

fn config(fixture: &Fixture) -> CodexConfig {
    CodexConfig {
        binary: Some(fixture.binary.clone()),
        home: Some(fixture.configured_home.clone()),
        ..CodexConfig::default()
    }
}

pub(super) async fn released(fixture: &Fixture) {
    drop(fixture.owner());
    tokio::time::timeout(OBSERVATION_TIMEOUT, fixture.children_released())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires local Python"]
async fn codex_host_missing_binary_and_precancelled_admission_have_no_launch_or_home_effect() {
    let fixture = Fixture::new("chatgpt");
    let mut settings = config(&fixture);
    settings.home = Some(fixture.directory.path().join("untouched-home"));
    settings.binary = Some(fixture.directory.path().join("absent-binary"));
    for cancelled in [false, true] {
        let result = with_host(
            &settings,
            LiveMode::Chatgpt,
            None,
            Instant::now() + OBSERVATION_TIMEOUT,
            async {
                if !cancelled {
                    std::future::pending::<()>().await;
                }
            },
            async |_| -> Result<(), Error> { unreachable!() },
        )
        .await;
        assert_eq!(result, Err(if cancelled { Error::Control } else { Error::CodexBinary }));
        assert!(!settings.home.as_ref().unwrap().exists());
        assert!(!fixture.home.join("launches").exists());
    }
}
