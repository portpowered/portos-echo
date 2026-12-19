//! Restricted PATHs for device-script witnesses. Neither Echo has a usable awk:
//! the Echo Show 5 (Android 7.1) has none and the Echo Show 8's crashes
//! (docs/program/baselines.md). Only the named host tools are linked in; the
//! awk stub records the call and fails, so a script that still reaches for awk
//! fails its witness. The Echo Show 8's tools keep sha256sum and `head -c`;
//! the Echo Show 5's drop sha256sum, give head a stub that refuses -c and stat
//! one that refuses -L, as Android 7.1's toybox does.
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
};

/// The host tools linked in, by the toybox or toolbox applet name.
const TOOLS: [&str; 22] = [
    "cat",
    "chmod",
    "dd",
    "df",
    "find",
    "head",
    "ls",
    "mkdir",
    "mv",
    "printf",
    "readlink",
    "rm",
    "sed",
    "sh",
    "sha256sum",
    "sort",
    "stat",
    "tail",
    "tee",
    "touch",
    "tr",
    "wc",
];

/// Prefix `root` (for fixture shims) to the restricted tool directory. With
/// `android_7_1` the tools are the Echo Show 5's: no sha256sum, a head that
/// refuses -c and a stat that refuses -L. The host's stat, like toybox's,
/// does not follow a symlink without -L.
pub fn path(root: &Path, android_7_1: bool) -> io::Result<OsString> {
    if !android_7_1 {
        return tools(root, "no-awk-tools", &TOOLS);
    }
    let kept: Vec<_> = TOOLS
        .into_iter()
        .filter(|tool| !matches!(*tool, "sha256sum" | "head" | "stat"))
        .collect();
    let path = tools(root, "android-7.1-tools", &kept)?;
    let head = root.join("android-7.1-tools/head");
    if !head.exists() {
        let log = log(root, "head-c-called")?;
        let refuse = format!("printf '%s\\n' \"head $*\" >> '{log}'; exit 1");
        stub(&head, "-c*", &refuse)?;
        // Toybox prints its usage, then this line, and fails.
        let refuse = "printf 'usage: stat [-f] [-c FORMAT] FILE...\\n\\nstat: Unknown option L\\n' >&2; exit 1";
        stub(&root.join("android-7.1-tools/stat"), "-L*", refuse)?;
    }
    Ok(path)
}

/// A host tool that runs `refuse` when an argument matches `option`.
fn stub(path: &Path, option: &str, refuse: &str) -> io::Result<()> {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let host = host(name)?;
    let host = host.to_str().ok_or_else(|| io::Error::other("host tool path"))?;
    fs::write(
        path,
        format!("#!/bin/sh\nfor arg do case $arg in {option}) {refuse} ;; esac; done\nexec '{host}' \"$@\"\n"),
    )?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn tools(root: &Path, name: &str, tools: &[&str]) -> io::Result<OsString> {
    let bin = root.join(name);
    if !bin.exists() {
        fs::create_dir(&bin)?;
        for tool in tools {
            symlink(host(tool)?, bin.join(tool))?;
        }
        let awk = bin.join("awk");
        let log = log(root, "awk-called")?;
        fs::write(&awk, format!("#!/bin/sh\nprintf 'awk\\n' >> '{log}'\nexit 127\n"))?;
        fs::set_permissions(&awk, fs::Permissions::from_mode(0o700))?;
    }
    let mut path = root.as_os_str().to_owned();
    path.push(":");
    path.push(&bin);
    Ok(path)
}

fn host(tool: &str) -> io::Result<PathBuf> {
    ["/bin", "/usr/bin"]
        .iter()
        .map(|directory| Path::new(directory).join(tool))
        .find(|candidate| candidate.exists())
        .ok_or_else(|| io::Error::other(format!("host lacks {tool}")))
}

fn log(root: &Path, name: &str) -> io::Result<String> {
    root.join(name)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("fixture path"))
}

/// Fails when any witness under `root` reached for awk, or read with `head -c`
/// on the Android 7.1 tools. Probing whether `head -c 0` works is allowed.
pub fn assert_unused(root: &Path) {
    assert!(!root.join("awk-called").exists(), "a device script called awk");
    let head = fs::read_to_string(root.join("head-c-called")).unwrap_or_default();
    assert!(
        head.lines().all(|call| call == "head -c 0"),
        "a device script read with head -c: {head}"
    );
}
