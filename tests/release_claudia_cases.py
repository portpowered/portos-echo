"""Release witnesses for the packs the bundle carries, Claudia's above all.

Her art and script are never in this repository, so these cases pin
synthetic stand-ins (ECHO_CLAUDIA_PIN, ECHO_CLAUDIA_DIR) and check what the
build does with them: every file unmodified and checked against the pin and
her definition, her notice in the pack, a licence that is not Apache-2.0,
and the same archive from every build.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import tarfile
from unittest.mock import patch

from test_echo_install import require

ROOT = Path(__file__).resolve().parents[1]
COMMIT = "c" * 40
NOTICE = b"""# Notices

## Claudia

"Claudia" artwork by anabology, a synthetic stand-in. You may not reuse,
modify or redistribute it apart from Port OS.

## Others

Not hers.
"""


def sha(data):
    return hashlib.sha256(data).hexdigest()


def synthetic_claudia(work):
    """Her files at the pinned paths, and a pin naming them; returns the
    checkout and pin paths, which the build reads through the environment."""
    checkout = work / "portos-characters"
    directory = checkout / "characters/claudia"
    directory.mkdir(parents=True)
    files = {"character.js": b"window.portosCharacter.define({interface: 1, mount() {}});\n",
             "portrait.png": b"\x89PNG synthetic portrait " * 8, "poster.png": b"\x89PNG synthetic poster " * 8}
    definition = {"format": 1, "name": "Claudia", "kind": "script", "entry": "character.js",
                  "assets": [{"path": name, "bytes": len(data), "sha256": sha(data)} for name, data in files.items()],
                  "frame": {"width": 4, "height": 5}, "states": {"idle": "Idling"}}
    files["character.json"] = json.dumps(definition).encode()
    for name, data in files.items():
        (directory / name).write_bytes(data)
    (checkout / "characters/claudia/NOTICE.md").write_bytes(NOTICE)
    pin = {"name": "claudia", "version": "0.1.0", "repository": "portpowered/portos-characters", "commit": COMMIT,
           "directory": "characters/claudia", "notice": "characters/claudia/NOTICE.md",
           "license": "LicenseRef-Claudia-Art",
           "files": {**{name: sha(data) for name, data in files.items()}, "NOTICE.md": sha(NOTICE)}}
    pin_path = work / "claudia.json"
    pin_path.write_text(json.dumps(pin))
    os.environ.update(ECHO_CLAUDIA_DIR=str(checkout), ECHO_CLAUDIA_PIN=str(pin_path))
    return checkout, pin_path


def refused(function, message):
    try:
        function()
    except ValueError as error:
        require(str(error) == message, f"diagnostic {error!r}, expected {message!r}")
    else:
        raise AssertionError("accepted: " + message)


def pack_cases(packs, checkout):
    name, data = packs.claudia_pack()
    require(name == "claudia-0.1.0.screenpack.tar.gz" and packs.claudia_pack()[1] == data,
            "Claudia's pack is not one deterministic archive")
    files = packs.verify_claudia(data)
    source = checkout / "characters/claudia"
    require(all(files[leaf] == (source / leaf).read_bytes() for leaf in packs.CLAUDIA_FILES),
            "Claudia's files changed on the way into her pack")
    manifest = json.loads(files["pack.json"])
    require(manifest == {"format": 1, "name": "claudia", "version": "0.1.0", "license": "LicenseRef-Claudia-Art",
                         "notice": "NOTICE.txt", "character": {"rest": "poster.png", "script": "character.json"}},
            "Claudia's pack.json differs")
    notice = files["NOTICE.txt"].decode()
    require(notice.startswith("## Claudia\n") and "Not hers" not in notice
            and notice.endswith(f"Source: https://github.com/portpowered/portos-characters/tree/{COMMIT}/characters/claudia\n"),
            "Claudia's notice section differs")
    print("release-kit: claudia pack=deterministic files=unmodified license=LicenseRef-Claudia-Art notice=PASS")


def source_cases(packs, checkout):
    script = checkout / "characters/claudia/character.js"
    original = script.read_bytes()
    script.write_bytes(original + b"//")
    refused(packs.claudia_pack, "Claudia character.js differs from its pin")
    script.write_bytes(original)
    # The definition must name the files as they are, even when re-pinned.
    definition_path = checkout / "characters/claudia/character.json"
    definition = json.loads(definition_path.read_bytes())
    definition["assets"][0]["bytes"] += 1
    changed = json.dumps(definition).encode()
    pin_path = Path(os.environ["ECHO_CLAUDIA_PIN"])
    pin = json.loads(pin_path.read_text())
    saved = (definition_path.read_bytes(), pin_path.read_text())
    definition_path.write_bytes(changed)
    pin["files"]["character.json"] = sha(changed)
    pin_path.write_text(json.dumps(pin))
    refused(packs.claudia_pack, "Claudia character.js differs from her definition")
    pin["license"] = "Apache-2.0"
    pin_path.write_text(json.dumps(pin))
    refused(packs.claudia_pack, "invalid Claudia pin")
    definition_path.write_bytes(saved[0])
    pin_path.write_text(saved[1])
    # A Git LFS file comes from the media host at the same commit.
    pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:0\n"
    asked = []

    def urlopen(url, timeout):
        asked.append(url)
        return io.BytesIO(pointer if url.startswith("https://raw.") else b"art")

    with patch.object(packs.urllib.request, "urlopen", urlopen):
        require(packs.github("portpowered/portos-characters", COMMIT, "a/portrait.png") == b"art", "LFS file not fetched")
    require(asked == [f"https://raw.githubusercontent.com/portpowered/portos-characters/{COMMIT}/a/portrait.png",
                      f"https://media.githubusercontent.com/media/portpowered/portos-characters/{COMMIT}/a/portrait.png"],
            "LFS fetch order differs")
    print("release-kit: claudia tampered=REFUSED definition=REFUSED apache=REFUSED lfs=media")


def bundle_cases(pack, archive):
    """The bundle carries the release's default eyes and Claudia and the
    config pins nothing; a bundle without her, or with her changed, is refused."""
    packs = pack.package_packs
    payload = pack.archive_payload(archive)
    release = json.loads(payload["MANIFEST"])["version"]
    default = archive.parent / f"default-{release}.screenpack.tar.gz"
    require(pack.tomllib.loads(payload["examples/bridge.echo.toml"].decode())["screen"]["packs"] == [],
            "release config pins a pack")
    claudia = "screenpacks/claudia-0.1.0.screenpack.tar.gz"
    carried = sorted(name for name in payload if name.startswith("screenpacks/"))
    require(carried == [claudia, "screenpacks/" + default.name], "carried packs differ")
    packs.verify_bundle(payload, release, default, (payload["bin/echo-bridge"],))
    files = packs.read(payload[claudia])
    apache = json.dumps({**json.loads(files["pack.json"]), "license": "Apache-2.0"}).encode()
    for seeded, message in (
            ({name: data for name, data in payload.items() if name != claudia}, "carried screen packs mismatch"),
            ({**payload, claudia: packs.archive({**files, "character.js": files["character.js"] + b"//"})},
             "Claudia pack differs from its pin"),
            ({**payload, claudia: packs.archive({**files, "pack.json": apache})}, "invalid Claudia pack")):
        refused(lambda: packs.verify_bundle(seeded, release, default, (b"",)), message)
    embedded = (b"bridge" + files["character.js"] + b"bridge",)
    refused(lambda: packs.verify_bundle(payload, release, default, embedded),
            "Claudia data embedded in executable or JavaScript")
    print("release-kit: carried packs=default+claudia config packs=[] missing=REFUSED changed=REFUSED apache=REFUSED")
