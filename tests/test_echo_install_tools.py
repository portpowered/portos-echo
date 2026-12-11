"""Fake adb and remote device tools for the T3 installer witnesses.

The authored shell starts a fresh interpreter for every adb, ps, stat, chown,
chmod, date and sleep call: hundreds per witness. Keep each start cheap by
importing builtin modules only. pathlib, json and subprocess each pull in re
and more; only the rare paths that need pathlib import it, lazily.
"""
import errno
import os
import select
import stat
import sys

SENTINEL = "synthetic-private-content-do-not-print"


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def read(path):
    with open(path) as source:
        return source.read()


def write(path, text, mode="w"):
    with open(path, mode) as target:
        target.write(text)


SHORT_ESCAPES = {'"': '\\"', "\\": "\\\\", "\b": "\\b", "\f": "\\f", "\n": "\\n", "\r": "\\r", "\t": "\\t"}


def json_line(values):
    """json.dumps for a list of str, byte for byte; ledger readers use json.loads."""
    def encode(text):
        out = []
        for character in text:
            code = ord(character)
            if character in SHORT_ESCAPES:
                out.append(SHORT_ESCAPES[character])
            elif 0x20 <= code < 0x7F:
                out.append(character)
            elif code > 0xFFFF:
                code -= 0x10000
                out.append("\\u%04x\\u%04x" % (0xD800 | code >> 10, 0xDC00 | code & 0x3FF))
            else:
                out.append("\\u%04x" % code)
        return '"' + "".join(out) + '"'
    return "[" + ", ".join(encode(value) for value in values) + "]"


def ownership_attribute(path):
    path = os.fspath(path)
    info = os.stat(path)
    if stat.S_ISFIFO(info.st_mode):
        # Linux forbids user xattrs on FIFOs. Keep their generation-specific
        # metadata on the parent directory, which supports user xattrs.
        return os.path.dirname(path) or ".", f"user.echo_fifo_{info.st_ino}_{info.st_ctime_ns}"
    return path, "user.echo_install_owner"


def owner(base, path):
    target, attribute = ownership_attribute(path)
    try:
        return os.getxattr(target, attribute).decode("ascii")
    except OSError as error:
        if error.errno != errno.ENODATA:
            raise
        return "0:0"


def set_owner(base, path, value):
    # Follow the filesystem object's lifetime: rename/hardlink retain ownership,
    # deletion destroys it, and inode reuse cannot inherit a deleted owner.
    target, attribute = ownership_attribute(path)
    os.setxattr(target, attribute, value.encode("ascii"))


def run_shell(command, script, env, timeout):
    """subprocess.run(["/bin/sh", "-c", command], input=script, timeout=timeout)
    with the caller's stdout and stderr, without importing subprocess."""
    import fcntl
    actions = []
    if script is not None:
        data = script.encode()
        reader, writer = os.pipe()
        # The whole script fits the pipe before the shell starts, then EOF.
        size = fcntl.fcntl(writer, fcntl.F_SETPIPE_SZ, max(len(data), 65536))
        require(len(data) <= size, "device script exceeds the pipe")
        view = memoryview(data)
        while view:
            view = view[os.write(writer, view):]
        os.close(writer)
        actions.append((os.POSIX_SPAWN_DUP2, reader, 0))
    sys.stdout.flush()
    sys.stderr.flush()
    pid = os.posix_spawn("/bin/sh", ["/bin/sh", "-c", command], env, file_actions=actions)
    if script is not None:
        os.close(reader)
    exited = os.pidfd_open(pid)
    poller = select.poll()
    poller.register(exited, select.POLLIN)
    if not poller.poll(timeout * 1000):
        import signal
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        raise AssertionError("device shell exceeded its fixture timeout")
    os.close(exited)
    return os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])


def await_ready(path, seconds):
    fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    require(bool(poller.poll(seconds * 1000)), "fixture did not announce readiness")
    os.read(fd, 100)
    os.close(fd)


def fake_adb():
    """Translate the fixed remote filesystem into a fresh Linux sandbox."""
    args = sys.argv[2:]
    base = os.environ["FAKE_ROOT"]
    write(os.path.join(base, "ledger"), json_line(args) + "\n", "a")
    if args[:1] == ["-s"]:
        args = args[2:]
    print(SENTINEL, file=sys.stderr)
    fault = os.path.join(base, "fault")
    if os.path.exists(fault) and read(fault) in " ".join(args):
        os.unlink(fault)
        print(SENTINEL)
        return 1
    if args == ["devices"]:
        print("List of devices attached\n" + read(os.path.join(base, "devices")))
        return 0
    if args[0] == "push":
        destination = args[2].replace("/data/local", os.path.join(base, "remote"))
        with open(args[1], "rb") as source, open(destination, "wb") as target:
            target.write(source.read())
        set_owner(base, destination, "0:0")
        print(SENTINEL)
        return 0
    if args[0] == "shell" and len(args) == 2:
        return device_shell(base, args[1])
    return 1


def device_shell(base, command):
    def local(text):
        text = text.replace("/system/bin/sh", "/bin/sh")
        text = text.replace("/data/local", os.path.join(base, "remote"))
        return text.replace("/proc/", os.path.join(base, "proc") + "/")
    script = sys.stdin.read() if command.startswith("sh -s -- --device ") else None
    if script is not None:
        script = local(script)
    command = local(command)
    pause = os.path.join(base, "pause")
    if os.path.exists(pause) and read(pause) in command:
        os.unlink(pause)
        write(os.path.join(base, "paused"), "paused")
        read(os.path.join(base, "release"))
    env = dict(os.environ, PATH=os.path.join(base, "remote-tools") + ":/usr/bin:/bin")
    code = run_shell(command, script, env, 5)
    if code:
        # Fixed labels only: never expose remote commands or private stderr.
        stage = next((label for text, label in (
            ("find ", "migration"), ("mv -f", "publication"),
            ("mkdir", "directory"), ("ps -A", "process"),
            ("chmod", "mode")) if text in command), "other")
        write(os.path.join(base, "failed-stage"), stage)
    if "setsid " in command and code == 0:
        # Readiness comes from the real child, not a scheduling sleep.
        await_ready(os.path.join(base, "ready"), 4)
    return code


