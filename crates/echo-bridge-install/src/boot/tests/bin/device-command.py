#!/usr/bin/python3
"""Local fixture for Alexa, Android settings, the screen package and RTC."""

import json
import sys
from pathlib import Path

tool = Path(sys.argv[0])
root = tool.parent.parent
args = sys.argv[1:]
stage = args[0]
state_file = root / "device.json"
state = json.loads(state_file.read_text())
packages = state["packages"]
settings = state["settings"]
# "package/class": 0 default, 1 enabled, 2 disabled; a class not listed does not exist.
components = state.get("components", {})
installed = root / "installed/base.apk"
with (root / "device-commands").open("a") as transcript:
    print((root / "time").read_text(), tool.name, *args, file=transcript)

if (root / "fail").exists() and (root / "fail").read_text().split() == [tool.name, *args]:
    print("fixture raw diagnostic")
    sys.exit(7)

# A `pm` killed at its bound after Android took the change: the dump right after still shows the old state, and
# the one after that the new.
late, pending, seen = root / "late", root / "late-pending.json", root / "late-seen"
if late.exists() and late.read_text().split() == [tool.name, *args]:
    late.unlink()
    pending.write_text(json.dumps([args[-1], {"disable": 2, "default-state": 0, "enable": 1}[stage]]))
    print("fixture killed at its bound")
    sys.exit(7)
if tool.name == "dumpsys" and pending.exists():
    if seen.exists():
        component, value = json.loads(pending.read_text())
        components = state.setdefault("components", {})
        components[component] = value
        pending.unlink()
        seen.unlink()
    else:
        seen.write_text("")

if tool.name == "dumpsys":
    assert args == ["package", args[-1]]
    name = args[-1]
    if name not in packages:
        sys.exit(0)  # Android prints no package section for a missing package.
    flags = "SYSTEM HAS_CODE PERSISTENT" if name in state.get("persistent", []) else "SYSTEM HAS_CODE"
    print("    codePath=" + state.get("paths", {}).get(name, "/system/priv-app/" + name))
    print(f"    pkgFlags=[ {flags} ]\n    privatePkgFlags=[ PRIVILEGED ]")
    if name in state.get("libraries", []):
        print("    libraries:\n      " + name)
    print(f"  User 0: installed=true enabled={packages[args[-1]]}")
    for header, wanted in (("disabledComponents:", 2), ("enabledComponents:", 1)):
        listed = [c.split("/")[1] for c, value in components.items() if c.split("/")[0] == name and value == wanted]
        if listed:
            print("      " + header)
            for cls in listed:
                print("        " + cls)
elif tool.name == "pm":
    if stage == "list":
        assert args[:4] == ["list", "packages", "--user", "0"]
        if args[4:] == ["-e"]:
            for pkg, enabled in packages.items():
                if enabled in (0, 1):
                    print("package:" + pkg)
        else:
            assert args[4:] == ["org.portos.echoscreen"]
            if installed.exists():
                print("package:org.portos.echoscreen")
    elif stage == "path":
        assert args[1:] == ["--user", "0", "org.portos.echoscreen"]
        assert installed.exists()
        if (root / "bad-path").exists():
            print("fixture invalid package path")
            sys.exit(0)
        print("package:" + str(installed))
        print("package:" + str(installed.with_name("split_config.apk")))
    elif stage == "install":
        assert args[1] == "-r"
        candidate = Path(args[2]).read_bytes()
        if (root / "install-fails").exists() or not candidate.startswith((b"fixture-apk:", b"PK\x03\x04")):
            print("Failure [invalid fixture APK]")
        elif (root / "install-noop").exists():
            print("Success")
        else:
            installed.parent.mkdir(exist_ok=True)
            installed.write_bytes(candidate)
            print("Success")
    elif stage == "grant":
        assert args[1:] == ["--user", "0", "org.portos.echoscreen", "android.permission.CAMERA"]
        assert installed.exists()
    elif "/" in args[-1]:
        assert args[1:3] == ["--user", "0"] and len(args) == 4
        if args[-1] not in components:
            sys.exit(1)  # Pm's IllegalArgumentException for a missing package or class.
        components[args[-1]] = {"disable": 2, "default-state": 0, "enable": 1}[stage]
    else:
        assert args[1:3] == ["--user", "0"]
        packages[args[-1]] = {"disable-user": 3, "default-state": 0, "enable": 1}[stage]
elif tool.name == "settings":
    assert args[:2] == ["--user", "0"]
    action, namespace, *fields = args[2:]
    values = settings.setdefault(namespace, {})
    if action == "get":
        print(values.get(fields[0], "null"))
    elif action == "list":
        for key, value in values.items():
            print(f"{key}={value}")
    elif action == "put":
        values[fields[0]] = fields[1]
    else:
        assert action == "delete"
        values.pop(fields[0], None)
elif tool.name == "am":
    if stage == "broadcast":
        assert args[1:-1] == [
            "--user", "0", "-a",
            "com.amazon.android.service.wifidiags.SET_ENABLEWIFIDIAGS",
            "--ez", "val",
        ]
        assert args[-1] in ("true", "false")
        print("Broadcast completed: result=0")
    else:
        assert args[:6] == ["start", "-W", "--user", "0", "-n", "org.portos.echoscreen/.MainActivity"]
        if len(args) != 6:
            assert args[6:8] == ["--es", "url"] and len(args) == 9
        assert installed.exists()
        print("Status: ok")
else:
    assert tool.name == "hwclock" and args == ["-w", "-u"]

state_file.write_text(json.dumps(state))
