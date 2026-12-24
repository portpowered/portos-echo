"""The patch files `prepare_source.py --embed` applies to the embedded Codex source."""
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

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
