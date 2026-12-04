"""Build directories for a release dist: fresh by default, or kept in an operator's cache directory.

By default every dist builds cold inside its temporary work directory. With `--cache-dir DIR` the Cargo home,
the bridge and installer target directories and the ARMv7 Codex overrides live at fixed paths under DIR, so a
later dist recompiles only what changed. Cargo decides by source mtimes, so this module also keeps those honest:
the ARMv7 overrides are regenerated only when their inputs change, and the embedded Codex source is touched when
the dist switches to a different prepared source, whose files may be older than the cached build.
"""
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tomllib

from package_screen import BundleError

# Everything `scripts/prepare-codex-embed-armv7.sh` reads besides the prepared Codex source.
ARMV7_INPUTS = ("scripts/prepare-codex-embed-armv7.sh", "third_party/codex/prepare_source.py",
                "third_party/codex/patches/0003-pagable-arm-layout.patch")
ARMV7_LOCKED = ("pagable", "mxc-sdk")
PERSONAL = re.compile(r"^(?:/home/[^/]+|/Users/[^/]+|[A-Za-z]:[\\/]Users[\\/][^\\/]+)(?:[\\/]|$)", re.I)


@dataclass(frozen=True)
class DistDirs:
    cargo_home: Path
    bridge_target: Path
    setup_target: Path
    codex_armv7: Path


def cache_root(value, root, home):
    """The operator's cache directory, refused where native build paths would leak into the binaries."""
    path = Path(value)
    if not path.is_absolute():
        raise BundleError("cache directory must be absolute")
    path = path.resolve()
    if (path.is_relative_to(root.resolve()) or path.is_relative_to(home.resolve())
            or PERSONAL.match(path.as_posix())):
        raise BundleError("cache directory must be outside the checkout and home directories")
    return path


def armv7_key(root):
    """Digest of the ARMv7 override inputs: the helper scripts, the patch and the two locked crates they vendor."""
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    locked = sorted((package["name"], package["version"], package.get("source", ""), package.get("checksum", ""))
                    for package in lock["package"] if package["name"] in ARMV7_LOCKED)
    digest = hashlib.sha256(json.dumps(locked).encode())
    for name in ARMV7_INPUTS:
        digest.update(b"\0" + name.encode() + b"\0" + (root / name).read_bytes())
    return digest.hexdigest()


def reuse_armv7(cache, root):
    """The fixed ARMv7 override directory, emptied unless it is complete and was made from the same inputs."""
    work, stamp = cache / "codex-armv7", cache / "codex-armv7.key"
    key = armv7_key(root)
    if not (work / "ready").is_file() or not stamp.is_file() or stamp.read_text() != key:
        shutil.rmtree(work, ignore_errors=True)
        # The helper marks completion with `ready`; a failed run leaves none and is redone next time.
        stamp.write_text(key)
    return work


def refresh_codex_source(cache, root):
    """Touch the active prepared Codex source when it differs from the one the cached build used.

    Each prepared source keeps the mtimes it was created with. Switching back to an older one behind the same
    `.cache/codex-embed` link would otherwise look up to date to Cargo. Returns whether files were touched."""
    source = (root / ".cache/codex-embed").resolve()
    if not source.is_dir():
        raise BundleError("run make prepare-codex-embed first")
    stamp = cache / "codex-source"
    if stamp.is_file() and stamp.read_text() == source.name:
        return False
    for directory, _, files in os.walk(source):
        for path in (Path(directory) / name for name in files):
            # A link's target inside the tree is touched itself; Cargo reads files through links.
            if not path.is_symlink():
                os.utime(path)
    stamp.write_text(source.name)
    return True


@contextmanager
def dist_dirs(cache_dir, work, root, home):
    """Yield the build directories; with a cache directory, hold its lock for the whole dist."""
    if cache_dir is None:
        yield DistDirs(work / "cargo-home", work / "bridge-target", work / "setup-target", work / "codex-embed")
        return
    cache = cache_root(cache_dir, root, home)
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    import fcntl  # the dist builds on Linux only

    with (cache / "lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise BundleError("cache directory is in use by another dist") from None
        refresh_codex_source(cache, root)
        yield DistDirs(cache / "cargo-home", cache / "bridge-target", cache / "setup-target",
                       reuse_armv7(cache, root))


def main(arguments):
    """CI's ARMv7 build: print the fixed override directory under a cache, emptied unless its inputs match.

    Run from the checkout. The CI cache restores the directory and its stamp together."""
    if len(arguments) != 2 or arguments[0] != "armv7-dir":
        raise SystemExit("usage: package_cache.py armv7-dir <cache directory>")
    cache = Path(arguments[1])
    cache.mkdir(parents=True, exist_ok=True)
    print(reuse_armv7(cache, Path.cwd()))


if __name__ == "__main__":
    main(sys.argv[1:])
