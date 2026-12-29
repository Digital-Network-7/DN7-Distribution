"""Resilience, permission and traffic checks on a disposable database."""
import http.client
import sqlite3
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from workflow import cli, running, PASSWORD, manifest

def fresh_schema(d):
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init','--username','custom',password=PASSWORD)
    path=d/'data'/'distribution.sqlite3'
    with sqlite3.connect(path) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(4,)
        assert db.execute('PRAGMA application_id').fetchone()==(0x444E3744,)
        assert [row[1] for row in db.execute('PRAGMA table_info(signing)')]==['id','public_key']
        assert {r[1] for r in db.execute('PRAGMA table_info(download_stats)')} == {
            'id', 'started', 'salt', 'downloads', 'unique_ips'
        }
        started = db.execute('SELECT started FROM download_stats').fetchone()[0]
        assert db.execute('PRAGMA integrity_check').fetchone()==('ok',)
        assert not db.execute('PRAGMA foreign_key_check').fetchall()
        db.execute('INSERT INTO download_ips VALUES(randomblob(32),0)')
        db.execute('UPDATE download_stats SET unique_ips=1')
    with running(d) as s:
        s.login(username='custom')
        overview = s.call('/admin/api/overview')
        assert overview['unique_ips']==1
        assert overview['counting_since']==started and 'project_since' not in overview
        first_day = (started + 8*3600) // 86400
        for day in overview['days']:
            assert (day['downloads'] is None) == (day['day'] < first_day)
    with sqlite3.connect(path) as db:
        assert db.execute('SELECT count(*) FROM download_ips').fetchone()==(0,)
        assert [r[1] for r in db.execute('PRAGMA table_info(projects)')]==[
            'slug', 'name', 'enabled', 'updated', 'limit_bytes', 'policy']
        db.execute("ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT ''")
        db.execute("INSERT INTO projects(slug,name,description,updated) VALUES ('pkg','Keep','Remove',0)")
    for mode in ('serve','cleanup'):
        assert 'projects.description' in cli(d,mode,success=False).stderr
    with sqlite3.connect(path) as db:
        assert db.execute('SELECT name,description FROM projects').fetchone()==('Keep','Remove')
        db.execute('ALTER TABLE projects DROP COLUMN description')
        assert db.execute('PRAGMA integrity_check').fetchone()==('ok',)
    with running(d) as s:
        s.login(username='custom')
        assert s.call('/admin/api/projects')[0]['name']=='Keep'
        assert b'Keep' in s.call('/') and b'Remove' not in s.call('/')
    for app,version in [(0,4),(0x444E3744,5)]:
        with sqlite3.connect(path) as db:
            db.execute('PRAGMA application_id='+str(app))
            db.execute('PRAGMA user_version='+str(version))
        cli(d,'serve',success=False)
        cli(d,'cleanup',success=False)
        with sqlite3.connect(path) as db:
            assert db.execute('PRAGMA user_version').fetchone()==(version,)
            assert db.execute('PRAGMA application_id').fetchone()==(app,)

