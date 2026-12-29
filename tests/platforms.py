"""Compact update queries on disposable sites. See tests/migration.rs for schema upgrades."""
import base64
import hashlib
import sqlite3
import tempfile
from pathlib import Path
from urllib.parse import quote, urlencode
from workflow import PASSWORD, cli, manifest, running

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

def compact(s,endpoint,version,os=None,arch=None):
    dims={k:v for k,v in [('os',os),('arch',arch)] if v}
    query='?'+urlencode(dims) if dims else ''
    address=endpoint+query
    result=s.call(address)
    assert set(result)=={'version','files'} and result['version']==version, address
    full=s.call(fixed(version))
    assert all(set(f)=={'url','bytes','sha256','signature','os','arch'} for f in full['files'])
    selected=[{k:v for k,v in f.items() if k not in dims} for f in full['files']
              if all(f[k]==v for k,v in dims.items())]
    assert selected and result['files']==selected
    for f in selected:
        assert f['url'].startswith('/demo/'+quote(version)+'/')
        assert f['bytes']==len(RAW) and f['sha256']==hashlib.sha256(RAW).hexdigest()
        assert len(base64.b64decode(f['signature'],validate=True))==64
        assert s.call(f['url'])==RAW
    param=('&' if dims else '?')+'installed_sha256='
    digest=hashlib.sha256(RAW).hexdigest()
    assert s.call(address+param+'0'*64)==result
    # Even two identical files are ambiguous. Resolve the selection before comparing.
    hit=address+param+digest
    status=204 if len(selected)==1 else 200
    assert s.call(hit,expect=status)==(b'' if status==204 else result)
    assert s.call(hit,method='HEAD',expect=status)==b''
    return result

def metadata(s):
    compact(s,LATEST,'v1.10.0')
    compact(s,PREVIEW,'v3.1.0-rc1')
    full=compact(s,fixed('v1.2.0'),'v1.2.0')
    assert len(full['files'])==6 and full['files'][0]['os']=='windows'
    assert [f['url'] for f in s.call(LATEST+QUERY)['files']]==['/demo/v1.2.0/'+quote(NAME),'/demo/v1.2.0/portable']
    compact(s,fixed('v4.0.0'),'v4.0.0','linux','aarch64')
    assert s.call(LATEST+'?arch=x86_64&os=windows')['version']=='v1.10.0'
    # v3.1.0-rc1 has files matching each dimension individually but not both.
    for os,arch,preview in [('linux',None,'v3.1.0-rc1'),(None,'aarch64','v3.1.0-rc1'),
                            ('linux','aarch64','v3.0.0-rc1'),('linux','x86_64','v1.2.0')]:
        for endpoint,version in [(LATEST,'v1.2.0'),(PREVIEW,preview),(fixed('v1.2.0'),'v1.2.0')]:
            compact(s,endpoint,version,os,arch)
    digest=hashlib.sha256(RAW).hexdigest()
    for endpoint in (LATEST,PREVIEW,fixed('v1.2.0')):
        for q in ['?os=', '?arch=', '?os=Linux', '?arch=amd64', '?os=-', '?arch=-',
                  '?track=preview', QUERY+'&unknown=x', QUERY+'&os=linux', QUERY+'&arch=x86']:
            s.call(endpoint+q,expect=422)
        for value in ['',digest.upper(),digest[:-1],digest+'0','z'*64,digest+'&installed_sha256='+digest]:
            s.call(endpoint+'?installed_sha256='+value,expect=422)
        for q in ['?os=macos','?arch=riscv64','?os=macos&arch=x86_64']:
            s.call(endpoint+q+'&installed_sha256='+digest,expect=404)
        for sig in [endpoint+'.sig',endpoint[:-5]+'.sig']:
            s.call(sig,expect=404)
            s.call(sig+QUERY,expect=404)
    for version in ('v1.10.0','v3.1.0-rc1','v9.9.9'):
        s.call(fixed(version)+QUERY,expect=404)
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
        # The filter matrix issues over 150 queries in one burst on this site.
        s.call('/admin/api/settings', dict(card='api_limits', api_rps=0,
                                         api_ip_rps=20, api_ip_burst=256), 'PATCH')
        metadata(s)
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
        assert [f['url'] for f in s.call(LATEST+'?arch=aarch64')['files']]==['/demo/v1.2.0/ignore-linux-arm64']
        target=next(f['id'] for f in old['files'] if f['path']==NAME)
        url=edit+target+'/platform'
        s.call(url,{'os':'invalid'},'PUT',expect=422)
        s.call(url,{},'PUT')
        after=s.call(LATEST+QUERY)
        assert after['version']=='v1.2.0' and len(after['files'])==1
        assert after['files'][0]==before['files'][0]
        filtered=s.call(fixed('v1.2.0')+QUERY)
        assert filtered==after
        assert s.call(ADMIN+old['id'])['updated']==old['updated']
        s.call(ADMIN+old['id']+'/channel',{'channel':'none'},'PUT')
        assert s.call(LATEST+QUERY)['version']=='v1.0.0'
        assert s.call(fixed('v1.2.0')+QUERY)==filtered
        s.call(ADMIN+old['id']+'/channel',{'channel':'stable'},'PUT')
        signing=d/'data'/'signing.key'
        signing.rename(d/'hold')
        try:
            s.call(url,{'os':None},'PUT')
            assert s.call(LATEST+QUERY)['version']=='v1.0.0'
            s.call(url,{},'PUT')
            assert s.call(fixed('v1.2.0')+QUERY)==filtered
            s.call(ADMIN+old['id'],method='DELETE')
            assert s.call(LATEST+QUERY)['version']=='v1.0.0'
            for q in ('','?os=linux','?arch=aarch64',QUERY):
                s.call(fixed('v1.2.0')+q,expect=410)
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
        ident=s.call(url)
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':False},'PUT')
        for endpoint in (LATEST,PREVIEW,fixed('v1.5.0')):
            s.call(endpoint+QUERY,expect=404)
        s.call('/admin/api/projects/demo',{'name':'Demo','enabled':True},'PUT')
        assert s.call(url)==ident
    for origin in ('https://mirror.example','https://dist.example',''):
        config='[server]\nlisten="127.0.0.1:0"\n'
        if origin: config+='public_origin="'+origin+'"\n'
        (d/'site.toml').write_text(config)
        with running(d) as s:
            doc=s.call(url)
            for obj in (doc,s.call(fixed('v1.5.0')+QUERY)):
                assert obj==ident
                assert obj['files'][0]['url']=='/demo/v1.5.0/bin/app%20linux-arm64%2B%23'

