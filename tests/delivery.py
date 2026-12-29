"""Static asset negotiation, per-project lists and atomic directory refreshes."""
import gzip
import hashlib
import http.client
import re
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from platforms import create, publish, setup
from workflow import manifest, running


def get(site, path, encoding='identity', method='GET', status=200):
    conn = http.client.HTTPConnection(site.host, timeout=10)
    try:
        conn.request(method, path, headers={'Accept-Encoding': encoding})
        response = conn.getresponse()
        body = response.read()
        assert response.status == status, (path, response.status)
        return response.headers, body
    finally:
        conn.close()


class Delivery(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        setup(root)
        server = running(root)
        self.site = server.__enter__()
        self.addCleanup(server.__exit__, None, None, None)

    def test_asset_fingerprints_and_gzip(self):
        s = self.site
        token = rb'/assets/[a-z0-9.-]+\?v=[0-9a-f]{64}'
        pages = [s.call('/'), s.call('/admin/')]
        refs = set(re.findall(token, b''.join(pages)))
        self.assertEqual(len(refs), 7)
        for ref in refs:
            path, digest = ref.decode().split('?v=')
            url = ref.decode()
            h, body = get(s, url)
            self.assertEqual(hashlib.sha256(body).hexdigest(), digest)
            self.assertEqual(h['Cache-Control'], 'public, max-age=31536000, immutable')
            self.assertEqual(h['Vary'].lower(), 'accept-encoding')
            self.assertIsNone(h['Content-Encoding'])
            for encoding in ('gzip', 'br, GZip;q=0.8', '*'):
                gz, raw = get(s, url, encoding)
                self.assertEqual(gz['Content-Encoding'], 'gzip')
                self.assertEqual(gz['Vary'], h['Vary'])
                self.assertEqual(gz['Cache-Control'], h['Cache-Control'])
                self.assertEqual(gzip.decompress(raw), body)
                self.assertLess(len(raw), len(body))
            head, empty = get(s, url, 'gzip', 'HEAD')
            self.assertEqual(head['Content-Encoding'], 'gzip')
            self.assertEqual(int(head['Content-Length']), len(raw))
            self.assertFalse(empty)
            for encoding in ('gzip;q=0, *;q=1', 'gzip;q=0.000', 'br', 'gzip;q=broken',
                             'identity;q=1, gzip;q=0.5'):
                h, raw = get(s, url, encoding)
                self.assertIsNone(h['Content-Encoding'])
                self.assertEqual(body, raw)
            rejected, _ = get(s, url, 'gzip;q=0, identity;q=0', status=406)
            self.assertEqual(rejected['Cache-Control'], 'no-store')
            self.assertEqual(rejected['Vary'], 'Accept-Encoding')
            for stale in (path, path+'?v=old', url+'&extra=1'):
                h, raw = get(s, stale)
                self.assertEqual(h['Cache-Control'], 'no-store')
                self.assertEqual(body, raw)
            if path.endswith('/admin.js'):
                pages.append(body)
        key = create(s)
        publish(s, key, 'v1.0.0', {'file': {}})
        for path, status in [('/', 200), ('/demo/', 200), ('/admin/', 200), ('/demo/v1.0.0/', 200),
                             ('/demo/latest.json', 200), ('/demo/latest/', 302),
                             ('/demo/v1.0.0/file', 200), ('/assets/unknown.js', 404)]:
            h, body = get(s, path, 'gzip', status=status)
            self.assertEqual(h['Cache-Control'], 'no-store')
            self.assertIsNone(h['Content-Encoding'])
            if path.endswith('/') and status == 200:
                pages.append(body)
        for page in pages:
            self.assertNotIn(b'/assets/', re.sub(token, b'', page))
            self.assertTrue(set(re.findall(token, page)).issubset(refs))

    def test_project_lists_keep_key_scope_and_pending_visibility(self):
        s = self.site
        first = create(s)
        reader = s.issue('demo', permissions=['read'])['key']
        s.call('/admin/api/projects', {'slug': 'other', 'name': 'Other'}, expect=201)
        other = s.issue('other')['key']
        publish(s, first, 'v1.0.0', {'demo': {}})
        publish(s, other, 'v2.0.0', {'other': {}})
        api = '/api/v1/releases'
        s.call(api, manifest('v1.1.0', {'pending': b'data'}), key=first, expect=201)
        admin = '/admin/api/releases'
        all_rows = s.call(admin)
        self.assertEqual(len(all_rows), 3)
        for slug in ('demo', 'other', 'missing'):
            expected = [r for r in all_rows if r['project'] == slug]
            self.assertEqual(s.call(admin+'?project='+slug), expected)
        self.assertEqual([r['version'] for r in s.call(api+'?project=demo', key=reader)], ['v1.0.0'])
        s.call(api+'?project=other', key=reader, expect=403)
        s.call(api+'?project=demo', key=first, expect=403)

    def test_directory_refresh_and_concurrent_settings(self):
        s = self.site
        self.assertIn(b'No projects', s.call('/'))
        key = create(s)
        self.assertIn(b'/demo/', s.call('/'))
        self.assertIn(b'No files', s.call('/demo/'))
        release = publish(s, key, 'v1.0.0', {'file': {}})
        self.assertIn(b'v1.0.0', s.call('/demo/'))
        settings = '/admin/api/settings'
        config = dict(card='site', title='Example & Demo', footer='Changed',
                      github='https://example.org', logo='')
        s.call(settings, config, 'PATCH')
        for path in ('/', '/demo/', '/demo/v1.0.0/'):
            self.assertIn(b'Example &amp; Demo', s.call(path))
        def save():
            for n in range(5):
                s.call(settings, dict(card='api_limits', api_rps=0, api_ip_rps=100, api_ip_burst=50+n), 'PATCH')
        with ThreadPoolExecutor(2) as pool:
            changes = pool.submit(save)
            s.call('/admin/api/releases/'+release['id'], method='DELETE')
            changes.result()
        self.assertNotIn(b'v1.0.0', s.call('/demo/'))
        self.assertEqual(s.call(settings)['api_ip_burst'], 54)
        s.call('/demo/latest.json', expect=404)
        s.call('/demo/v1.0.0/', expect=410)
        s.call('/admin/api/projects/demo', {'enabled':False,'name':'Demo'}, 'PUT')
        s.call('/demo/', expect=404)
        self.assertNotIn(b'/demo/', s.call('/'))


if __name__ == '__main__':
    unittest.main()
