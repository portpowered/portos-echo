"""Verify and cache the Codex release that Echo builds and tests against.

`codex.release` pins the release (owner, 2026-12-04): its tag, tag commit and the
SHA-256 digests GitHub publishes for the Linux app-server assets. This script is
the only reader of the pin. `CODEX_RELEASE` names another release for a local
reproduction only; CI never sets it, and `scripts/codex_bump.py` proposes newer
releases as a pull request that edits `codex.release`.

    codex_release.py resolve <root>   print tag=, version= and commit= lines
    codex_release.py host <root>      provision the Linux x86_64 app server, print its path
    codex_release.py embed <root>     provision the pinned embedded Cargo source
"""
import datetime
import email.utils
import hashlib
import http.client
import json
import os
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request

REPOSITORY = 'https://github.com/openai/codex'
API = 'https://api.github.com/repos/openai/codex'
STABLE = re.compile(r'rust-v(\d+)\.(\d+)\.(\d+)')
TARGET = 'x86_64-unknown-linux-musl'
POINTER = 'current.json'
PIN = 'codex.release'
DOWNLOAD_HOSTS = {'github.com', 'raw.githubusercontent.com'}
DOWNLOAD_DELAYS = (2, 4, 8, 16)


def digest(path):
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def authenticate_download(request):
    url = urllib.parse.urlsplit(request.full_url)
    if url.scheme == 'https' and url.hostname in DOWNLOAD_HOSTS:
        token = os.environ.get('GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
        if token:
            # urllib leaves this header behind. The redirect handler checks the next URL.
            request.add_unredirected_header('Authorization', 'Bearer ' + token)
    return request


class DownloadRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, url):
        redirected = super().redirect_request(request, response, code, message, headers, url)
        return authenticate_download(redirected) if redirected is not None else None


def retry_delay(value, fallback):
    if not value:
        return fallback
    value = value.strip()
    try:
        if re.fullmatch(r'[0-9]+', value):
            return int(value)
        date = email.utils.parsedate_to_datetime(value)
        if date.tzinfo is None:
            date = date.replace(tzinfo=datetime.timezone.utc)
        return max(0, date.timestamp() - time.time())
    except (ValueError, OverflowError):
        return fallback


def copy_download(source, target):
    while True:
        try:
            chunk = source.read(shutil.COPY_BUFSIZE)
        except (ConnectionError, TimeoutError, http.client.IncompleteRead) as error:
            raise urllib.error.URLError('download interrupted') from error
        if not chunk:
            return
        target.write(chunk)


def open_download(opener, url):
    try:
        return opener.open(authenticate_download(urllib.request.Request(url)), timeout=120)
    except (ConnectionError, TimeoutError) as error:
        raise urllib.error.URLError('download interrupted') from error
    except (ValueError, http.client.HTTPException):
        raise ValueError('download failed (invalid request or response)') from None


def download_failure(error):
    # Preserve the rate-limit signal used by CI monitoring without printing upstream text.
    limited = error.code == 429 or (error.code == 403 and (
        'rate limit exceeded' in str(error.reason).lower() or error.headers.get('X-RateLimit-Remaining') == '0'))
    detail = ': rate limit exceeded' if limited else ''
    return ValueError(f'download failed (HTTP {error.code}{detail})')


def fetch(url, path):
    opener = urllib.request.build_opener(DownloadRedirect())
    for delay in (*DOWNLOAD_DELAYS, None):
        try:
            with open_download(opener, url) as source, path.open('wb') as target:
                copy_download(source, target)
            return
        except urllib.error.HTTPError as error:
            with error:
                if delay is None or not (error.code in (403, 429) or 500 <= error.code <= 599):
                    raise download_failure(error) from None
                delay = retry_delay(error.headers.get('Retry-After'), delay)
        except urllib.error.URLError:
            if delay is None:
                raise ValueError('download failed (network error)') from None
        time.sleep(delay)


