"""End-to-end checks for signed per-platform updates and v1/v2 migrations."""
import hashlib
import http.client
import json
import sqlite3
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import quote, urlencode
from workflow import BIN, PASSWORD, cli, manifest, running

API='/api/v1/releases'
ADMIN='/admin/api/releases/'
LATEST='/demo/latest.json'
PREVIEW='/demo/preview.json'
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

def fixed(version):
    return '/demo/'+quote(version)+'/manifest.json'

def paths(endpoint,query=''):
    return endpoint+query,endpoint+'.sig'+query,endpoint[:-5]+'.sig'+query

def read(s,path):
    c=http.client.HTTPConnection(s.host,timeout=10)
    try:
        c.request('GET',path)
        r=c.getresponse()
        assert r.status==200 and r.getheader('Cache-Control')=='no-store',(path,r.status)
        return r.read()
    finally:
        c.close()

def signed(s,endpoint,query=''):
    body,sig,alias=[read(s,path) for path in paths(endpoint,query)]
    assert sig==alias and json.loads(sig)['key_id']==json.loads(body)['key_id'],endpoint+query
    return body,sig

def verify_update(root,s,target,version,os,arch):
    pointer=target in ('latest','preview')
    endpoint='/demo/'+target+'.json' if pointer else fixed(target)
    query='?'+urlencode({k:v for k,v in [('os',os),('arch',arch)] if v})
    body,signature=signed(s,endpoint,query)
    obj=json.loads(body)
    assert obj['project']=='demo' and obj['version']==version,endpoint+query
    assert (obj['os'],obj['arch'])==(os,arch) and 'track' not in obj
    assert obj['manifest_url']==fixed(version)
    raw,full_sig=signed(s,fixed(version))
    full=json.loads(raw)
    assert hashlib.sha256(raw).hexdigest()==obj['manifest_sha256']
    assert full['type']=='manifest' and full['version']==version and full['channel']==obj['channel']
    if pointer:
        original=s.call(endpoint)
        assert obj['type']=='resolution' and obj['name']==target
        assert obj['sequence']==original['sequence'] and obj['expires']==original['expires']
    else:
        assert obj['type']=='filtered_manifest' and obj['published_at']==full['published_at']
        assert {'sequence','expires','name'}.isdisjoint(obj)
    # Derive the exact subset from the full signed manifest, including partial platform hints.
    expected=[dict(f,url='/demo/'+quote(version)+'/'+quote(f['path'])) for f in full['files']
              if (os is None or f['os']==os) and (arch is None or f['arch']==arch)]
    assert expected and obj['files']==expected,(endpoint+query,obj['files'])

    dest=root/'demo'/version
    dest.mkdir(parents=True)
    pub=root/'keys.json'
    pub.write_bytes(read(s,'/.well-known/dn7-distribution.json'))
    platform=[os or '-',arch or '-']
    base=dest.parent/(target if pointer else 'manifest@'+version)
    doc=base.with_name(base.name+'.'+'.'.join(platform)+'.json')
    sig=doc.with_suffix('.json.sig')
    doc.write_bytes(body)
    sig.write_bytes(signature)
    (dest/'manifest.json').write_bytes(raw)
    (dest/'manifest.json.sig').write_bytes(full_sig)
    for f in obj['files']:
        path=dest/f['path']
        path.parent.mkdir(parents=True,exist_ok=True)
        path.write_bytes(read(s,f['url']))

    def check(ok,seq=None,selection=platform):
        args=[BIN,'verify','--public-key',str(pub),str(root),'demo',target,'--platform',*selection]
        if seq is not None:
            args.extend(['--min-sequence',str(seq)])
        result=subprocess.run(args,capture_output=True,timeout=10)
        assert (result.returncode==0)==ok,(args,result.stderr)
    check(True)
    if pointer:
        check(True,obj['sequence'])
        check(False,obj['sequence']+1)
    else:
        check(False,1)
        check(False,0)
    if os=='linux' and arch=='aarch64':
        check(False,selection=['-','-'])
        for f in [doc,sig,dest/'manifest.json',dest/'manifest.json.sig',dest/obj['files'][0]['path']]:
            original=f.read_bytes()
            f.write_bytes(original+b'!')
            check(False)
            f.write_bytes(original)

