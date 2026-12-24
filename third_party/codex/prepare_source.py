"""Prepare an official Codex release checkout for the Android ARMv7 build.

These steps replace the retired release-specific patch files 0001, 0002 and
the first 0004. Each finds its place by content, so it applies to whichever
release the build selected, and each stops the build when its anchor is gone.
ADR 0028 rules: external locked dependencies are preserved, mode constants are
only widened losslessly, and no filesystem behaviour changes.

Embedded preparation also versions private Cargo paths so the combined
workspace can keep denying wildcard dependency requirements, and applies the
patch files EMBEDDED_PATCHES names with `git apply`, which refuses a patch
whose context moved.

    prepare_source.py <codex checkout>
    prepare_source.py --embed <codex checkout>
    prepare_source.py --mxc <work directory>
"""
import copy
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

PLACEHOLDER = "0.0.0"
VENDORED = 'openssl-sys = { workspace = true, features = ["vendored"] }'
ANDROID_TABLE = "[target.armv7-linux-androideabi.dependencies]"
MODE_FILE = "codex-rs/exec-server/src/no_follow/unix.rs"
BARE_MODE = re.compile(r"(?<!u32::from\()libc::(S_IF[A-Z]+)")
MXC_SOURCE = "git+https://github.com/microsoft/mxc?rev="
EMBEDDED_GIT_REQUIREMENTS = {
    "mxc-sdk": MXC_SOURCE,
    "nucleo": "git+https://github.com/helix-editor/nucleo.git?rev=",
}
MXC_HOSTS = 'any(target_os = "windows", target_os = "linux", target_os = "macos")'
MXC_CALL = re.compile(r"^([ \t]*)crate::mxc_engine::run::\w+\(.*\);$")
FUNCTION = re.compile(r"^(?:pub(?:\([a-z]+\))? )?(?:async )?fn ")
PRIVATE_PATH = re.compile(r'(?P<key>\bpath\s*=\s*)"(?P<path>[^"\n]+)"')
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
PATCHES = Path(__file__).resolve().parent / "patches"
# Applied to the embedded source only, in order.
EMBEDDED_PATCHES = (
    "0004-direct-web-run-literature-search.patch",
    "0005-realtime-v2-webrtc-chatgpt.patch",
    "0006-live-api-and-mcp-sign-in.patch",
)
PATCHED_FILE = re.compile(r"^--- a/(.+)$", re.MULTILINE)


class PrepareError(Exception):
    pass


def packages(lock_text):
    return tomllib.loads(lock_text)["package"]


def external(lock_text):
    return [package for package in packages(lock_text) if "source" in package]


def align_lock(root):
    """Give every local workspace entry in Cargo.lock the workspace version.

    A release tag sets the workspace version in Cargo.toml and leaves the lock's
    local entries at the placeholder, so `cargo --locked` refuses the tree."""
    manifest = tomllib.loads((root / "codex-rs/Cargo.toml").read_text())
    expected = manifest["workspace"]["package"]["version"]
    path = root / "codex-rs/Cargo.lock"
    original = path.read_text()
    local = {package["name"] for package in packages(original) if "source" not in package}
    blocks = original.split("\n[[package]]\n")
    for index, block in enumerate(blocks[1:], start=1):
        if re.search(r'^source = "', block, re.M):
            continue
        blocks[index] = align_block(block, expected)
    aligned = "\n[[package]]\n".join(blocks)
    # A dependency is listed as "name version" only when two versions of it are locked.
    aligned = re.sub(r'^ "([^" ]+) ' + re.escape(PLACEHOLDER) + r'"',
                     lambda match: f' "{match[1]} {expected}"' if match[1] in local else match[0],
                     aligned, flags=re.M)
    if external(aligned) != external(original):
        raise PrepareError("lock alignment changed an external dependency")
    for package in packages(aligned):
        if "source" not in package and package["version"] != expected:
            raise PrepareError(f"local package {package['name']} is locked at {package['version']}; expected {expected}")
    return (path, aligned), expected, len(local)


