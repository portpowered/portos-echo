//! T3 `connection` journeys: the real executable, the recording adb and a
//! loopback screen server. No real adb, Echo, account, key or browser.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
/// `METHOD path` and the body of each request the bridge got.
type Requests = Arc<Mutex<Vec<(String, Value)>>>;
static NEXT: AtomicU64 = AtomicU64::new(0);

const PAIRING: &str = "SYNTHETIC-PAIR";
const SECRET: &str = "SYNTHETIC_VALUE";
const READ: &str = "GET /settings/v2/connections";
const SEND: &str = "POST /settings/v2/connections";
const PAGE: &str = "https://signin.example.invalid/a"; // lint-rules: allow-literal synthetic sign-in page, never opened
const REDIRECT: &str = "https://echo.example.invalid:8765/callback/SYNTHETIC_ID"; // lint-rules: allow-literal synthetic redirect address, never contacted
const SERVER: &str = "https://mcp.example.invalid/mcp"; // lint-rules: allow-literal synthetic server address, never contacted

struct Fixture {
    root: PathBuf,
    callback: u16,
    requests: Requests,
}

impl Fixture {
    /// `answer` is the bridge: request line in, status and body out.
    fn new(mut answer: impl FnMut(&str) -> (u16, Value) + Send + 'static) -> Result<Self> {
        let root = std::env::temp_dir().join(format!(
            "echo-setup-connection-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let callback = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        fs::write(root.join("devices"), "SYNTHETIC-DEVICE\tdevice\n")?;
        let replies = [format!("{}\n", listener.local_addr()?.port()), "41002\n".to_owned()];
        fs::write(root.join("forward-replies.json"), serde_json::to_vec(&replies)?)?;
        fs::write(root.join("forwards.json"), "[]")?;
        fs::write(root.join("forward-targets.json"), "{}")?;
        let config = include_str!("../../../examples/bridge.echo.toml");
        fs::write(
            root.join("setup-config"),
            format!("{config}\n[connections]\ncodex_callback_port = {callback}\n"),
        )?;
        fs::write(root.join("setup-pairing"), format!("{PAIRING}\n"))?;
        let requests = Requests::default();
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = serve(stream, &seen, &mut answer);
            }
        });
        Ok(Self {
            root,
            callback,
            requests,
        })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_echo-setup"));
        command
            .env("ECHO_SETUP_TEST_ROOT", &self.root)
            .arg("connection")
            .args(args)
            .args(["--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Run with `input` on stdin, and check what must hold after any command.
    fn run(&self, args: &[&str], input: &str) -> Result<Output> {
        let mut child = self.command(args).stdin(Stdio::piped()).spawn()?;
        // A command that asks for nothing may end before it is written.
        let _ = child.stdin.take().ok_or("missing stdin")?.write_all(input.as_bytes());
        self.ended(child)
    }

    fn ended(&self, child: Child) -> Result<Output> {
        let output = child.wait_with_output()?;
        assert_eq!(fs::read_to_string(self.root.join("forwards.json"))?, "[]");
        let ledger = fs::read(self.root.join("ledger"))?;
        for bytes in [&output.stdout, &output.stderr, &ledger] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(SECRET) && !text.contains(PAIRING));
        }
        Ok(output)
    }

    fn requests(&self) -> Vec<(String, Value)> {
        self.requests.lock().map_or_default(|requests| requests.clone())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn serve(mut stream: TcpStream, seen: &Requests, answer: &mut impl FnMut(&str) -> (u16, Value)) -> Result {
    let mut bytes = Vec::new();
    let (head, length) = loop {
        let mut chunk = [0; 1024];
        let count = stream.read(&mut chunk)?;
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8(bytes[..end].to_vec())?.to_lowercase();
            let length = head
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.lines().next());
            break (end + 4, length.map_or(Ok(0), str::parse)?);
        }
        if count == 0 {
            return Err("no request".into());
        }
    };
    while bytes.len() < head + length {
        let mut chunk = [0; 1024];
        let count = stream.read(&mut chunk)?;
        bytes.extend_from_slice(&chunk[..count]);
    }
    let line = String::from_utf8_lossy(&bytes)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    let (request, token) = line.split_once("?token=").ok_or("no pairing")?;
    assert_eq!(token, format!("{PAIRING} HTTP/1.1"));
    let body = serde_json::from_slice(&bytes[head..]).unwrap_or(Value::Null);
    seen.lock()
        .map_err(|_| "a reader failed")?
        .push((request.to_owned(), body));
    let (status, reply) = answer(request);
    let reply = reply.to_string();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    stream.write_all(format!("{head}{reply}").as_bytes())?;
    Ok(())
}