def metadata(d,s):
    # Unfiltered pointers keep their global target even when a platform falls back.
    for endpoint,name,v in [(LATEST,'latest','v1.10.0'),(PREVIEW,'preview','v3.1.0-rc1')]:
        raw,_=signed(s,endpoint)
        obj=json.loads(raw)
        assert obj['type']=='pointer' and obj['name']==name and obj['version']==v
        assert {'os','arch','files'}.isdisjoint(obj)
        assert obj['manifest_sha256']==hashlib.sha256(read(s,fixed(v))).hexdigest()
    full=json.loads(signed(s,fixed('v1.2.0'))[0])
    assert full['type']=='manifest' and {'os','arch','sequence','expires'}.isdisjoint(full)
    assert len(full['files'])==6 and full['files'][0]['os']=='windows'
    assert [f['path'] for f in s.call(LATEST+QUERY)['files']]==[NAME,'portable']
    assert s.call(fixed('v4.0.0')+QUERY)['channel']=='none'
    assert s.call(LATEST+'?arch=x86_64&os=windows')['version']=='v1.10.0'
    # v3.1.0-rc1 has a Linux file and an aarch64 file but no file matching both.
    for os,arch,preview in [('linux',None,'v3.1.0-rc1'),(None,'aarch64','v3.1.0-rc1'),
                            ('linux','aarch64','v3.0.0-rc1'),('linux','x86_64','v1.2.0')]:
        for target,version in [('latest','v1.2.0'),('preview',preview),('v1.2.0','v1.2.0')]:
            with tempfile.TemporaryDirectory(dir=d) as tmp:
                verify_update(Path(tmp),s,target,version,os,arch)
    with tempfile.TemporaryDirectory(dir=d) as tmp:
        verify_update(Path(tmp),s,'v4.0.0','v4.0.0','linux','aarch64')

    for endpoint in (LATEST,PREVIEW,fixed('v1.2.0')):
        for path in paths(endpoint):
            for q in ['?os=', '?arch=', '?os=Linux', '?arch=amd64', '?os=-', '?arch=-',
                      '?track=preview', QUERY+'&unknown=x', QUERY+'&os=linux', QUERY+'&arch=x86']:
                s.call(path+q,expect=422)
            for q in ['?os=macos','?arch=riscv64','?os=macos&arch=x86_64']:
                s.call(path+q,expect=404)
    for version in ('v1.10.0','v3.1.0-rc1','v9.9.9'):
        for path in paths(fixed(version),QUERY):
            s.call(path,expect=404)
    for suffix in ('','.sig'):
        s.call('/api/v1/projects/demo/resolve'+suffix+QUERY,expect=404)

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
                    'ignore-linux-arm64':{'os':None},'app-windows-arm64':{'arch':'x86_64'},
                    'linux-x64':{},'linux-noarch':{'arch':None}})
        indexed={f['path']:(f['os'],f['arch']) for f in old['files']}
        assert indexed=={NAME:('linux','aarch64'),'ignore-linux-arm64':(None,'aarch64'),
                         'portable':('linux','aarch64'),'app-windows-arm64':('windows','x86_64'),
                         'linux-x64':('linux','x86_64'),'linux-noarch':('linux',None)}
        publish(s,key,'v1.10.0',{'app-win-x64.exe':{}})
        publish(s,key,'v4.0.0',{NAME:{},'manifest.linux.aarch64.json':{}},'none')
        publish(s,key,'v3.0.0-rc1',{NAME:{}})
        publish(s,key,'v3.1.0-rc1',{'linux-only':{},'aarch64-only':{}})
        metadata(d,s)
        ptr='/admin/api/projects/demo/pointers/latest'
        s.call(ptr,{'version':'v1.10.0'},'PUT')
        for q in (QUERY,'?os=linux','?arch=aarch64'):
            s.call(LATEST+q,expect=404)
            assert s.call(fixed('v1.2.0')+q)['version']=='v1.2.0'
        s.call(ptr,{'version':None},'PUT')
        before=s.call(LATEST+QUERY)
        edit=ADMIN+old['id']+'/files/'
        for f in old['files']:
            if f['path'] in (NAME,'portable'):
                s.call(edit+f['id']+'/platform',{'os':None,'arch':None},'PUT')
        assert s.call(LATEST+QUERY)['version']=='v1.0.0'
        s.call(fixed('v1.2.0')+QUERY,expect=404)
        assert [f['path'] for f in s.call(LATEST+'?arch=aarch64')['files']]==['ignore-linux-arm64']
        target=next(f['id'] for f in old['files'] if f['path']==NAME)
        url=edit+target+'/platform'
        s.call(url,{'os':'invalid'},'PUT',expect=422)
        s.call(url,{},'PUT')
        after=s.call(LATEST+QUERY)
        assert after['version']=='v1.2.0' and after['sequence']>before['sequence']
        assert after['manifest_sha256']!=before['manifest_sha256']
        filtered=s.call(fixed('v1.2.0')+QUERY)
        assert filtered['files']==after['files'] and filtered['manifest_sha256']==after['manifest_sha256']
        assert filtered['published_at']==s.call(ADMIN+old['id'])['updated']==old['updated']
        s.call(ADMIN+old['id']+'/channel',{'channel':'none'},'PUT')
        assert s.call(LATEST+QUERY)['version']=='v1.0.0'
        assert s.call(fixed('v1.2.0')+QUERY)['channel']=='none'
        s.call(ADMIN+old['id']+'/channel',{'channel':'stable'},'PUT')
        signing=d/'data'/'signing.key'
        signing.rename(d/'hold')
        try:
            s.call(url,{'os':None},'PUT',expect=500)
            assert s.call(LATEST+QUERY)['version']=='v1.2.0'
            assert s.call(fixed('v1.2.0')+QUERY)==filtered
            s.call(ADMIN+old['id'],method='DELETE')
            for path in paths(LATEST,QUERY):
                s.call(path,expect=404)
            for q in ('','?os=linux','?arch=aarch64',QUERY):
                for path in paths(fixed('v1.2.0'),q):
                    s.call(path,expect=410)
            assert s.call(LATEST)['version']=='v1.10.0'
        finally:
            (d/'hold').rename(signing)
    with running(d) as s:
        assert s.call(LATEST+QUERY)['version']=='v1.0.0'
        s.call(fixed('v1.2.0')+QUERY,expect=410)