def align_block(block, expected):
    match = re.search(r'^version = "([^"]+)"$', block, re.M)
    name = re.search(r'^name = "([^"]+)"$', block, re.M)
    if not match or not name:
        raise PrepareError("unreadable local lock entry")
    if match[1] not in (PLACEHOLDER, expected):
        raise PrepareError(f"local package {name[1]} is locked at {match[1]}; expected {expected}")
    return block[:match.start(1)] + expected + block[match.end(1):]


def vendor_openssl(root):
    """Build OpenSSL from source for Android ARMv7 only, as upstream does for musl.

    The build has no static OpenSSL prefix for this target. TLS verification and
    the CA bundle are unchanged, and no other target's dependencies change."""
    path = root / "codex-rs/core/Cargo.toml"
    text = path.read_text()
    if VENDORED not in text.splitlines():
        raise PrepareError("OpenSSL anchor missing: core/Cargo.toml no longer vendors openssl-sys for any target")
    if ANDROID_TABLE in text:
        raise PrepareError("OpenSSL step is stale: core/Cargo.toml already has an Android ARMv7 dependency table")
    addition = ("\n# Build OpenSSL from source for the Android ARMv7 deployment.\n"
                + ANDROID_TABLE + "\n" + VENDORED + "\n")
    prepared = text.rstrip("\n") + "\n" + addition
    before, after = tomllib.loads(text), tomllib.loads(prepared)
    added = after["target"].pop("armv7-linux-androideabi")
    if after != before or added != {"dependencies": {"openssl-sys": {"workspace": True, "features": ["vendored"]}}}:
        raise PrepareError("OpenSSL step changed more than the Android ARMv7 dependency table")
    return path, prepared


def widen_modes(root):
    """Widen libc mode constants to u32 on the statx and fstatat paths.

    Android ARMv7 libc mode constants are u16 while the mode fields compared
    with them are u32. `u32::from` is lossless on every target; the masks, the
    syscalls and the symlink rejection are unchanged."""
    path = root / MODE_FILE
    if not path.is_file():
        raise PrepareError("mode-width anchor missing: " + MODE_FILE)
    text = path.read_text()
    anchors = {"statx": "u32::from(metadata.stx_mode) & libc::S_IFMT",
               "fstatat": "metadata.st_mode & libc::S_IFMT"}
    for name, anchor in anchors.items():
        if anchor not in text:
            raise PrepareError(f"mode-width anchor missing: the {name} path no longer reads `{anchor}`")
    allowed = re.compile(r"(?:& |kind == )libc::S_IF[A-Z]+")
    if len(allowed.findall(text)) != len(BARE_MODE.findall(text)):
        raise PrepareError("mode-width step is stale: a libc mode constant is used outside a mask or comparison")
    widened = BARE_MODE.sub(r"u32::from(libc::\1)", text)
    if BARE_MODE.search(widened) or widened.count("u32::from(libc::S_IF") != len(BARE_MODE.findall(text)):
        raise PrepareError("mode-width step did not widen every constant")
    return (path, widened), len(BARE_MODE.findall(text))


def private_dependencies(manifest):
    for section in (manifest, manifest.get("workspace", {}), *manifest.get("target", {}).values()):
        for kind in DEPENDENCY_TABLES:
            yield from section.get(kind, {}).values()


def path_versions(workspace, path, text, release):
    """Give private path dependencies explicit requirements without changing their source."""
    original = tomllib.loads(text)
    expected = copy.deepcopy(original)
    versions = {}
    for dependency in private_dependencies(expected):
        if not isinstance(dependency, dict) or "path" not in dependency or "version" in dependency:
            continue
        relative = dependency["path"]
        target = (path.parent / relative / "Cargo.toml").resolve()
        if not target.is_relative_to(workspace):
            raise PrepareError(f"embedded path dependency leaves the prepared workspace: {relative}")
        if not target.is_file():
            raise PrepareError(f"embedded path dependency has no manifest: {relative}")
        package = tomllib.loads(target.read_text(encoding="utf-8")).get("package", {})
        version = package.get("version")
        if version == {"workspace": True}:
            version = release
        if not isinstance(version, str):
            raise PrepareError(f"embedded path dependency has no concrete version: {relative}")
        dependency["version"] = versions[relative] = "=" + version
    if not versions:
        return text
    prepared = "\n".join(add_path_version(line, versions) for line in text.split("\n"))
    if tomllib.loads(prepared) != expected:
        raise PrepareError(f"embedded dependency path anchors changed: {path.relative_to(workspace)}")
    return prepared


