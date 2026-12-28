"""Channel, pointer, quota and signature behavior on disposable databases."""
import sqlite3
import tempfile
import time
from pathlib import Path
from workflow import running, cli, manifest, PASSWORD

ADMIN='/admin/api/releases/'
API='/api/v1/releases'

def scenario(d):
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\n')
    cli(d,'init',password=PASSWORD)
    with running(d) as s:
        s.login()
        def project(name):
            s.call('/admin/api/projects',{'slug':name,'name':name},expect=201)
            return s.issue(name)['key']
        key=project('demo')
        def stage(v,channel=None,owner=key,body=b'abc',expect=201):
            data=manifest(v,{'beta.zip':body})
            if channel is not None: data['channel']=channel
            batch=s.call(API,data,key=owner,expect=expect)
            if expect==201:
                s.call(API+'/'+batch['id']+'/files/'+batch['files'][0]['id'],body,'PUT',key=owner)
            return batch
        def publish(v,channel=None,owner=key,body=b'abc'):
            batch=stage(v,channel,owner,body)
            return s.call(API+'/'+batch['id']+'/publish',{},key=owner)
        stage('invalid','other',expect=422)
        for i,marker in enumerate(['ALPHA','Beta','rC','pre','preview','dev','nightly','canary','snapshot']):
            assert stage('test'+str(i)+'-._+'[i%4]+marker+'2')['channel']=='preview'
        stable=publish('v1.0.0')
        assert stable['channel']=='stable'
        assert b'>stable<' in s.call('/demo/')
        assert publish('manual-beta','none')['channel']=='none'
        assert stage('manual','preview')['channel']=='preview'
        assert stage('force-dev','stable')['channel']=='stable'
        def classify(r,c):
            s.call(ADMIN+r['id']+'/channel',{'channel':c},'PUT')
            assert s.call(ADMIN+r['id'])['channel']==c
        classify(stable,'preview')
        classify(stable,'stable')

        import http.client
        def target(name,v,suffix='',method='GET'):
            conn=http.client.HTTPConnection(s.host)
            conn.request(method,'/demo/'+name+'/'+suffix)
            res=conn.getresponse()
            assert res.status==302 and res.getheader('Location')=='/demo/'+v+'/'+suffix,(v,res.status,res.headers)
            assert 'no-store' in res.getheader('Cache-Control')
            conn.close()
        for reserved in ['latest','PrEVieW','Latest.json','preview.JSON.sig','PREVIEW.','LATEST.foo.bar']:
            stage(reserved,expect=422)
        target('latest','v1.0.0')
        early=publish('v2.0.0-rc.2')
        publish('v2.0.0-rc.10')
        publish('v9.0.0','none')
        publish('v0.8.7')
        target('latest','v1.0.0')
        target('preview','v2.0.0-rc.10')
        target('latest','v1.0.0','beta.zip')
        target('latest','v1.0.0','manifest.json.sig','HEAD')
        target('preview','v2.0.0-rc.10','linux/x86%2064/%E5%8C%85%23.zip?a=1&b=2')
        target('preview','v2.0.0-rc.10','dir/')
        s.call('/demo/latest/%2e%2e/secret',expect=404)
        s.call('/demo/latest/a%2Fb',expect=404)
        pointers='/admin/api/projects/demo/pointers'
        def pin(name,version,expect=200):
            s.call(pointers+'/'+name,{'version':version},'PUT',expect)
        pin('latest','v9.0.0',422)
        pin('latest',early['version'],422)
        pin('preview',early['version'])
        target('preview',early['version'])
        newer=publish('v3.0.0')
        target('preview','v3.0.0')
        assert s.call(pointers)['preview']['locked']==early['version']
        pin('latest','v1.0.0')
        target('preview',early['version'])
        target('latest','v1.0.0')
        pin('latest',None)
        classify(newer,'none')
        target('latest','v1.0.0')
        target('preview',early['version'])
        s.call(ADMIN+early['id'],method='DELETE')
        target('preview','v2.0.0-rc.10')
        s.call('/admin/api/projects/demo',{'name':'demo','enabled':False},'PUT')
        s.call('/demo/latest/',expect=404)
        s.call('/demo/preview/beta.zip',expect=404)
        s.call('/admin/api/projects/demo',{'name':'demo','enabled':True},'PUT')

        # A classify-only key can change an existing release, never another project.
        publisher=project('promote')
        publish('v0.9.0',owner=publisher)
        release=publish('v1.0.0','preview',publisher)
        def change(version,channel,token,expect=200):
            return s.call('/api/v1/versions/'+version+'/channel',{'channel':channel},'PUT',expect,key=token)
        change('v1.0.0','stable',publisher,403)
        change('v1.0.0','stable',None,401)
        grant=s.issue('promote',permissions=['classify'])
        editor=grant['key']
        s.call(API,key=editor,expect=403)
        stage('cannot-upload',owner=editor,expect=403)
        change('v1.0.0','latest',editor,422)
        s.call('/api/v1/versions/v1.0.0/channel',{'channel':'none','project':'demo'},'PUT',422,key=editor)
        change('1.0.0','preview',editor,404)
        change('v2.0.0-rc.10','stable',editor,404)
        pending=stage('pending',owner=publisher)
        change('pending','preview',editor,409)
        untouched=s.call(ADMIN+pending['id'])
        assert untouched['status']=='pending' and untouched['channel']=='stable'
        s.call('/api/v1/versions/v1.0.0/channel',b'["stable"]','PUT',422,key=editor,
               headers={'Content-Type':'application/json'})
        removed=publish('dead','none',publisher)
        s.call(ADMIN+removed['id'],method='DELETE')
        change('dead','preview',editor,409)
        s.call('/promote/dead/',expect=410)
        def events():
            with sqlite3.connect(d/'data'/'distribution.sqlite3') as db:
                return db.execute("SELECT actor,subject FROM events WHERE action='channel_changed' AND actor=?",
                                  (grant['id'],)).fetchall()
        original=s.call('/promote/v1.0.0/manifest.json')
        assert original['channel']=='preview'
        assert change('v1.0.0','stable',editor)==dict(ok=True,version='v1.0.0',channel='stable',
                                                    changed=True,latest='v1.0.0',preview='v1.0.0')
        assert s.call('/promote/v1.0.0/manifest.json')==dict(original,channel='stable')
        assert s.call('/promote/v1.0.0/beta.zip')==b'abc'
        assert s.call(ADMIN+release['id'])['channel']=='stable'
        snapshots=[s.call('/promote/'+name+'.json') for name in ('latest','preview')]
        assert change('v1.0.0','stable',editor)['changed'] is False
        assert snapshots==[s.call('/promote/'+name+'.json') for name in ('latest','preview')]
        assert events()==[(grant['id'],'promote/v1.0.0/stable')]
        assert change('v1.0.0','none',editor)['preview']=='v0.9.0'
        empty=change('v0.9.0','none',editor)
        assert empty['latest'] is None and empty['preview'] is None
        s.call('/promote/latest/',expect=404)
        s.call('/promote/preview/',expect=404)
        assert change('v0.9.0','stable',editor)['latest']=='v0.9.0'
        assert s.call('/demo/v1.0.0/manifest.json')['channel']=='stable'
        assert change('v1.0.0','preview',editor)['latest']=='v0.9.0'
        s.call('/admin/api/projects/promote/pointers/latest',{'version':'v0.9.0'},'PUT')
        assert change('v1.0.0','stable',editor)['latest']=='v0.9.0'
        s.call('/admin/api/projects/promote',{'name':'promote','enabled':False},'PUT')
        change('v1.0.0','none',editor,401)
        s.call('/admin/api/projects/promote',{'name':'promote','enabled':True},'PUT')
        s.call('/admin/api/keys/'+grant['id'],{'action':'revoke'})
        change('v1.0.0','none',editor,401)

        limited=project('limited')
        quota='/admin/api/projects/limited/storage'
        def plan(limit,policy='auto',confirm=None,expect=200):
            data={'limit_bytes':limit,'policy':policy}
            if confirm is not None: data['confirm']=confirm
            return s.call(quota,data,'PUT',expect)
        def apply(limit,policy='auto'):
            review=plan(limit,policy)
            plan(limit,policy,review['confirm'])
        def keep(r,value):
            s.call(ADMIN+r['id']+'/keep',{'keep':value},'PUT')
        apply(6,'reject')
        stage('big',owner=limited,body=b'1234567',expect=413)
        publish('1.0.0',owner=limited)
        pending=stage('hold',owner=limited)
        assert plan(2,'reject')['remove']==[]
        apply(2,'reject')
        assert s.call('/limited/1.0.0/beta.zip')==b'abc'
        s.call(API+'/'+pending['id']+'/publish',{},key=limited,expect=413)
        assert s.call(ADMIN+pending['id'])['status']=='pending'
        stage('another',owner=limited,expect=413)
        s.call(ADMIN+pending['id']+'/discard',{})
        apply(0)
        previous=publish('1.1.0-beta',owner=limited)
        misc=publish('nightly','none',limited)
        official=publish('1.1.0',owner=limited)
        candidate=publish('1.2.0-beta',owner=limited)
        tail=publish('last','none',limited)
        review=plan(9)
        assert [r['version'] for r in review['remove']]==['1.1.0-beta','nightly','1.0.0']
        s.call('/limited/1.1.0-beta/')
        keep(previous,True)
        plan(9,confirm=review['confirm'],expect=409)
        keep(previous,False)
        apply(18)
        upload=stage('2.0.0',owner=limited,body=b'1234')
        s.call('/limited/1.1.0-beta/')
        keep(previous,True)
        keep(misc,True)
        stage('too-large',owner=limited,expect=413)
        s.call(API+'/'+upload['id']+'/publish',{},key=limited,expect=413)
        s.call('/limited/1.0.0/')
        keep(misc,False)
        keep(previous,False)
        # Quota eviction and publication roll back together on a signing failure.
        keyfile=d/'data'/'signing.key'
        keyfile.rename(d/'offline')
        s.call(API+'/'+upload['id']+'/publish',{},key=limited,expect=500)
        s.call('/limited/1.1.0-beta/')
        s.call('/limited/nightly/')
        (d/'offline').rename(keyfile)
        s.call(API+'/'+upload['id']+'/publish',{},key=limited)
        for v in ['1.1.0-beta','nightly']:
            s.call('/limited/'+v+'/beta.zip',expect=410)
            stage(v,owner=limited,expect=409)
        for r in [official,candidate,tail]:
            s.call('/limited/'+r['version']+'/')
        for _ in range(100):
            if not (d/'data'/'releases'/previous['id']).exists(): break
            time.sleep(.05)
        assert not (d/'data'/'releases'/previous['id']).exists()
        assert any(e['action']=='quota_removed' for e in s.call('/admin/api/overview')['events'])

        review=plan(13)
        assert len(review['remove'])==1
        removed=review['remove'][0]['version']
        s.call('/limited/'+removed+'/')
        plan(13,confirm=review['confirm'])
        s.call('/limited/'+removed+'/',expect=410)

        # Publish older branches later. Each tier follows publication order,
        # including when the newest published version is unclassified.
        owner=project('history')
        quota='/admin/api/projects/history/storage'
        for version,channel in [('4.0.0','stable'),('3.0.0','stable'),('6.0.0','preview'),
                                ('2.0.0','preview'),('z','none'),('a','none'),
                                ('5.0.0','stable'),('7.0.0','preview'),('tail','none')]:
            publish(version,channel,owner,b'x')
        assert [v['version'] for v in plan(3)['remove']]==['6.0.0','2.0.0','z','a','4.0.0','3.0.0']
        apply(9)
        publish('8.0.0','stable',owner,b'abcdef')
        for version in ['6.0.0','2.0.0','z','a','4.0.0','3.0.0']:
            s.call('/history/'+version+'/',expect=410)
        for version in ['tail','7.0.0','5.0.0','8.0.0']:
            s.call('/history/'+version+'/')

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp:
        scenario(Path(tmp))
    print('Release policies OK')
