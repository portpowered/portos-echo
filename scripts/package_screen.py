"""Build and verify the Android screen inputs for release assembly."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
WITNESS = "t3_embedded_javascript_is_served_outside_the_checkout"
APK_TAG = bytes(byte ^ 0xa5 for byte in b"PORTOS_ECHO_APK_PAYLOAD_1!")


class BundleError(ValueError):
    """Only fixed diagnostics and validated public member names reach the CLI."""


def digest(data):
    return hashlib.sha256(data).hexdigest()


def embedded_screen(bridge):
    start = bridge.find(APK_TAG)
    if start < 0:
        raise BundleError("bridge has no embedded screen APK")
    header = start + len(APK_TAG)
    size = int.from_bytes(bridge[header + 32:header + 36], "little")
    apk = bridge[header + 36:header + 36 + size]
    if (not 0 < size <= 32 * 1024**2 or len(apk) != size
            or bridge[header:header + 32].hex() != digest(apk)
            or bridge.find(APK_TAG, start + 1) != -1):
        raise BundleError("invalid embedded screen APK")
    return apk


def screen_bundle(env):
    directory = ROOT / "web/screen"
    # Provision locked packages explicitly; the project's normal npm mode is offline.
    subprocess.run(["npm", "ci", "--ignore-scripts", "--offline=false"], cwd=directory, env=env, check=True)
    subprocess.run(["npm", "run", "build"], cwd=directory, env=env, check=True)
    env["ECHO_SCREEN_BUNDLE"] = str(directory / "dist/screen.js")


def witness_ran(stdout):
    """True when a libtest run of the witness alone passed exactly one test."""
    return re.search(r"^test result: ok\. 1 passed;", stdout, re.MULTILINE) is not None


def screen_proof():
    """Compile once, then exercise prebuilt HTTP witnesses outside the checkout."""
    env = dict(os.environ)
    # Keep the ordinary developer path covered before compiling the embedded form.
    env.pop("ECHO_SCREEN_BUNDLE", None)
    subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "echo-screen-server"],
                   cwd=ROOT, env=env, check=True)
    screen_bundle(env)
    result = subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "echo-screen-server",
                             "--no-run", "--message-format=json"],
                            cwd=ROOT, env=env, check=True, stdout=subprocess.PIPE, text=True)
    artifacts = [json.loads(line) for line in result.stdout.splitlines()]
    binaries = [(item["target"]["name"], Path(item["executable"]).resolve()) for item in artifacts
                if item.get("reason") == "compiler-artifact" and item.get("executable")
                and item["profile"]["test"]]
    if not any(name == "screen_t3" for name, _ in binaries):
        raise BundleError("missing prebuilt screen witnesses")
    with tempfile.TemporaryDirectory(prefix="echo-screen-proof-", dir="/tmp") as temporary:
        env["ECHO_SCREEN_TEST_CWD"] = temporary
        for name, binary in binaries:
            observed = subprocess.run([str(binary)], cwd=temporary, env=env, check=True,
                                      timeout=60, stdout=subprocess.PIPE, text=True)
            print(observed.stdout, end="", flush=True)
            if name == "screen_t3":
                # Run the witness alone: in the full run another test's output can split its "... ok" line.
                witness = subprocess.run([str(binary), WITNESS, "--exact"], cwd=temporary, env=env,
                                         check=True, timeout=60, stdout=subprocess.PIPE, text=True)
                print(witness.stdout, end="", flush=True)
                if not witness_ran(witness.stdout):
                    raise BundleError("embedded screen HTTP witness did not execute")
    print("release-kit: developer_screen=PASS embedded_screen_http_outside_checkout=PASS", flush=True)
