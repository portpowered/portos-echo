//! Open a sign-in page in this PC's own browser. No shell reads the address.
use std::process::{Command, Stdio};

/// Whether `url` is a page to open: https, with nothing a terminal would act on.
pub(super) fn is_page(url: &str) -> bool {
    url.len() <= 8192
        && url.bytes().all(|byte| byte.is_ascii_graphic())
        && reqwest::Url::parse(url)
            .is_ok_and(|url| url.scheme() == "https" && url.username().is_empty() && url.password().is_none())
}

/// Ask the system to open the page; it says nothing about the page itself.
pub(super) fn open(url: &str) -> bool {
    let mut command = command(url);
    crate::adb::process::shield(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

fn command(url: &str) -> Command {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let mut command = Command::new(std::path::PathBuf::from(root).join("System32/rundll32.exe"));
        command.args(["url.dll,FileProtocolHandler", url]);
        return command;
    }
    let mut command = Command::new("xdg-open");
    command.arg(url);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_https_page_is_opened_and_as_one_argument() {
        let page = "https://127.0.0.1/a?state=SYNTHETIC_VALUE&x=%22y";
        assert!(is_page(page));
        for refused in [
            "http://127.0.0.1/",
            "file:///etc/hosts",
            "https://user@127.0.0.1/",
            "https://127.0.0.1/ x",
            "https://127.0.0.1/\u{1b}[2J",
            "--help",
        ] {
            assert!(!is_page(refused), "{refused}");
        }
        let command = command(page);
        assert_eq!(command.get_args().last(), Some(std::ffi::OsStr::new(page)));
    }
}
