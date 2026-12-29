"""Public query limits and independent settings on disposable local sites."""
import hashlib
import http.client
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from platforms import API, LATEST, PREVIEW, RAW, create, fixed, publish, setup
from workflow import running

SETTINGS = '/admin/api/settings'
KEYS = '/.well-known/dn7-distribution.json'
FIXED = fixed('v1.0.0')
DEFAULTS = dict(api_rps=0, api_ip_rps=20, api_ip_burst=50)


def limits(site, total=0, rate=1, burst=1):
    config = dict(api_rps=total, api_ip_rps=rate, api_ip_burst=burst)
    site.call(SETTINGS, dict(card='api_limits', **config), 'PATCH')
    return config


def limited(site, path, method='GET', headers=None):
    conn = http.client.HTTPConnection(site.host, timeout=5)
    try:
        conn.request(method, path, headers=headers or {})
        response = conn.getresponse()
        assert response.status == 429, (path, response.status)
        assert response.getheader('Retry-After') == '1'
        assert response.getheader('Cache-Control') == 'no-store'
        if method == 'HEAD':
            assert not response.read()
    finally:
        conn.close()


def settings(d):
    setup(d)
    with running(d) as s:
        s.login()
        initial = s.call(SETTINGS)
        assert DEFAULTS.items() <= initial.items(), initial
        assert (initial['max_connections'], initial['mbps'], initial['per_ip']) == (0, 100, 12)
        for invalid in [dict(max_connections=10001), dict(per_ip=0)]:
            s.call(SETTINGS, {**initial, **invalid}, 'PUT', expect=422)
        for invalid in [dict(api_rps=1000001), dict(api_ip_rps=-1),
                        dict(api_ip_burst=0), dict(api_ip_burst=1000001),
                        dict(api_rps=0.5), dict(per_ip=2)]:
            s.call(SETTINGS, {**DEFAULTS, 'card':'api_limits', **invalid}, 'PATCH', expect=422)
        assert s.call(SETTINGS) == initial
        changed = limits(s, total=9, rate=5, burst=3)
        assert s.call(SETTINGS) == {**initial, **changed}
        s.call(SETTINGS, dict(card='limits', max_connections=29, mbps=50,
                              per_ip=4, ip_mbps=18, connection_mbps=9), 'PATCH')
        saved = s.call(SETTINGS)
        assert changed.items() <= saved.items() and saved['per_ip'] == 4
    with running(d) as s:
        s.login()
        assert s.call(SETTINGS) == saved
        assert saved['max_connections'] == 29
        s.call(SETTINGS, dict(card='limits', max_connections=0, mbps=100,
                             per_ip=4, ip_mbps=18, connection_mbps=9), 'PATCH')
    with running(d) as s:
        s.login()
        assert s.call(SETTINGS) == {**saved, 'max_connections':0, 'mbps':100}


def routes(d):
    setup(d)
    with running(d) as s:
        key = create(s)
        publish(s, key, 'v1.0.0', {'latest.json':{}})
        limits(s, burst=4)
        s.call(KEYS, method='HEAD')
        s.call(LATEST + '?installed_sha256=' + hashlib.sha256(RAW).hexdigest(), expect=204)
        s.call('/demo/preview%2Ejson?os=bad', expect=422)
        s.call('/absent/v1.0.0/manifest.json', expect=404)
        for path in (LATEST, PREVIEW, FIXED, KEYS, '/absent/latest.json', '/demo/%6Catest.json'):
            limited(s, path)
        limited(s, KEYS, 'HEAD')
        # No forwarding header is trusted by default.
        limited(s, PREVIEW, headers={'X-Real-IP':'192.0.2.8'})
        s.call('/healthz')
        s.call('/demo/')
        s.call('/demo/latest/manifest.json', expect=302)
        assert s.call('/demo/v1.0.0/latest.json') == RAW
        s.call(API, expect=401)
        # A normal catalog refresh must not replenish the IP budget.
        s.call('/admin/api/projects/demo', {'name':'Updated', 'enabled':True}, 'PUT')
        limited(s, KEYS)
        limits(s, rate=0)
        for _ in range(65):
            s.call(KEYS)
        limits(s)
        s.call(FIXED)
        limited(s, LATEST)


def concurrent_requests(d):
    setup(d)
    with running(d) as s:
        s.login()
        limits(s, burst=7)
        def query(_):
            conn = http.client.HTTPConnection(s.host, timeout=5)
            try:
                conn.request('GET', KEYS)
                response = conn.getresponse()
                response.read()
                return response.status
            finally:
                conn.close()
        with ThreadPoolExecutor(max_workers=8) as pool:
            codes = list(pool.map(query, range(24)))
        assert codes.count(200) == 7 and codes.count(429) == 17, codes


def client_addresses(d):
    setup(d)
    with running(d) as s:
        s.login()
        s.call(SETTINGS+'/proxy', dict(enabled=True, trusted_proxies=['127.0.0.1'],
                                       real_ip_header='X-Real-IP'), 'PUT')
        def ip(addr):
            return {'X-Real-IP':addr}
        limits(s)
        s.call(KEYS, headers=ip('2001:db8:1::1'))
        limited(s, KEYS, headers=ip('2001:db8:1::cafe'))
        s.call(KEYS, headers=ip('2001:db8:1:1::1'))
        s.call(KEYS, headers=ip('192.0.2.4'))
        limited(s, KEYS, headers=ip('::ffff:192.0.2.4'))
        s.call(KEYS, headers=ip('192.0.2.5'))
        # Turning on just the site-wide limit must work across different addresses.
        limits(s, total=1, rate=0)
        s.call(KEYS, headers=ip('192.0.2.100'))
        limited(s, KEYS, headers=ip('192.0.2.101'))
        limits(s, total=0, rate=0)
        s.call(KEYS, headers=ip('192.0.2.101'))


if __name__ == '__main__':
    for check in (settings, routes, client_addresses, concurrent_requests):
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp))
        print(check.__name__, 'OK')