def add_path_version(line, versions):
    match = PRIVATE_PATH.search(line)
    if not match or match["path"] not in versions or line.lstrip().startswith("#"):
        return line
    version = json.dumps(versions[match["path"]])
    if line[:match.start()].strip().endswith(("{", ",")):
        return f"{line[:match.end()]}, version = {version}{line[match.end():]}"
    if not line[:match.start()].strip():
        return f"{line}\nversion = {version}"
    return line


def version_private_paths(workspace, release, prepared_core):
    core_path, core_text = prepared_core
    edits = {}
    for path in sorted(workspace.rglob("Cargo.toml")):
        text = core_text if path == core_path else path.read_text(encoding="utf-8")
        prepared = path_versions(workspace, path, text, release)
        if path == core_path or text != prepared:
            edits[path] = prepared
    return edits


def version_locked_git(text, lock_text):
    """Keep the two reviewed Git sources and make their locked versions explicit."""
    original = tomllib.loads(text)
    expected = copy.deepcopy(original)
    dependencies = expected["workspace"].get("dependencies", {})
    for name, prefix in EMBEDDED_GIT_REQUIREMENTS.items():
        declared = dependencies.get(name, {})
        if not declared or "version" in declared:
            continue
        rev = declared.get("rev")
        if not isinstance(rev, str) or "git+" + declared.get("git", "") + "?rev=" != prefix:
            raise PrepareError(f"embedded Git dependency identity changed: {name}")
        matched = [p["version"] for p in packages(lock_text) if p["name"] == name
                   and p.get("source", "").startswith(prefix + rev + "#")]
        anchor = re.compile(rf"^{re.escape(name)}\s*=\s*\{{", re.MULTILINE)
        if len(matched) != 1 or len(anchor.findall(text)) != 1:
            raise PrepareError(f"embedded Git dependency version anchor changed: {name}")
        declared["version"] = "=" + matched[0]
        text = anchor.sub(lambda match: match[0] + f' version = "={matched[0]}",', text)
    if tomllib.loads(text) != expected:
        raise PrepareError("embedded Git dependency preparation changed unrelated fields")
    return text


def version_locked_openssl(text, lock_text):
    original = tomllib.loads(text)
    dependencies = original["workspace"].get("dependencies", {})
    if dependencies.get("openssl-sys") != "*":
        return text
    matched = [p["version"] for p in packages(lock_text) if p["name"] == "openssl-sys"
               and p.get("source") == "registry+https://github.com/rust-lang/crates.io-index"]
    anchor = 'openssl-sys = "*"'
    if len(matched) != 1 or text.count(anchor) != 1:
        raise PrepareError("embedded OpenSSL version anchor changed")
    version = "=" + matched[0]
    dependencies["openssl-sys"] = version
    prepared = text.replace(anchor, f'openssl-sys = "{version}"')
    if tomllib.loads(prepared) != original:
        raise PrepareError("embedded OpenSSL preparation changed unrelated fields")
    return prepared


def update_etherparse(text):
    """Select the compatible registry patch that fixes RUSTSEC-2026-0596, 0720 and 0721."""
    original = tomllib.loads(text)
    linux = original.get("target", {}).get('cfg(target_os = "linux")', {})
    dependency = linux.get("dependencies", {}).get("etherparse", {})
    if dependency.get("version") != "=0.21.1":
        return text
    anchor = 'etherparse = { version = "=0.21.1",'
    if text.count(anchor) != 1:
        raise PrepareError("embedded etherparse version anchor changed")
    dependency["version"] = "=0.21.2"
    prepared = text.replace(anchor, 'etherparse = { version = "=0.21.2",')
    if tomllib.loads(prepared) != original:
        raise PrepareError("embedded etherparse preparation changed unrelated fields")
    return prepared


def embedded_manifests(workspace, version, lock_text, prepared_core):
    manifests = version_private_paths(workspace, version, prepared_core)
    root = workspace / "Cargo.toml"
    root_text = manifests.get(root, root.read_text(encoding="utf-8"))
    manifests[root] = version_locked_openssl(version_locked_git(root_text, lock_text), lock_text)
    sandbox = workspace / "linux-sandbox/Cargo.toml"
    if sandbox.is_file():
        manifests[sandbox] = update_etherparse(manifests.get(sandbox, sandbox.read_text(encoding="utf-8")))
    return manifests.items()


