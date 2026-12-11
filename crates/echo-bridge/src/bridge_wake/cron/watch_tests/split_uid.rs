//! T3: the real exec server probes its workspace under a different Linux UID.
use super::{Conditions, Timers, arm, file, fixture_with, tool};
use crate::bridge_endpoint::voice::Voice;
use echo_config::BridgeConfig;
use rustix::process::{getegid, geteuid};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    fs,
    io::Read as _,
    net::{SocketAddr, TcpListener},
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const CHILD_LISTEN: &str = "ECHO_TEST_WATCH_EXEC_LISTEN";
const EXEC_UID: &str = "2000";

#[tokio::test]
#[ignore = "targeted Linux split-UID witness; needs noninteractive sudo to launch the exec UID"]
async fn t3_watch_workspace_split_uids() {
    if let Some(listen) = std::env::var_os(CHILD_LISTEN) {
        assert_eq!(geteuid().as_raw().to_string(), EXEC_UID);
        let listen = listen.to_str().unwrap().parse().unwrap();
        let digest = Sha256::digest(token()).into();
        tokio::select! {
            result = echo_codex_embed::serve(listen, digest) => result.unwrap(),
            closed = tokio::task::spawn_blocking(|| std::io::stdin().read(&mut [0])) => {
                assert_eq!(closed.unwrap().unwrap(), 0);
            }
        }
        return;
    }

    assert!(!geteuid().is_root());
    let home = tempfile::tempdir().unwrap();
    let workspace = home.path().join("workspace");
    let _restore = prepare(home.path(), &workspace);
    let token_file = home.path().join("exec-token");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = listener.local_addr().unwrap();
    drop(listener);
    let mut role = launch(listen);
    wait_ready(listen).await;
    let config = config(home.path(), &workspace, &token_file, listen);
    exercise(&config, &workspace, &token_file).await;
    exercise_modified(&config, &workspace).await;
    drop(role.stdin.take());
    assert!(role.wait().await.unwrap().success());
}

fn token() -> String {
    "ab".repeat(32)
}

fn config(home: &Path, workspace: &Path, token_file: &Path, listen: SocketAddr) -> BridgeConfig {
    let example = include_str!("../../../../../../examples/bridge.example.toml");
    BridgeConfig::from_toml_str(&format!(
        "{example}\n[home]\ndir = {}\n[codex]\nhome = {}\n[codex.exec]\nlisten = '{listen}'\nworkspace = {}\ntoken_file = {}\n",
        json!(home),
        json!(home.join("codex")),
        json!(workspace),
        json!(token_file)
    ))
    .unwrap()
}

fn prepare<'a>(home: &Path, workspace: &'a Path) -> RestoreOwner<'a> {
    fs::set_permissions(home, fs::Permissions::from_mode(0o710)).unwrap();
    fs::create_dir(workspace).unwrap();
    fs::set_permissions(workspace, fs::Permissions::from_mode(0o700)).unwrap();
    let outside = home.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(outside.join("ready.txt"), "outside").unwrap();
    symlink(&outside, workspace.join("escape")).unwrap();
    assert!(owners(workspace, &format!("{EXEC_UID}:{EXEC_UID}")));
    RestoreOwner(workspace)
}

struct RestoreOwner<'a>(&'a Path);

impl Drop for RestoreOwner<'_> {
    fn drop(&mut self) {
        let identity = format!("{}:{}", geteuid().as_raw(), getegid().as_raw());
        let restored = owners(self.0, &identity);
        assert!(restored || std::thread::panicking());
    }
}

fn owners(workspace: &Path, identity: &str) -> bool {
    Command::new("sudo")
        .args(["-n", "chown", identity, "--"])
        .arg(workspace)
        .status()
        .is_ok_and(|status| status.success())
}

fn exec_command() -> Command {
    let mut command = Command::new("sudo");
    command
        .args(["-n", "setpriv", "--reuid", EXEC_UID, "--regid", EXEC_UID, "--groups"])
        .arg(getegid().as_raw().to_string())
        .args(["--bounding-set=-all", "--inh-caps=-all", "--"]);
    command
}