/// The bridge's state with one saved connection, or none.
fn state(saved: Option<(&str, &str)>) -> Value {
    let connections: Vec<Value> = saved
        .map(|(auth, status)| {
            json!({"name":"docs", "display_name":"Docs", "auth":auth, "status":status,
                "approval":"approve", "key_set":auth == "own_app"})
        })
        .into_iter()
        .collect();
    json!({"version":2, "connections":connections, "catalog":[
        {"name":"docs", "display_name":"Docs", "auth":["key", "oauth"]},
        {"name":"mail", "display_name":"Mail", "auth":["own_app"], "redirect_url":REDIRECT}
    ]})
}

fn waiting() -> Value {
    let mut state = state(Some(("own_app", "needs_signin")));
    state["signin"] = json!({"name":"docs", "input":"signin", "url":PAGE, "expires_at_unix":1});
    state
}

/// The events printed with `--json`.
fn events(output: &Output) -> Result<Vec<Value>> {
    let text = String::from_utf8(output.stdout.clone())?;
    text.lines().map(|line| Ok(serde_json::from_str(line)?)).collect()
}

fn error(output: &Output, code: i32) -> Result<String> {
    assert_eq!(output.status.code(), Some(code));
    let event = events(output)?.pop().ok_or("no result")?;
    assert_eq!((&event["command"], &event["ok"]), (&json!("connection"), &json!(false)));
    Ok(event["error"].as_str().ok_or("no error")?.to_owned())
}

#[test]
fn t3_list_names_what_is_saved_and_what_can_be_added() -> Result {
    let fixture = Fixture::new(|_| (200, state(Some(("key", "connected")))))?;
    let output = fixture.run(&["list"], "")?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!(
            "docs (Docs), key: connected, may make changes\nCan be added: mail (Mail), own-app\n\
             Your own app must list this redirect address, exactly as it is:\n{REDIRECT}\n"
        )
    );
    Ok(())
}

/// The address comes before the id and secret are asked for, so also without
/// them. `docs` has none, as with a bridge that gives none.
#[test]
fn t3_an_own_apps_redirect_address_is_shown_before_its_secret() -> Result {
    let saved = |name: &str| {
        let mut state = state(Some(("own_app", "needs_signin")));
        state["connections"][0]["name"] = json!(name);
        state
    };
    let shown = "Your own app must list this redirect address, exactly as it is:\n";
    for (name, args, code) in [
        ("docs", &["add", "mail"][..], 1),
        ("docs", &["app", "docs", "--client-id", "SYNTHETIC_ID"], 0),
        ("mail", &["app", "mail", "--client-id", "SYNTHETIC_ID"], 0),
        ("mail", &["list"], 0),
    ] {
        let fixture = Fixture::new(move |_| (200, saved(name)))?;
        let output = fixture.run(args, SECRET)?;
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        let text = String::from_utf8(output.stdout)?;
        let count = text.matches(&format!("{shown}{REDIRECT}\n")).count();
        assert_eq!(
            count,
            usize::from(args[1..] != ["docs", "--client-id", "SYNTHETIC_ID"]),
            "{text}"
        );
        assert_eq!(text.matches(shown).count(), count);
    }
    Ok(())
}