def gate_code_mode_wrappers(workspace):
    path = workspace / "core/src/tools/spec_plan.rs"
    if not path.is_file():
        raise PrepareError("code-mode wrapper anchor missing: core/src/tools/spec_plan.rs")
    text = path.read_text(encoding="utf-8")
    anchor = """    if !matches!(tool_mode, ToolMode::CodeMode | ToolMode::CodeModeOnly) {
        return (BTreeMap::new(), None);
    }

    let mut code_mode_tool_names = BTreeMap::new();"""
    if text.count(anchor) != 1:
        raise PrepareError("code-mode wrapper anchor must occur exactly once in core/src/tools/spec_plan.rs")
    gated = anchor.replace(
        "ToolMode::CodeModeOnly) {",
        "ToolMode::CodeModeOnly)\n"
        "        || !turn_context.config.features.enabled(Feature::CodeModeHost)\n"
        "    {",
    )
    return path, text.replace(anchor, gated)


def linux_platform_probe(root):
    """Keep the locked os_info API and detect platform metadata without forking."""
    path = root / "os-info/src/linux/mod.rs"
    text = path.read_text(encoding="utf-8")
    replacements = (
        ("mod lsb_release;\n", ""),
        ("use crate::{architecture, bitness, Info, Type};", "use crate::{Bitness, Info, Type};"),
        ("lsb_release::get()\n        .or_else(file_release::get)", "file_release::get()"),
        ("info.bitness = bitness::get();", """info.bitness = if usize::BITS == 64 {
        Bitness::X64
    } else {
        Bitness::X32
    };"""),
        ("info.architecture = architecture::get();", """info.architecture = nix::sys::utsname::uname()
        .ok()
        .and_then(|value| value.machine().to_str().map(str::to_owned));"""),
    )
    for original, prepared in replacements:
        if text.count(original) != 1:
            raise PrepareError("os_info Linux platform probe anchor changed")
        text = text.replace(original, prepared)
    return path, text


def embedded_declaration_reader(workspace):
    """Project a speculative step through Codex's own router and serializers."""
    additions = (
        ("core/src/codex_thread.rs", "    /// Resolves the model selected for future turns",
         """    /// Read the model-facing tools without admitting a turn.
    pub async fn echo_tool_declarations(&self) -> CodexResult<Vec<serde_json::Value>> {
        let turn = self.session.new_default_turn().await;
        let cancel = tokio_util::sync::CancellationToken::new();
        let step = self.session.capture_speculative_step_context(turn, &cancel).await?;
        let specs = step.tool_router.model_visible_specs();
        let tools = if step.settings.model_info.use_responses_lite {
            codex_tools::create_tools_json_for_responses_lite(specs.iter())
        } else {
            codex_tools::create_tools_json_for_responses_api(&specs)
        }?;
        Ok(tools)
    }

"""),
        ("app-server/src/in_process.rs", "impl ThreadPermissionsReader {\n",
         """    /// Read declarations from a thread owned by this embedded server.
    pub async fn echo_tool_declarations(&self, id: ThreadId) -> IoResult<Vec<serde_json::Value>> {
        let manager = self.thread_manager.get().and_then(Weak::upgrade)
            .ok_or_else(|| IoError::new(ErrorKind::BrokenPipe, "embedded app server is closed"))?;
        let thread = manager.get_thread(id).await.map_err(|err| IoError::new(ErrorKind::NotFound, err))?;
        thread.echo_tool_declarations().await.map_err(IoError::other)
    }

"""),
        ("app-server-client/src/lib.rs", "    /// Reads effective permissions for a thread loaded in this embedded server.",
         """    /// Read model-facing declarations without sending an RPC or starting a turn.
    pub async fn echo_tool_declarations(&self, id: ThreadId) -> IoResult<Vec<serde_json::Value>> {
        self.thread_permissions_reader.echo_tool_declarations(id).await
    }

"""),
    )
    for relative, anchor, method in additions:
        path = workspace / relative
        text = path.read_text(encoding="utf-8")
        if text.count(anchor) != 1:
            raise PrepareError(f"embedded declaration reader anchor must occur exactly once in {relative}")
        replacement = anchor + method if anchor.endswith("\n") else method + anchor
        yield path, text.replace(anchor, replacement)


