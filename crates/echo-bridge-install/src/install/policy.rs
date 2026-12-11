//! Athena's model rules and confined domain are derived from the pinned
//! echo-dot-assist installer (7e0c758, MIT, see `third_party/hassmic/LICENSE`).

use std::path::Path;

use echo_boot::Result;

use super::files::{self, Files, ROOT};

pub(super) const PATH: &str = "/vendor/etc/selinux/precompiled_sepolicy";
macro_rules! pin {
    ($digest:literal) => {
        const SHA256: &str = $digest;
        const CHECKSUM_MISMATCH: &str = concat!("magiskpolicy checksum mismatch. Expected SHA-256 ", $digest, ".");
    };
}
pin!("e5fafc1fa9486950ce9ba476f5723754d260014515ced72b4560238e6c560f3a");
const MODEL_RULES: &str = "\
allow init su process { transition siginh rlimitinh noatsecure }
allow su shell_exec file { read getattr map execute entrypoint open }
allow su system_file file { read getattr map execute entrypoint open }
allow su su process setcurrent
allow domain su binder { call transfer }
allow domain su fd use
allow domain su process sigchld
allow domain su fifo_file { read write getattr ioctl append lock map open }
allow domain su file { read write getattr ioctl append lock map open }
allow domain su unix_stream_socket { connectto read write getattr ioctl shutdown }
allow netd su tcp_socket { read write getattr getopt setopt ioctl }
allow netd su udp_socket { read write getattr getopt setopt ioctl }
allow netd su rawip_socket { read write getattr getopt setopt ioctl }
";

const DOMAIN_RULES: &str = "\
type hassmic domain
allow hassmic * * *
deny hassmic * property_service *
deny hassmic * process { transition dyntransition setcurrent setexec ptrace }
deny hassmic * { file dir lnk_file sock_file fifo_file chr_file blk_file } { relabelfrom relabelto }
deny hassmic * service_manager { add }
deny hassmic * binder { set_context_mgr }
deny hassmic * security { setenforce load_policy setbool setsecparam setcheckreqprot read_policy }
allow su hassmic process { dyntransition transition siginh rlimitinh noatsecure }
";

/// SHA-256 of the rules this release adds to the stock policy.
pub(super) fn rules_digest() -> Result<String> {
    use sha2::{Digest as _, Sha256};
    let mut hash = Sha256::new();
    hash.update(MODEL_RULES);
    hash.update(DOMAIN_RULES);
    super::files::hex_digest(&hash.finalize())
}