def unlock_and_origin(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        rc=publish(s,key,'v1.0.0-rc1',{'win-x64.exe':{}})
        publish(s,key,'v1.5.0',{NAME:{}})
        publish(s,key,'v2.0.0',{'win-x64.exe':{}})
        s.call('/admin/api/projects/demo/pointers/preview',{'version':'v1.0.0-rc1'},'PUT')
        url=PREVIEW+QUERY
        s.call(url,expect=404)
        s.call(ADMIN+rc['id'],method='DELETE')
        assert s.call(url)['version']=='v1.5.0'
        ident=s.call(url)['sequence']
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':False},'PUT')
        for endpoint in (LATEST,PREVIEW,fixed('v1.5.0')):
            for path in paths(endpoint,QUERY):
                s.call(path,expect=404)
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':True},'PUT')
        assert s.call(url)['sequence']==ident
    for origin in ('https://mirror.example','https://dist.example',''):
        config='[server]\nlisten="127.0.0.1:0"\n'
        if origin: config+='public_origin="'+origin+'"\n'
        (d/'site.toml').write_text(config)
        with running(d) as s:
            doc=s.call(url)
            for obj in (doc,s.call(fixed('v1.5.0')+QUERY)):
                assert obj['manifest_url']==origin+fixed('v1.5.0')
                assert obj['files'][0]['url']==origin+'/demo/v1.5.0/bin/app%20linux-arm64%2B%23'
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

def migration_v2(d):
    setup(d)
    data=d/'data'
    dbfile=data/'distribution.sqlite3'
    with running(d) as s:
        key=create(s)
        publish(s,key,'v1.0.0',{'win-x64.exe':{'os':'linux','arch':'aarch64'},
                               'linux-arm64':{'os':None,'arch':None}})
        before=signed(s,fixed('v1.0.0'))
        seq=s.call(LATEST)['sequence']
    with sqlite3.connect(dbfile) as db:
        db.executescript("DROP TABLE manifest_filters; DELETE FROM resolutions; PRAGMA user_version=2;")
    cli(d,'serve',success=False)
    (data/'signing.key').rename(d/'hold')
    cli(d,'migrate',success=False)
    with sqlite3.connect(dbfile) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(2,)
        assert not db.execute("SELECT 1 FROM sqlite_master WHERE name='manifest_filters'").fetchall()
    (d/'hold').rename(data/'signing.key')
    cli(d,'migrate')
    with running(d) as s:
        assert signed(s,fixed('v1.0.0'))==before
        version=s.call(LATEST+QUERY)
        assert version['sequence']>seq
        for endpoint in [LATEST,PREVIEW,fixed('v1.0.0')]:
            assert [f['path'] for f in s.call(endpoint+QUERY)['files']]==['win-x64.exe']
            s.call(endpoint+'?os=windows',expect=404)
    cli(d,'migrate')
    with running(d) as s:
        assert s.call(LATEST+QUERY)==version

def migration(d):
    setup(d)
    data=d/'data'
    dbfile=data/'distribution.sqlite3'
    with running(d) as s:
        key=create(s)
        old=publish(s,key,'v1.0.0',{NAME:{}})
        seq=s.call('/demo/latest.json')['sequence']
    with sqlite3.connect(dbfile) as db:
        db.executescript('DROP TABLE manifest_filters; DROP TABLE resolutions; ALTER TABLE files DROP COLUMN os; '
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
        assert s.call(LATEST+QUERY)['version']=='v1.0.0'
        assert s.call('/demo/latest.json')['sequence']>seq
        assert s.call('/demo/v1.0.0/manifest.json')['published_at']==old['updated']
        assert s.call(API,manifest('v1.0.0',{NAME:RAW}),key=key)['id']==old['id']
        assert s.call(LATEST+QUERY)['files'][0]['sha256']==hashlib.sha256(RAW).hexdigest()
    with sqlite3.connect(dbfile) as db:
        assert db.execute('PRAGMA user_version').fetchone()==(3,)
        assert db.execute('PRAGMA integrity_check').fetchone()==('ok',)
        assert not db.execute('PRAGMA foreign_key_check').fetchall()

if __name__=='__main__':
    for check in (exercise,migration,migration_v2,unlock_and_origin,reject_positional):
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp))
        print(check.__name__,'OK')
