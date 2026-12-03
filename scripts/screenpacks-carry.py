#!/usr/bin/env python3
"""Fetch the reviewed carried screen packs from their source releases and verify them."""

import argparse
import importlib.util
from pathlib import Path
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zlib


SPEC = importlib.util.spec_from_file_location("screenpacks_index", Path(__file__).with_name("screenpacks-index.py"))
INDEX = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(INDEX)
LIMITS = ((INDEX.ARCHIVE, 65 * INDEX.MIB), (INDEX.PREVIEW, 4 * INDEX.MIB))


def fetch(url, limit):
    with urllib.request.urlopen(url, timeout=120) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise ValueError("carried asset exceeds its size limit")
    return data


def carry(carried, base, tag, out):
    """Download, verify and atomically stage every carried archive and preview."""
    if out.exists() or out.is_symlink():
        raise ValueError("carried output already exists")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".carried-", dir=out.parent) as temporary:
        stage = Path(temporary)
        for row in carried:
            identity = f"{row['name']}@{row['version']}"
            if row["source_tag"] == tag:
                raise ValueError(f"{identity}: source release is the release being built")
            stem = f"{row['name']}-{row['version']}"
            work = stage / ".verify"
            work.mkdir()
            for suffix, limit in LIMITS:
                (work / (stem + suffix)).write_bytes(fetch(f"{base}{row['source_tag']}/{stem}{suffix}", limit))
            try:
                # The same digest, manifest identity and rest-still checks the index applies.
                list(INDEX.carried_assets(work, [row]))
            except (EOFError, KeyError, OSError, TypeError, ValueError, AttributeError, struct.error,
                    subprocess.CalledProcessError, tarfile.TarError, zlib.error) as error:
                raise ValueError(f"{identity}: {error or type(error).__name__}") from error
            for suffix, _ in LIMITS:
                (work / (stem + suffix)).rename(stage / (stem + suffix))
            work.rmdir()
        stage.rename(out)
    return [f"{row['name']}@{row['version']}={row['sha256']}" for row in carried]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", type=Path, required=True, help="reviewed carried pack list")
    parser.add_argument("--repository", required=True)
    parser.add_argument("--tag", required=True, help="the release being built")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--source-base", help="release download base; tests pass a file: URL")
    args = parser.parse_args()
    if not re.fullmatch("v" + INDEX.VERSION, args.tag) or not re.fullmatch(
            r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repository):
        parser.error("expected a release tag and an OWNER/REPO repository")
    base = args.source_base or f"https://github.com/{args.repository}/releases/download/"
    if not re.match(r"(https|file):", base) or not base.endswith("/"):
        parser.error("--source-base must be an https: or file: URL ending in /")
    try:
        carried = INDEX.load_carried(args.list)
        staged = carry(carried, base, args.tag, args.out)
    except (OSError, ValueError) as error:
        print(f"screenpacks-carry: {error}", file=sys.stderr)
        return 1
    for line in staged:
        print(f"carried {line}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
