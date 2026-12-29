"""Exercise transfer limits and removal on disposable HTTP and TLS sites."""
import http.client
import socket
import sqlite3
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from action import configure_tls
from workflow import PASSWORD, cli, manifest, running

API = '/api/v1/releases'
ADMIN = '/admin/api/releases/'

def setup(d, tls=False):
    if tls:
        configure_tls(d)
    else:
        (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d, 'init', password=PASSWORD)

def project(s):
    s.login()
    s.call('/admin/api/projects', {'slug':'xxx','name':'App'}, expect=201)
    return s.issue()['key']

def begin(s, key, version, body=b'abc'):
    return s.call(API, manifest(version, {'file':body}), key=key, expect=201)

def endpoint(batch):
    return API+'/'+batch['id']+'/files/'+batch['files'][0]['id']

def publish(s, key, version, body=b'abc'):
    batch = begin(s, key, version, body)
    s.call(endpoint(batch), body, 'PUT', key=key)
    s.call(API+'/'+batch['id']+'/publish', {}, key=key)
    return batch['id']

def until(check, seconds=5):
    end = time.monotonic()+seconds
    while not check():
        assert time.monotonic()<end, 'condition not reached'
        time.sleep(.05)

def idle(tls):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        setup(d, tls)
        with running(d, tls=tls) as s:
            key = project(s)
            limits = s.call('/admin/api/settings')
            limits.update(per_ip=1, mbps=0, ip_mbps=0, connection_mbps=0)
            s.call('/admin/api/settings', limits, 'PUT')
            s.call('/admin/api/settings/proxy', dict(enabled=True, trusted_proxies=['127.0.0.1'],
                   real_ip_header='X-Real-IP'), 'PUT')
            publish(s, key, '1', b'x'*(16*1024*1024))
            route = '/xxx/1/file'
            conn = (http.client.HTTPSConnection(s.host, context=s.context, timeout=8) if tls
                    else http.client.HTTPConnection(s.host, timeout=8))
            conn.connect()
            conn.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 32768)
            conn.request('GET', route, headers={'X-Real-IP':'2001:db8:1:2::1'})
            response = conn.getresponse()
            assert response.status==200
            probe = {'Range':'bytes=0-0','X-Real-IP':'2001:db8:1:2::2'}
            other = {**probe,'X-Real-IP':'2001:db8:1:3::1'}
            s.call('/admin/api/settings', {**limits,'max_connections':1}, 'PUT')
            s.call(route, headers=other, expect=429)
            s.call('/admin/api/settings', {**limits,'max_connections':0}, 'PUT')
            s.call(route, headers=probe, expect=429)
            assert s.call(route, headers=other, expect=206)==b'x'
            time.sleep(55)
            s.call(route, headers=probe, expect=429)
            time.sleep(10)
            assert s.call(route, headers=probe, expect=206)==b'x'
            try:
                response.read()
            except (http.client.IncompleteRead, ConnectionResetError):
                pass
            else:
                raise AssertionError('idle download completed')
            finally:
                conn.close()

def ranges(s, key):
    publish(s, key, 'empty', b'')
    assert s.call('/xxx/empty/file', headers={'Range':'bytes=0-'})==b''
    publish(s, key, 'data')
    for value in ['bytes=0-0,2-2','items=1-','bytes=-0','bytes=2-1','bytes=abc-']:
        assert s.call('/xxx/data/file', headers={'Range':value})==b'abc'
    s.call('/xxx/data/file', headers={'Range':'bytes=3-'}, expect=416)
    assert s.call('/xxx/data/file', headers={'Range':'bytes=1-'}, expect=206)==b'bc'
    data = bytes(range(251))*601
    publish(s, key, 'blocks', data)
    before = s.call('/admin/api/overview')
    assert s.call('/xxx/blocks/file') == data
    slices = [(7,32768), (19,65536), (32763,65539), (11,131089)]
    for start, count in slices:
        headers = {'Range': f'bytes={start}-{start+count-1}'}
        assert s.call('/xxx/blocks/file', headers=headers, expect=206) == data[start:start+count]
    after = s.call('/admin/api/overview')
    assert after['traffic']-before['traffic'] == len(data)+sum(count for _,count in slices)
    assert after['downloads']-before['downloads'] == 1