def api(path, accept='application/vnd.github+json'):
    headers = {'Accept': accept, 'User-Agent': 'codex-release-resolver', 'X-GitHub-Api-Version': '2022-11-28'}
    # A token only raises the rate limit; the release metadata is public.
    token = os.environ.get('GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
    if token:
        headers['Authorization'] = 'Bearer ' + token
    request = urllib.request.Request(API + path, headers=headers)
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def version(tag):
    match = STABLE.fullmatch(tag)
    return tuple(int(part) for part in match.groups()) if match else None


def stable(record):
    return not record.get('draft') and not record.get('prerelease') and version(record.get('tag_name', ''))


def host_asset_names():
    return tuple(prefix + TARGET + '.tar.gz' for prefix in ('codex-', 'codex-code-mode-host-'))


def minimum(root):
    settings = tomllib.loads((root / PIN).read_text())
    floor = version('rust-v' + settings.get('minimum', ''))
    if settings.get('repo') != REPOSITORY or floor is None:
        raise ValueError('invalid ' + PIN)
    return floor


def pinned(root):
    """The pinned release: tag, version, commit and the host asset digests."""
    settings = tomllib.loads((root / PIN).read_text())
    tag, commit, assets = settings.get('tag'), settings.get('commit'), settings.get('assets')
    release = version(tag) if isinstance(tag, str) else None
    if (release is None or release < minimum(root) or not re.fullmatch(r'[0-9a-f]{40}', str(commit))
            or not isinstance(assets, dict) or sorted(assets) != sorted(host_asset_names())
            or not all(isinstance(value, str) and re.fullmatch(r'[0-9a-f]{64}', value) for value in assets.values())):
        raise ValueError('invalid pin in ' + PIN)
    return {'tag': tag, 'version': '.'.join(map(str, release)), 'commit': commit, 'assets': dict(assets)}


def published_release(tag):
    """A published stable release: its tag, version, tag commit and published asset digests."""
    record = json.loads(api('/releases/tags/' + tag))
    if not stable(record) or record.get('tag_name') != tag:
        raise ValueError('not a published stable release')
    commit = api('/commits/' + tag, 'application/vnd.github.sha').decode().strip()
    if not re.fullmatch(r'[0-9a-f]{40}', commit):
        raise ValueError('release tag did not resolve to a commit')
    assets = {}
    for asset in record.get('assets', []):
        algorithm, _, value = (asset.get('digest') or '').partition(':')
        if algorithm == 'sha256' and re.fullmatch(r'[0-9a-f]{64}', value):
            assets[asset['name']] = value
    return {'tag': tag, 'version': '.'.join(map(str, version(tag))), 'commit': commit, 'assets': assets}


def requested_release(root):
    """The pinned tag, or the tag a local CODEX_RELEASE override names."""
    requested = os.environ.get('CODEX_RELEASE', '').strip()
    if requested and version(requested) is None:
        raise ValueError('CODEX_RELEASE must name a stable rust-v release tag')
    return requested or pinned(root)['tag']


def resolve(root):
    """The release to use, checked against GitHub: the pin, or a local override."""
    pin, tag = pinned(root), requested_release(root)
    if version(tag) < minimum(root):
        raise ValueError(tag + ' is older than the minimum in ' + PIN)
    release = published_release(tag)
    if tag == pin['tag'] and (release['commit'] != pin['commit']
                              or any(release['assets'].get(name) != value for name, value in pin['assets'].items())):
        raise ValueError('published release differs from ' + PIN)
    return release


def metadata_path(base, value):
    return (base / value).resolve(strict=True)


def checkout_roots(root):
    marker = root / '.git'
    if marker.is_dir():
        return (root,)
    if not marker.is_file():
        raise ValueError('repository metadata missing')
    prefix, separator, value = marker.read_text().strip().partition(': ')
    if prefix != 'gitdir' or not separator:
        raise ValueError('invalid repository metadata')
    gitdir = metadata_path(root, value)
    common = gitdir / 'commondir'
    if common.is_file():
        shared = metadata_path(gitdir, common.read_text().strip())
        return (root, shared.parent)
    return (root,)


def cache_directory(root):
    default = pathlib.Path(os.environ.get('XDG_CACHE_HOME', pathlib.Path.home() / '.cache')) / 'portos-echo/codex'
    cache = pathlib.Path(os.environ.get('ECHO_CODEX_CACHE_DIR', default))
    if not cache.is_absolute():
        raise ValueError('cache must be absolute')
    cache = cache.resolve()
    # Reject caches inside any checkout, including this lane's shared main checkout.
    if any(cache.is_relative_to(checkout) for checkout in checkout_roots(root)):
        raise ValueError('cache must be outside repository')
    return cache


def host_assets(published_digests):
    """(archive name, expected digest, archive member, executable name, digest record)."""
    rows = (('codex-' + TARGET, 'codex-' + TARGET, 'binary.sha256'),
            ('codex-code-mode-host-' + TARGET, 'codex-code-mode-host', 'code-mode-host.sha256'))
    assets = []
    for member, binary, record in rows:
        expected = published_digests.get(member + '.tar.gz')
        if not isinstance(expected, str) or not re.fullmatch(r'[0-9a-f]{64}', expected):
            raise ValueError('release publishes no SHA-256 digest for ' + member + '.tar.gz')
        assets.append((member + '.tar.gz', expected, member, binary, record))
    return assets


def published_directory(cache, commit, assets):
    # The paired identity leaves codex-only caches untouched and forces a fresh
    # atomic publication with both verified executables.
    return cache / commit / TARGET / '-'.join(expected for _, expected, _, _, _ in assets)


def verified_binary(published, assets):
    for archive, expected, _, binary, record in assets:
        path = published / binary
        if digest(published / archive) != expected or digest(path) != (published / record).read_text().strip():
            raise ValueError('SHA-256 mismatch')
        if not os.access(path, os.X_OK):
            raise ValueError('invalid cached executable')
    if not all((published / name).is_file() for name in ('LICENSE', 'NOTICE')):
        raise ValueError('cached attribution missing')
    return published / assets[0][3]


def stage_asset(stage, tag, asset):
    archive_name, expected, member_name, binary_name, record = asset
    archive = stage / archive_name
    fetch(REPOSITORY + '/releases/download/' + tag + '/' + archive_name, archive)
    if digest(archive) != expected:
        raise ValueError('SHA-256 mismatch')
    with tarfile.open(archive) as bundle:
        members = bundle.getmembers()
        if len(members) != 1 or members[0].name != member_name or not members[0].isfile():
            raise ValueError('unexpected archive member')
        bundle.extractall(stage, filter='data')
    binary = stage / binary_name
    if member_name != binary_name:
        (stage / member_name).rename(binary)
    binary.chmod(0o700)
    (stage / record).write_text(digest(binary) + '\n')


def publish(published, release, assets):
    lock = published.with_name(published.name + '.lock')
    published.parent.mkdir(parents=True, exist_ok=True)
    try:
        lock.mkdir()
    except FileExistsError as error:
        raise ValueError('another fetch owns this release; lock retained') from error
    try:
        if not published.exists():
            with tempfile.TemporaryDirectory(prefix='fetch-', dir=published.parent) as stage:
                stage = pathlib.Path(stage)
                for asset in assets:
                    stage_asset(stage, release['tag'], asset)
                for notice in ('LICENSE', 'NOTICE'):
                    fetch('https://raw.githubusercontent.com/openai/codex/' + release['commit'] + '/' + notice,
                          stage / notice)
                # Rename only after extraction, digest and attribution have succeeded.
                os.rename(stage, published)
        return verified_binary(published, assets)
    finally:
        lock.rmdir()


def remember(cache, release, assets):
    """Record the provisioned release so offline readers find it without the network."""
    record = {'tag': release['tag'], 'commit': release['commit'],
              'assets': {archive: expected for archive, expected, _, _, _ in assets}}
    with tempfile.NamedTemporaryFile('w', dir=cache, prefix='current-', delete=False) as target:
        json.dump(record, target)
    os.replace(target.name, cache / POINTER)


def remembered(root, cache):
    try:
        record = json.loads((cache / POINTER).read_text())
        commit, tag = record['commit'], record['tag']
        assets = host_assets(record['assets'])
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise ValueError('binary missing; provision before testing') from error
    pin = pinned(root)
    expected = requested_release(root)
    if not re.fullmatch(r'[0-9a-f]{40}', str(commit)) or expected != tag or (
            tag == pin['tag'] and (commit != pin['commit'] or record['assets'] != pin['assets'])):
        raise ValueError('binary missing; provision before testing')
    published = published_directory(cache, commit, assets)
    if not published.exists():
        raise ValueError('binary missing; provision before testing')
    return published, assets


def host(root):
    if platform.system() != 'Linux' or platform.machine() not in ('x86_64', 'AMD64'):
        raise ValueError('unsupported host; requires Linux x86_64')
    cache = cache_directory(root)
    if os.environ.get('ECHO_CODEX_OFFLINE') == '1':
        published, assets = remembered(root, cache)
        return verified_binary(published, assets)
    release = resolve(root)
    assets = host_assets(release['assets'])
    published = published_directory(cache, release['commit'], assets)
    binary = verified_binary(published, assets) if published.exists() else publish(published, release, assets)
    remember(cache, release, assets)
    print('codex-app-server: ' + release['tag'] + ' ' + release['commit'] + ' '
          + ' '.join('sha256:' + expected for _, expected, _, _, _ in assets), file=sys.stderr)
    return binary


def embedded_release(root):
    pin = pinned(root)
    return {key: pin[key] for key in ('tag', 'version', 'commit')}


def fetch_embedded_source(checkout, commit):
    def git(*args):
        return subprocess.run(['git', '-c', 'core.autocrlf=false', '-C', str(checkout), *args],
                              check=True, text=True, stdout=subprocess.PIPE).stdout.strip()

    git('init', '--quiet')
    git('fetch', '--quiet', '--depth=1', REPOSITORY + '.git', commit)
    if git('rev-parse', 'FETCH_HEAD') != commit:
        raise ValueError('wrong embedded source identity')
    git('checkout', '--quiet', '--detach', commit)


def stage_locked_os_info(checkout, work):
    lock = tomllib.loads((checkout / 'codex-rs/Cargo.lock').read_text())
    packages = [package for package in lock['package'] if package['name'] == 'os_info']
    if len(packages) != 1:
        raise ValueError('expected one locked os_info package')
    package = packages[0]
    version, checksum = package.get('version', ''), package.get('checksum', '')
    if (package.get('source') != 'registry+https://github.com/rust-lang/crates.io-index'
            or not re.fullmatch(r'\d+\.\d+\.\d+', version) or not re.fullmatch(r'[0-9a-f]{64}', checksum)):
        raise ValueError('invalid locked os_info identity')
    name = f'os_info-{version}'
    archive = work / f'{name}.crate'
    fetch(f'https://static.crates.io/crates/os_info/{archive.name}', archive)
    if digest(archive) != checksum:
        raise ValueError('os_info archive differs from the locked checksum')
    with tarfile.open(archive) as bundle:
        bundle.extractall(work, filter='data')
    (work / name).rename(checkout / 'os-info')


def publish_embedded_link(link, active, source):
    if os.name == 'nt':
        if active.is_junction() and active.resolve() == source:
            return
        if active.exists() or active.is_symlink() or active.is_junction():
            raise ValueError('Windows installer manifest cache belongs to a different preparation')
        # The Windows installer CI needs resolution only. A junction does not
        # require the developer-mode privilege used by directory symlinks.
        subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
                        '$ErrorActionPreference = "Stop"; '
                        'New-Item -ItemType Junction -Path $env:ECHO_CODEX_EMBED_LINK '
                        '-Target $env:ECHO_CODEX_EMBED_SOURCE | Out-Null'],
                       check=True, env={**os.environ, 'ECHO_CODEX_EMBED_LINK': str(link),
                                        'ECHO_CODEX_EMBED_SOURCE': str(source)})
    else:
        # The link's relative path is interpreted after it moves next to the source.
        link.symlink_to(source.name, target_is_directory=True)
    os.replace(link, active)