def embedded_realtime_shutdown(workspace, sources):
    """Cancel provider setup before thread shutdown waits on its submission queue."""
    replacements = (
        ("core/src/codex_thread.rs",
         "    pub async fn shutdown_and_wait(&self) -> CodexResult<()> {\n",
         "    pub async fn shutdown_and_wait(&self) -> CodexResult<()> {\n"
         "        self.session.conversation.echo_thread_shutdown.cancel();\n"),
        ("core/src/realtime_conversation.rs",
         "    recovery_required: AtomicBool,\n",
         "    recovery_required: AtomicBool,\n    pub(crate) echo_thread_shutdown: CancellationToken,\n"),
        ("core/src/realtime_conversation.rs",
         "            recovery_required: AtomicBool::new(false),\n",
         "            recovery_required: AtomicBool::new(false),\n"
         "            echo_thread_shutdown: CancellationToken::new(),\n"),
        ("core/src/realtime_conversation.rs",
         "    let prepared_start = match prepare_realtime_start(sess, params).await {\n",
         "    let shutdown = &sess.conversation.echo_thread_shutdown;\n"
         "    let preparation = prepare_realtime_start(sess, params).or_cancel(shutdown).await?;\n"
         "    let mut prepared_start = match preparation {\n"),
        ("core/src/realtime_conversation.rs",
         "    if let Err(err) = handle_start_inner(sess, &sub_id, prepared_start).await {\n",
         "    prepared_start.attachment_control.token = shutdown.child_token();\n"
         "    if let Err(err) = handle_start_inner(sess, &sub_id, prepared_start).await {\n"),
    )
    for relative, anchor, replacement in replacements:
        path = workspace / relative
        text = sources[path] if path in sources else path.read_text(encoding="utf-8")
        if text.count(anchor) != 1:
            raise PrepareError(f"embedded realtime shutdown anchor must occur exactly once in {relative}")
        sources[path] = text.replace(anchor, replacement)


def embedded_patches(root, check):
    """Check, or apply, the embedded patch files at the checkout root. Each may build on those before it.

    The check applies them to a scratch copy of the files they name. One `git apply --check` of them all
    refuses a second patch to the same file on Windows (git 2.56, "wrong type")."""
    if not check:
        return apply_patches(root)
    texts = [(PATCHES / name).read_text("utf-8") for name in EMBEDDED_PATCHES]
    with tempfile.TemporaryDirectory(prefix="codex-patches-") as scratch:
        for path in {path for text in texts for path in PATCHED_FILE.findall(text)}:
            if (root / path).is_file():
                (Path(scratch) / path).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(root / path, Path(scratch) / path)
        return apply_patches(scratch)


def apply_patches(root):
    command = ["git", "-c", "core.autocrlf=false", "-C", str(root), "apply", "-p1", "-"]
    for name in EMBEDDED_PATCHES:
        result = subprocess.run(command, input=(PATCHES / name).read_bytes(), capture_output=True, check=False)
        if result.returncode != 0:
            reason = result.stderr.decode("utf-8", "replace").splitlines()
            raise PrepareError(f"embedded patch {name} does not apply: {reason[0] if reason else 'git gave no reason'}")


def gate_mxc(sdk):
    """Configure out, on hosts without it, the engine's calls into its `run` module.

    The locked SDK compiles `mod run` only for Windows, Linux and macOS, yet two
    dispatch functions name it unconditionally, so no other target compiles.
    Both first return an error on such a host, so the calls were unreachable
    there. On the three supported hosts the compiled code is unchanged."""
    engine = sdk / "src/core/mxc_engine"
    module, dispatch = engine / "mod.rs", engine / "dispatch.rs"
    if not module.is_file() or not dispatch.is_file():
        raise PrepareError("mxc anchor missing: the SDK has no engine dispatch module")
    text = dispatch.read_text()
    refusal = f"#[cfg(not({MXC_HOSTS}))]"
    if f"#[cfg({MXC_HOSTS})]\nmod run;" not in module.read_text() or refusal not in text:
        raise PrepareError("mxc step is stale: the engine no longer configures `run` out by host")
    prepared, checked, count = [], False, 0
    for line in text.split("\n"):
        checked = "ensure_host_supported()?;" in line or (checked and not FUNCTION.match(line))
        if "crate::mxc_engine::run::" in line and (not prepared or prepared[-1].strip() != f"#[cfg({MXC_HOSTS})]"):
            call = MXC_CALL.match(line)
            if not call or not checked:
                raise PrepareError("mxc step is stale: a use of `run` is not a statement behind the host check")
            prepared.append(f"{call[1]}#[cfg({MXC_HOSTS})]")
            count += 1
        prepared.append(line)
    return (dispatch, "\n".join(prepared)), count


