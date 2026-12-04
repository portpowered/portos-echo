"""Check that codex.release is the one place that chooses the Codex release.

Fails when the pin is invalid, when the Codex packages in Cargo.lock or the
embedded crate's requirements disagree with it, when a known consumer stops
going through scripts/codex_release.py, or when a workflow or build script
names a Codex release, a newest-release selection or an override of its own.

    lint_codex_pin.py [<repository root>]
"""
import pathlib
import re
import subprocess
import sys
import tomllib

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import codex_release  # noqa: E402

EMBED_MANIFEST = 'crates/echo-codex-embed/Cargo.toml'
EMBED_SOURCE = '../../.cache/codex-embed/codex-rs/'
# Each consumer must reach the pin through the one reader.
CONSUMERS = {
    'Makefile': ('scripts/codex_release.py embed .', 'sh scripts/codex-app-server.sh'),
    # The embedded build cache must be keyed on the pin, or a bump restores the old release's build.
    '.github/actions/setup/action.yml': ('make prepare-codex-embed', "'codex.release'"),
    '.github/actions/sim/action.yml': ('sh scripts/codex-app-server.sh',),
    '.github/workflows/ci.yml': ('sh scripts/codex-app-server.sh',),
    '.github/workflows/echo-setup.yml': ('scripts/codex_release.py embed .',),
    '.github/workflows/codex-bump.yml': ('scripts/codex_bump.py check .', 'scripts/codex_bump.py write .'),
    # The release bundle takes the embedded source's commit, LICENSE and NOTICE from `codex_release.py embed`.
    'scripts/package_codex.py': ('scripts/codex_release.py"), "embed"',),
}
TAG = re.compile(r'rust-v\d+\.\d+\.\d+')
# What a workflow, action or build script must never contain.
FORBIDDEN = (
    (TAG, 'names a Codex release; only codex.release does'),
    (re.compile(r'releases/latest'), 'selects the latest release; use codex.release'),
    (re.compile(r'newest[ _-]stable', re.IGNORECASE), 'selects the newest release; only codex_bump.py does'),
    (re.compile(r'embedded-source\.toml'), 'reads the retired embedded-source.toml; use codex.release'),
)
WORKFLOW_ONLY = (
    (re.compile(r'\bCODEX_RELEASE\b'), 'overrides the pin; CODEX_RELEASE is for local reproduction only'),
    (re.compile(r'\bCODEX_EMBED_REFRESH\b'), 'stages an unpinned embedded source'),
)
# The pin's own reader, writer and checks may name releases.
EXEMPT = {'codex.release', 'scripts/codex_release.py', 'scripts/codex_bump.py', 'scripts/lint_codex_pin.py'}


def scanned(path):
    """Workflows, actions, the Makefile and the non-test build scripts."""
    name = pathlib.PurePosixPath(path)
    if path in EXEMPT or name.name.startswith('test_') or name.suffix not in ('.yml', '.yaml', '.py', '.sh', ''):
        return False
    return (path.startswith(('.github/workflows/', '.github/actions/')) or path == 'Makefile'
            or (path.startswith('scripts/') and name.suffix in ('.py', '.sh'))
            or (path.startswith('third_party/codex/') and name.suffix in ('.py', '.sh')))


def lock_errors(root, pin):
    lock = tomllib.loads((root / 'Cargo.lock').read_text(encoding='utf-8'))
    local = [package for package in lock.get('package', []) if package['name'].startswith('codex-') and 'source' not in package]
    if not local:
        return ['Cargo.lock: no embedded Codex packages']
    return [f"Cargo.lock: {package['name']} {package['version']} differs from the pinned {pin['version']}"
            for package in local if package['version'] != pin['version']]


def manifest_errors(root, pin):
    manifest = tomllib.loads((root / EMBED_MANIFEST).read_text(encoding='utf-8'))
    errors = []
    for table in manifest.get('target', {}).values():
        for name, dependency in table.get('dependencies', {}).items():
            if not name.startswith('codex-'):
                continue
            requirement = dependency.get('version', '') if isinstance(dependency, dict) else ''
            floor = codex_release.version('rust-v' + requirement.removeprefix('>='))
            if (not isinstance(dependency, dict) or not str(dependency.get('path', '')).startswith(EMBED_SOURCE)
                    or 'git' in dependency or not requirement.startswith('>=') or floor is None
                    or floor > codex_release.version(pin['tag'])):
                errors.append(f'{EMBED_MANIFEST}: {name} must be a prepared-source path with a floor at or below the pin')
    return errors


def consumer_errors(root):
    errors = []
    for path, needles in CONSUMERS.items():
        target = root / path
        text = target.read_text(encoding='utf-8') if target.is_file() else ''
        errors += [f'{path}: no longer runs "{needle}"' for needle in needles if needle not in text]
    return errors


def scan_errors(root, files):
    errors = []
    for path in sorted(filter(scanned, files)):
        rules = FORBIDDEN + (WORKFLOW_ONLY if path.startswith('.github/') else ())
        if path == '.github/workflows/codex-bump.yml':
            rules = tuple(rule for rule in rules if rule[0].pattern != FORBIDDEN[2][0].pattern)
        for number, line in enumerate((root / path).read_text(encoding='utf-8').splitlines(), 1):
            errors += [f'{path}:{number}: {message}' for pattern, message in rules if pattern.search(line)]
    return errors


def check(root, files):
    try:
        pin = codex_release.pinned(root)
    except (OSError, ValueError, tomllib.TOMLDecodeError) as error:
        return [f'{codex_release.PIN}: {error}']
    return lock_errors(root, pin) + manifest_errors(root, pin) + consumer_errors(root) + scan_errors(root, files)


def tracked(root):
    output = subprocess.run(['git', '-C', str(root), 'ls-files', '-z'], check=True, stdout=subprocess.PIPE).stdout
    return [name for name in output.decode().split('\0') if name and (root / name).is_file()]


def main(arguments):
    root = pathlib.Path(arguments[0] if arguments else pathlib.Path(__file__).resolve().parents[1]).resolve()
    errors = check(root, tracked(root))
    for error in errors:
        print('lint-codex-pin: ' + error, file=sys.stderr)
    if errors:
        return 1
    print(f"lint-codex-pin: ok ({codex_release.pinned(root)['tag']} in codex.release, Cargo.lock and every consumer)")
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