def runas(base, args):
    from pathlib import Path
    base = Path(base)
    require(args[:2] == ["nobody", "3990,inet,input"], "wrong launch identity")
    # The private script and its inputs must be accessible before execution.
    for path in (base / "remote/echo-bridge/private").rglob("*"):
        require(owner(base, path).split(":")[0] == "9999", "nobody cannot access root-owned state")
    if len(args) > 3 and args[3] == str(base / "remote/echo-bridge/private/launch.sh"):
        from test_echo_install_lifecycle import prepared_run
        prepared_run(base)
        if (base / "synthetic-bridge").exists():
            # Keep installed ARM bytes intact; substitute only the executable edge.
            launcher = Path(args[3]).read_text()
            binary = str(base / "remote/echo-bridge/bin/echo-bridge") + " --config "
            require(launcher.count(binary) == 1, "unexpected executable boundary")
            args = [*args[:3], "-c", launcher.replace(binary, str(base / "synthetic-bridge") + " --config ")]
    (base / "runas-user").write_text("nobody")
    os.execvpe(args[2], args[2:], dict(os.environ, FAKE_UID="9999"))


def chown(base, args):
    require(os.environ.get("FAKE_UID", "0") == "0", "nonroot chown")
    operands = [arg for arg in args if not arg.startswith("-")]
    value = operands[0]
    for name in operands[1:]:
        entries = [name]
        if "-R" in args:
            from pathlib import Path
            entries.extend(Path(name).rglob("*"))
        for entry in entries:
            set_owner(base, entry, value)
        write(os.path.join(base, "ownership-ledger"), name + "=" + value + "\n", "a")
    return 0


def metadata_tool(base, name, args):
    if name == "runas":
        return runas(base, args)
    if name in ("stat", "chmod") and os.environ.get("FAKE_UID") == "9999":
        require(owner(base, args[-1]).split(":")[0] == "9999", "nobody access denied")
    if name == "chown":
        return chown(base, args)
    if name == "stat" and args[1] in ("%u", "%u:%g:%a", "%u:%h:%a", "%u:%a"):
        for path in args[2:]:
            value, info = owner(base, path), os.stat(path)
            if args[1] == "%u": print(value.split(":")[0])
            elif args[1] == "%u:%h:%a":
                print(value.split(":")[0] + ":" + str(info.st_nlink) + ":" + format(info.st_mode & 0o777, "o"))
            elif args[1] == "%u:%a": print(value.split(":")[0] + ":" + format(info.st_mode & 0o777, "o"))
            else: print(value + ":" + format(info.st_mode & 0o777, "o"))
        return 0
    os.execv("/usr/bin/" + name, [name, *args])


def process_list(base):
    user_mode = "PID,USER,NAME" in sys.argv
    users = os.path.join(base, "process-user")
    user = read(users) if os.path.exists(users) else "nobody"
    print("PID USER NAME" if user_mode else "PID NAME\n12 sh echo-bridge launcher")
    path = os.path.join(base, "child-pid")
    if os.path.exists(os.path.join(base, "running")):
        print("13 " + (user + " " if user_mode else "") + "echo-bridge")
    elif os.path.exists(path) and read(os.path.join(base, "mode")) != "hidden":
        try:
            if read(os.path.join("/proc", read(path), "stat")).split(") ")[1].split()[0] != "Z":
                print(read(path) + " " + (user + " " if user_mode else "") + "echo-bridge")
                if user_mode and read(os.path.join(base, "mode")) == "stale":
                    write(os.path.join(base, "stale-observed"), "", "a")
        except FileNotFoundError:
            pass


def remote_tool():
    base = os.environ["FAKE_ROOT"]
    name = sys.argv[2]
    if name in ("runas", "chown", "stat", "chmod"):
        return metadata_tool(base, name, sys.argv[3:])
    if name == "ps":
        process_list(base)
    elif name == "date":
        clock = os.path.join(base, "clock")
        value = int(read(clock)) if os.path.exists(clock) else 0
        if read(os.path.join(base, "mode")) == "deadline" and value == 1:
            value = 20
        write(clock, str(value + 1))
        print(value)
    elif name == "sleep":
        # Advance the virtual deadline only after a failed, observed stale poll.
        # The nobody FIFO-holder and stop cleanup must not advance this clock.
        run = os.path.join(base, "remote/echo-bridge/private/run")
        if (os.environ.get("FAKE_UID") != "9999" and os.path.exists(os.path.join(base, "stale-observed"))
                and not os.path.exists(os.path.join(base, "stale-expired"))
                and not os.path.exists(os.path.join(run, "stop"))):
            clock = os.path.join(base, "clock")
            write(clock, str(int(read(clock)) + 20))
            write(os.path.join(base, "stale-expired"), "", "a")
    return 0


if __name__ == "__main__":
    if sys.argv[1:2] == ["--tool"]:
        sys.exit(remote_tool())
    require(sys.argv[1:2] == ["--fake-adb"], "only a test boundary entry point")
    sys.exit(fake_adb())
