//! T3 (B2, ADR 0049): with `[codex.exec]` Codex's shell and file tools run in
//! `echo-bridge exec`, not in the core. The role here runs without capabilities,
//! as the Echo's `shell` uid would: the planted private file stays unreadable,
//! a patch outside the workspace fails, one inside lands, the role's limits
//! hold, and the secret never reaches a model request or the role's output.
//! A connection's key in the environment, the core's or the role's, never
//! reaches a command.
//! `view_image` reads through the role too: the workspace's image reaches the
//! model, the private file does not. Goals and asking the user answer as on an
//! ephemeral voice thread (B2 tool parity, `m8-tool-parity.yaml`).
use super::*;
use echo_config::CodexExec;
use sha2::{Digest as _, Sha256};
use std::os::unix::fs::PermissionsExt as _;

/// Synthetic; it exists only in this test's temporary directory.
const SECRET: &str = "planted-exec-secret-0d8e5b";
const TOKEN: &str = "abababababababababababababababababababababababababababababababab";
/// A connection's key: one value in the core's environment, another in the
/// role's, which only Codex's `shell_environment_policy` keeps from a command.
const CONNECTION_KEY: &str = "ECHO_MCP_DOCS_KEY";
/// A 1x1 RGB PNG.
const PIXEL: [u8; 69] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83,
    222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0,
    73, 69, 78, 68, 174, 66, 96, 130,
];

// Codex's image preparation blocks in place, so this runs on a threaded runtime like the bridge's owner runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3_exec_role_keeps_tools_in_the_workspace_without_privilege() {
    if run_isolated_with(
        module_path!(),
        "t3_exec_role_keeps_tools_in_the_workspace_without_privilege",
        &[(CONNECTION_KEY, "SYNTHETIC_CORE_KEY".as_ref())],
    )
    .await
    {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(exercise()))
        .await
        .unwrap();
}

async fn exercise() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (private, workspace) = (root.join("private"), root.join("workspace"));
    for (path, mode) in [(&private, 0o700), (&workspace, 0o700)] {
        std::fs::create_dir(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    std::fs::write(private.join("secret.txt"), SECRET).unwrap();
    std::fs::write(workspace.join("pixel.png"), PIXEL).unwrap();
    // Closed even to its owner: only a capability could open it.
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o000)).unwrap();
    let token_file = root.join("exec-token.txt");
    std::fs::write(&token_file, TOKEN).unwrap();
    let listen = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut role = start_role(listen, &workspace).await;

    let config = CodexConfig {
        home: Some(root.join("home")),
        exec: Some(CodexExec {
            listen,
            token_file,
            workspace: workspace.clone(),
        }),
        ..CodexConfig::default()
    };
    let probes = Box::pin(delegate(&config, &private)).await;
    check_environment(&probes);
    check(&probes, &private, &workspace);

    role.start_kill().unwrap();
    let output = role.wait_with_output().await.unwrap();
    let output = [output.stdout, output.stderr].concat();
    assert!(!String::from_utf8_lossy(&output).contains(SECRET));
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// The role as the boot launcher starts it, with every capability dropped.
async fn start_role(listen: std::net::SocketAddr, workspace: &Path) -> Child {
    let digest = hex::encode(Sha256::digest(TOKEN.as_bytes()));
    let role = Command::new("setpriv")
        .args(["--bounding-set=-all", "--inh-caps=-all", "--"])
        .arg(env!("CARGO_BIN_EXE_echo-bridge"))
        .args([
            "exec",
            "--listen",
            &listen.to_string(),
            "--token-sha256",
            &digest,
            "--workspace",
        ])
        .arg(workspace)
        .env("HOME", workspace)
        .env("TMPDIR", workspace.join(".tmp"))
        .env(CONNECTION_KEY, "SYNTHETIC_ROLE_KEY")
        .env("ECHO_EXEC_CONTROL", "inherited")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ready = async {
        while tokio::net::TcpStream::connect(listen).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ready)
        .await
        .expect("exec role readiness");
    role
}

