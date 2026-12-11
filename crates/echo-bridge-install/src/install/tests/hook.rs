//! T3 init hook. /data is mounted nosuid, and this kernel has no `process2`
//! class to allow a transition on an exec from it, so init enters `su` on the
//! /system shell, which then execs `bin/boot` with no transition.

use std::{fs, os::unix::fs::PermissionsExt};

use super::HOOK_GOLDEN;

/// Splits an init rc line the way init's tokenizer does: whitespace
/// separates words, and double quotes group them.
fn rc_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = None::<String>;
    let mut quoted = false;
    for character in line.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            ' ' | '\t' if !quoted => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    assert!(!quoted, "unterminated quote in {line:?}");
    words.extend(word);
    words
}

#[test]
fn t3_a2_device_install_hook_execs_boot_through_system_shell() {
    let dir = tempfile::tempdir().unwrap();
    let boot = dir.path().join("boot");
    let calls = dir.path().join("calls");
    fs::write(
        &boot,
        format!(
            "#!/bin/sh\nprintf '%s|' \"$0\" \"$@\" >>'{}'\necho >>'{}'\n",
            calls.display(),
            calls.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&boot, fs::Permissions::from_mode(0o755)).unwrap();
    let services: Vec<_> = HOOK_GOLDEN
        .lines()
        .filter(|line| line.starts_with("service "))
        .map(rc_words)
        .collect();

    assert_eq!(services.len(), 2);
    for (words, action) in services.iter().zip(["firewall", "run"]) {
        let script = format!("exec /data/local/echo/bin/boot boot {action}");
        assert_eq!(words[2..], ["/system/bin/sh", "-c", script.as_str()]);
        let status = std::process::Command::new("/bin/sh")
            .arg(&words[3])
            .arg(words[4].replace("/data/local/echo/bin/boot", boot.to_str().unwrap()))
            .status()
            .unwrap();
        assert!(status.success());
    }
    let boot = boot.display();
    assert_eq!(
        fs::read_to_string(&calls).unwrap(),
        format!("{boot}|boot|firewall|\n{boot}|boot|run|\n")
    );
}
