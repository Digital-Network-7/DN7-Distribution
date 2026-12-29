"""Exercise the release archive with a disposable recipient on the native Linux runner."""
import importlib.util
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('symbols', ROOT / 'scripts/symbols.py')
symbols = importlib.util.module_from_spec(spec)
spec.loader.exec_module(symbols)


class Symbols(unittest.TestCase):
    def test_trace_matches_the_correct_build(self):
        m = dict(version='v1.2.3', arch='aarch64', build_id='aba1')
        line = 'dn7-panic version=1.2.3 arch=aarch64 build_id=aba1 mode=link at=main.rs:1:1 truncated=false pcs=0x24,0x40'
        self.assertEqual(symbols.trace_pcs(m, line), ['0x24', '0x40'])
        for old, new in [('aba1', 'ff'), ('1.2.3', '1.2.4'), ('aarch64', 'x86_64'),
                         ('mode=link', 'mode=runtime'), ('0x24', '--help'),
                         ('0x40', 'xyz'), ('0x24,0x40', ''), ('dn7-panic', 'foo')]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                symbols.trace_pcs(m, line.replace(old, new))

    @unittest.skipUnless(os.environ.get('SYMBOL_BINARY'), 'requires a Linux binary with DWARF')
    def test_encryption_identity_and_pairing(self):
        full = Path(os.environ['SYMBOL_BINARY']).resolve()
        arch = platform.machine()
        tag = 'v1.2.3'
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            key, other = d/'key', d/'wrong-key'
            for private in (key, other):
                subprocess.run(['age-keygen', '-o', private], check=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            recipient = d/'recipient'
            recipient.write_bytes(subprocess.check_output(['age-keygen', '-y', key]))
            binary, archive = symbols.pack(full, tag, arch, 'f'*40, recipient, d)
            self.assertEqual(list((d/'dist').iterdir()), [binary])
            self.assertEqual(list((d/'sealed').iterdir()), [archive])
            self.assertTrue(archive.read_bytes().startswith(b'age-encryption.org/'))
            self.assertNotIn(b'diagnostics.rs', archive.read_bytes())
            stored = d/'store'
            checked = symbols.verify(binary, archive, key, 'f'*40, store=stored)
            saved, = (stored/tag).iterdir()
            self.assertEqual(saved.read_bytes(), archive.read_bytes())
            self.assertEqual(saved.stat().st_mode & 0o777, 0o600)
            symbols.verify(binary, archive, key, 'f'*40, store=stored)
            saved.write_bytes(b'prior copy')
            with self.assertRaises(ValueError):
                symbols.verify(binary, archive, key, 'f'*40, store=stored)
            self.assertEqual(saved.read_bytes(), b'prior copy')
            self.assertEqual(checked['arch'], arch)
            self.assertEqual(checked['version'], tag)
            self.assertEqual(checked['build_id'], symbols.build_id(full))
            with self.assertRaises(subprocess.CalledProcessError):
                symbols.verify(binary, archive, other, 'f'*40)
            with self.assertRaises(ValueError):
                symbols.verify(binary, archive, key, 'b'*40)
            with binary.open('ab') as f:
                f.write(b'changed')
            with self.assertRaises(ValueError):
                symbols.verify(binary, archive, key, 'f'*40)
            with self.assertRaises(ValueError):
                symbols.pack(binary, tag, arch, 'f'*40, recipient, d/'second')


if __name__ == '__main__':
    unittest.main()
