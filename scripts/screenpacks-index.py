#!/usr/bin/env python3
"""Stage the gallery assets from the verified release pack archives."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zlib


VERSION = r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*)?"
ARCHIVE = ".screenpack.tar.gz"
INDEX = "screenpacks.json"
MIB = 1024**2


# These independent editions travel with the gallery, outside the runtime kit.
VOICE = Path(__file__).resolve().parent / "packs" / "voice"
VOICE_ARCHIVES = ("dots-1.3.1" + ARCHIVE, "voice-orb-1.2.1" + ARCHIVE,
                  "grok-bot-1.1.1" + ARCHIVE, "meta-muse-1.1.1" + ARCHIVE)


def pack_checksums(dist, tag):
    expected = {f"default-{tag[1:]}{ARCHIVE}", f"companion-0.2.2{ARCHIVE}"}
    if {path.name for path in dist.glob(f"*{ARCHIVE}")} != expected:
        raise ValueError("invalid shipped pack membership")
    checksums = {}
    for line in (dist / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        digest, _, name = line.partition("  ")
        if name.endswith(ARCHIVE):
            if name in checksums or not re.fullmatch("[0-9a-fA-F]{64}", digest):
                raise ValueError("invalid pack checksum membership")
            checksums[name] = digest.lower()
    if checksums.keys() != expected:
        raise ValueError("missing shipped pack checksum")
    return sorted(checksums.items())


def pack_members(source):
    members = {}
    total = 0
    for member in source:
        if (not member.isfile() or member.name in members
                or not re.fullmatch(r"[A-Za-z0-9_./-]+", member.name)
                or any(part in ("", ".", "..") for part in member.name.split("/"))):
            raise ValueError("invalid pack member")
        total += member.size
        if len(members) == 64 or total > 64 * MIB:
            raise ValueError("pack exceeds archive limits")
        members[member.name] = member
    return members


def manifest_rest(source, members, stem):
    manifest = members["pack.json"]
    if manifest.size > 64 * 1024:
        raise ValueError("pack manifest too large")
    fields = json.load(source.extractfile(manifest))
    name, version = fields["name"], fields["version"]
    if (type(fields["format"]) is not int or fields["format"] != 1
            or not re.fullmatch(r"[a-z][a-z0-9-]{0,47}", name)
            or not re.fullmatch(VERSION, version) or stem != f"{name}-{version}"):
        raise ValueError("pack manifest identity does not match asset")
    rest = fields["character"]["rest"]
    if not rest.endswith(".png") or members[rest].size > 4 * MIB:
        raise ValueError("invalid pack rest still")
    preview = source.extractfile(members[rest]).read()
    validate_png(preview)
    subprocess.run([
        "ffmpeg", "-v", "error", "-xerror", "-nostdin", "-f", "image2pipe", "-c:v", "png",
        "-i", "pipe:0", "-frames:v", "1", "-f", "null", "-",
    ], input=preview, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    return name, version, preview


def validate_png(data):
    if not data.startswith(b"\x89PNG\r\n\x1a\n") or not data[8:16] == b"\x00\x00\x00\rIHDR":
        raise ValueError("rest still is not a PNG")
    width, height = struct.unpack(">II", data[16:24])
    if not 0 < width <= 2048 or not 0 < height <= 2048:
        raise ValueError("invalid PNG dimensions")
    offset, image = 8, False
    while offset + 12 <= len(data):
        size, kind = struct.unpack_from(">I4s", data, offset)
        end = offset + 8 + size
        if end + 4 > len(data) or zlib.crc32(data[offset + 4:end]) != struct.unpack_from(">I", data, end)[0]:
            break
        if kind == b"IDAT" and size:
            image = True
        if kind == b"IEND":
            if size == 0 and image and end + 4 == len(data):
                return
            break
        offset = end + 4
    raise ValueError("invalid PNG chunks")


def read_pack(path, digest):
    if path.is_symlink():
        raise ValueError("pack archive is a symlink")
    with path.open("rb") as stream:
        if path.stat().st_size > 65 * MIB or hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError("pack checksum mismatch or archive too large")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:gz") as source:
            return manifest_rest(source, pack_members(source), path.name.removesuffix(ARCHIVE))


def generate(dist, tag, repository, out):
    if out.exists() or out.is_symlink():
        raise ValueError("gallery output already exists")
    base = f"https://github.com/{repository}/releases/download/{tag}/"
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".screenpacks-", dir=out.parent) as temporary:
        stage = Path(temporary)
        packs = []
        assets = [(dist / asset, digest) for asset, digest in pack_checksums(dist, tag)]
        for asset in VOICE_ARCHIVES:
            path = stage / asset
            shutil.copyfile(VOICE / asset, path)
            with path.open("rb") as stream:
                assets.append((path, hashlib.file_digest(stream, "sha256").hexdigest()))
        for path, digest in assets:
            asset = path.name
            name, version, still = read_pack(path, digest)
            preview = asset.removesuffix(ARCHIVE) + ".preview.png"
            (stage / preview).write_bytes(still)
            packs.append({"name": name, "version": version, "asset_url": base + asset,
                          "sha256": digest, "preview_url": base + preview, "license": "Apache-2.0"})
        index = json.dumps({"version": 1, "packs": packs}, indent=2) + "\n"
        (stage / INDEX).write_bytes(index.encode("utf-8"))
        stage.rename(out)
    return index


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if not re.fullmatch("v" + VERSION, args.tag) or not re.fullmatch(
            r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repository):
        parser.error("expected a release tag and an OWNER/REPO repository")
    try:
        index = generate(args.dist, args.tag, args.repository, args.out)
    except (EOFError, KeyError, OSError, TypeError, ValueError, AttributeError,
            struct.error, subprocess.CalledProcessError, tarfile.TarError, zlib.error):
        print("screenpacks: invalid release input or output unavailable", file=sys.stderr)
        return 1
    sys.stdout.write(index)
    return 0


if __name__ == "__main__":
    sys.exit(main())
