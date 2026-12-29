"""Signatures, atomic rollback, clock checks, renewal and mirror checks."""
import hashlib, http.client, json, sqlite3, stat, subprocess, tempfile, time
from pathlib import Path
from workflow import running, cli, manifest, PASSWORD, BIN

def exercise(d):
    config='[server]\nlisten="127.0.0.1:0"\n'
    (d/'site.toml').write_text(config)
    cli(d,'init',password=PASSWORD)
    data=d/'data'
    keyfile=data/'signing.key'
    assert stat.S_IMODE(keyfile.stat().st_mode)==0o600
    api='/admin/api/releases'
    def upload(v):
        batch=s.call(api,dict(project='app',**manifest(v,{'dir/a':b'abc'})),expect=201)
        base=api+'/'+batch['id']
        s.call(base+'/files/'+batch['files'][0]['id'],b'abc','PUT')
        return base
    def read(path):
        return s.call('/app/'+path)
    with running(d) as s:
        s.login()
        s.call('/admin/api/projects',{'slug':'app','name':'App'},expect=201)
        for path in ['manifest.json','manifest.json.sig','manifest.sig','manifest.json/child']:
            s.call(api,dict(project='app',**manifest('conflict',{path:b'a'})),expect=422)
        v=upload('1.0.0')
        keyfile.rename(data/'hold')
        s.call(v+'/publish',{},expect=500)
        s.call('/app/1.0.0/',expect=404)
        assert s.call(v)['status']=='pending'
        (data/'hold').rename(keyfile)
        s.call(v+'/publish',{})
        first=read('latest.json')
        assert first['version']=='1.0.0' and first['expires']>time.time()
        assert read('1.0.0/manifest.json')['channel']=='stable'
        sig=read('1.0.0/manifest.json.sig')
        keys=s.call('/.well-known/dn7-distribution.json')
        assert set(keys)=={'format','keys'} and keys['format']==1 and len(keys['keys'])==1
        assert sig['key_id']==keys['keys'][0]['key_id']
        s.call(v+'/channel',{'channel':'preview'},'PUT')
        assert sig!=read('1.0.0/manifest.json.sig')
        s.call('/app/latest.json',expect=404)
        editor=s.issue('app',permissions=['classify'])['key']
        endpoint='/api/v1/versions/1.0.0/channel'
        before=read('preview.json')
        keyfile.rename(data/'hold')
        try:
            s.call(endpoint,{'channel':'stable'},'PUT',key=editor,expect=500)
            assert s.call(v)['channel']=='preview'
            assert read('1.0.0/manifest.json')['channel']=='preview'
            assert read('preview.json')==before
            s.call('/app/latest.json',expect=404)
        finally:
            (data/'hold').rename(keyfile)
        assert s.call(endpoint,{'channel':'stable'},'PUT',key=editor)['latest']=='1.0.0'
        mirror=d/'mirror'
        def get(path):
            conn=http.client.HTTPConnection(s.host)
            conn.request('GET','/'+path)
            res=conn.getresponse()
            assert res.status==200 and res.getheader('Cache-Control')=='no-store'
            raw=res.read()
            conn.close()
            file=mirror/path
            file.parent.mkdir(parents=True,exist_ok=True)
            file.write_bytes(raw)
            return raw
        pub='.well-known/dn7-distribution.json'
        get(pub)
        raw=get('app/1.0.0/manifest.json')
        get('app/1.0.0/manifest.json.sig')
        get('app/1.0.0/dir/a')
        pointer=json.loads(get('app/latest.json'))
        assert pointer['manifest_sha256']==hashlib.sha256(raw).hexdigest()
        get('app/latest.json.sig')
        def mirror_check(ok=True,minimum=0):
            p=subprocess.run([BIN,'verify','--public-key',str(mirror/pub),str(mirror),'app','latest',
                              '--min-sequence',str(minimum)],capture_output=True,timeout=20)
            assert (p.returncode==0)==ok, p.stderr
        mirror_check()
        mirror_check(False,pointer['sequence']+1)
        fixed=[BIN,'verify','--public-key',str(mirror/pub),str(mirror),'app','1.0.0']
        assert subprocess.run(fixed,capture_output=True,timeout=20).returncode==0
        assert subprocess.run(fixed+['--min-sequence','0'],capture_output=True,timeout=20).returncode!=0
        for bad in [keys['keys'][0],{'format':2,'keys':keys['keys']},{'format':1,'keys':[]},
                    {'format':1,'keys':keys['keys']*2}]:
            (mirror/pub).write_text(json.dumps(bad))
            mirror_check(False)
        (mirror/pub).write_text(json.dumps(keys))
        for name in ['latest.json','latest.json.sig','1.0.0/manifest.json','1.0.0/dir/a']:
            path=mirror/'app'/name
            saved=path.read_bytes()
            path.write_bytes(saved+b'!')
            mirror_check(False)
            path.write_bytes(saved)
        mirror_check()
        s.call(upload('2.0.0')+'/publish',{})
        high=read('latest.json')['sequence']
        assert high>first['sequence']
    with sqlite3.connect(data/'distribution.sqlite3') as db:
        db.execute('UPDATE pointers SET expires=0')
    with running(d) as s:
        assert read('latest.json')['sequence']>high
    with sqlite3.connect(data/'distribution.sqlite3') as db:
        db.execute('UPDATE pointers SET expires=0')
        db.execute('UPDATE pointers SET sequence=?',(int(time.time()*1000)+600000,))
    with running(d) as s:
        s.login()
        assert s.call('/admin/api/overview')['clock_alert']
        s.call(upload('3.0.0')+'/publish',{},expect=503)
        s.call('/app/3.0.0/',expect=404)

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp: exercise(Path(tmp))
    print('Ed25519 signing and mirror verification OK')
