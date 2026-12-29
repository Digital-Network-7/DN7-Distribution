"""End-to-end checks for signed per-platform updates and the v1 migration."""
import hashlib
import http.client
import json
import sqlite3
import subprocess
import tempfile
from pathlib import Path
from workflow import BIN, PASSWORD, cli, manifest, running

API='/api/v1/releases'
ADMIN='/admin/api/releases/'
RESOLVE='/api/v1/projects/demo/resolve'
QUERY='?os=linux&arch=aarch64'
NAME='bin/app linux-arm64+#'
RAW=b'test asset'

def setup(d):
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init',password=PASSWORD)

def create(s):
    s.login()
    s.call('/admin/api/projects',{'slug':'demo','name':'Demo'},expect=201)
    return s.issue('demo')['key']

def publish(s,key,v,files,channel=None):
    body=manifest(v,{p:RAW for p in files})
    if channel: body['channel']=channel
    for f in body['files']:
        f.update(files[f['path']])
    batch=s.call(API,body,key=key,expect=201)
    url=API+'/'+batch['id']
    for f in batch['files']:
        s.call(url+'/files/'+f['id'],RAW,'PUT',key=key)
    result=s.call(url+'/publish',{},key=key)
    assert s.call(API,body,key=key)['id']==batch['id']
    return result

def verify_update(d,s):
    def read(path):
        c=http.client.HTTPConnection(s.host)
        c.request('GET',path)
        r=c.getresponse()
        assert r.status==200 and r.getheader('Cache-Control')=='no-store'
        body=r.read()
        c.close()
        return body
    root=d/'mirror'
    dest=root/'demo'/'v1.2.0'
    (dest/'bin').mkdir(parents=True)
    pub=root/'keys.json'
    pub.write_bytes(read('/.well-known/dn7-distribution.json'))
    doc=dest.parent/'resolve.latest.linux.aarch64.json'
    doc.write_bytes(read(RESOLVE+QUERY))
    sig=doc.with_suffix('.json.sig')
    sig.write_bytes(read(RESOLVE+'.sig'+QUERY))
    obj=json.loads(doc.read_bytes())
    assert obj['track']=='latest' and obj['version']=='v1.2.0' and obj['type']=='resolution'
    assert obj['manifest_url']=='/demo/v1.2.0/manifest.json'
    assert [f['path'] for f in obj['files']]==[NAME,'portable']
    assert obj['files'][0]['url']=='/demo/v1.2.0/bin/app%20linux-arm64%2B%23'
    for f in obj['files']:
        (dest/f['path']).write_bytes(read(f['url']))
    for ext in ['manifest.json','manifest.json.sig']:
        (dest/ext).write_bytes(read('/demo/v1.2.0/'+ext))
    assert hashlib.sha256((dest/'manifest.json').read_bytes()).hexdigest()==obj['manifest_sha256']
    def check(ok,seq=0):
        p=subprocess.run([BIN,'verify','--public-key',str(pub),str(root),'demo','latest',
                          '--platform','linux','aarch64','--min-sequence',str(seq)],capture_output=True,timeout=10)
        assert (p.returncode==0)==ok,p.stderr
    check(True,obj['sequence'])
    check(False,obj['sequence']+1)
    for f in [doc,sig,dest/'manifest.json',dest/'manifest.json.sig',dest/NAME]:
        original=f.read_bytes()
        f.write_bytes(original+b'!')
        check(False)
        f.write_bytes(original)

