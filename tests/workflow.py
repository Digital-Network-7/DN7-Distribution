"""Integration tests use disposable sites and a newly initialized database."""
import ssl, contextlib, hashlib, http.client, json, os, secrets, subprocess, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BIN = str(Path(os.environ.get('BIN', 'target/debug/dn7-distribution')).resolve())
PASSWORD = secrets.token_urlsafe(24)

def cli(root, mode, *extra, password=None, success=True):
    p = subprocess.run([BIN, mode, '--config', 'site.toml', *extra], cwd=root, input=password,
                       capture_output=True, text=True, timeout=25)
    assert (p.returncode == 0) == success, (mode,p.returncode,p.stderr)
    return p

@contextlib.contextmanager
def running(root, tls=False):
    p = subprocess.Popen([BIN,'serve','--config','site.toml'],cwd=root,stdout=subprocess.PIPE,text=True)
    try:
        url = p.stdout.readline().strip().split(' ')[-1]
        scheme = 'https' if tls else 'http'
        assert url.startswith(scheme+'://127.0.0.1:'), url
        client = Client(url.split('//')[1])
        if tls:
            client.context = ssl.create_default_context(cafile=str(root/'cert.pem'))
        yield client
    finally:
        p.terminate()
        p.wait(timeout=12)
        assert p.returncode == 0

class Client:
    def __init__(self, host):
        self.host = host
        self.context = None
        self.cookie = ''
    def call(self, path, data=None, method=None, expect=200, key=None, headers=None):
        h = {}
        if path.startswith('/admin/api/'):
            h.update({'X-DN7-Admin':'1','Cookie':self.cookie,'Origin':('https://' if self.context else 'http://')+self.host})
        h.update(headers or {})
        if key: h['Authorization']='Bearer '+key
        if isinstance(data, dict):
            h['Content-Type']='application/json'
            data=json.dumps(data)
        c=(http.client.HTTPSConnection(self.host,timeout=25,context=self.context) if self.context
           else http.client.HTTPConnection(self.host,timeout=25))
        c.request(method or ('POST' if data is not None else 'GET'),path,data,h)
        r=c.getresponse()
        if r.getheader('Set-Cookie'): self.cookie=r.getheader('Set-Cookie').split(';')[0]
        body=r.read()
        c.close()
        assert r.status in (expect if isinstance(expect,tuple) else (expect,)), (path,r.status,expect)
        return json.loads(body) if body and 'json' in r.getheader('Content-Type','') else body
    def login(self, pw=PASSWORD, username='admin'):
        self.call('/admin/api/login',{'username':username,'password':pw})
    def issue(self,project='xxx',**extra):
        return self.call('/admin/api/keys',{'project':project,'name':'CI',**extra},expect=201)

def manifest(version, files):
    return {'version':version,'files':[{'path':name,'bytes':len(raw),'sha256':hashlib.sha256(raw).hexdigest()} for name,raw in files.items()]}