fn launch(listen: SocketAddr) -> tokio::process::Child {
    let test = format!(
        "{}::t3_watch_workspace_split_uids",
        module_path!().split_once("::").unwrap().1
    );
    let mut command = exec_command();
    command
        .arg("env")
        .arg(format!("{CHILD_LISTEN}={listen}"))
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--ignored", "--nocapture"])
        .stdin(Stdio::piped());
    tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn wait_ready(listen: SocketAddr) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::net::TcpStream::connect(listen).await.is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn exercise(config: &BridgeConfig, workspace: &Path, token_file: &Path) {
    fixture_with(
        |_| Conditions::configured(config, None),
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                arm(&timers, &port, &file("ready.txt", "created"), 30).await["error"],
                "unavailable"
            );
            fs::write(token_file, token()).unwrap();
            fs::set_permissions(token_file, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                arm(&timers, &port, &file("escape/ready.txt", "created"), 30).await["error"],
                "outside_roots"
            );
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await,
                json!({"wakes":[]})
            );
            let absolute = workspace.join("absolute.txt");
            for (index, path) in ["ready.txt", absolute.to_str().unwrap()].into_iter().enumerate() {
                let marker = workspace.join(path);
                assert_eq!(
                    fs::symlink_metadata(&marker).unwrap_err().kind(),
                    std::io::ErrorKind::PermissionDenied
                );
                assert_eq!(
                    arm(&timers, &port, &file(path, "created"), 30).await,
                    json!({"id":format!("w_{}", index + 1),"label":"Marker","state":"armed"})
                );
                assert!(!inbox.pending());
                assert!(
                    exec_command()
                        .args(["sh", "-c", "umask 077; printf ready > \"$1\"", "watch-fixture"])
                        .arg(&marker)
                        .status()
                        .unwrap()
                        .success()
                );
                assert_eq!(poll_due(&timers, &voice).await, 1);
                let wake = inbox.take().unwrap().wake;
                assert_eq!(wake.origin.name(), "watch");
                assert_eq!(wake.params.unwrap()["fired"], json!({"path":path,"change":"created"}));
                assert!(!inbox.pending());
                assert!(timers.start_conditions().is_empty());
            }
        },
    )
    .await;
}

async fn exercise_modified(config: &BridgeConfig, workspace: &Path) {
    let path = "modified.txt";
    let marker = workspace.join(path);
    write_at(&marker, "old", "@1700000000.123100000");
    fixture_with(
        |_| Conditions::configured(config, None),
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                arm(&timers, &port, &file(path, "modified"), 30).await,
                json!({"id":"w_1","label":"Marker","state":"armed"})
            );
            assert_eq!(poll_due(&timers, &voice).await, 1);
            assert!(!inbox.pending());

            write_at(&marker, "new", "@1700000000.123200000");
            assert_eq!(poll_due(&timers, &voice).await, 1);
            let wake = inbox
                .take()
                .expect("an equal-size sub-millisecond rewrite must fire")
                .wake;
            assert_eq!(wake.origin.name(), "watch");
            assert_eq!(
                Value::Object(wake.params.unwrap()),
                json!({"job":"synthetic","fired":{"path":path,"change":"modified"}})
            );
            assert_eq!(poll_due(&timers, &voice).await, 0);
            assert!(!inbox.pending());
        },
    )
    .await;
}

fn write_at(marker: &Path, content: &str, modified: &str) {
    assert!(
        exec_command()
            .args([
                "sh",
                "-c",
                "umask 077; printf '%s' \"$2\" > \"$1\" && touch -m -d \"$3\" -- \"$1\"",
                "watch-fixture",
            ])
            .arg(marker)
            .args([content, modified])
            .status()
            .unwrap()
            .success()
    );
}

async fn poll_due(timers: &Timers, voice: &Voice) -> usize {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1)).await;
    let reads = timers.start_conditions();
    tokio::time::resume();
    let count = reads.len();
    for read in reads {
        let (id, reading) = read.await.unwrap();
        timers.condition_read(voice, &id, reading);
    }
    count
}
