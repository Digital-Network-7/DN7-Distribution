"""Exercise the upgrade acceptance step with disposable files and simulated live checks."""
import fcntl
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'deploy'))
import finish_upgrade as job

TAG = 'v1.2.3'
NAME = 'pre-v1.2.3-20261229T061514Z'
SHA = hashlib.sha256(b'official binary').hexdigest()
PUBLIC = 'a' * 64


class FinishUpgrade(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.keys = self.root / 'keys'
        self.keys.mkdir()
        self.folder = self.root / 'rollback' / NAME
        (self.folder / 'conf').mkdir(parents=True)
        for item in ('conf/site.toml', 'compose.yaml', 'data.tar.gpg', 'data.tar.gpg.sha256'):
            (self.folder / item).write_bytes(b'backup')
        self.key = self.keys / (NAME + '.key')
        self.key.write_bytes(b'backup key')
        self.key.chmod(0o600)
        (self.root / '.deploy.lock').touch()
        self.live = self.root / 'data/signing.key'
        self.live.parent.mkdir()
        self.live.write_bytes(b'live')
        self.other = self.folder.with_name('pre-v1.2.2-20261229T051514Z')
        self.other.mkdir()
        self.state = {'Id': 'original', 'Image': 'image', 'RestartCount': 0,
                      'Config': {'Image': 'dn7-dist:' + TAG},
                      'Mounts': [{'Source': str(self.root / src), 'Destination': dest}
                                 for src, dest in [('data', '/data'), ('conf', '/etc/dn7')]],
                      'State': {'Running': True, 'Health': {'Status': 'healthy'},
                                'Pid': 42, 'StartedAt': 'first'}}
        self.inspect = self.mock('inspect_container', return_value=self.state)
        self.digest = self.mock('binary_sha256', return_value=SHA)
        self.http = self.mock('get', side_effect=self.response)

    def mock(self, name, **kwargs):
        p = patch.object(job, name, **kwargs)
        self.addCleanup(p.stop)
        return p.start()

    def response(self, path):
        if path.startswith('/.well-known/'):
            return json.dumps({'keys': [{'public_key': PUBLIC}]}).encode()
        if 'manifest.json' in path:
            return json.dumps({'version': TAG, 'files': [{'sha256': SHA}]}).encode()
        return b'ok\n' if path == '/healthz' else b'html'

    def finish(self, name=NAME):
        job.finish(self.root, self.keys, TAG, SHA, PUBLIC, name)

    def retained(self, name=NAME):
        with self.assertRaises((RuntimeError, OSError)):
            self.finish(name)
        self.assertTrue((self.folder / 'data.tar.gpg').is_file())
        self.assertTrue(self.key.is_file())
        self.assertEqual(self.live.read_bytes(), b'live')

    def test_success_removes_only_this_upgrade(self):
        self.finish()
        self.assertFalse(self.folder.exists())
        self.assertFalse(self.key.exists())
        self.assertTrue(self.other.exists())
        self.assertEqual(self.live.read_bytes(), b'live')
        self.assertGreaterEqual(self.http.call_count, 10)

    def test_check_only_keeps_backup(self):
        self.finish(None)
        self.assertTrue(self.key.exists())
        self.assertTrue((self.folder / 'data.tar.gpg').exists())

    def test_verification_requires_release_sync_and_pinned_key(self):
        for value in (SHA, PUBLIC):
            with self.subTest(value=value):
                self.http.side_effect = lambda path: self.response(path).replace(value.encode(), b'wrong')
                self.retained()

    def test_concurrent_deployment_blocks_removal(self):
        with (self.root / '.deploy.lock').open('rb') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.retained()
        self.inspect.assert_not_called()

    def test_public_check_failure(self):
        self.http.side_effect = OSError('HTTPS failed')
        self.retained()

    def test_wrong_binary_or_restart(self):
        self.digest.return_value = '0' * 64
        self.retained()
        self.digest.return_value = SHA
        self.state['RestartCount'] = 1
        self.retained()

    def test_container_replaced_before_removal(self):
        self.inspect.side_effect = [self.state, dict(self.state, Id='replacement')]
        self.retained()

    def test_unexpected_files_or_wrong_release(self):
        self.retained('../' + NAME)
        self.retained(self.other.name)
        (self.folder / 'extra').touch()
        self.retained()

    def test_shared_or_redirected_key_is_never_removed(self):
        self.key.unlink()
        self.key.symlink_to(self.live)
        self.retained()

    def test_io_error_keeps_decryption_key(self):
        with patch.object(Path, 'unlink', side_effect=OSError('I/O failure')):
            self.retained()


if __name__ == '__main__':
    unittest.main()