def vendor_mxc(work):
    """Vendor the exact mxc-sdk checkout cargo locked, with `gate_mxc` applied.

    `metadata.json` is `cargo metadata --locked` for the Android target, so the
    checkout is the one the release's lock names. The override is a private
    `paths` entry beside pagable's; Cargo.lock is not touched."""
    packages = json.loads((work / "metadata.json").read_text())["packages"]
    found = [package for package in packages if package["name"] == "mxc-sdk"]
    if not found:
        print("prepare-source: mxc-sdk is not locked by this release")
        return
    if len(found) != 1 or not (found[0].get("source") or "").startswith(MXC_SOURCE):
        raise PrepareError("mxc step is stale: mxc-sdk is not the single locked git checkout")
    sdk = Path(found[0]["manifest_path"]).parent
    root = next((parent for parent in (sdk, *sdk.parents) if (parent / ".cargo-ok").is_file()), None)
    if root is None:
        raise PrepareError("mxc anchor missing: mxc-sdk is not in a cargo git checkout")
    _, count = gate_mxc(sdk)
    if count == 0:
        print("prepare-source: mxc-sdk needs no Android gate")
        return
    vendor = work / "vendor/mxc"
    vendor.parent.mkdir(exist_ok=True)
    shutil.copytree(root, vendor, symlinks=True, ignore=shutil.ignore_patterns(".git"))
    (path, text), count = gate_mxc(vendor / sdk.relative_to(root))
    path.write_text(text, newline="\n")
    config = work / "cargo-config.toml"
    paths = tomllib.loads(config.read_text())["paths"] if config.is_file() else []
    paths.append(str(vendor / sdk.relative_to(root)))
    config.write_text("paths = [" + ", ".join(json.dumps(path) for path in paths) + "]\n")
    print(f"prepare-source: mxc-sdk={found[0]['source'].rsplit('#', 1)[-1]} android_gates={count}")


def main(arguments):
    if len(arguments) == 2 and arguments[0] == "--mxc":
        return vendor_mxc(Path(arguments[1]))
    embedded = len(arguments) == 2 and arguments[0] == "--embed"
    if not embedded and len(arguments) != 1:
        raise PrepareError("usage: prepare_source.py [--embed] <codex checkout> | --mxc <work directory>")
    root = Path(arguments[-1]).resolve()
    lock, version, local = align_lock(root)
    manifest = vendor_openssl(root)
    modes, widened = widen_modes(root)
    manifests = embedded_manifests(root / "codex-rs", version, lock[1], manifest) if embedded else (manifest,)
    embedded_sources = {}
    if embedded:
        workspace = root / "codex-rs"
        embedded_sources.update((linux_platform_probe(root), gate_code_mode_wrappers(workspace)))
        embedded_sources.update(embedded_declaration_reader(workspace))
        embedded_realtime_shutdown(workspace, embedded_sources)
        embedded_patches(root, check=True)
    # Nothing is written unless every step found its anchor. The release uses LF,
    # and the patches applied next expect it, so Windows must not write CRLF.
    for path, text in (lock, modes, *manifests, *embedded_sources.items()):
        path.write_text(text, encoding="utf-8", newline="\n")
    if embedded:
        embedded_patches(root, check=False)
    print(f"prepare-source: version={version} local_lock_entries={local} openssl=vendored-armv7 mode_constants_widened={widened}")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except PrepareError as error:
        print(f"build-codex-armv7: {error}", file=sys.stderr)
        sys.exit(1)
