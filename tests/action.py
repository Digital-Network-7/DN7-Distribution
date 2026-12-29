"""Run the local Action against a real disposable TLS service."""
import os
import subprocess
import tempfile
from pathlib import Path
from workflow import cli, running, PASSWORD

ACTION = Path(__file__).resolve().parents[1] / 'action' / 'publish.cjs'

def configure_tls(d):
    (d/'tls.cnf').write_text('[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ext\n'
                             '[dn]\nCN=localhost\n[ext]\nsubjectAltName=IP:127.0.0.1\n'
                             'basicConstraints=critical,CA:TRUE\n')
    subprocess.run(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-days','1',
                    '-config','tls.cnf','-keyout','key.pem','-out','cert.pem'],
                   cwd=d,check=True,capture_output=True)
    (d/'site.toml').write_text('[server]\nlisten="127.0.0.1:0"\ntls_cert="cert.pem"\ntls_key="key.pem"\n')

def test(d):
    configure_tls(d)
    cli(d,'init',password=PASSWORD)
    cli(d,'check')
    with running(d,tls=True) as s:
        s.login()
        s.call('/admin/api/projects',{'slug':'xxx','name':'XXX'},expect=201)
        token=s.issue()
        origin='https://'+s.host
        workspace=d/'workspace'
        workspace.mkdir()
        def run(ok=True, pattern='dist/**', server=origin, version='v1', script=ACTION, replace=False,
                channel="", pinned="", expected="", platforms=""):
            env={**os.environ,'GITHUB_WORKSPACE':str(workspace),'GITHUB_OUTPUT':str(d/'out'),
                 'NODE_EXTRA_CA_CERTS':str(d/'cert.pem'),'INPUT_API-KEY':token['key'],
                 'INPUT_REPLACE-PENDING':str(replace).lower(),'INPUT_FILES':pattern,'INPUT_SERVER':server,'INPUT_VERSION':version,'INPUT_CHANNEL':channel,'INPUT_PUBLIC-KEY':pinned,
                 'INPUT_EXPECTED-PROJECT':expected,'INPUT_PLATFORMS':platforms}
            p=subprocess.run(['node',str(script)],cwd=workspace,env=env,timeout=35,capture_output=True,text=True)
            assert token['key'] not in p.stdout+p.stderr
            assert (p.returncode==0)==ok, p.stdout+p.stderr
        run(False)
        for path in ['linux/app','windows/app.exe']:
            file=workspace/'dist'/path
            file.parent.mkdir(parents=True)
            file.write_text(path)
        run(False,server='http://'+s.host)
        run(script=Path(__file__).with_name('backoff.cjs').resolve(),version='backoff')
        run(False,expected='wrong-project')
        batch,=s.call('/admin/api/releases')
        assert batch['status']=='pending'
        detail=s.call('/api/v1/releases/'+batch['id'],key=token['key'])
        assert not any(f['ready'] for f in detail['files'])
        run(script=Path(__file__).with_name('drop-response.cjs').resolve(),expected='xxx')
        run(pinned=s.call('/.well-known/dn7-distribution.json')['keys'][0]['public_key'])
        run(False,pinned='0'*64)
        run(script=Path(__file__).with_name('tamper.cjs').resolve())
        run(script=Path(__file__).with_name('platforms.cjs').resolve())
        assert (d/'out').read_text()==('url='+origin+'/xxx/v1/\n')*2
        assert len(s.call('/admin/api/releases'))==1
        assert s.call('/xxx/v1/linux/app')==b'linux/app'
        assert s.call('/xxx/v1/windows/app.exe')==b'windows/app.exe'
        platforms='{"linux/app":{"os":"macos","arch":"aarch64"},"windows/app.exe":{"os":null}}'
        run(version='platforms',platforms=platforms)
        run(version='platforms',platforms=platforms)
        listed={f['url']:f for f in s.call('/xxx/platforms/manifest.json')['files']}
        assert listed['/xxx/platforms/linux/app']['os']=='macos'
        assert listed['/xxx/platforms/linux/app']['arch']=='aarch64'
        assert listed['/xxx/platforms/windows/app.exe']['os'] is None
        special=workspace/'dist'/'linux'/'安装包 +#!%.bin'
        special.write_text('special')
        run(version='v1.0.0+build')
        assert s.call('/xxx/v1.0.0%2Bbuild/linux/%E5%AE%89%E8%A3%85%E5%8C%85%20%2B%23%21%25.bin')==b'special'
        special.unlink()
        (workspace/'dist'/'empty').touch()
        run(version='v-empty',channel='none')
        assert next(r for r in s.call('/admin/api/releases') if r['version']=='v-empty')['channel']=='none'
        assert s.call('/xxx/v-empty/empty') == b''
        (workspace/'dist'/'empty').unlink()
        file.write_text('changed')
        run(False)
        run(False,replace=True)
        for version,owner in [('retry',token),('foreign',s.issue())]:
            old=s.call('/api/v1/releases',{'version':version,'files':[
                {'path':'app','bytes':1,'sha256':'0'*64}]},key=owner['key'],expect=201)
            run(False,version=version)
            assert s.call('/api/v1/releases/'+old['id'],key=owner['key'])['status']=='pending'
            run(owner==token,version=version,replace=True,
                script=Path(__file__).with_name('drop-response.cjs').resolve() if owner==token else ACTION)
        assert s.call('/xxx/retry/windows/app.exe')==b'changed'
        assert s.call('/api/v1/releases/'+old['id'],key=owner['key'])['status']=='pending'
        s.call('/admin/api/keys/'+token['id'],{'action':'revoke'})
        run(False,version='v2')
        s.call('/xxx/v2/',expect=404)
        assert s.call('/xxx/v1/windows/app.exe')==b'windows/app.exe'
    print('TLS, local Action, two platforms, empty input, conflict, retry and revocation OK')

if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp:
        test(Path(tmp))