pub(super) trait Tool {
    fn policy(&mut self, tool: &Path, args: &[&Path], print: bool) -> Result<String>;
    fn verify_policy_tool(&self, files: &Files<'_>, tool: &Path) -> Result<()>;
}

pub(super) fn verify_policy_tool(files: &Files<'_>, path: &Path) -> Result<()> {
    use std::{io::Read, os::unix::fs::MetadataExt};

    let mut file = files.trusted_file(path)?;
    let metadata = file.metadata().map_err(|_| "inspect policy tool")?;
    if metadata.len() > 1024 * 1024 || metadata.mode() & 0o100 == 0 {
        return Err("invalid policy tool");
    }
    let mut elf = [0; 20];
    file.read_exact(&mut elf).map_err(|_| "read policy tool header")?;
    if &elf[..6] != b"\x7fELF\x01\x01" || elf[18..] != [40, 0] {
        return Err("policy tool requires ARM ELF32");
    }
    if files::digest(files.trusted_file(path)?)? != SHA256 {
        return Err(CHECKSUM_MISMATCH);
    }
    Ok(())
}

pub(super) fn prepare(files: &Files<'_>, ops: &mut impl Tool, tool: &Path, work: &Path) -> Result<()> {
    let input = work.join("policy.original");
    files.copy(files.trusted_file(&files.path(PATH))?, &input, ROOT, 0o600)?;
    let model = work.join("model.rules");
    let intermediate = work.join("policy.model");
    files.write(&model, MODEL_RULES.as_bytes(), ROOT, 0o600)?;
    apply(ops, tool, &input, &model, &intermediate)?;
    let rules = ops.policy(
        tool,
        &[Path::new("--load"), &intermediate, Path::new("--print-rules")],
        true,
    )?;
    let output = work.join("policy.next");
    if has_type(&rules) {
        confined(&rules)?;
        files::rename(&intermediate, &output)?;
    } else {
        let domain = work.join("domain.rules");
        let rules = inbound_rules(&rules)?;
        files.write(&domain, rules.as_bytes(), ROOT, 0o600)?;
        apply(ops, tool, &intermediate, &domain, &output)?;
        let result = ops.policy(tool, &[Path::new("--load"), &output, Path::new("--print-rules")], true)?;
        confined(&result)?;
    }
    if files
        .trusted_file(&output)?
        .metadata()
        .map_err(|_| "inspect compiled policy")?
        .len()
        == 0
    {
        return Err("empty compiled policy");
    }
    Ok(())
}

fn apply(ops: &mut impl Tool, tool: &Path, source: &Path, rules: &Path, output: &Path) -> Result<()> {
    let _output = ops.policy(
        tool,
        &[
            Path::new("--load"),
            source,
            Path::new("--apply"),
            rules,
            Path::new("--save"),
            output,
        ],
        false,
    )?;
    Ok(())
}

fn has_type(rules: &str) -> bool {
    rules.lines().any(|line| line.starts_with("type hassmic "))
}

fn confined(rules: &str) -> Result<()> {
    if !has_type(rules) || !rules.lines().any(|line| line.starts_with("allow init su process ")) {
        return Err("policy lacks A2 boot domains");
    }
    for line in rules.lines() {
        let parts: Vec<_> = line.split_ascii_whitespace().collect();
        match parts.as_slice() {
            ["permissive", "hassmic"] | ["allow", "hassmic", _, "property_service", ..] => {
                return Err("policy does not confine hassmic");
            }
            ["allow", "hassmic", _, "process", permissions @ ..]
                if permissions
                    .iter()
                    .any(|word| matches!(*word, "dyntransition" | "setcurrent" | "setexec" | "ptrace")) =>
            {
                return Err("policy does not confine hassmic");
            }
            _ => (),
        }
    }
    Ok(())
}

fn inbound_rules(rules: &str) -> Result<String> {
    use std::fmt::Write as _;
    let mut output = DOMAIN_RULES.to_owned();
    let permissive: std::collections::BTreeSet<_> = rules
        .lines()
        .filter_map(|line| line.strip_prefix("permissive "))
        .collect();
    for line in rules.lines() {
        let mut parts = line.splitn(4, ' ');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("type"), Some("su"), Some("{"), Some(attributes)) => {
                writeln!(output, "typeattribute hassmic {{ {attributes}").map_err(|_| "encode domain rules")?;
            }
            (Some(verb @ ("allow" | "allowxperm")), Some(source), Some("su"), Some(rest))
                if source != "su" && valid_name(source) =>
            {
                writeln!(output, "{verb} {source} hassmic {rest}").map_err(|_| "encode domain rules")?;
            }
            (Some("type_transition"), Some("su"), Some(executable), Some(rest)) => {
                if let Some(domain) = rest
                    .strip_prefix("process ")
                    .filter(|name| valid_name(name) && !permissive.contains(name))
                {
                    writeln!(output, "type_transition hassmic {executable} process {domain}\nallow hassmic {domain} process {{ transition siginh rlimitinh noatsecure }}")
                        .map_err(|_| "encode domain transition")?;
                }
            }
            _ => (),
        }
    }
    Ok(output)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{fs, io::Write, os::unix::fs::PermissionsExt, process::ExitCode};

    use super::super::{
        report_install,
        tests::{Fixture, snapshot},
    };

    // T1 exercises the installer with a scratch tree and in-process effects.
    // Keep the existing selector for the activation suite and review witness.
    #[test]
    fn t3_a2_device_install_policy_digest_refusal_reports_pin() {
        let mut fixture = Fixture::new(false);
        fixture.host.verify_pinned_policy = true;
        let tool = "data/local/stage/magiskpolicy";
        let mut elf = [0; 20];
        elf[..6].copy_from_slice(b"\x7fELF\x01\x01");
        elf[18..].copy_from_slice(&40_u16.to_le_bytes());
        fixture.write(tool, &elf);
        fs::set_permissions(fixture.path(tool), fs::Permissions::from_mode(0o700)).unwrap();
        let before = snapshot(fixture.root.path());

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let exit = report_install(fixture.call(true).map(str::to_owned), &mut stdout, &mut stderr);
        let stderr = String::from_utf8(stderr).unwrap();
        let policy_calls = fixture
            .host
            .calls
            .iter()
            .filter(|call| call.as_str() == "policy")
            .count();
        let effect_calls = fixture.host.calls.len() + fixture.host.step_and_label_calls;
        let after = snapshot(fixture.root.path());

        assert_eq!(exit, ExitCode::from(1));
        assert_eq!(stdout, b"");
        assert_eq!(
            stderr,
            "echo-bridge install: magiskpolicy checksum mismatch. Expected SHA-256 \
             e5fafc1fa9486950ce9ba476f5723754d260014515ced72b4560238e6c560f3a.\n"
        );
        assert_eq!(policy_calls, 0);
        assert_eq!(effect_calls, 0);
        assert_eq!(after, before);
        writeln!(
            std::io::stdout(),
            "exit={exit:?} stdout={stdout:?} stderr={stderr:?} \
             policy_calls={policy_calls} effect_calls={effect_calls} tree_unchanged={}",
            after == before
        )
        .unwrap();
    }
}
