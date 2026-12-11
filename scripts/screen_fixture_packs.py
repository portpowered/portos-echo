"""Build the generated screen packs the screen tests share, once per source hash and encoder.

The packs land in .cache/screen-packs/<key>/, laid out as 0.1.0/ (template), 0.2.0/ (template),
0.3.0/ (default) and companion/, each as its generator writes it, and companion-continuous/: the
Companion's held clips encoded again as the 30 fps clips they replace, which
tests/test_companion_holds.py compares them with. The key hashes this script, the generators and
their sources, that test, the generators' Python and zlib, and `ffmpeg -version`, so a cached set
is reused only while every input that shapes its bytes is unchanged. CI caches the directory by
that key.

  python3 -B scripts/screen_fixture_packs.py          print the directory, building it if missing
  python3 -B scripts/screen_fixture_packs.py --key    print the key only
"""

import argparse
import fcntl
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / ".cache" / "screen-packs"
SOURCES = ("scripts/screen_fixture_packs.py", "scripts/make-template-screenpack.sh",
           "scripts/make-companion-screenpack.sh", "scripts/packs/default",
           "scripts/packs/companion", "tests/test_companion_holds.py")
# Directory name, generator, arguments.
PACKS = (
    ("0.1.0", "make-template-screenpack.sh", ("--version", "0.1.0", "--name", "template")),
    ("0.2.0", "make-template-screenpack.sh", ("--version", "0.2.0", "--name", "template")),
    ("0.3.0", "make-template-screenpack.sh", ("--version", "0.3.0", "--name", "default")),
    ("companion", "make-companion-screenpack.sh", ("--version", "0.2.3")),
)
# The 30 fps reference clips, encoded by the holds test from the Companion generator's frames.
CONTINUOUS = "companion-continuous"
COMPLETE = ".complete"


def files():
    for name in SOURCES:
        path = ROOT / name
        if path.is_file():
            yield path
            continue
        yield from sorted(p for p in path.rglob("*")
                          if p.is_file() and "__pycache__" not in p.parts)


def key():
    digest = hashlib.sha256()
    for path in files():
        digest.update(path.relative_to(ROOT).as_posix().encode() + b"\0")
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    # The generators run python3 and ffmpeg from PATH, whatever interpreter runs this script.
    runtime = "import sys, zlib; print(sys.version, zlib.ZLIB_RUNTIME_VERSION)"
    for tool in (["python3", "-c", runtime], ["ffmpeg", "-version"]):
        digest.update(subprocess.run(tool, capture_output=True, check=True).stdout)
    return digest.hexdigest()[:32]


def build(stage):
    # Independent packs encode in parallel. Their reports go to stderr: stdout is the directory.
    children = [(name, subprocess.Popen(["sh", f"scripts/{script}", *args, "--out",
                                         str(stage / name)], cwd=ROOT, stdout=sys.stderr))
                for name, script, args in PACKS]
    children.append((CONTINUOUS, subprocess.Popen(
        ["python3", "-B", "tests/test_companion_holds.py", "--continuous",
         str(stage / CONTINUOUS)], cwd=ROOT, stdout=sys.stderr)))
    failed = [name for name, child in children if child.wait() != 0]
    if failed:
        raise SystemExit(f"screen fixture packs: generation failed: {' '.join(failed)}")


def ensure():
    """The directory of the packs for the current inputs, built first if it is missing."""
    current = key()
    packs = CACHE / current
    if (packs / COMPLETE).is_file():
        return packs
    CACHE.mkdir(parents=True, exist_ok=True)
    # make test-unit-python runs its suites side by side, and several ask for the packs: one builds
    # them while the others wait, so none removes a set that another is building or reading.
    with open(CACHE / ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if (packs / COMPLETE).is_file():
            return packs
        # Sets made from other inputs are never read again.
        for stale in CACHE.iterdir():
            if stale.name != current and not stale.name.startswith("."):
                shutil.rmtree(stale, ignore_errors=True)
        shutil.rmtree(packs, ignore_errors=True)
        with tempfile.TemporaryDirectory(prefix=".build-", dir=CACHE) as directory:
            stage = Path(directory) / current
            stage.mkdir()
            build(stage)
            (stage / COMPLETE).write_text(current + "\n", encoding="ascii")
            stage.rename(packs)
    return packs


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--key", action="store_true", help="print the cache key only")
    args = parser.parse_args()
    print(key() if args.key else ensure(), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