def exercise(d):
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init',password=PASSWORD)
    cli(d,'init',password=PASSWORD,success=False)
    with running(d) as s:
        s.call('/admin/api/me',expect=401)
        s.call('/admin/api/login',{'password':PASSWORD},expect=422)
        s.call('/admin/api/login',{'username':'other','password':PASSWORD},expect=401)
        s.login()
        assert s.call('/admin/api/me')['username']=='admin'
        old=s.cookie
        s.call('/admin/api/logout',{})
        s.cookie=old
        s.call('/admin/api/me',expect=401)
        s.login()
        for slug in ['xxx','yyy']:
            s.call('/admin/api/projects',{'slug':slug,'name':slug.upper()},expect=201)
        s.call('/admin/api/projects',{'slug':'xxx','name':'Other'},expect=409)
        s.call('/admin/api/projects',{'slug':'admin','name':'Other'},expect=422)
        assert b'XXX' in s.call('/')
        # A public request sees only the loaded catalog, even across a DB-only edit.
        import sqlite3
        db=sqlite3.connect(d/'data'/'distribution.sqlite3')
        db.execute("UPDATE projects SET name='db-only' WHERE slug='xxx'")
        db.commit()
        db.close()
        assert b'db-only' not in s.call('/')
        s.call('/admin/api/projects/xxx',{'name':'Refreshed','enabled':True},'PUT')
        assert b'Refreshed' in s.call('/')
        s.call('/xxx/')
        a=s.issue()
        key=a['key']
        second=s.issue('yyy')['key']
        assert key not in json.dumps(s.call('/admin/api/keys'))
        api='/api/v1/releases'
        s.call(api,expect=401)
        s.call(api,key=key,expect=403)
        # The original upload key needs neither read nor delete to unblock CI.
        other=s.issue(permissions=['read','upload','publish','delete'])['key']
        old=s.call(api,manifest('retry',{'app':b'old'}),key=key,expect=201)
        base=api+'/'+old['id']
        changed=manifest('retry',{'app':b'new'})
        assert s.call(api,changed,key=key,expect=409)=={
            'error':'pending_manifest_conflict','pending_id':old['id']}
        assert 'pending_id' not in s.call(api,changed,key=other,expect=409)
        s.call(base+'/discard',{},key=other,expect=403)
        s.call(base+'/discard',{},key=second,expect=404)
        s.call('/admin/api/releases/'+old['id'],method='DELETE',expect=409)
        upload=base+'/files/'+old['files'][0]['id']
        s.call(upload,b'old','PUT',key=key)
        s.call(base+'/discard',{},key=key)
        assert not (d/'data'/'staging'/old['id']).exists()
        fresh=s.call(api,changed,key=key,expect=201)
        assert fresh['id']!=old['id'] and not fresh['files'][0]['ready']
        s.call(upload,b'old','PUT',key=key,expect=404)
        s.call(base+'/publish',{},key=key,expect=404)
        s.call(base+'/discard',{},key=key,expect=404)
        assert s.call(api,changed,key=key)['id']==fresh['id']
        s.call(api+'/'+fresh['id']+'/discard',{},key=key)
        items={'linux/app':b'abcdef','win/app.exe':b'98765'}
        m=manifest('v1.0',items)
        s.call(api,manifest('bad',{'../outside':b'a'}),key=key,expect=422)
        r=s.call(api,m,key=key,expect=201)
        url=api+'/'+r['id']
        assert s.call(api,m,key=key)['id']==r['id']
        s.call(api,manifest('v1.0',{'x':b'a'}),key=key,expect=409)
        s.call(url,key=second,expect=404)
        for i,f in enumerate(r['files']):
            link=url+'/files/'+f['id']
            s.call(link,b'bad','PUT',422,key)
            s.call(link,items[f['path']],'PUT',200,key)
            if i==0:
                s.call(url+'/publish',{},key=key,expect=409)
                s.call('/xxx/v1.0/linux/app',expect=404)
                assert b'v1.0' not in s.call('/xxx/')
        with ThreadPoolExecutor(2) as pool:
            results=list(pool.map(lambda _:s.call(url+'/publish',{},key=key),range(2)))
        assert all(x['url']=='/xxx/v1.0/' for x in results)
        assert s.call('/xxx/v1.0/linux/app')==b'abcdef'
        assert s.call('/xxx/v1.0/linux/app',headers={'Range':'bytes=1-3'},expect=206)==b'bcd'
        s.call('/xxx/v1.0/linux/app',headers={'Range':'bytes=9-'},expect=416)
        s.call('/xxx/v1.0/linux/app',method='HEAD')
        stats=s.call('/admin/api/overview')
        assert (stats['downloads'],stats['unique_ips'],stats['traffic'])==(1,1,9)
        assert [(d['project'],d['downloads'],d['traffic']) for d in stats['project_days']]==[('xxx',1,9)]
        assert {p['slug']:p['downloads'] for p in s.call('/admin/api/projects')}=={'xxx':1,'yyy':0}
        s.call(url+'/discard',{},key=key,expect=409)
        s.call('/admin/api/releases/'+r['id']+'/discard',{},expect=409)
        s.call(url,method='DELETE',key=key,expect=403)
        pending=s.call(api,manifest('v2',{'a':b'a'}),key=key,expect=201)
        s.call('/admin/api/keys/'+a['id'],{'action':'revoke'})
        s.call(api+'/'+pending['id']+'/publish',{},key=key,expect=401)
        s.call(api+'/'+pending['id']+'/discard',{},key=key,expect=401)
        for enabled in [False,True]:
            s.call('/admin/api/projects/xxx',{'name':'XXX','enabled':enabled},'PUT')
            s.call('/xxx/v1.0/linux/app',expect=200 if enabled else 404)
            if not enabled:
                s.call('/admin/api/releases/'+pending['id']+'/discard',{})
        s.call(api,manifest('v2',{'a':b'new'}),key=other,expect=201)
        # A publish and discard racing on the same ID must have exactly one winner.
        race=s.call(api,manifest('race',{'app':b'payload'}),key=other,expect=201)
        race_url=api+'/'+race['id']
        s.call(race_url+'/files/'+race['files'][0]['id'],b'payload','PUT',key=other)
        with ThreadPoolExecutor(2) as pool:
            publish=pool.submit(s.call,race_url+'/publish',{},expect=(200,404),key=other)
            discard=pool.submit(s.call,race_url+'/discard',{},expect=(200,409),key=other)
            published=publish.result().get('status')=='published'
            assert published != bool(discard.result().get('ok'))
        if published:
            s.call('/xxx/race/app',method='HEAD')
            s.call(race_url,method='DELETE',key=other)
        else:
            s.call('/xxx/race/app',expect=404)
            s.call(api,manifest('race',{'app':b'other'}),key=other,expect=201)
        another=Client(s.host)
        another.login()
        account='/admin/api/account'
        s.call(account,{'current':'wrong','username':'editor'},'PUT',403)
        s.call(account,{'current':PASSWORD,'username':'a b'},'PUT',422)
        s.call(account,{'current':PASSWORD,'username':'editor','password':'short'},'PUT',422)
        assert s.call('/admin/api/me')['username']=='admin'
        s.call(account,{'current':PASSWORD,'username':'editor'},'PUT')
        another.call('/admin/api/me',expect=401)
        s.call('/admin/api/me',expect=401)
        s.call('/admin/api/login',{'username':'admin','password':PASSWORD},expect=401)
        s.login(username='editor')
        assert s.call('/admin/api/me')['username']=='editor'
        old=s.cookie
        new=secrets.token_urlsafe(20)
        s.call('/admin/api/password',{'current':PASSWORD,'password':new})
        s.cookie=old
        s.call('/admin/api/me',expect=401)
    with running(d) as s:
        s.login(new,'editor')
        assert s.call('/xxx/v1.0/linux/app')==b'abcdef'
        overview=s.call('/admin/api/overview')
        assert (overview['downloads'],overview['unique_ips'],overview['traffic'])==(3,1,21)
        assert len(overview['days'])==30
        assert overview['days'][0]['downloads'] is None
        totals=lambda name: sum(item[name] or 0 for item in overview['days'])
        assert (totals('traffic'), totals('downloads'))==(21,3)
        assert all(day['unique_ips'] <= 1 for day in overview['days'] if day['unique_ips'] is not None)
    with running(d) as s:
        s.login(new,'editor')
        assert s.call('/xxx/v1.0/win/app.exe')==b'98765'
        s.call('/admin/api/releases/'+r['id'],method='DELETE')
        s.call('/admin/api/releases/'+r['id']+'/discard',{},expect=409)
        s.call('/xxx/v1.0/linux/app',expect=410)
        stats=s.call('/admin/api/overview')
        assert stats['files']==0
        assert (stats['downloads'],stats['unique_ips'],stats['traffic'])==(4,1,26)
        assert sum(d['downloads'] for d in stats['project_days'])==4
        assert sum(d['traffic'] for d in stats['project_days'])==26
    cli(d,'cleanup')
    assert not (d/'data'/'releases'/r['id']).exists()
    with running(d) as s:
        s.login(new,'editor')
        s.call('/admin/api/releases',{'project':'xxx',**m},expect=409)
    print('Administrator, projects, key isolation, atomic publication, HTTP Range and cleanup OK')

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp: exercise(Path(tmp))
