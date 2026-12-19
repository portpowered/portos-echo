//! The quickstart's recording adb and echo-setup: scripted replies only, never a device.
//! The executable's name picks the role: `adb.exe` is adb, anything else is echo-setup.
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::Path;

pub fn run(root: &Path) -> io::Result<()> {
    let program = std::env::args_os()
        .next()
        .ok_or_else(|| io::Error::other("missing argv"))?;
    let adb = Path::new(&program)
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("adb"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut record = vec![if adb { "adb" } else { "setup" }.to_owned()];
    record.extend(args.iter().cloned());
    append(root, "ledger", &serde_json::to_string(&record)?)?;
    let key = match (adb, args.first().map(String::as_str), args.get(1)) {
        (true, Some("devices"), _) => "devices".to_owned(),
        (true, Some("-s"), _) if args[2..] == ["shell", "getprop", "ro.product.device"] => {
            return writeln!(io::stdout(), "{}\r", fs::read_to_string(root.join("codename"))?);
        }
        (false, Some("wifi"), Some(operation)) => format!("wifi-{operation}"),
        (false, Some(command), _) => command.to_owned(),
        _ => std::process::exit(1),
    };
    if key == "wifi-join" {
        let mut line = Vec::new();
        io::stdin().lock().read_until(b'\n', &mut line)?;
        let line = line.strip_suffix(b"\n").unwrap_or(&line);
        // Only a digest is kept: the plaintext must reach no file.
        append(root, "stdin-digests", &echo_setup::integrity::digest(line))?;
    }
    if let Some(bundle) = args
        .windows(2)
        .find(|pair| pair[0] == "--from-dir")
        .map(|pair| Path::new(&pair[1]))
    {
        let manifest = echo_setup::integrity::digest(&fs::read(bundle.join("MANIFEST"))?);
        let bridge = echo_setup::integrity::digest(&fs::read(bundle.join("bin/echo-bridge"))?);
        append(root, "bundles", &format!("{manifest} {bridge}"))?;
    }
    reply(root, &key)
}

/// Replays the next scripted reply for `key`; the last one repeats.
fn reply(root: &Path, key: &str) -> io::Result<()> {
    let replies: Value = serde_json::from_slice(&fs::read(root.join("replies.json"))?)?;
    let list = replies[key]
        .as_array()
        .ok_or_else(|| io::Error::other(format!("no reply for {key}")))?;
    let counter = root.join(format!("count-{key}"));
    let index: usize = fs::read_to_string(&counter).map_or(0, |text| text.parse().unwrap_or(0));
    fs::write(&counter, (index + 1).to_string())?;
    let reply = list
        .get(index.min(list.len().saturating_sub(1)))
        .ok_or_else(|| io::Error::other("empty replies"))?;
    for (field, mut stream) in [
        ("out", Box::new(io::stdout()) as Box<dyn Write>),
        ("err", Box::new(io::stderr())),
    ] {
        if let Some(text) = reply[field].as_str() {
            write!(stream, "{text}\r\n")?;
        }
    }
    let code = reply["code"]
        .as_i64()
        .and_then(|code| i32::try_from(code).ok())
        .unwrap_or(0);
    std::process::exit(code);
}

fn append(root: &Path, name: &str, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(root.join(name))?;
    file.write_all(format!("{line}\n").as_bytes())
}
