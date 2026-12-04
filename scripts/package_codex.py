"""Release inputs for the Codex that echo-bridge embeds: its source identity, its attribution and the CA store.

The bridge-only release ships no Codex executable (B1 story 003). The reviewed embedded source supplies the commit
and the LICENSE/NOTICE texts; the CA store is the pinned curl.se bundle.
"""
from pathlib import Path
import re
import shutil
import subprocess
import sys
import urllib.request

from package_screen import BundleError, digest

ROOT = Path(__file__).resolve().parents[1]
# Unchanged since the first native release: bin/cacert.pem is shared by both slots and must stay identical.
CA_URL = "https://curl.se/ca/cacert-2026-11-05.pem"
CA_SHA256 = "427c064216761a1e72a8b30f0d954d08cb6e4435a82091fb865afd20c8497285"


def ca_bundle():
    """The pinned Mozilla CA store, verified before it can enter a release."""
    try:
        with urllib.request.urlopen(CA_URL, timeout=60) as response:
            data = response.read()
    except OSError:
        raise BundleError("CA bundle download failed") from None
    if digest(data) != CA_SHA256:
        raise BundleError("CA bundle differs from its pinned digest")
    return data


def codex_inputs(out, env):
    """The embedded Codex source identity and attribution, and the pinned CA, staged in `out`."""
    output = subprocess.check_output([sys.executable, str(ROOT / "scripts/codex_release.py"), "embed", str(ROOT)],
                                     cwd=ROOT, env=env, text=True)
    commits = re.findall(r"(?m)^commit=([0-9a-f]{40})$", output)
    sources = re.findall(r"(?m)^source=(/.+)/codex-rs$", output)
    if len(commits) != 1 or len(sources) != 1:
        raise BundleError("missing Codex source identity")
    out.mkdir()
    for name in ("LICENSE", "NOTICE"):
        shutil.copyfile(Path(sources[0]) / name, out / name)
    (out / "cacert.pem").write_bytes(ca_bundle())
    return commits[0]
