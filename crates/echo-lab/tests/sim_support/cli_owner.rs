//! Private adapters retain the selected executable and collect its real child.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn install(source: &Path, target: &Path) {
    if !target.exists() && std::fs::hard_link(source, target).is_err() {
        std::fs::copy(source, target).unwrap();
    }
}

pub fn prepare(root: &Path) {
    let directory = root.join("owners");
    std::fs::create_dir(&directory).unwrap();
    let cli = Path::new(env!("CARGO_BIN_EXE_echo-lab"));
    install(cli, &directory.join(cli.file_name().unwrap()));
    for name in ["echo-bridge", "echo-lab-sim-script", "echo-lab-sim-bridge"] {
        let original = cli.with_file_name(name);
        if original.is_file() {
            selected(root, original.to_str().unwrap());
        }
    }
}

pub fn cli(root: &Path) -> PathBuf {
    root.join("owners")
        .join(Path::new(env!("CARGO_BIN_EXE_echo-lab")).file_name().unwrap())
}

pub fn selected(root: &Path, original: &str) -> String {
    let path = Path::new(original);
    let mut bytes = [0; 4];
    if std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_err()
    {
        return original.into();
    }
    // Preserve missing/invalid-executable tests at the delivered spawn boundary.
    if !(bytes.starts_with(b"MZ") || bytes.starts_with(b"\x7fELF")) {
        std::fs::write(root.join("owners/unlaunchable"), original).unwrap();
        return original.into();
    }
    let target = root.join("owners").join(path.file_name().unwrap());
    install(Path::new(super::SIM_SCRIPT.as_str()), &target);
    let selection = target.with_extension("target");
    if !selection.exists() {
        std::fs::write(selection, original).unwrap();
    }
    target.to_str().unwrap().into()
}

/// The runner never publishes a bridge child's stderr; the selected adapter keeps it beside its
/// receipt. A failing test prints each one's tail.
pub fn print_stderr_tails(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root.join("owners")) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|extension| extension != "stderr") {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned();
        let lines: Vec<_> = text.lines().collect();
        let tail = &lines[lines.len().saturating_sub(40)..];
        let _ = writeln!(
            std::io::stderr(),
            "--- bridge child stderr {} (last {} of {} lines) ---\n{}",
            path.display(),
            tail.len(),
            lines.len(),
            tail.join("\n")
        );
    }
}

pub fn assert_closed(root: &Path) {
    let directory = root.join("owners");
    let mut count = 0;
    for entry in std::fs::read_dir(&directory).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "started") {
            let bytes = std::fs::read(path.with_extension("collected"));
            assert!(bytes.is_ok(), "bridge listener owner did not complete");
            let receipt: serde_json::Value = serde_json::from_slice(&bytes.unwrap()).unwrap();
            assert_eq!(receipt["owner_completed"], true, "bridge listener owner survived");
            count += 1;
        }
    }
    assert!(
        count > 0 || directory.join("unlaunchable").is_file(),
        "bridge owner observation never started"
    );
}