def reject_positional(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        p=publish(s,key,'v1.0.0',{NAME:{}})
        url=ADMIN+p['id']+'/files/'+p['files'][0]['id']+'/platform'
        for body in [b'[]',b'{"extra":null}',b'["linux","aarch64"]',b'{"os":"linux","os":"windows"}']:
            s.call(url,body,'PUT',expect=422,headers={'Content-Type':'application/json'})

def installed(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        publish(s,key,'v1.0.0+build',{NAME:{}})
        for addr in (LATEST,PREVIEW,fixed('v1.0.0+build')):
            result=compact(s,addr,'v1.0.0+build','linux','aarch64')
            assert result['files'][0]['url']=='/demo/v1.0.0%2Bbuild/'+quote(NAME)
        publish(s,key,'nightly',{'portable':{}},'none')
        assert compact(s,fixed('nightly'),'nightly')['files'][0]['arch'] is None

def snapshot_reads(d):
    setup(d)
    with running(d) as s:
        key=create(s)
        row=publish(s,key,'v1.0.0',{NAME:{}})
    with running(d) as s:
        urls=[endpoint+QUERY for endpoint in (LATEST,PREVIEW,fixed('v1.0.0'))]
        expected=s.call(urls[0])
        digest=expected['files'][0]['sha256']
        # Bypass normal snapshot refresh on this disposable site. No query
        # should open the artifact or consult the on-disk version or signature.
        files=d/'data'/'releases'/row['id']
        files.rename(d/'held')
        try:
            with sqlite3.connect(d/'data'/'distribution.sqlite3') as db:
                db.execute("UPDATE projects SET enabled=0")
                db.execute("DELETE FROM pointers")
                db.execute("UPDATE files SET sha256=?, signature=zeroblob(64)",('0'*64,))
            for url in urls:
                assert s.call(url)==expected
                assert s.call(url+'&installed_sha256='+digest,expect=204)==b''
        finally:
            (d/'held').rename(files)

if __name__=='__main__':
    for check in (installed,snapshot_reads,exercise,unlock_and_origin,reject_positional):
        with tempfile.TemporaryDirectory() as tmp:
            check(Path(tmp))
        print(check.__name__,'OK')