def exercise(d):
    config=d/'site.toml'
    config.write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init',password=PASSWORD)
    api = '/api/v1/releases'
    data = d/'data'
    content = b'abcdefgh' * 131072
    batch = manifest('v3', {'dir/app':content})
    with running(d) as s:
        s.login()
        s.call('/admin/api/projects',{'slug':'xxx','name':'App'},expect=201)
        s.call('/admin/api/me',headers={'Origin':'https://other.example'},expect=403)
        key = s.issue()
        token = key['key']
        for action, status in [('disable',401),('enable',403)]:
            s.call('/admin/api/keys/'+key['id'], {'action':action})
            s.call(api,key=token,expect=status)
        reader = s.issue(permissions=['read'])['key']
        s.call(api,batch,key=reader,expect=403)
        exp = s.issue(expires=int(time.time())+2)['key']
        impossible = manifest('huge', {str(i):b'a' for i in range(1024)})
        for f in impossible['files']:
            f['bytes'] = 64 * 1024**3
        s.call(api,impossible,key=token,expect=507)
        with ThreadPoolExecutor(2) as pool:
            def create(_):
                return s.call(api,batch,key=token,expect=(200,201))
            first, second = pool.map(create,range(2))
        rid = first['id']
        assert second['id'] == rid and s.call(api,key=reader)==[]
        base = api+'/'+rid
        endpoint = base+'/files/'+first['files'][0]['id']
        # Drop the TCP upload before the declared length, then retry the same file.
        connection = http.client.HTTPConnection(s.host)
        connection.request('PUT',endpoint,content[:128],
                           {'Content-Length':str(len(content)),'Authorization':'Bearer '+token})
        connection.close()
        s.call(base+'/publish',{},key=token,expect=409)
        s.call(endpoint,content,'PUT',key=token)
        partial=s.call(api,manifest('partial',{'app':content}),key=token,expect=201)
        prefix=api+'/'+partial['id']
        conn=http.client.HTTPConnection(s.host,timeout=5)
        conn.request('PUT',prefix+'/files/'+partial['files'][0]['id'],content[:128],
                     {'Content-Length':str(len(content)),'Authorization':'Bearer '+token})
        for _ in range(100):
            if any((data/'uploads').iterdir()): break
            time.sleep(.01)
        assert any((data/'uploads').iterdir())
        cli(d,'cleanup')
        assert any((data/'uploads').iterdir())
        s.call(prefix+'/discard',{},key=token)
        conn.send(content[128:])
        assert conn.getresponse().status==404
        conn.close()
        aborted=s.call(api,manifest('retry',{'app':content}),key=token,expect=201)
        abort_id=aborted['id']
        s.call(api+'/'+abort_id+'/files/'+aborted['files'][0]['id'],content,'PUT',key=token)
        s.call(api,manifest('stale',{'x':b'a'}),key=token,expect=201)
    # Recreate the exact persistent state between atomic rename and DB commit.
    (data/'staging'/rid).rename(data/'releases'/rid)
    leftover=data/'releases'/abort_id
    (data/'staging'/abort_id).rename(leftover)
    route = '/xxx/v3/dir/app'
    with running(d) as s:
        s.login()
        s.call(api+'/'+abort_id+'/discard',{},key=token)
        assert not leftover.exists()
        s.call(route,expect=404)
        s.call(base+'/publish',{},key=token)
        assert s.call(api,key=reader)[0]['status']=='published'
        assert len(s.call('/admin/api/releases'))==2
        with ThreadPoolExecutor(2) as pool:
            def part(r):
                return s.call(route,headers={'Range':'bytes='+r},expect=206)
            assert b''.join(pool.map(part,['0-517','518-']))==content
        stats=s.call('/admin/api/overview')
        assert (stats['downloads'],stats['unique_ips'])==(1,1)
        limits=s.call('/admin/api/settings')
        limits.update(per_ip=1,connection_mbps=1)
        s.call('/admin/api/settings',limits,'PUT')
        before=s.call('/admin/api/overview')['traffic']
        conn=http.client.HTTPConnection(s.host,timeout=5)
        start=time.monotonic()
        conn.request('GET',route)
        response=conn.getresponse()
        assert response.read(65536)==content[:65536]
        assert time.monotonic()-start>0.16
        s.call(route,expect=429)
        response.close()
        conn.close()
        time.sleep(.5)
        stats=s.call('/admin/api/overview')
        assert 65536 <= stats['traffic']-before < len(content)
        assert stats['downloads']==1
        time.sleep(max(0,exp_time(exp,s)-time.time()+.1))
        s.call(api,key=exp,expect=401)
    db=sqlite3.connect(data/'distribution.sqlite3')
    db.execute("UPDATE releases SET updated=0 WHERE version='stale'")
    db.commit()
    db.close()
    # Simulate a crash after the discard commit but before file reclamation.
    leftover.mkdir()
    with running(d) as s:
        cli(d,'cleanup')
        s.call(route,method='HEAD')
    assert not leftover.exists()
    config.write_text('[server]\nlisten="127.0.0.1:0"\ntrusted_proxy="127.0.0.1"\n'
                      'public_origin="https://download.example.org"\n')
    with running(d) as s:
        s.call('/healthz')
        s.call('/')
        headers={'X-Real-IP':'192.0.2.1','Origin':'https://download.example.org'}
        status='/admin/api/settings/proxy/status'
        s.call(status,headers=headers,expect=401)
        s.call('/admin/api/login',{'username':'admin','password':PASSWORD},headers=headers)
        def inspect_ip(source,client='127.0.0.1',**extra):
            result=s.call(status,headers={'Origin':headers['Origin'],**extra})
            assert result==dict(direct_ip='127.0.0.1',client_ip=client,source=source),result
        inspect_ip('forwarded','192.0.2.1',**headers)
        inspect_ip('forwarded',**{'X-Real-IP':'127.0.0.1'})
        inspect_ip('missing')
        inspect_ip('invalid',**{'X-Real-IP':'not-an-ip'})
        assert [r['version'] for r in s.call('/admin/api/releases', headers=headers)]==['v3']
        assert s.call('/admin/api/settings', headers=headers)['per_ip']==1
        limits=s.call('/admin/api/settings', headers=headers)
        limits.update(per_ip=8,connection_mbps=0)
        s.call('/admin/api/settings',limits,'PUT',headers=headers)
        def download(ip):
            assert s.call(route,headers={**headers,'X-Real-IP':ip})==content
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(download,['192.0.2.1','192.0.2.1','::ffff:192.0.2.1','2001:db8::1']))
        stats=s.call('/admin/api/overview',headers=headers)
        assert (stats['downloads'],stats['unique_ips'])==(5,3)
        for ran in ['4-8','0-4','0-4','9-']:
            s.call(route,headers={**headers,'Range':'bytes='+ran},expect=206)
        stats=s.call('/admin/api/overview',headers=headers)
        assert (stats['downloads'],stats['unique_ips'])==(6,3)
        assert sum(row['downloads'] for row in stats['project_days'])==6
        assert sum(row['traffic'] for row in stats['project_days'])==stats['traffic']
        endpoint='/admin/api/settings/proxy'
        previous=s.call(endpoint,headers=headers)
        assert previous['trusted_proxies']==['127.0.0.1']
        assert previous['real_ip_header']=='X-Real-IP'
        updated=dict(previous,real_ip_header='X-Forwarded-For',
                     trusted_proxies=['127.0.0.1','192.0.2.0/24','2001:db8::/32'])
        for bad in [dict(trusted_proxies=[]),dict(trusted_proxies=['0.0.0.0/0']),
                    dict(trusted_proxies=['192.0.2.2/24']),dict(real_ip_header='invalid header')]:
            s.call(endpoint,{**updated,**bad},'PUT',422,headers=headers)
        assert s.call(endpoint,headers=headers)==previous
        assert s.call(endpoint,updated,'PUT',headers=headers)==updated
        forwarded={'X-Forwarded-For':'198.51.100.40, 192.0.2.2, 2001:db8::1','Origin':headers['Origin']}
        inspect_ip('forwarded','198.51.100.40',**forwarded)
        inspect_ip('forwarded','2001:db8:5::10',**{'X-Forwarded-For':'2001:db8:5::10'})
        assert s.call(route,headers=forwarded)==content
        counted=s.call('/admin/api/overview',headers=headers)['unique_ips']
        assert counted==4
        # Missing, malformed or untrusted client headers must never block a public download.
        for h in [{},{'X-Forwarded-For':'bad value'}]:
            assert s.call(route,headers=h)==content
        fallback=s.call('/admin/api/overview',headers=headers)['unique_ips']
        assert fallback==counted  # The loopback peer was already counted before the proxy was enabled.
        s.call(endpoint,dict(updated,trusted_proxies=['192.0.2.0/24']),'PUT',headers=headers)
        inspect_ip('untrusted',**forwarded)
        assert s.call(route,headers={'X-Forwarded-For':'203.0.113.19'})==content
        assert s.call('/admin/api/overview',headers=headers)['unique_ips']==fallback
        s.call(endpoint,dict(updated,enabled=False),'PUT',headers=headers)
        inspect_ip('disabled',**forwarded)
        assert s.call(route,headers={'X-Forwarded-For':'203.0.113.19'})==content
        assert s.call('/admin/api/overview',headers=headers)['unique_ips']==fallback
        s.call(endpoint,updated,'PUT',headers=headers)
    cli(d,'check')
    with running(d) as s:
        s.call('/healthz')
        s.call('/admin/api/login',{'username':'admin','password':PASSWORD},headers=forwarded)
        assert s.call(endpoint,headers=forwarded)==updated
        assert s.call('/admin/api/settings',headers=forwarded)['per_ip']==8
        s.call('/healthz',headers={'X-Forwarded-For':'bad value'})
    config.write_text('[server]\nlisten="127.0.0.1:0"\ntrusted_proxy="192.0.2.7"\n'
                      'public_origin="https://download.example.org"\n')
    with running(d) as s:
        s.call('/')
        s.call('/healthz')
        assert s.call(route)==content
        s.call('/admin/api/me',expect=403)
    db=sqlite3.connect(data/'distribution.sqlite3')
    assert db.execute('SELECT count(*),min(length(digest)) FROM download_ips').fetchone()==(fallback,32)
    db.close()
    print('Crash boundary, concurrent batch, dropped upload, limits, partial traffic, expiry, cleanup and proxy OK')

def exp_time(token,s):
    return next(k['expires'] for k in s.call('/admin/api/keys') if token.startswith(k['prefix']))

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp: fresh_schema(Path(tmp))
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
