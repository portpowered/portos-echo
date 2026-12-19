"""The screen packs a release bundle carries under `screenpacks/`.

echo-setup installs them over adb (crates/echo-setup/src/install/packs.rs),
so a first boot shows the default character with no network and no
published release. The bundle carries the default eyes and Claudia.

Claudia's art and script are anabology's and Port OS's, under her own notice
rather than this repository's licence: they are never committed here. The
build fetches them unmodified from portpowered/portos-characters at the
commit release/claudia.json pins, checks every file against that pin and her
character.json, and packs them with the notice's Claudia section and a
licence that is not Apache-2.0.
"""
import gzip
import io
import json
import os
from pathlib import Path
import re
import tarfile
import urllib.request
import zipfile

from package_screen import BundleError, digest

ROOT = Path(__file__).resolve().parents[1]
CLAUDIA_PIN = ROOT / "release/claudia.json"
PREFIX = "screenpacks/"
PACK_LIMIT = 65 * 1024**2
NOTICE = "NOTICE.txt"
# The pack's own files: her definition, script and art, and the notice.
CLAUDIA_FILES = ("character.json", "character.js", "portrait.png", "poster.png")


def pin():
    # The release kit's tests pin synthetic stand-ins for her files.
    data = json.loads(Path(os.environ.get("ECHO_CLAUDIA_PIN") or CLAUDIA_PIN).read_text())
    if (not re.fullmatch(r"[0-9a-f]{40}", data["commit"]) or data["license"] == "Apache-2.0"
            or set(data["files"]) != {*CLAUDIA_FILES, "NOTICE.md"}):
        raise BundleError("invalid Claudia pin")
    return data


def github(repository, commit, path):
    """A file at the pinned commit; Git LFS files come from the media host."""
    raw = f"https://raw.githubusercontent.com/{repository}/{commit}/{path}"
    with urllib.request.urlopen(raw, timeout=120) as response:
        data = response.read()
    if data.startswith(b"version https://git-lfs.github.com/spec/"):
        media = f"https://media.githubusercontent.com/media/{repository}/{commit}/{path}"
        with urllib.request.urlopen(media, timeout=300) as response:
            data = response.read()
    return data


def source(pinned, fetch=None):
    """Every pinned file, checked. ECHO_CLAUDIA_DIR reads a local checkout of
    the pinned commit instead of the network."""
    local = os.environ.get("ECHO_CLAUDIA_DIR")
    if fetch is None:
        if local:
            fetch = lambda _repository, _commit, path: (Path(local) / path).read_bytes()  # noqa: E731
        else:
            fetch = github
    directory, files = pinned["directory"], {}
    for name, expected in sorted(pinned["files"].items()):
        path = pinned["notice"] if name == "NOTICE.md" else f"{directory}/{name}"
        data = fetch(pinned["repository"], pinned["commit"], path)
        if digest(data) != expected:
            raise BundleError(f"Claudia {name} differs from its pin")
        files[name] = data
    definition = json.loads(files["character.json"])
    assets = {asset["path"]: asset for asset in definition.get("assets", [])}
    if definition.get("kind") != "script" or definition.get("entry") != "character.js" or set(assets) != set(CLAUDIA_FILES[1:]):
        raise BundleError("invalid Claudia definition")
    for name, asset in assets.items():
        if asset["bytes"] != len(files[name]) or asset["sha256"] != digest(files[name]):
            raise BundleError(f"Claudia {name} differs from her definition")
    return files


def claudia_notice(pinned, notice):
    """The notice's Claudia section, and where it came from."""
    match = re.search(r"(?ms)^## Claudia\n.*?(?=^## |\Z)", notice.decode())
    if match is None or "redistribute" not in match[0]:
        raise BundleError("Claudia notice section missing")
    origin = f"https://github.com/{pinned['repository']}/tree/{pinned['commit']}/{pinned['directory']}"
    return (match[0].rstrip() + f"\n\nSource: {origin}\n").encode()


def archive(files):
    """A deterministic pack archive: sorted USTAR members, no times or owners."""
    buffer = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buffer, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as target:
            for name, data in sorted(files.items()):
                info = tarfile.TarInfo(name)
                info.size, info.mode, info.mtime = len(data), 0o644, 0
                target.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def claudia_pack(fetch=None):
    """(asset name, archive bytes) for Claudia's pack."""
    pinned = pin()
    files = source(pinned, fetch)
    manifest = {
        "format": 1, "name": pinned["name"], "version": pinned["version"],
        "character": {"rest": "poster.png", "script": "character.json"},
        "license": pinned["license"], "notice": NOTICE,
    }
    members = {name: files[name] for name in CLAUDIA_FILES}
    members[NOTICE] = claudia_notice(pinned, files["NOTICE.md"])
    members["pack.json"] = json.dumps(manifest, sort_keys=True, indent=2).encode() + b"\n"
    return f"{pinned['name']}-{pinned['version']}.screenpack.tar.gz", archive(members)


def read(data):
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as source:
        members = source.getmembers()
        if len(members) > 64 or any(not m.isfile() for m in members):
            raise BundleError("invalid carried pack members")
        files = {m.name: source.extractfile(m).read() for m in members}
    if len(files) != len(members):
        raise BundleError("duplicate carried pack member")
    return files


def verify_claudia(data):
    """Claudia's carried pack is her pinned files, her notice, and no Apache claim."""
    pinned = pin()
    files = read(data)
    manifest = json.loads(files.get("pack.json", b"{}"))
    if set(files) != {*CLAUDIA_FILES, NOTICE, "pack.json"} or manifest.get("license") != pinned["license"]:
        raise BundleError("invalid Claudia pack")
    if "apache" in manifest["license"].lower() or manifest.get("notice") != NOTICE or b"anabology" not in files[NOTICE]:
        raise BundleError("Claudia pack licence or notice")
    if any(digest(files[name]) != pinned["files"][name] for name in CLAUDIA_FILES):
        raise BundleError("Claudia pack differs from its pin")
    return files


def exclude_screen_pack(name, files, binaries):
    for data in files.values():
        if any(data in binary for binary in binaries):
            raise BundleError(f"{name} data embedded in executable or JavaScript")


def exclude_companion_from_apk(files, data):
    if any(content in data for content in files.values()):
        raise BundleError("companion data embedded in APK")
    apk = io.BytesIO(data)
    if zipfile.is_zipfile(apk):
        with zipfile.ZipFile(apk) as source:
            for member in source.infolist():
                entry = source.read(member)
                if any(content in entry for content in files.values()):
                    raise BundleError("companion data embedded in APK")


def bundle_members(default_archive, claudia):
    """The bundle's `screenpacks/` members: the default eyes and Claudia."""
    name, data = claudia
    if len(default_archive.read_bytes()) > PACK_LIMIT or len(data) > PACK_LIMIT:
        raise BundleError("carried pack too large")
    return {PREFIX + default_archive.name: default_archive.read_bytes(), PREFIX + name: data}


def verify_bundle(payload, release, default_asset, binaries):
    """The bundle carries exactly the default eyes (the release's own asset)
    and Claudia; none of their data is in the executable or the page."""
    carried = {name: data for name, data in payload.items() if name.startswith(PREFIX)}
    default = PREFIX + f"default-{release}.screenpack.tar.gz"
    claudia = PREFIX + "{name}-{version}.screenpack.tar.gz".format(**pin())
    if set(carried) != {default, claudia} or carried[default] != default_asset.read_bytes():
        raise BundleError("carried screen packs mismatch")
    exclude_screen_pack("Claudia", verify_claudia(carried[claudia]), binaries)
    return carried
