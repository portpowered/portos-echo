//! Own the loopback Muse fake and the bridge's private Muse state until closed.
use echo_svc_muse::{fake::FakeMuse, import_pairing};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const PAIRING: &str = "pairing.json";
const REPORT: &str = "Muse test job completed";

#[derive(Default)]
pub struct Muse {
    fake: Option<FakeMuse>,
    pub root: PathBuf,
    pub roots: PathBuf,
    pub prompts: Vec<Value>,
    pub reports: Vec<Value>,
    pub admission: Value,
    /// The Muse clock before the deadline control, as the bridge acknowledged it.
    pub clock: Option<u64>,
}

impl Muse {
    /// Start the fake, then import its pairing into the bridge's private state directory.
    pub async fn start(&mut self, root: &Path) -> Result<(), String> {
        let fake = FakeMuse::start().await.map_err(|_| "m7: Muse fake startup failed")?;
        self.root = root.join("muse");
        self.roots = root.join("muse-roots.pem");
        std::fs::create_dir(&self.root).map_err(|_| "m7: cannot own Muse directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700));
            private.map_err(|_| "m7: private directory permissions")?;
        }
        import_pairing(&self.root.join(PAIRING), &fake.upstream_pairing()).map_err(|_| "m7: pairing import failed")?;
        std::fs::write(&self.roots, fake.roots_pem()).map_err(|_| "m7: cannot write Muse roots")?;
        self.fake = Some(fake);
        Ok(())
    }

    /// Read the one live durable task; the success case then reports through the fake.
    /// Record the one live durable task for `id` and return its absolute deadline.
    pub fn admit(&mut self, id: &str) -> Result<u64, String> {
        let raw = std::fs::read(self.root.join("tasks.json")).map_err(|_| "m7: missing durable task")?;
        let snapshot: Value = serde_json::from_slice(&raw).map_err(|_| "m7: invalid durable task")?;
        let tasks = snapshot["tasks"]
            .as_array()
            .filter(|tasks| tasks.len() == 1)
            .ok_or("m7: expected one durable task")?;
        let record = &tasks[0];
        if record["task_id"] != id || record["state"] != "live" {
            return Err("m7: progress must belong to the current live task".into());
        }
        let deadline = record["deadline_unix_seconds"]
            .as_u64()
            .ok_or("m7: missing task deadline")?;
        self.admission = record.clone();
        Ok(deadline)
    }

    /// Have the gadget report `id` completed through `echo.report.result`.
    pub async fn report(&mut self, id: &str) -> Result<(), String> {
        let fake = self.fake.as_ref().ok_or("m7: missing Muse fake")?;
        let report = fake
            .report(id, "completed", REPORT)
            .await
            .map_err(|_| "m7: report was not acknowledged")?;
        self.reports.push(report);
        Ok(())
    }

    pub fn collect(&mut self) -> Result<(), String> {
        let fake = self.fake.as_ref().ok_or("m7: missing Muse fake")?;
        self.prompts = fake
            .observed()
            .prompts
            .into_iter()
            .map(|prompt| json!({"session_id":prompt.session_id,"task_id":prompt.task_id,"message":prompt.message}))
            .collect();
        Ok(())
    }

    pub fn close(&mut self) {
        self.fake = None;
    }
}
