"""Offline voice overlay of an explicitly nominated TOML; never reads credentials.

The caller validates both input and output with echo-config. Only explicit real
mode projects; the fake-Live projection is retired (A5) and is refused before
the nominated file is opened.
"""
import json
from pathlib import Path
import sys
import tomllib


def table_lines(table, prefix=""):
    lines = []
    for key, value in table.items():
        if not isinstance(value, dict) and not (
                isinstance(value, list) and value and isinstance(value[0], dict)):
            lines.append(json.dumps(key) + " = " + json.dumps(value, ensure_ascii=False))
    for key, value in table.items():
        name = prefix + json.dumps(key)
        if isinstance(value, dict):
            lines += ["[" + name + "]"] + table_lines(value, name + ".")
        elif isinstance(value, list) and value and isinstance(value[0], dict):
            for item in value:
                lines += ["[[" + name + "]]"] + table_lines(item, name + ".")
    return lines


def project(path, settings=None, real=False):
    if not real:
        raise ValueError("the fake-Live projection is retired")
    with path.open("rb") as source:
        config = tomllib.loads(source.read(65537).decode("utf-8"))
    for name in ["echo", "live", "agent", "mcp", "screen", "audit"]:
        if not isinstance(config[name], dict):
            raise ValueError("missing table")
    # Inspect only this nominated TOML, never any referenced state.
    if settings:
        if any(key not in ("session_listen_seconds", "session_max_seconds")
               or type(value) is not int for key, value in settings.items()):
            raise ValueError("invalid voice setting")
        config.setdefault("voice", {}).update(settings)
    return "\n".join(table_lines(config)) + "\n"


try:
    settings = json.loads(sys.argv[2]) if len(sys.argv) > 2 else {}
    real = len(sys.argv) > 3 and sys.argv[3] == "real"
    print(json.dumps({"toml": project(Path(sys.argv[1]), settings, real)}))
except (OSError, ValueError, TypeError, KeyError, OverflowError):
    sys.stderr.write("device: invalid or unsafe nominated bridge configuration\n")
    sys.exit(1)
