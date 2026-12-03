"""T2 witness for the released index and its copied preview stills."""

import argparse
import hashlib
from io import BytesIO
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "schemas/release/screenpacks.schema.json"
SCRIPT = ROOT / "scripts/screenpacks-index.py"
SUFFIX = ".screenpack.tar.gz"
REPOSITORY = "portpowered/portos-echo"
TAG = "v0.3.0"
KEYWORDS = {"$schema", "title", "type", "additionalProperties", "required",
            "properties", "const", "items", "pattern", "minLength"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_schema(schema, value):
    require(schema.keys() <= KEYWORDS, "unsupported index schema keyword")
    if "const" in schema:
        expected = schema["const"]
        require(type(value) is type(expected) and value == expected, "wrong constant")
    if schema.get("type") == "object":
        require(isinstance(value, dict), "expected object")
        properties = schema["properties"]
        require(set(schema["required"]) <= value.keys(), "missing property")
        require(schema["additionalProperties"] is False and value.keys() <= properties.keys(),
                "unexpected property")
        for key, child in properties.items():
            if key in value:
                check_schema(child, value[key])
    elif schema.get("type") == "array":
        require(isinstance(value, list), "expected array")
        for item in value:
            check_schema(schema["items"], item)
    elif schema.get("type") == "string":
        require(isinstance(value, str), "expected string")
        require(len(value) >= schema.get("minLength", 0), "short string")
        require(re.fullmatch(schema.get("pattern", r"[\s\S]*"), value), "invalid string")
    else:
        require("type" not in schema and "const" in schema, "unsupported schema type")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify(stage, dist, tag, repository):
    index = json.loads((stage / "screenpacks.json").read_bytes())
    check_schema(json.loads(SCHEMA.read_bytes()), index)
    base = f"https://github.com/{repository}/releases/download/{tag}/"
    expected = {"default": tag[1:], "companion": "0.2.2", "dots": "1.3.1", "voice-orb": "1.2.1",
                "grok-bot": "1.1.1", "meta-muse": "1.1.1"}
    require(len(index["packs"]) == len(expected), "wrong number of packs")
    require({row["name"]: row["version"] for row in index["packs"]} == expected,
            "wrong pack identities")
    previews = {"screenpacks.json"}
    for row in index["packs"]:
        stem = f"{row['name']}-{row['version']}"
        archive = dist / (stem + SUFFIX)
        if row["name"] in ("voice-orb", "dots", "meta-muse", "grok-bot"):
            archive = stage / archive.name
            previews.add(archive.name)
            with tarfile.open(archive) as pack:
                manifest = json.load(pack.extractfile("pack.json"))
                slots = manifest["layout"]["slots"]
                clock_y, date_y = (77, 69) if row["name"] in ("dots", "grok-bot") else (68, 89)
                require(slots["clock"] == {"x": 95, "y": clock_y} and slots["date"] == {"x": 95, "y": date_y},
                        "clock and date must share the portrait layout")
                character = manifest["character"]
                shapes = character["mouth"]
                require(set(shapes) == set(("closed", "half", "open", *"aiueo")), "missing speech shape")
                require(len({pack.extractfile(file).read() for file in shapes.values()}) == 8,
                        "repeated speech artwork")
                require(set(character["states"]) >= {"speaking", "listening", "thinking", "connecting",
                                                      "setup", "approval", "error", "muted"}, "missing state")
        still = stem + ".preview.png"
        require(row["asset_url"] == base + archive.name, "wrong archive URL")
        require(row["preview_url"] == base + still, "wrong preview URL")
        require(row["sha256"] == digest(archive), "wrong index digest")
        require(row["license"] == "Apache-2.0", "wrong first-party license")
        with tarfile.open(archive, "r:gz") as source:
            manifest = json.load(source.extractfile("pack.json"))
            preview = source.extractfile(manifest["character"]["rest"]).read()
        require((stage / still).read_bytes() == preview, "preview differs from archived rest still")
        subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", str(stage / still),
                        "-frames:v", "1", "-f", "null", "-"], check=True)
        previews.add(still)
    require({item.name for item in stage.iterdir()} == previews, "wrong gallery asset membership")
    return index


