//! Scripted photo reply and image publication on the prebuilt bridge.
mod screen;
use super::{duplex::World, provider::Control};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{controlled, selectors},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use echo_codex::codex_supervisor::{HomeMode, LocalHome, SupervisorConfig};
use serde_json::json;
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    time::Duration,
};
use tokio::time::Instant;

pub(in crate::lab_run) const ID: &str = "photo-edit-screen";
const QUESTION: &str = "Make the latest photo a watercolor and show it.";
const URL: &str = "/media/images/photo-edit-fixture.png";
const JPEG: &[u8] = include_bytes!("../../../../../../../tests/goldens/lab-frame.jpg");
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";

pub(in crate::lab_run) fn utterance(value: &str) -> Result<Step, String> {
    if value == QUESTION {
        Ok(Step::SayText(value.into()))
    } else {
        Err("photo edit: wrong utterance".into())
    }
}

pub(in crate::lab_run) struct PhotoEdit<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    deadline: Instant,
    trace: Option<crate::lab_run::sim::trace::Trace>,
}

impl<'a> PhotoEdit<'a> {
    pub(in crate::lab_run) fn new(options: &'a Options) -> Result<Self, String> {
        Ok(Self {
            options,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "photo edit: runtime unavailable")?,
            deadline: Instant::now() + Duration::from_secs(120),
            trace: None,
        })
    }
}

impl Driver for PhotoEdit<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match step {
            Step::SayText(text) if text == QUESTION && self.trace.is_none() => {
                self.trace = Some(self.runtime.block_on(controlled(
                    run(self.options, artifacts),
                    self.options.cancel.as_deref(),
                    self.deadline,
                ))?);
                Ok(())
            }
            Step::Trace(values) => selectors::check(
                &self.trace.as_ref().ok_or("photo edit: missing journey")?.records,
                &selectors::parse(values)?,
                None,
            ),
            _ => Err("photo edit: unexpected journey step".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        Ok(())
    }
}

async fn run(options: &Options, artifacts: &mut Artifacts) -> Result<crate::lab_run::sim::trace::Trace, String> {
    snapshot(options, artifacts).await?;
    let root = artifacts.root.join("photo-edit.private");
    let file = root.join("agent-home/media/images/photo-edit-fixture.png");
    let script = json!({"photo_edit":{
        "leg":"publication","url":URL,"png":PNG,"path":file
    }});
    let mut world = World::start(options, root, &script, |_| Ok(())).await?;
    let mut page = screen::Page::connect(&world.trace.records).await?;
    let outcome = publication(&mut world, &mut page).await;
    let model_steps = world.provider.count("models");
    let (ledger, trace) = world.close().await?;
    for record in &trace.records {
        artifacts.observation(record)?;
    }
    let (paired_size, unpaired_status) = outcome.map_err(|error| {
        format!(
            "{error}; model steps={model_steps}; blocked routes={}; fixture receipts={}",
            ledger["blocked_routes"], ledger["photo_edit"]
        )
    })?;
    if ledger["photo_edit"] != json!({"scripted_pngs":1,"snapshot_outputs":0,"note_before_render":true}) {
        return Err("photo edit: unexpected scripted completion or note count".into());
    }
    artifacts.event(
        "photo_edit.screen",
        None,
        Some(
            &json!({
                "url":URL,"scripted_pngs":1,"note_before_render":true,
                "paired_status":200,"exact_png_bytes":paired_size,"unpaired_status":unpaired_status
            })
            .to_string(),
        ),
    )?;
    artifacts.checks.insert("photo_edit_screen".into(), true);
    Ok(trace)
}

