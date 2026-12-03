use super::*;

pub(super) async fn released(fixture: &Fixture) {
    drop(fixture.owner());
    tokio::time::timeout(OBSERVATION_TIMEOUT, fixture.children_released())
        .await
        .unwrap();
}
