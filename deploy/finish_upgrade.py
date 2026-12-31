"""Final acceptance step on the dn7-dist host. A backup ID scopes deletion to one upgrade."""
import argparse
import fcntl
import hashlib
import http.client
import json
from pathlib import Path
import re
import stat
import subprocess


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def inspect_container():
    return json.loads(subprocess.check_output(['docker', 'inspect', 'dn7-dist'], timeout=15))[0]


def binary_sha256(pid):
    with open(f'/proc/{pid}/exe', 'rb') as stream:
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
        return digest.hexdigest()


def instance(root, version):
    container = inspect_container()
    state = container['State']
    require(container['Config']['Image'] == 'dn7-dist:' + version, 'unexpected image')
    require(state['Running'] and state['Health']['Status'] == 'healthy'
            and container['RestartCount'] == 0, 'unhealthy or restarted container')
    mounts = {m['Destination']: m['Source'] for m in container['Mounts']}
    require(mounts.get('/data') == str(root / 'data')
            and mounts.get('/etc/dn7') == str(root / 'conf'), 'unexpected mounts')
    return container['Id'], container['Image'], state['StartedAt'], state['Pid']


def get(path):
    # Check the first hop only. Do not visit, log or return an authorization ticket.
    connection = http.client.HTTPSConnection('dist.dn7.cn', timeout=10)
    try:
        connection.request('GET', path)
        response = connection.getresponse()
        if path == '/admin/':
            page = response.read(65536)
            require(response.status == 200 and response.getheader('Cache-Control') == 'no-store'
                    and 'frame-src https://id.dn7.cn' in response.getheader('Content-Security-Policy', '')
                    and b'data-auth="dn7_browser"' in page
                    and b'src="https://id.dn7.cn/dn7-id.js"' in page
                    and b'src="/assets/signin.js?v=' in page
                    and b'href="/admin/oidc/login"' in page
                    and b'type="password"' not in page and b'data-tab=' not in page,
                    'expected an uncached DN7 ID guest page')
            return page
        if path == '/admin/oidc/login':
            require(response.status == 303 and response.getheader('Cache-Control') == 'no-store'
                    and re.fullmatch(r'https://id\.dn7\.cn/authorize\?request=[A-Za-z0-9_-]{1,256}',
                                     response.getheader('Location', '')),
                    'expected an uncached DN7 ID sign-in redirect')
            return b'sso'
        require(response.status == 200, 'unexpected response for ' + path)
        return response.read(1024 * 1024)
    finally:
        connection.close()


def verify(root, version, sha256, public_key, original):
    require(binary_sha256(original[-1]) == sha256, 'running binary differs from Release')
    require(get('/healthz').strip() == b'ok' and get('/') and get('/admin/')
            and get('/admin/oidc/login'), 'site check failed')
    keys = json.loads(get('/.well-known/dn7-distribution.json'))['keys']
    require(any(k['public_key'] == public_key for k in keys), 'signing key mismatch')
    manifest = json.loads(get(f'/dn7-distribution/{version}/manifest.json?os=linux&arch=x86_64'))
    require(manifest['version'] == version and [f['sha256'] for f in manifest['files']] == [sha256],
            'synchronized Release mismatch')
    require(instance(root, version) == original, 'container changed during verification')


def backup_files(root, keys, version, name):
    require(re.fullmatch(r'pre-' + re.escape(version) + r'-[0-9]{8}T[0-9]{6}Z', name),
            'backup ID does not match target version')
    folder = root / 'rollback' / name
    for path in (folder, folder / 'conf', keys):
        require(path.resolve(strict=True) == path and path.is_dir() and not path.is_mount(),
                'unexpected backup directory')
    files = [folder / f for f in ('data.tar.gpg', 'data.tar.gpg.sha256', 'compose.yaml', 'conf/site.toml')]
    require(set(folder.iterdir()) == set(files[:3] + [folder / 'conf'])
            and list((folder / 'conf').iterdir()) == files[3:], 'unexpected backup contents')
    key = keys / (name + '.key')
    for path in files + [key]:
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size > 0,
                'missing, linked or empty backup file')
    require(stat.S_IMODE(key.stat().st_mode) == 0o600, 'unsafe backup key permissions')
    return folder, files, key


def finish(root, keys, version, sha256, public_key, name):
    require(re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', version), 'invalid Release tag')
    with (root / '.deploy.lock').open('rb') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        original = instance(root, version)
        verify(root, version, sha256, public_key, original)
        if name is None:
            return
        folder, files, key = backup_files(root, keys, version, name)
        require(instance(root, version) == original, 'container changed before cleanup')
        for path in files:
            path.unlink()
        (folder / 'conf').rmdir()
        folder.rmdir()
        key.unlink()
        require(not folder.exists() and not key.exists(), 'backup cleanup incomplete')
        print('Removed upgrade backup and dedicated key:', name, flush=True)
        verify(root, version, sha256, public_key, original)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('version')
    cli.add_argument('sha256', help='GitHub Release SHA-256 for Linux x86_64')
    cli.add_argument('public_key', help='pinned Ed25519 public key in hex')
    mode = cli.add_mutually_exclusive_group(required=True)
    mode.add_argument('--check-only', action='store_true')
    mode.add_argument('--backup-id', help='exact pre-vX.Y.Z-YYYYMMDDTHHMMSSZ directory name')
    args = cli.parse_args()
    finish(Path('/srv/dn7/dist'), Path.home() / '.config/dn7-dist-backups',
           args.version, args.sha256, args.public_key, args.backup_id)
    print('Verified dn7-dist', args.version)
