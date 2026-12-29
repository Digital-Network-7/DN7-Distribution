"""Publish, edit, restart and verify file signatures on a disposable site."""
import base64, hashlib, json, stat, subprocess, tempfile
from pathlib import Path
from workflow import running, cli, manifest, PASSWORD, BIN

VERSION='1.0.0+1'
BASE='/app/1.0.0%2B1/'
PATH='dir/a +#'
PAYLOAD=b'abc'
PUB='/.well-known/dn7-distribution.json'

def verify_mirror(root,keys,doc,selections):
    """Every mode needs only its own JSON and the selected artifacts."""
    project=root/'app'
    release=project/VERSION
    artifact=release/PATH
    artifact.parent.mkdir(parents=True)
    artifact.write_bytes(PAYLOAD)
    trusted=root/'keys.json'
    trusted.write_text(json.dumps(keys))
    def check(target,*options,ok=True):
        args=[BIN,'verify','--public-key',str(trusted),str(root),'app',target,*options]
        result=subprocess.run(args,capture_output=True,timeout=15)
        assert (result.returncode==0)==ok,(target,options,result.stderr)

    for target,path in [('latest',project/'latest.json'),('preview',project/'preview.json'),
                        (VERSION,release/'manifest.json')]:
        path.write_text(json.dumps(doc))
        check(target)
        check(target,'--min-sequence','0',ok=False)
        path.unlink()

    for target,os,arch,response in selections:
        stem='manifest@'+VERSION if target==VERSION else target
        path=project/f'{stem}.{os}.{arch}.json'
        path.write_text(json.dumps(response))
        check(target,'--platform',os,arch)
        check(target,'--platform',os,arch,'--min-sequence','0',ok=False)
        path.unlink()

    path=project/'latest.json'
    path.write_text(json.dumps(doc))
    for bad in [keys['keys'][0],{'format':2,'keys':keys['keys']},{'format':1,'keys':[]},
                {'format':1,'keys':keys['keys']*2}]:
        trusted.write_text(json.dumps(bad))
        check('latest',ok=False)
    trusted.write_text(json.dumps(keys))
    item=doc['files'][0]
    for update in [{'url':'/other/1.0.0%2B1/a'}, {'bytes':4}, {'sha256':'0'*64},
                   {'signature':base64.b64encode(bytes(64)).decode()}, {'signature':None}]:
        path.write_text(json.dumps(dict(doc,files=[dict(item,**update)])))
        check('latest',ok=False)
    path.write_text(json.dumps(doc))
    artifact.write_bytes(b'xyz')
    check('latest',ok=False)
    # A matching checksum in untrusted JSON still needs a valid signature.
    path.write_text(json.dumps(dict(doc,files=[dict(item,sha256=hashlib.sha256(b'xyz').hexdigest())])))
    check('latest',ok=False)
    artifact.write_bytes(PAYLOAD)
    path.write_text(json.dumps(doc))
    check('latest')

def exercise(d):
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init',password=PASSWORD)
    data=d/'data'
    keyfile=data/'signing.key'
    assert stat.S_IMODE(keyfile.stat().st_mode)==0o600
    api='/admin/api/releases'
    with running(d) as s:
        s.login()
        s.call('/admin/api/projects',{'slug':'app','name':'App'},expect=201)
        for path in ['manifest.json','manifest.json/child']:
            s.call(api,dict(project='app',**manifest('conflict',{path:b'a'})),expect=422)
        batch=s.call(api,dict(project='app',**manifest(VERSION,{PATH:PAYLOAD})),expect=201)
        v=api+'/'+batch['id']
        f=v+'/files/'+batch['files'][0]['id']
        s.call(f,PAYLOAD,'PUT')
        keyfile.rename(data/'hold')
        s.call(v+'/publish',{},expect=500)
        s.call(BASE,expect=404)
        assert s.call(v)['status']=='pending'
        (data/'hold').rename(keyfile)
        s.call(v+'/publish',{})
        first=s.call('/app/latest.json')
        assert set(first)=={'version','files'} and first['version']==VERSION
        assert first==s.call(BASE+'manifest.json')==s.call('/app/preview.json')
        item=first['files'][0]
        assert item['url']==BASE+'dir/a%20%2B%23' and s.call(item['url'])==PAYLOAD
        assert item['sha256']==hashlib.sha256(PAYLOAD).hexdigest()
        assert len(base64.b64decode(item['signature'],validate=True))==64
        keys=s.call(PUB)
        assert set(keys)=={'format','keys'} and keys['format']==1 and len(keys['keys'])==1
        for path in ['/app/latest.json.sig','/app/latest.sig','/app/preview.json.sig',
                     '/app/preview.sig',BASE+'manifest.json.sig',BASE+'manifest.sig']:
            s.call(path,expect=404)

        # Editing metadata must not need a signing key or modify the original signature.
        editor=s.issue('app',permissions=['classify'])['key']
        endpoint='/api/v1/versions/1.0.0%2B1/channel'
        keyfile.rename(data/'hold')
        try:
            s.call(v+'/channel',{'channel':'preview'},'PUT')
            s.call('/app/latest.json',expect=404)
            assert s.call('/app/preview.json')==first
            assert s.call(endpoint,{'channel':'stable'},'PUT',key=editor)['latest']==VERSION
            s.call(f+'/platform',{'os':'linux','arch':'aarch64'},'PUT')
            for target in (BASE+'manifest.json','/app/latest.json','/app/preview.json'):
                selected=s.call(target+'?os=linux&arch=aarch64')
                assert selected['files'][0]['signature']==item['signature']
            s.call('/admin/api/projects/app/pointers/latest',{'version':VERSION},'PUT')
            current=s.call('/app/latest.json')
            assert current['files']==[dict(item,os='linux',arch='aarch64')]
        finally:
            (data/'hold').rename(keyfile)
    with running(d) as s:
        assert current==s.call('/app/latest.json') and keys==s.call(PUB)
        selections=[]
        for target,path in [('latest','/app/latest.json'),('preview','/app/preview.json'),
                            (VERSION,BASE+'manifest.json')]:
            for os,arch,query in [('linux','-','os=linux'),('-','aarch64','arch=aarch64'),
                                  ('linux','aarch64','os=linux&arch=aarch64')]:
                selections.append((target,os,arch,s.call(path+'?'+query)))
    verify_mirror(d/'mirror',keys,current,selections)

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp: exercise(Path(tmp))
    print('Ed25519 file signatures, metadata edits, restart and offline verification OK')