#[test]
fn t3_a_wrong_line_reads_nothing_and_runs_no_adb() -> Result {
    let fixture = Fixture::new(|_| (200, state(None)))?;
    for args in [
        &["key", "docs", SECRET][..],
        &["add", "mail", "--client-secret", SECRET],
    ] {
        let output = fixture.command(args).output()?;
        assert_eq!(output.status.code(), Some(2));
        assert!(!String::from_utf8(output.stderr)?.contains(SECRET));
    }
    assert!(!fixture.root.join("ledger").exists());
    Ok(())
}

#[test]
fn t3_a_catalog_services_key_goes_from_stdin_to_the_bridge_only() -> Result {
    let answer = |request: &str| {
        let saved = request.starts_with("PUT").then_some(("key", "pending"));
        (200, state(saved))
    };
    let fixture = Fixture::new(answer)?;
    let output = fixture.run(&["add", "docs", "--json"], &format!("{SECRET}\r\n"))?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(events(&output)?[0]["connection"]["status"], "pending");
    let key = json!({"version":2, "key":SECRET});
    let sent = [
        (READ.to_owned(), Value::Null),
        ("PUT /settings/v2/connections/docs/key".to_owned(), key),
    ];
    assert_eq!(fixture.requests(), sent);
    Ok(())
}

#[test]
fn t3_a_refused_app_for_a_new_address_takes_its_page_back() -> Result {
    let answer = |request: &str| match request {
        READ | SEND => (200, state(None)),
        _ => (422, json!({"version":2, "message":"The Echo could not save it."})),
    };
    let fixture = Fixture::new(answer)?;
    let args = ["add", SERVER, "--name", "crm", "--client-id", "SYNTHETIC_ID", "--json"];
    let output = fixture.run(&args, SECRET)?;
    assert_eq!(error(&output, 1)?, "connection_refused");
    assert_eq!(events(&output)?[0]["message"], "The Echo could not save it.");
    let requests = fixture.requests();
    let connect = json!({"operation":"connect", "version":2, "name":"crm", "url":SERVER, "auth":"own_app"});
    let app = json!({"version":2, "client_id":"SYNTHETIC_ID", "client_secret":SECRET});
    let sent = [
        (SEND.to_owned(), connect),
        ("PUT /settings/v2/connections/crm/app".to_owned(), app),
        (SEND.to_owned(), json!({"operation":"cancel", "version":2})),
    ];
    assert_eq!(requests[1..], sent);
    Ok(())
}

#[test]
fn t3_approval_and_removal_name_one_connection() -> Result {
    for (args, operation, extra) in [
        (
            &["approval", "docs", "read-only"][..],
            "set_approval",
            ("approval", json!("read_only")),
        ),
        (&["remove", "docs"], "disconnect", ("confirm", json!(true))),
    ] {
        let fixture = Fixture::new(|_| (200, state(Some(("oauth", "connected")))))?;
        assert_eq!(fixture.run(args, "")?.status.code(), Some(0));
        let mut sent = json!({"operation":operation, "version":2, "name":"docs"});
        sent[extra.0] = extra.1;
        assert_eq!(fixture.requests()[1], (SEND.to_owned(), sent));
    }
    Ok(())
}

/// A bridge whose sign-in page is up from the first read after the connect.
/// `after` is what the next reads find.
fn signing_in(after: impl Fn() -> Value + Send) -> impl FnMut(&str) -> (u16, Value) + Send {
    let mut reads = 0;
    move |request| {
        reads += usize::from(request == READ);
        let state = match reads {
            0 | 1 => state(Some(("own_app", "needs_signin"))),
            2 => waiting(),
            _ => after(),
        };
        (200, state)
    }
}