def preparation_digest(helper):
    """The helper, its modules and the patch files beside it: a change to any prepares a new source."""
    inputs = hashlib.sha256()
    modules = sorted(path for path in helper.parent.glob('*.py') if not path.name.startswith('test_'))
    for path in (*modules, *sorted((helper.parent / 'patches').glob('*.patch'))):
        inputs.update(path.name.encode() + b'\0' + path.read_bytes() + b'\0')
    return inputs.hexdigest()


def stage_embedded_release(root, release):
    cache = root / '.cache'
    helper = root / 'third_party/codex/prepare_source.py'
    source = cache / f"codex-embed-{release['commit']}-{preparation_digest(helper)}"
    active = cache / 'codex-embed'
    cache.mkdir(exist_ok=True)
    managed = active.is_symlink() or (os.name == 'nt' and active.is_junction())
    if active.exists() and not managed:
        raise ValueError('embedded source path exists and is not a managed link')
    with tempfile.TemporaryDirectory(prefix='prepare-codex-', dir=cache) as temp:
        work = pathlib.Path(temp)
        if not source.is_dir():
            checkout = work / 'source'
            checkout.mkdir()
            fetch_embedded_source(checkout, release['commit'])
            manifest = tomllib.loads((checkout / 'codex-rs/Cargo.toml').read_text())
            if manifest['workspace']['package']['version'] != release['version']:
                raise ValueError('embedded workspace version differs from release')
            stage_locked_os_info(checkout, work)
            subprocess.run([sys.executable, str(helper), '--embed', str(checkout)], check=True)
            # Publish only after preparation. A concurrent restore can win this rename.
            try:
                checkout.rename(source)
            except OSError:
                if not source.is_dir():
                    raise
        link = work / 'active'
        publish_embedded_link(link, active, source)
    return active


def embedded(root):
    release = embedded_release(root)
    source = stage_embedded_release(root, release)
    print(f"tag={release['tag']}\ncommit={release['commit']}\nsource={source / 'codex-rs'}")


def main(arguments):
    if len(arguments) != 2 or arguments[0] not in ('resolve', 'host', 'embed'):
        raise ValueError('usage: codex_release.py resolve|host|embed <repository root>')
    root = pathlib.Path(arguments[1]).resolve()
    if arguments[0] == 'host':
        print(host(root))
        return
    if arguments[0] == 'embed':
        embedded(root)
        return
    release = resolve(root)
    for key in ('tag', 'version', 'commit'):
        print(key + '=' + release[key])


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except Exception as error:  # every failure is one diagnostic line and exit 1
        print('codex-app-server: ' + str(error), file=sys.stderr)
        sys.exit(1)