async fn snapshot(options: &Options, artifacts: &mut Artifacts) -> Result<(), String> {
    let root = artifacts.root.join("photo-history.private");
    let script = json!({"photo_edit":{"leg":"snapshot","jpeg":STANDARD.encode(JPEG)}});
    let mut world = World::start(options, root, &script, |_| Ok(())).await?;
    let _page = screen::Page::connect(&world.trace.records).await?;
    let outcome = async {
        delegate(&mut world).await?;
        world
            .wait("snapshot image reply", |world| world.count("item/tool/image") == 1, 20)
            .await
    }
    .await;
    let (ledger, trace) = world.close().await?;
    for record in &trace.records {
        artifacts.observation(record)?;
    }
    outcome?;
    let replies: Vec<_> = trace
        .records
        .iter()
        .filter(|row| row["event"] == "item/tool/image")
        .collect();
    if replies.len() != 1
        || replies[0]["success"] != true
        || replies[0]["images"] != json!([{"type":"inputImage","media_type":"image/jpeg","bytes":JPEG.len()}])
        || ledger["photo_edit"] != json!({"scripted_pngs":0,"snapshot_outputs":1,"note_before_render":false})
    {
        return Err("photo edit: wrong snapshot receipt".into());
    }
    artifacts.event(
        "photo_edit.snapshot",
        None,
        Some(&json!({"snapshot_outputs":1,"jpeg_bytes":JPEG.len()}).to_string()),
    )
}

async fn delegate(world: &mut World) -> Result<(), String> {
    world.satellite.speak(true).await?;
    world.connected().await?;
    world.transcript("photo-edit", "user", QUESTION, true).await?;
    world.provider.control(Control::Delegate(0)).await
}

async fn publication(world: &mut World, page: &mut screen::Page) -> Result<(usize, u16), String> {
    delegate(world).await?;
    world
        .wait(
            "edited page",
            |world| {
                world.trace.records.iter().any(|row| {
                    row["event"] == "a2ui.sent" && row["kind"] == "updateComponents" && row["surface_id"] == "edited"
                })
            },
            20,
        )
        .await?;
    page.image(URL).await?;
    let expected = STANDARD.decode(PNG).map_err(|_| "photo edit: invalid PNG fixture")?;
    page.read_png(URL, &expected).await
}

pub(super) fn configure(root: &Path, origin: &str) -> Result<(), String> {
    let codex = root.join("home");
    let agent = root.join("agent-home");
    let mut private = std::fs::DirBuilder::new();
    private.mode(0o700);
    let mut settings = SupervisorConfig::new(codex.clone());
    settings.home_mode = HomeMode::Chatgpt;
    let lease = LocalHome::reserve(&settings).map_err(|_| "photo edit: cannot reserve Codex home")?;
    private
        .create(&agent)
        .map_err(|_| "photo edit: cannot create agent home")?;
    let claims = json!({"exp":4_000_000_000_u64,"email":"local@example.invalid",
        "https://api.openai.com/auth":{"chatgpt_account_id":"synthetic-local","chatgpt_plan_type":"plus"}}); // lint-rules: allow-literal inert synthetic JWT claim key
    let token = format!("e30.{}.synthetic", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let auth = json!({"auth_mode":"chatgpt","tokens":{"id_token":token,"access_token":token,
        "refresh_token":"synthetic-local","account_id":"synthetic-local"},"last_refresh":"2096-01-01T00:00:00Z"});
    std::fs::write(codex.join("auth.json"), auth.to_string()).map_err(|_| "photo edit: cannot write synthetic auth")?;
    std::fs::set_permissions(codex.join("auth.json"), std::fs::Permissions::from_mode(0o600))
        .map_err(|_| "photo edit: cannot protect synthetic auth")?;
    std::fs::write(
        codex.join("config.toml"),
        format!("chatgpt_base_url = '{origin}/backend-api/'\n"),
    )
    .map_err(|_| "photo edit: cannot route ChatGPT fixture")?;
    drop(lease);
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "photo edit: cannot read bridge config")?;
    let text = text
        .replace("mode = \"api_key\"", "mode = \"chatgpt\"")
        .replace("delegate_model = 'gpt-5.4'", "delegate_model = 'gpt-6.1-sol'")
        .replace("[mcp]\nserver = []", &format!("[[mcp.server]]\nname = 'photo-fixture'\nurl = '{origin}/mcp'\nauth = 'none'\nallow_tools = ['test.snapshot']"));
    std::fs::write(
        path,
        format!("{text}\n[home]\ndir = '{}'\nagent_tools = false\n", agent.display()),
    )
    .map_err(|_| "photo edit: cannot write bridge config".into())
}