#[test]
fn t3_a_sign_in_holds_the_callback_forward_until_it_ends() -> Result {
    let fixture = Fixture::new(signing_in(|| state(Some(("own_app", "connected")))))?;
    let output = fixture.run(&["signin", "docs", "--no-browser", "--json"], "")?;
    assert_eq!(output.status.code(), Some(0));
    let events = events(&output)?;
    assert_eq!(
        (&events[1]["type"], &events[1]["url"]),
        (&json!("signin"), &json!(PAGE))
    );
    assert_eq!(events[2]["connection"]["status"], "connected");
    let connect = json!({"operation":"connect", "version":2, "name":"docs"});
    assert_eq!(fixture.requests()[1], (SEND.to_owned(), connect));
    let port = format!("tcp:{}", fixture.callback);
    let ledger = fs::read_to_string(fixture.root.join("ledger"))?;
    let calls: Vec<Vec<String>> = ledger
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    let ours: Vec<&[String]> = calls
        .iter()
        .filter(|call| call.contains(&port))
        .map(|call| &call[2..])
        .collect();
    assert_eq!(ours.len(), 2);
    assert_eq!(ours[0], ["forward", "--no-rebind", &port, &port]);
    assert_eq!(ours[1], ["forward", "--remove", &port]);
    Ok(())
}

#[test]
fn t3_a_taken_port_is_refused_before_the_echo_is_asked() -> Result {
    let fixture = Fixture::new(signing_in(waiting))?;
    let _taken = TcpListener::bind(("127.0.0.1", fixture.callback))?;
    let output = fixture.run(&["signin", "docs", "--no-browser", "--json"], "")?;
    assert_eq!(error(&output, 1)?, "connection_port_in_use");
    assert_eq!(fixture.requests().len(), 1);
    Ok(())
}

#[test]
fn t3_an_echo_that_never_answers_ends_at_the_deadline() -> Result {
    let fixture = Fixture::new(|_| {
        loop {
            std::thread::park();
        }
    })?;
    let output = fixture.run(&["list", "--json", "--timeout-seconds", "1"], "")?;
    assert_eq!(error(&output, 3)?, "connection_timeout");
    Ok(())
}

#[cfg(unix)]
#[test]
fn t3_ctrl_c_takes_the_sign_in_and_its_forward_back() -> Result {
    use std::io::{BufRead as _, BufReader};
    let fixture = Fixture::new(signing_in(waiting))?;
    let mut child = fixture.command(&["signin", "docs", "--no-browser", "--json"]).spawn()?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("missing stdout")?).lines();
    while !lines.next().ok_or("no sign-in page")??.contains(PAGE) {}
    let pid = child.id().to_string();
    assert!(Command::new("kill").args(["-INT", &pid]).status()?.success());
    let result: Value = serde_json::from_str(&lines.next().ok_or("no result")??)?;
    assert_eq!(result["error"], "connection_cancelled");
    assert_eq!(fixture.ended(child)?.status.code(), Some(1));
    let cancel = json!({"operation":"cancel", "version":2});
    assert_eq!(fixture.requests().last(), Some(&(SEND.to_owned(), cancel)));
    Ok(())
}

/// `script` gives the command a real terminal, which would echo what is typed.
#[cfg(target_os = "linux")]
#[test]
fn t3_a_key_typed_at_a_terminal_is_not_shown() -> Result {
    let fixture = Fixture::new(|_| (200, state(Some(("key", "pending")))))?;
    let line = format!(
        "'{}' connection key docs --adb '{}'",
        env!("CARGO_BIN_EXE_echo-setup"),
        env!("CARGO_BIN_EXE_echo-setup-test-adb")
    );
    let mut child = Command::new("script")
        .args(["-qfec", &line, "/dev/null"])
        .env("ECHO_SETUP_TEST_ROOT", &fixture.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("missing stdin")?;
    let mut terminal = child.stdout.take().ok_or("missing stdout")?;
    let mut shown = Vec::new();
    while !String::from_utf8_lossy(&shown).contains("not shown as you type") {
        let mut byte = [0];
        terminal.read_exact(&mut byte)?;
        shown.push(byte[0]);
    }
    input.write_all(format!("{SECRET}\n").as_bytes())?;
    terminal.read_to_end(&mut shown)?;
    assert!(!String::from_utf8_lossy(&shown).contains(SECRET));
    assert_eq!(fixture.ended(child)?.status.code(), Some(0));
    assert_eq!(fixture.requests()[1].1["key"], SECRET);
    Ok(())
}
