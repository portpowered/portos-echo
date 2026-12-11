//! Scripted photo reply and image publication on the prebuilt bridge.
mod screen;
use super::{duplex::World, provider::Control};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{controlled, m2::codex::config::Root, selectors, trace::Trace},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use echo_codex::codex_supervisor::{HomeMode, LocalHome, SupervisorConfig};
use serde_json::{Value, json};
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
    trace: Option<Trace>,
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

async fn run(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    snapshot(options, artifacts).await?;
    // The Live runner can stop asking the provider for more work after a tool.
    // The paired-screen step starts a fresh call with the same committed media.
    let agent = Root::create(artifacts.root.join("photo-agent.private"))?;
    let expected = STANDARD.decode(PNG).map_err(|_| "photo edit: invalid PNG fixture")?;
    let mut trace = completion(options, artifacts, &agent.0, &expected).await?;
    let (screen_trace, paired_size, unpaired_status) = render(options, artifacts, &agent.0, &expected).await?;
    trace.records.extend(screen_trace.records);
    artifacts.event(
        "photo_edit.screen",
        None,
        Some(
            &json!({
                "url":URL,"paired_status":200,"exact_png_bytes":paired_size,"unpaired_status":unpaired_status
            })
            .to_string(),
        ),
    )?;
    artifacts.checks.insert("photo_edit_screen".into(), true);
    Ok(trace)
}

async fn completion(
    options: &Options,
    artifacts: &mut Artifacts,
    agent: &Path,
    expected: &[u8],
) -> Result<Trace, String> {
    let root = artifacts.root.join("photo-edit.private");
    let file = agent.join("media/images/photo-edit-fixture.png");
    let script = json!({"photo_edit":{
        "leg":"publication","url":URL,"png":PNG,"path":file,"agent_home":agent
    }});
    let mut world = World::start(options, root, &script, |_| Ok(())).await?;
    let _page = screen::Page::connect(&world.trace.records).await?;
    let outcome = async {
        delegate(&mut world).await?;
        world
            .wait("committed PNG", |world| world.trace.records.iter().any(saved_image), 20)
            .await
    }
    .await;
    let (ledger, trace) = world.close().await?;
    for record in &trace.records {
        artifacts.observation(record)?;
    }
    outcome?;
    if ledger["photo_edit"]["scripted_pngs"] != 1 || trace.records.iter().filter(|row| saved_image(row)).count() != 1 {
        return Err("photo edit: unexpected scripted completion count".into());
    }
    let bytes = std::fs::read(&file).map_err(|_| "photo edit: missing committed PNG")?;
    let mode = std::fs::metadata(&file)
        .map_err(|_| "photo edit: missing PNG mode")?
        .permissions()
        .mode()
        & 0o777;
    if bytes != expected || mode != 0o600 {
        return Err("photo edit: wrong PNG bytes or mode".into());
    }
    artifacts.event(
        "photo_edit.committed",
        None,
        Some(
            &json!({"scripted_pngs":1,"png_bytes":bytes.len(),
        "mode":"0600","note_seen":ledger["photo_edit"]["note_seen"]})
            .to_string(),
        ),
    )?;
    Ok(trace)
}

fn saved_image(row: &Value) -> bool {
    row["event"] == "media.saved" && row["kind"] == "image" && row["outcome"].is_null()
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
        || ledger["photo_edit"]["snapshot_outputs"] != 1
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

async fn render(
    options: &Options,
    artifacts: &mut Artifacts,
    agent: &Path,
    expected: &[u8],
) -> Result<(Trace, usize, u16), String> {
    let root = artifacts.root.join("photo-screen.private");
    let script = json!({"photo_edit":{"leg":"screen","url":URL,"agent_home":agent}});
    let mut world = World::start(options, root, &script, |_| Ok(())).await?;
    let mut page = screen::Page::connect(&world.trace.records).await?;
    let outcome = paired_screen(&mut world, &mut page, expected).await;
    let (ledger, trace) = world.close().await?;
    for record in &trace.records {
        artifacts.observation(record)?;
    }
    let (paired_size, unpaired_status) = outcome?;
    if ledger["photo_edit"]["screen_requests"] != 1 {
        return Err("photo edit: unexpected screen request count".into());
    }
    Ok((trace, paired_size, unpaired_status))
}

async fn paired_screen(world: &mut World, page: &mut screen::Page, expected: &[u8]) -> Result<(usize, u16), String> {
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
    page.read_png(URL, expected).await
}

pub(super) fn configure(root: &Path, origin: &str, fixture: &Value) -> Result<(), String> {
    let codex = root.join("home");
    let private;
    let agent = match fixture["agent_home"].as_str() {
        Some(path) => Path::new(path),
        None => {
            private = root.join("agent-home");
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&private)
                .map_err(|_| "photo edit: cannot create agent home")?;
            &private
        }
    };
    let mut settings = SupervisorConfig::new(codex.clone());
    settings.home_mode = HomeMode::Chatgpt;
    let lease = LocalHome::reserve(&settings).map_err(|_| "photo edit: cannot reserve Codex home")?;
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