def stage_fixture(dist, default, companion):
    copies = [Path(path) for path in (default, companion)]
    dist.mkdir()
    for path in copies:
        shutil.copyfile(path, dist / path.name)
    (dist / "SHA256SUMS").write_text(
        "".join(f"{digest(path)}  {path.name}\n" for path in copies), encoding="ascii")


def builder(name, output, version, *args):
    subprocess.run(["sh", str(ROOT / "scripts" / name), "--out", str(output),
                    "--version", version, *args], check=True)


class ReleaseIndex(unittest.TestCase):
    fixture = None
    browse_assets = None

    def setUp(self):
        case = tempfile.TemporaryDirectory()
        self.addCleanup(case.cleanup)
        self.root = Path(case.name)
        self.dist = self.root / "dist"
        default, companion = self.fixture
        stage_fixture(self.dist, default, companion)

    def run_generator(self, out):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--dist", str(self.dist), "--tag", TAG,
             "--repository", REPOSITORY, "--out", str(out)],
            capture_output=True, check=False,
        )

    def test_release_index(self):
        out = self.root / "gallery"
        result = self.run_generator(out)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, (out / "screenpacks.json").read_bytes())
        index = verify(out, self.dist, TAG, REPOSITORY)
        if self.browse_assets:
            shutil.copytree(out, self.browse_assets)
        print("R01 " + " ".join(
            f"{row['name']}@{row['version']}={row['sha256']}" for row in index["packs"]),
            flush=True)

    def test_altered_pack_leaves_no_publication(self):
        out = self.root / "gallery"
        with (self.dist / f"default-0.3.0{SUFFIX}").open("ab") as pack:
            pack.write(b"altered")
        result = self.run_generator(out)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertFalse(out.exists())
        self.assertEqual(list(self.root.iterdir()), [self.dist])
        print("R02 exit=1 stdout_bytes=0 published=false staged=false", flush=True)

    def test_invalid_manifest_or_rest_is_refused_even_with_matching_checksum(self):
        name = f"default-0.3.0{SUFFIX}"
        path = self.dist / name
        checksums = self.dist / "SHA256SUMS"
        original = checksums.read_text(encoding="ascii")
        original_digest = digest(path)
        manifest = {"format": 1, "name": "default", "version": "0.3.0",
                    "character": {"rest": "rest.png"}}
        for invalid in ("identity", "missing_rest", "invalid_png"):
            with self.subTest(invalid=invalid):
                fields = manifest | ({"name": "incorrect"} if invalid == "identity" else {})
                members = {"pack.json": json.dumps(fields).encode()}
                if invalid != "missing_rest":
                    members["rest.png"] = b"not a PNG"
                with tarfile.open(path, "w:gz") as archive:
                    for filename, content in members.items():
                        member = tarfile.TarInfo(filename)
                        member.size = len(content)
                        archive.addfile(member, BytesIO(content))
                checksums.write_text(original.replace(original_digest, digest(path)), encoding="ascii")
                out = self.root / invalid
                result = self.run_generator(out)
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertFalse(out.exists())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", type=Path)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--tag", default=TAG)
    parser.add_argument("--repository", default=REPOSITORY)
    parser.add_argument("--fixture", nargs=2, metavar=("DEFAULT", "COMPANION"))
    parser.add_argument("--browse-assets", type=Path)
    args = parser.parse_args()
    if args.verify is not None:
        if args.dist is None:
            parser.error("--verify requires --dist")
        index = verify(args.verify, args.dist, args.tag, args.repository)
        print(f"screenpacks: schema=PASS packs={len(index['packs'])} previews=decoded")
        return 0
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        if args.fixture:
            ReleaseIndex.fixture = args.fixture
        else:
            builder("make-template-screenpack.sh", root / "default", "0.3.0", "--name", "default")
            builder("make-companion-screenpack.sh", root / "companion", "0.2.2")
            ReleaseIndex.fixture = (root / "default" / f"default-0.3.0{SUFFIX}",
                                    root / "companion" / f"companion-0.2.2{SUFFIX}")
        ReleaseIndex.browse_assets = args.browse_assets
        return int(not unittest.main(argv=[sys.argv[0]], exit=False).result.wasSuccessful())


if __name__ == "__main__":
    sys.exit(main())
