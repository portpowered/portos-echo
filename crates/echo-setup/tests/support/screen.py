"""T3 authored device shell; isolated Android tools/files, no adb or hardware."""
import os
import sys

ROOT = os.path.realpath(__file__)
for _ in range(5):
    ROOT = os.path.dirname(ROOT)
sys.path.insert(0, os.path.join(ROOT, "tests"))
# pm and am start one interpreter per call: import builtin-only helpers here.
from test_echo_install_tools import SENTINEL, json_line, read, require, write  # noqa: E402

PACKAGE_QUERY = ["pm", "list", "packages", "--show-versioncode", "org.portos.echoscreen"]
GRANT = ["pm", "grant", "org.portos.echoscreen", "android.permission.CAMERA"]
START = ["am", "start", "-n", "org.portos.echoscreen/.MainActivity"]


def android_tool():
    root = os.environ["FAKE_ROOT"]
    def path(name):
        return os.path.join(root, name)
    args = sys.argv[2:]
    require(os.path.isdir(path("remote/echo-bridge.lock")), "screen mutation bypassed lock")
    write(path("screen-ledger"), json_line(args) + "\n", "a")
    print(SENTINEL, file=sys.stderr)
    fault = read(path("screen-fault")) if os.path.exists(path("screen-fault")) else ""
    if fault in (args[0], args[1] if args[0] == "pm" else "unused"):
        return 1
    version = path("screen-version")
    if args == PACKAGE_QUERY:
        if os.path.exists(version):
            print("package:org.portos.echoscreen versionCode:" + read(version))
        return 0
    if args[:3] == ["pm", "install", "-r"]:
        with open(args[3], "rb") as apk:
            require(apk.read() == b"synthetic APK", "wrong APK installed")
        write(version, "2")
        print("Success")
        return 0
    if args == GRANT:
        require(read(version) == "2", "grant preceded upgrade")
        write(path("screen-granted"), "", "a")
        return 0
    require(args == START, "activity differs")
    require(os.path.isfile(path("screen-granted")), "launch preceded grant")
    if fault == "launch-error":
        print("Error: " + SENTINEL, file=sys.stderr)
    print(SENTINEL)
    return 0


def fixture(box):
    import shlex
    from pathlib import Path
    # Supply the installed APK directly. Installation has its own witness and
    # does not need to run for each screen failure and retry.
    apk = box.device / "apk/echo-screen.apk"
    apk.parent.mkdir(parents=True)
    apk.write_bytes(b"synthetic APK")
    apk.chmod(0o644)
    state = box.root / "remote/hassmic/state"
    state.mkdir()
    for path in box.script.parent.glob("echo-install*.sh"):
        path.write_text(path.read_text().replace("/data/local", str(box.root / "remote")))
    command = shlex.quote(sys.executable) + " -S " + shlex.quote(str(Path(__file__).resolve()))
    for tool in ("pm", "am"):
        path = box.root / "remote-tools" / tool
        path.write_text("#!/bin/sh\nexec " + command + " --tool " + tool + ' "$@"\n')
        path.chmod(0o755)
    box.env["PATH"] = str(box.root / "remote-tools") + ":/usr/bin:/bin"
    return state


GROUPS = {"lifecycle": ("missing", "older", "present", "locked"),
          "dependency": ("pm", "install", "grant", "am", "launch-error"),
          "paths": ("home-link", "stage-link", "hardlink", "parent-link")}


def run_cases():
    from concurrent.futures import ThreadPoolExecutor
    group = sys.argv[1]
    # Every fault owns its sandbox; run them side by side, as test_echo_install.py does.
    with ThreadPoolExecutor(max_workers=len(GROUPS[group])) as pool:
        list(pool.map(run_case, GROUPS[group]))
    print(f"screen: {group}=PASS privacy=PASS")


def run_case(fault):
    import json
    from test_echo_install import Sandbox, owner
    groups = GROUPS
    with Sandbox() as box:
        state = fixture(box)
        home = state / "screen_home"
        outside = box.root / "untouched"
        outside.write_text("untouched")
        if fault in ("older", "present"):
            (box.root / "screen-version").write_text("1" if fault == "older" else "2")
            (box.root / "screen-app-data").write_text("preserved")
        if fault in groups["dependency"]:
            (box.root / "screen-fault").write_text(fault)
        if fault == "home-link":
            home.symlink_to(outside)
        if fault == "stage-link":
            (state / ".echo-screen-home").symlink_to(outside)
        if fault == "hardlink":
            os.link(outside, state / ".echo-screen-home")
        if fault == "parent-link":
            state.rename(state.with_name("saved"))
            state.symlink_to(state.with_name("saved"), target_is_directory=True)
        if fault == "locked":
            (box.root / "remote/echo-bridge.lock").mkdir()
        box.run(["screen-setup"], 2)
        okay = fault in ("missing", "older", "present")
        result = box.run(["--device", "screen-setup"], 0 if okay else 1)
        require(result.stdout == ("echo-install: screen ready\n" if okay else ""), "screen result differs")
        require(outside.read_text() == "untouched", "screen followed link")
        require(not (box.device / "private/run").exists(), "screen started bridge")
        require((box.root / "remote/echo-bridge.lock").exists() == (fault == "locked"), "lock leaked")
        require(box.calls() == [], "direct screen invoked adb")
        ledger = box.root / "screen-ledger"
        if fault in groups["dependency"]:
            failed = [json.loads(line) for line in ledger.read_text().splitlines()]
            require(failed[-1][:2] == {
                "pm": PACKAGE_QUERY[:2], "install": ["pm", "install"],
                "grant": GRANT[:2], "am": START[:2], "launch-error": START[:2],
            }[fault], "failed stage did not stop")
            (box.root / "screen-fault").unlink()
            box.run(["--device", "screen-setup"])
            okay = True
        if okay:
            if fault in ("missing", "older", "present"):
                box.run(["--device", "screen-setup"])
            calls = [json.loads(line) for line in ledger.read_text().splitlines()]
            installs = [call for call in calls if call[:2] == ["pm", "install"]]
            expected = {"present": 0, "install": 2}.get(fault, 1)
            require(len(installs) == expected, "package install count differs")
            require(calls[-2:] == [GRANT, START], "grant and launch order differs")
            if fault in ("older", "present"):
                require((box.root / "screen-app-data").read_text() == "preserved", "upgrade replaced app data")
        else:
            require(not ledger.exists(), "Android mutations bypassed lock or path checks")
        if okay:
            require(home.read_text() == "org.portos.echoscreen\n", "home selection differs")
            require(home.stat().st_mode & 0o777 == 0o644, "home mode differs")
            require(owner(box.root, home) == "system:system", "home owner differs")
            require(not (state / ".echo-screen-home").exists(), "home stage leaked")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--tool"]:
        sys.exit(android_tool())
    run_cases()
