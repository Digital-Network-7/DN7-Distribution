"""Split, encrypt and verify private debug information for a single Linux release."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

RECIPIENT = Path(__file__).resolve().parents[1] / 'deploy/symbols.agepub'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def output(*args):
    return subprocess.check_output(args, text=True, env={**os.environ, 'LC_ALL': 'C'})


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def build_id(path):
    if shutil.which('readelf'):
        match = re.search(r'Build ID: ([0-9a-f]+)', output('readelf', '-n', path))
    else:
        # On macOS the system file utility also reads GNU ELF notes.
        match = re.search(r'BuildID\[\w+\]=([0-9a-f]+)', output('file', '-b', path))
    require(match and len(match[1]) >= 16, 'missing ELF Build ID')
    return match[1]


def metadata(binary, debug, tag, arch, revision):
    require(re.fullmatch(r'v\d+\.\d+\.\d+', tag), 'invalid release tag')
    require(re.fullmatch('[0-9a-f]{40}', revision), 'invalid git revision')
    machine = {'aarch64': 183, 'x86_64': 62}.get(arch)
    require(binary.name == f'dn7-distribution-{tag}-linux-{arch}', 'wrong asset name')
    identity = build_id(binary)
    require(identity == build_id(debug), 'debug file belongs to a different build')
    for path in (binary, debug):
        with path.open('rb') as stream:
            header = stream.read(20)
        require(header[:6] == b'\x7fELF\x02\x01'
                and int.from_bytes(header[18:20], 'little') == machine, 'wrong architecture')
    return dict(format=1, version=tag, arch=arch, commit=revision, build_id=identity,
                sha256=digest(binary), debug_sha256=digest(debug))


def pack(source, tag, arch, revision, recipient, root):
    """Publishable files are written only after the encrypted archive is ready."""
    sections = output('readelf', '-SW', source)
    require(all(f' {s} ' in sections for s in ['.debug_info', '.debug_line', '.symtab']),
            'unstripped ELF with DWARF required')
    require(re.fullmatch(r'v\d+\.\d+\.\d+', tag) and arch in ('aarch64', 'x86_64'),
            'invalid release name')
    name = f'dn7-distribution-{tag}-linux-{arch}'
    public = root/'dist'/name
    sealed = root/'sealed'/(name+'.debug.zip.age')
    for path in (public, sealed):
        path.parent.mkdir(parents=True, exist_ok=True)
        require(not path.exists(), 'output already exists')
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        tmp = Path(tmp)
        binary, debug = tmp/name, tmp/'program.debug'
        subprocess.run(['objcopy', '--only-keep-debug', source, debug], check=True)
        subprocess.run(['objcopy', '--strip-all', source, binary], check=True)
        binary.chmod(0o755)
        require(build_id(source) == build_id(binary), 'strip changed the Build ID')
        record = metadata(binary, debug, tag, arch, revision)
        # Exercise the actual symbol file before any published binary is eligible.
        symbols = output('nm', '-n', '--defined-only', source)
        # Rust also names compiler-generated glue after its enclosing function.
        # Resolve all candidates as a group and require an actual source location.
        candidates = re.findall(r'^([0-9a-f]+) [tT] \S*diagnostics\S*install\S*$', symbols, re.M)
        require(candidates, 'diagnostics entry point missing')
        at = output('addr2line', '-Cfi', '-e', debug, *('0x'+pc for pc in candidates))
        require(re.search(r'src/diagnostics\.rs:[1-9]\d*', at), 'source line lookup failed')
        bundle = tmp/'symbols.zip'
        with zipfile.ZipFile(bundle, 'x', compression=zipfile.ZIP_DEFLATED) as z:
            z.write(debug, 'program.debug')
            z.writestr('manifest.json', json.dumps(record, sort_keys=True))
        encrypted = tmp/'symbols.age'
        subprocess.run(['age', '-R', recipient, '-o', encrypted, bundle], check=True)
        encrypted.replace(sealed)
        binary.replace(public)
    return public, sealed


def trace_pcs(record, line):
    fields = line.split()
    require(fields and fields.pop(0) == 'dn7-panic', 'not a DN7 panic record')
    values = dict(field.split('=', 1) for field in fields)
    require(len(values) == len(fields) and values.get('mode') == 'link'
            and 'v'+values.get('version', '') == record['version']
            and values.get('arch') == record['arch']
            and values.get('build_id') == record['build_id'], 'trace and build do not match')
    pcs = values.get('pcs', '').split(',')
    require(len(pcs) <= 192 and all(re.fullmatch('0x[0-9a-f]{1,16}', pc) for pc in pcs),
            'invalid trace addresses')
    return pcs


def save_verified(source, target):
    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=target.parent) as temp:
        with source.open('rb') as src:
            shutil.copyfileobj(src, temp)
        temp.flush()
        os.fsync(temp.fileno())
        try:
            os.link(temp.name, target)
        except FileExistsError:
            require(not target.is_symlink() and target.is_file() and digest(target) == digest(source),
                    'different archive already exists')


def verify(binary, sealed, identity, revision, trace=None, store=None):
    with tempfile.TemporaryDirectory() as tmp:
        bundle = Path(tmp)/'symbols.zip'
        debug = Path(tmp)/'program.debug'
        snapshot = Path(tmp)/'archive.age'
        shutil.copyfile(sealed, snapshot)
        subprocess.run(['age', '-d', '-i', identity, '-o', bundle, snapshot], check=True)
        with zipfile.ZipFile(bundle) as z:
            require(sorted(z.namelist()) == ['manifest.json', 'program.debug']
                    and z.getinfo('manifest.json').file_size <= 4096
                    and z.getinfo('program.debug').file_size <= 512 * 1024 * 1024,
                    'unexpected archive contents')
            record = json.loads(z.read('manifest.json'))
            with z.open('program.debug') as src, debug.open('xb') as dest:
                shutil.copyfileobj(src, dest)
        require(record == metadata(binary, debug, record['version'], record['arch'], revision),
                'release digest or revision mismatch')
        if trace is not None:
            pcs = trace_pcs(record, trace)
            print(output('addr2line', '-aCfi', '-e', debug, *pcs), end='')
        if store is not None:
            name = binary.name+'.'+record['build_id']+'.debug.zip.age'
            save_verified(snapshot, store/record['version']/name)
        return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest='command', required=True)
    build = modes.add_parser('pack')
    build.add_argument('source', type=Path)
    build.add_argument('tag')
    build.add_argument('arch')
    check = modes.add_parser('verify')
    check.add_argument('binary', type=Path)
    check.add_argument('archive', type=Path)
    check.add_argument('--identity', type=Path, required=True)
    check.add_argument('--store', type=Path, help='persist the verified encrypted archive')
    check.add_argument('--trace', help='one dn7-panic line without a log prefix')
    for mode in (build, check):
        mode.add_argument('--commit', required=True)
    args = parser.parse_args()
    if args.command == 'pack':
        pack(args.source, args.tag, args.arch, args.commit, RECIPIENT, Path.cwd())
    else:
        print(json.dumps(verify(args.binary, args.archive, args.identity, args.commit, args.trace, args.store)))


if __name__ == '__main__':
    main()
