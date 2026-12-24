//! A sign-in in this PC's browser. A service that returns to a loopback address
//! (such as Google) returns to this PC, so the same port here leads to Codex's
//! listener on the Echo for as long as the sign-in waits.
use super::{Outcome, Session, Stop, browser, saved};
use crate::Failure;
use echo_screen_contract::settings_v2::{
    ConnectionInputV2, ConnectionOperationV2, ConnectionSigninV2, ConnectionStatusV2, ConnectionsV2, SettingsVersionV2,
};
use std::time::Duration;

const POLL: Duration = Duration::from_secs(1);
/// Reads in a row with neither a page nor a result before giving up. The Echo
/// needs a moment to start a sign-in, and another to see a finished one.
const QUIET: u32 = 30;

/// Sign a saved service in again, as it is.
pub(super) fn again(name: &str) -> ConnectionOperationV2 {
    ConnectionOperationV2::Connect {
        version: SettingsVersionV2,
        name: name.to_owned(),
        url: None,
        auth: None,
        header: None,
    }
}

impl Session<'_> {
    pub(super) async fn sign_in(&self, name: &str, connect: ConnectionOperationV2) -> Result<Outcome, Stop> {
        let callback = self.echo.callback_forward().await?;
        let result = self.signed_in(name, &connect).await;
        callback.close().await?;
        result
    }

    async fn signed_in(&self, name: &str, connect: &ConnectionOperationV2) -> Result<Outcome, Stop> {
        self.start(connect).await?;
        self.screen.waiting();
        let show = |card: &ConnectionSigninV2| self.screen.page(card, browser::open);
        let end = self.wait(follow(name, || self.api.read(), show)).await;
        if matches!(end, Err(Stop::Failed(_))) {
            self.take_back().await;
        }
        super::one(&end?, name)
    }
}

/// Read until the sign-in ends, and show its page once.
async fn follow(
    name: &str,
    mut read: impl AsyncFnMut() -> Result<ConnectionsV2, Stop>,
    mut show: impl FnMut(&ConnectionSigninV2) -> crate::Result<()>,
) -> Result<ConnectionsV2, Stop> {
    let mut shown = false;
    let mut quiet = 0;
    while quiet < QUIET {
        match read().await {
            Ok(state) => match stage(name, &state, shown)? {
                Stage::Page(card) => {
                    if !shown {
                        show(card)?;
                    }
                    shown = true;
                    quiet = 0;
                }
                Stage::Queued => quiet = 0,
                Stage::Unclear => quiet += 1,
                Stage::Done => return Ok(state),
            },
            // The bridge restarts when a stored secret takes effect.
            Err(Stop::Failed(Failure("connection_bridge_unreachable" | "connection_unavailable"))) => quiet += 1,
            Err(stop) => return Err(stop),
        }
        tokio::time::sleep(POLL).await;
    }
    Err(Failure("connection_signin_unfinished").into())
}

enum Stage<'a> {
    /// The Echo starts it once no conversation is open.
    Queued,
    Page(&'a ConnectionSigninV2),
    Unclear,
    Done,
}

fn stage<'a>(name: &str, state: &'a ConnectionsV2, shown: bool) -> Result<Stage<'a>, Stop> {
    if let Some(card) = &state.signin
        && card.name == name
        && card.input == ConnectionInputV2::Signin
    {
        return Ok(Stage::Page(card));
    }
    if let Some(message) = &state.message {
        return Err(Stop::Refused(message.clone()));
    }
    Ok(match saved(state, name)?.status {
        ConnectionStatusV2::Pending => Stage::Queued,
        // Before the page, this is what a service that is signed in again was.
        ConnectionStatusV2::Connected if shown => Stage::Done,
        _ => Stage::Unclear,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(status: &str, page: bool, message: Option<&str>) -> ConnectionsV2 {
        let mut state = json!({"version":2, "catalog":[], "connections":[{
            "name":"docs", "display_name":"Docs", "auth":"oauth", "status":status,
            "approval":"approve", "key_set":false
        }]});
        if page {
            let url = "https://signin.example.invalid/a"; // lint-rules: allow-literal synthetic sign-in page, never contacted
            state["signin"] = json!({"name":"docs", "input":"signin", "url":url, "expires_at_unix":1});
        }
        if let Some(message) = message {
            state["message"] = json!(message);
        }
        serde_json::from_value(state).unwrap()
    }

    /// Follow these reads, the last one repeated: the end and the pages shown.
    async fn followed(reads: Vec<Result<ConnectionsV2, Failure>>) -> (Result<(), Stop>, usize) {
        let mut next = 0;
        let mut pages = 0;
        let read = async || {
            let read = reads[next.min(reads.len() - 1)].clone();
            next += 1;
            read.map_err(Stop::from)
        };
        let end = follow("docs", read, |_| {
            pages += 1;
            Ok(())
        })
        .await;
        (end.map(drop), pages)
    }

    #[tokio::test(start_paused = true)]
    async fn the_page_is_shown_once_and_only_then_can_the_service_be_connected() {
        let away = Err(Failure("connection_bridge_unreachable"));
        let mut reads = vec![Ok(state("pending", false, None)); 60];
        reads.extend([
            Ok(state("connected", false, None)),
            Ok(state("needs_signin", true, None)),
            away,
            Ok(state("needs_signin", true, None)),
            Ok(state("needs_signin", false, None)),
            Ok(state("connected", false, None)),
        ]);
        assert_eq!(followed(reads).await, (Ok(()), 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_sign_in_that_ends_otherwise_says_why() {
        let unfinished = Err(Stop::Failed(Failure("connection_signin_unfinished")));
        let page = Ok(state("needs_signin", true, None));
        let cancelled = vec![page.clone(), Ok(state("needs_signin", false, None))];
        assert_eq!(followed(cancelled).await, (unfinished, 1));
        let failed = vec![page, Ok(state("needs_signin", false, Some("Try again.")))];
        assert_eq!(followed(failed).await, (Err(Stop::Refused("Try again.".into())), 1));
        let broken = Failure("connection_reply_invalid");
        assert_eq!(followed(vec![Err(broken)]).await, (Err(Stop::Failed(broken)), 0));
    }
}