def exercise(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        for bad in ['bogus','linux-x64',42,'']:
            body=manifest('v0.1.0',{'x':RAW})
            body['files'][0]['os']=bad
            s.call(API,body,key=key,expect=422)
        publish(s,key,'v1.0.0',{NAME:{}})
        old=publish(s,key,'v1.2.0',{NAME:{},'portable':{'os':'linux','arch':'aarch64'},
                    'ignore-linux-arm64':{'os':None},'app-windows-arm64':{'arch':'x86_64'}})
        indexed={f['path']:(f['os'],f['arch']) for f in old['files']}
        assert indexed=={NAME:('linux','aarch64'),'ignore-linux-arm64':(None,'aarch64'),
                         'portable':('linux','aarch64'),'app-windows-arm64':('windows','x86_64')}
        assert s.call('/demo/v1.2.0/manifest.json')['files'][0]['os']=='windows'
        publish(s,key,'v1.10.0',{'app-win-x64.exe':{}})
        publish(s,key,'v4.0.0',{NAME:{}},'none')
        publish(s,key,'v3.0.0-rc1',{NAME:{}})
        assert s.call(RESOLVE+QUERY+'&track=preview')['version']=='v3.0.0-rc1'
        assert s.call(RESOLVE+'?arch=x86_64&os=windows')['version']=='v1.10.0'
        s.call(RESOLVE+'?os=macos&arch=x86_64',expect=404)
        for q in ['',QUERY+'&track=unknown',QUERY+'&os=linux','?os=no&arch=x86']:
            s.call(RESOLVE+q,expect=(400,422))
        verify_update(d,s)
        ptr='/admin/api/projects/demo/pointers/latest'
        s.call(ptr,{'version':'v1.10.0'},'PUT')
        s.call(RESOLVE+QUERY,expect=404)
        s.call(ptr,{'version':None},'PUT')
        before=s.call(RESOLVE+QUERY)
        edit=ADMIN+old['id']+'/files/'
        for f in old['files']:
            if f['path'] in (NAME,'portable'):
                s.call(edit+f['id']+'/platform',{'os':None,'arch':None},'PUT')
        assert s.call(RESOLVE+QUERY)['version']=='v1.0.0'
        target=next(f['id'] for f in old['files'] if f['path']==NAME)
        url=edit+target+'/platform'
        s.call(url,{'os':'invalid'},'PUT',expect=422)
        s.call(url,{},'PUT')
        after=s.call(RESOLVE+QUERY)
        assert after['version']=='v1.2.0' and after['sequence']>before['sequence']
        assert after['manifest_sha256']!=before['manifest_sha256']
        assert s.call(ADMIN+old['id'])['updated']==old['updated']
        s.call(ADMIN+old['id']+'/channel',{'channel':'none'},'PUT')
        assert s.call(RESOLVE+QUERY)['version']=='v1.0.0'
        s.call(ADMIN+old['id']+'/channel',{'channel':'stable'},'PUT')
        signing=d/'data'/'signing.key'
        signing.rename(d/'hold')
        try:
            s.call(url,{'os':None},'PUT',expect=500)
            assert s.call(RESOLVE+QUERY)['version']=='v1.2.0'
            s.call(ADMIN+old['id'],method='DELETE')
            s.call(RESOLVE+QUERY,expect=404)
            s.call(RESOLVE+'.sig'+QUERY,expect=404)
            assert s.call('/demo/latest.json')['version']=='v1.10.0'
        finally:
            (d/'hold').rename(signing)
    with running(d) as s:
        assert s.call(RESOLVE+QUERY)['version']=='v1.0.0'

def unlock_and_origin(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        rc=publish(s,key,'v1.0.0-rc1',{'win-x64.exe':{}})
        publish(s,key,'v1.5.0',{NAME:{}})
        publish(s,key,'v2.0.0',{'win-x64.exe':{}})
        s.call('/admin/api/projects/demo/pointers/preview',{'version':'v1.0.0-rc1'},'PUT')
        url=RESOLVE+QUERY+'&track=preview'
        s.call(url,expect=404)
        s.call(ADMIN+rc['id'],method='DELETE')
        assert s.call(url)['version']=='v1.5.0'
        ident=s.call(url)['sequence']
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':False},'PUT')
        s.call(url,expect=404)
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':True},'PUT')
        assert s.call(url)['sequence']==ident
    for origin in ('https://mirror.example','https://dist.example',''):
        config='[server]\nlisten="127.0.0.1:0"\n'
        if origin: config+='public_origin="'+origin+'"\n'
        (d/'site.toml').write_text(config)
        with running(d) as s:
            doc=s.call(url)
            assert doc['manifest_url']==origin+'/demo/v1.5.0/manifest.json'
            assert doc['sequence']>ident
            ident=doc['sequence']

def reject_positional(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        p=publish(s,key,'v1.0.0',{NAME:{}})
        url=ADMIN+p['id']+'/files/'+p['files'][0]['id']+'/platform'
        for body in [b'[]',b'{"extra":null}',b'["linux","aarch64"]',b'{"os":"linux","os":"windows"}']:
            s.call(url,body,'PUT',expect=422,headers={'Content-Type':'application/json'})

def migration(d):
    setup(d)
    data=d/'data'
    dbfile=data/'distribution.sqlite3'
    with running(d) as s:
        key=create(s)
        old=publish(s,key,'v1.0.0',{NAME:{}})
        seq=s.call('/demo/latest.json')['sequence']
    with sqlite3.connect(dbfile) as db:
        db.executescript('DROP TABLE resolutions; ALTER TABLE files DROP COLUMN os; '
                         'ALTER TABLE files DROP COLUMN arch; PRAGMA user_version=1;')
    cli(d,'serve',success=False)
    (data/'staging').rename(d/'staging')
    (data/'staging').touch()
    cli(d,'migrate',success=False)
    with sqlite3.connect(dbfile) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(1,), 'partially migrated'
    (data/'staging').unlink()
    (d/'staging').rename(data/'staging')
    (data/'signing.key').rename(d/'hold')
    cli(d,'migrate',success=False)
    with sqlite3.connect(dbfile) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(1,)
        assert 'os' not in [f[1] for f in db.execute('PRAGMA table_info(files)')]
    (d/'hold').rename(data/'signing.key')
    cli(d,'migrate')
    cli(d,'migrate')
    with running(d) as s:
        assert s.call(RESOLVE+QUERY)['version']=='v1.0.0'
        assert s.call('/demo/latest.json')['sequence']>seq
        assert s.call('/demo/v1.0.0/manifest.json')['published_at']==old['updated']
        assert s.call(API,manifest('v1.0.0',{NAME:RAW}),key=key)['id']==old['id']
        assert s.call(RESOLVE+QUERY)['files'][0]['sha256']==hashlib.sha256(RAW).hexdigest()
    with sqlite3.connect(dbfile) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(2,)
        assert db.execute('PRAGMA integrity_check').fetchone()==('ok',)
        assert not db.execute('PRAGMA foreign_key_check').fetchall()

if __name__=='__main__':
    for check in (exercise,migration,unlock_and_origin,reject_positional):
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp))
        print(check.__name__,'OK')
