//! T3: the default delegated model, gpt-6.2-sol, searches through a direct `web.run`.
//!
//! The catalog lists `literature_search_query` for gpt-6.2-sol, and the live
//! backend refuses a direct `web.run` that declares it: HTTP 400 "web.run is
//! reserved" (Codex 0.174.0, measured 2026-12-05). The embedded source leaves
//! the field out of a direct declaration (`third_party/codex/patches/0004`).
//! The fake backend refuses by that schema, not by model name, so this witness
//! passes only while the declared `web.run` has no `literature_search_query`.
use super::*;

const DEFAULT: &str = "gpt-6.2-sol";

#[tokio::test]
async fn t3_pinned_tools_default_model_accepts_direct_web_run() {
    if run_isolated(module_path!(), "t3_pinned_tools_default_model_accepts_direct_web_run").await {
        return;
    }
    let (budget, search) = (ToolBudget::new(1, || Ok(7)), echo_config::WebSearch::Live);
    let run = Box::pin(exercise_engine((false, false, false), budget, DEFAULT, search));
    tokio::time::timeout(Duration::from_secs(25), run).await.unwrap();
}

#[test]
fn t3_pinned_tools_default_delegate_model_is_the_searching_model() {
    assert_eq!(echo_config::DEFAULT_DELEGATE_MODEL, DEFAULT);
}
