"""Carry the Codex runtime from an earlier verified release (ADR 0028: its ARMv7 build is not reproducible).

The installed release's bin/codex-app-server and bin/cacert.pem are shared across slots, so an update must
ship the same bytes. Preferred source: that release's dist directory, checked through SHA256SUMS by the
full kit verifier. Recovery source, when that dist is gone: its extracted bundle, whose MANIFEST must list
exactly the files present with matching digests. A bare directory of executables is never accepted.
This path expires with B1 story 003 (per-slot assets).
"""
from pathlib import Path
import re
import subprocess
import sys

from package_screen import BundleError, digest

CARRIED = ("bin/codex-app-server", "bin/cacert.pem")
ATTRIBUTION = ("licenses/codex/LICENSE", "licenses/codex/NOTICE")
LEAVES = ("codex-app-server", "cacert.pem", "LICENSE", "NOTICE")


def check_record(record, files, version):
    """A carried_from record names its source release and exactly the carried digests."""
    form = record.get("form") if isinstance(record, dict) else None
    keys = {"version", "source_commit", "form", "files"} | ({"archive_sha256"} if form == "dist" else set())
    if (form not in ("dist", "bundle") or set(record) != keys or not re.fullmatch(r"[0-9a-f]{40}", str(record["source_commit"]))
            or (form == "dist" and not re.fullmatch(r"[0-9a-f]{64}", str(record["archive_sha256"])))
            or record["files"] != {name: files.get(name) for name in CARRIED}):
        raise BundleError("invalid carried Codex record")
    version(record["version"])


def bundle_payload(kit, root):
    """Every regular file of an extracted release; links and other types are refused."""
    payload = {}
    for path in sorted(root.rglob("*")):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise BundleError("unsafe bundle member")
        if path.is_file():
            name = path.relative_to(root).as_posix()
            if not kit.safe_name(name):
                raise BundleError("unsafe bundle member")
            payload[name] = path.read_bytes()
    if "MANIFEST" not in payload:
        raise BundleError("missing release manifest")
    return payload


def pinned_codex(kit, env):
    """The Codex release this build pins: the newest stable one, or CODEX_RELEASE."""
    output = subprocess.check_output([sys.executable, str(kit.ROOT / "scripts/codex_release.py"), "resolve", str(kit.ROOT)],
                                     cwd=kit.ROOT, env=env, text=True)
    commits = re.findall(r"(?m)^commit=([0-9a-f]{40})$", output)
    if len(commits) != 1:
        raise BundleError("missing pinned Codex release")
    return commits[0]


def carried_codex(kit, source, out, pin):
    """Codex runtime and attribution from an earlier release, verified against its own records."""
    sums = source / "SHA256SUMS"
    if sums.is_file() and not sums.is_symlink():
        archives = sorted(source.glob("echo-*-armv7.tar.gz"))
        if len(archives) != 1:
            raise BundleError("carry source must hold one release archive")
        manifest = kit.verify(archives[0], sums)
        payload = kit.archive_payload(archives[0])
        form = {"form": "dist", "archive_sha256": digest(archives[0].read_bytes())}
    elif (source / "MANIFEST").is_file() and not (source / "MANIFEST").is_symlink():
        manifest, payload, _ = kit.verify_payload(bundle_payload(kit, source))
        form = {"form": "bundle"}
    else:
        raise BundleError("carry source is neither a dist nor a release bundle")
    if manifest["format"] != 2:
        raise BundleError("carry source is not a native release")
    if manifest["components"]["codex"]["source_commit"] != pin:
        raise BundleError("carried Codex source differs from the pinned release")
    out.mkdir()
    for name, leaf in zip((*CARRIED, *ATTRIBUTION), LEAVES, strict=True):
        (out / leaf).write_bytes(payload[name])
    (out / "codex-app-server").chmod(0o755)
    licenses = {name: data for name, data in payload.items()
                if name.startswith(("licenses/codex/", "licenses/spdx/")) and name not in ATTRIBUTION}
    record = {"version": manifest["version"], "source_commit": manifest["source_commit"], **form,
              "files": {name: manifest["files"][name] for name in CARRIED}}
    return record, licenses


def prepare(kit, env, out):
    """None without ECHO_CODEX_ARMV7_FROM; else (pinned commit, carried_from record, license texts)."""
    carry = env.get("ECHO_CODEX_ARMV7_FROM", "").strip()
    if not carry:
        return None
    pin = pinned_codex(kit, env)
    print("release-kit: carrying Codex from " + carry, flush=True)
    record, licenses = carried_codex(kit, Path(carry).resolve(strict=True), out, pin)
    return pin, record, licenses
