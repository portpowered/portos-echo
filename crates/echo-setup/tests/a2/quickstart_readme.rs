//! The runnable Linux examples shared by the CLI and native setup witnesses, from the guide's Quick start.
pub(super) const README: &str = include_str!("../../../../docs/guide.md");

pub(super) fn quick_start() -> Result<&'static str, &'static str> {
    let (_, section) = README
        .split_once("## Quick start")
        .ok_or("guide is missing the Quick start heading")?;
    let (section, _) = section
        .split_once("\n## ")
        .ok_or("guide is missing the heading after Quick start")?;
    Ok(section)
}

pub(super) fn example(section: &str, prefix: &str, version: &str) -> Result<Vec<String>, String> {
    let mut examples = section
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|code| code.starts_with(prefix));
    let example = examples
        .next()
        .ok_or_else(|| format!("missing guide example for {prefix}"))?;
    assert_eq!(examples.next(), None, "ambiguous guide example for {prefix}");
    Ok(example
        .split_whitespace()
        .map(|arg| arg.replace("<version>", version))
        .collect())
}

pub(super) fn install_command(section: &str, version: &str) -> Result<Vec<String>, String> {
    let argv = example(section, "./echo-setup-", version)?;
    assert_eq!(argv[0], format!("./echo-setup-{version}-linux-x86_64"));
    assert_eq!(&argv[1..], ["install"]);
    Ok(argv)
}