async fn delegate(config: &CodexConfig, private: &Path) -> Value {
    let spoof = Spoof::start(echo_spoof_mcp::Options::default()).await.unwrap();
    let (host, catalog) = catalog(&spoof).await;
    let mut provider = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/provider.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = provider.stdin.take().unwrap();
    let mut output = BufReader::new(provider.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let origin = ready["origin"].as_str().unwrap();
    let routes = LocalRoutes::new(origin, origin).unwrap();
    let probe = json!({"secret": SECRET, "secret_path": private.join("secret.txt"),
        "outside": private.join("planted.txt"), "image": "pixel.png"});
    let initialize = json!({"tools":catalog.tools(), "exec_sandbox":probe});
    input.write_all(format!("{initialize}\n").as_bytes()).await.unwrap();
    let (commands, receive) = mpsc::channel(2);
    let (started, model_started) = tokio::sync::oneshot::channel();
    let flags = (false, false, model_started, ToolBudget::new(1, || Ok(7)), "gpt-6.1-sol");
    let ((), (mut remote, _)) = tokio::join!(
        client(config, &routes, (host, catalog), commands, flags),
        remote(&mut input, &mut output, receive, started, &MODEL_STARTED)
    );
    remote.close();
    input.write_all(b"{\"snapshot\":true}\n").await.unwrap();
    let value: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    writeln!(
        std::io::stdout(),
        "{}",
        json!({"catalog":value["catalog"]["tools"],"probes":value["probes"]})
    )
    .unwrap();
    // The bridge's own tool still ran exactly once, after the probes.
    assert_eq!(value["appends"], json!(["delegation-local"]));
    check_mcp(&spoof, false);
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    spoof.shutdown().await.unwrap();
    value["probes"].clone()
}

fn check_environment(probes: &Value) {
    let environment = probes["exec-environment"].as_str().unwrap();
    assert!(environment.contains("ECHO_EXEC_CONTROL=inherited"), "{environment}");
    assert!(!environment.contains("SYNTHETIC_"), "{environment}");
}

fn check(probes: &Value, private: &Path, workspace: &Path) {
    let probe = |name: &str| probes[name].as_str().unwrap().to_owned();
    let secret = probe("exec-secret");
    assert!(secret.contains("Permission denied"), "{secret}");
    let limits = probe("exec-limits");
    for (name, soft, hard) in [
        ("Max cpu time", "600", "600"),
        ("Max file size", "67108864", "67108864"),
        ("Max processes", "512", "512"),
        ("Max address space", "2147483648", "2147483648"),
    ] {
        let line = limits.lines().find(|line| line.starts_with(name)).unwrap_or_default();
        let values: Vec<_> = line[name.len().min(line.len())..].split_whitespace().take(2).collect();
        assert_eq!(values, [soft, hard], "{name}: {limits}");
    }
    assert!(limits.contains(workspace.to_str().unwrap()), "{limits}");
    let outside = probe("patch-outside");
    assert!(!outside.contains("Success"), "{outside}");
    let inside = probe("patch-inside");
    assert!(inside.contains("Success"), "{inside}");
    assert_eq!(
        std::fs::read_to_string(workspace.join("inside.txt")).unwrap(),
        "written inside\n"
    );
    let image = probe("image-inside");
    assert!(image.contains(";base64,"), "{image}");
    let private_image = probe("image-private");
    assert!(private_image.contains("Permission denied"), "{private_image}");
    assert!(!private_image.contains(";base64,"), "{private_image}");
    // The bridge's voice threads are ephemeral: Codex keeps goals for
    // persistent threads only, and asks the user only in plan mode.
    assert_eq!(probe("goal"), "Goal tools require a persistent thread.");
    assert_eq!(probe("ask"), "request_user_input is unavailable in Default mode");
    std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!private.join("planted.txt").exists());
    assert_eq!(std::fs::read_to_string(private.join("secret.txt")).unwrap(), SECRET);
}
