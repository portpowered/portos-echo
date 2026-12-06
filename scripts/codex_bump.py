"""Propose the newest stable Codex release as a new pin.

Only .github/workflows/codex-bump.yml runs this. Nothing builds or tests with
the release it finds until a person merges the pull request that rewrites
`codex.release` (owner, 2026-12-04: "Pin with auto-bump").

    codex_bump.py check <root>    print current=, candidate= and newer=true|false lines
    codex_bump.py write <root>    rewrite codex.release for the newest stable release
"""
import json
import pathlib
import re
import sys

import codex_release

KEYS = ('tag', 'commit')


def newest_stable():
    """The newest stable rust-v* tag of openai/codex."""
    # Releases are listed newest first, and pre-releases outnumber stable ones.
    for page in range(1, 6):
        records = json.loads(codex_release.api(f'/releases?per_page=30&page={page}'))
        candidates = [record['tag_name'] for record in records if codex_release.stable(record)]
        if candidates:
            return max(candidates, key=codex_release.version)
        if not records:
            break
    raise ValueError('no stable rust-v release found')


def newer(current, candidate):
    """True when candidate is a stable tag strictly after current; never a downgrade."""
    current_version, candidate_version = codex_release.version(current), codex_release.version(candidate)
    if current_version is None or candidate_version is None:
        raise ValueError('not a stable rust-v release tag')
    return candidate_version > current_version


def render(text, release):
    """codex.release with the tag, commit and host asset digests of release; comments kept."""
    names = codex_release.host_asset_names()
    if any(not isinstance(release['assets'].get(name), str)
           or not re.fullmatch(r'[0-9a-f]{64}', release['assets'][name]) for name in names):
        raise ValueError(release['tag'] + ' publishes no SHA-256 digest for its Linux app-server assets')
    values = {'tag': release['tag'], 'commit': release['commit'], **{name: release['assets'][name] for name in names}}
    for key, value in values.items():
        quoted = re.escape(key if key in KEYS else f'"{key}"')
        text, count = re.subn(rf'(?m)^({quoted} = )"[^"\n]*"$', lambda match: f'{match.group(1)}"{value}"', text)
        if count != 1:
            raise ValueError(f'expected one {key} line in {codex_release.PIN}')
    return text


def main(arguments):
    if len(arguments) != 2 or arguments[0] not in ('check', 'write'):
        raise ValueError('usage: codex_bump.py check|write <repository root>')
    root = pathlib.Path(arguments[1]).resolve()
    current, candidate = codex_release.pinned(root)['tag'], newest_stable()
    if arguments[0] == 'check':
        print(f'current={current}\ncandidate={candidate}\nnewer={str(newer(current, candidate)).lower()}')
        return
    if not newer(current, candidate):
        raise ValueError(f'{candidate} is not newer than the pinned {current}')
    path = root / codex_release.PIN
    text = render(path.read_text(encoding='utf-8'), codex_release.published_release(candidate))
    path.write_bytes(text.encode('utf-8'))
    # The written pin must read back as a valid pin of the candidate.
    if codex_release.pinned(root)['tag'] != candidate:
        raise ValueError('rewritten pin does not name ' + candidate)
    print(f'tag={candidate}')


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except Exception as error:  # every failure is one diagnostic line and exit 1
        print('codex-bump: ' + str(error), file=sys.stderr)
        sys.exit(1)
