//! The runnable Linux examples shared by the CLI and native setup witnesses.
pub(super) const README: &str = include_str!("../../../../README.md");

pub(super) fn quick_start() -> &'static str {
    README
        .split_once("## Quick start")
        .unwrap()
        .1
        .split_once("\n## ")
        .unwrap()
        .0
}

pub(super) fn example(section: &str, prefix: &str, version: &str) -> Vec<String> {
    let mut examples = section
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|code| code.starts_with(prefix));
    let example = examples.next().unwrap();
    assert_eq!(examples.next(), None, "ambiguous README example for {prefix}");
    example
        .split_whitespace()
        .map(|arg| arg.replace("<version>", version))
        .collect()
}

pub(super) fn install_command(section: &str, version: &str) -> Vec<String> {
    let argv = example(section, "./echo-setup-", version);
    assert_eq!(argv[0], format!("./echo-setup-{version}-linux-x86_64"));
    assert_eq!(&argv[1..], ["install"]);
    argv
}