def uploads(d, s, first):
    connections = []
    try:
        for i in range(4):
            key = first if i == 0 else s.issue()['key']
            path = endpoint(begin(s, key, 'upload'+str(i)))
            for _ in range(4):
                c = http.client.HTTPConnection(s.host, timeout=5)
                c.request('PUT', path, b'a', {'Content-Length':'3','Authorization':'Bearer '+key})
                connections.append(c)
            until(lambda: len(list((d/'data'/'uploads').iterdir()))==len(connections))
            s.call(path, b'abc', 'PUT', key=key, expect=429)
        extra = s.issue()['key']
        other = endpoint(begin(s, extra, 'extra'))
        s.call(other, b'abc', 'PUT', key=extra, expect=429)
        s.call(path, b'abc', 'PUT', key='invalid', expect=401)
        s.call(path, b'abc', 'PUT', key=first, expect=403)
    finally:
        for c in connections:
            c.close()
    until(lambda: not any((d/'data'/'uploads').iterdir()))
    s.call(path, b'abc', 'PUT', key=key)

def staging(d, s, key):
    root = d/'data'
    with sqlite3.connect(root/'distribution.sqlite3') as db:
        db.execute("""CREATE TRIGGER reject_staged BEFORE INSERT ON events WHEN NEW.action='staged'
                   BEGIN SELECT RAISE(ABORT,'test rollback'); END""")
        before = set((root/'staging').iterdir())
        s.call(API, manifest('rollback', {'file':b'abc'}), key=key, expect=409)
        assert set((root/'staging').iterdir())==before
        db.execute('DROP TRIGGER reject_staged')
    batch = begin(s, key, 'retry')
    folder = root/'staging'/batch['id']
    folder.rmdir()
    assert s.call(API, manifest('retry', {'file':b'abc'}), key=key)['id']==batch['id']
    assert folder.is_dir()
    s.call(endpoint(batch), b'abc', 'PUT', key=key)
    folder.rename(root/'releases'/batch['id'])
    s.call(API, manifest('retry', {'file':b'abc'}), key=key)
    assert not folder.exists()
    s.call(API+'/'+batch['id']+'/publish', {}, key=key)

def reclaim(d, s, key):
    # Leave a non-directory at one release path to make removal fail reliably.
    root = d/'data'/'releases'
    bad = publish(s, key, 'one')
    good = publish(s, key, 'two')
    (root/bad).rename(d/'saved')
    (root/bad).write_bytes(b'blocked')
    s.call(ADMIN+bad, method='DELETE')
    s.call(ADMIN+good, method='DELETE')
    until(lambda: not (root/good).exists(), 7)
    cli(d, 'cleanup')
    with sqlite3.connect(d/'data'/'distribution.sqlite3') as db:
        def state(rid):
            return db.execute("""SELECT purge,ready FROM releases JOIN files ON release=releases.id
                                WHERE releases.id=?""", (rid,)).fetchone()
        assert state(good)==(0,0)
        assert state(bad)==(1,1)
        (root/bad).unlink()
        (d/'saved').rename(root/bad)
        until(lambda: state(bad)==(0,0), 7)
    assert not (root/bad).exists()

def removal(d, s, key):
    data = d/'data'
    publish(s,key,'1.0.0')
    rid = publish(s,key,'2.0.0')
    publish(s,key,'3.0.0-rc1')
    old = s.call('/xxx/latest.json')
    preview = s.call('/xxx/preview.json')
    (data/'signing.key').rename(d/'offline')
    s.call(ADMIN+rid, method='DELETE')
    s.call('/xxx/2.0.0/file',expect=410)
    for suffix in ['.sig','.json.sig']:
        s.call('/xxx/latest'+suffix,expect=404)
    assert s.call('/xxx/preview.json')==preview
    editor = s.issue('xxx', permissions=['classify'])['key']
    def retry():
        return s.call('/api/v1/versions/1.0.0/channel', {'channel':'stable'}, 'PUT', key=editor)
    result = retry()
    assert result['changed'] is False and result['latest']=='1.0.0', result
    assert result['preview']==preview['version']
    new = s.call('/xxx/latest.json')
    assert old['version']=='2.0.0' and new['version']=='1.0.0'
    assert new==s.call('/xxx/1.0.0/manifest.json')
    (d/'offline').rename(data/'signing.key')
    conn = http.client.HTTPConnection(s.host, timeout=5)
    conn.request('GET', '/xxx/latest/file')
    response = conn.getresponse()
    assert response.status==302 and response.getheader('Location')=='/xxx/1.0.0/file'
    conn.close()

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp:
        site = Path(tmp)
        setup(site)
        with running(site) as client:
            token = project(client)
            staging(site, client, token)
            ranges(client, token)
            uploads(site, client, token)
            reclaim(site, client, token)
            removal(site, client, token)
    with ThreadPoolExecutor(2) as pool:
        list(pool.map(idle, [False,True]))
    print('Batch rollback, Range, upload limits, offline pointer updates and HTTP/TLS send timeout OK')
