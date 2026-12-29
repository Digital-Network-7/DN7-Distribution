'use strict'

// Run against the two-file v1 release created in action.py.
const assert = require('node:assert/strict')
const publish = require('../action/publish.cjs')

async function test() {
  const env = { ...process.env, GITHUB_OUTPUT:'' }
  let requests = 0
  const stop = async () => {
    requests++
    throw new publish.PublishError('Unexpected API call')
  }
  for (const input of [
    '{', 'null', '[]', '"linux"', '{"dist/linux/app":{"os":"linux"}}',
    '{"linux/app":null}', '{"linux/app":[]}', '{"linux/app":{"cpu":"arm"}}',
    '{"linux/app":{"__proto__":null}}', '{"linux/app":{"os":"Linux"}}',
    '{"linux/app":{"arch":"amd64"}}', '{"linux/app":{"os":false}}',
    '{"linux/app":{"arch":["arm"]}}'
  ]) {
    await assert.rejects(publish({...env,INPUT_PLATFORMS:input},stop), /Invalid platforms/)
  }
  assert.equal(requests,0)

  const overrides = {'linux/app':{os:null,arch:'aarch64'}, 'windows/app.exe':{arch:null}}
  const explicit = {...env,INPUT_PLATFORMS:JSON.stringify(overrides)}
  // Reject an ignored override, including a clear dropped by a legacy server.
  for (const change of [f => delete f.os, f => f.os='linux', f => f.arch='arm']) {
    let sent
    await assert.rejects(publish(explicit, async (_,init) => {
      sent = JSON.parse(init.body).files
      const files = sent.map(f => ({...f,id:'b'.repeat(64)}))
      change(files.find(f => f.path==='linux/app'))
      return Response.json({id:'a'.repeat(64),status:'pending',files})
    }), /Platform mismatch/)
    assert.deepEqual(Object.fromEntries(sent.map(({path,bytes,sha256,...fields}) => [path,fields])),overrides)
  }

  // Inference is allowed on creation only. Check the original payload sent to older sites.
  let original
  await assert.rejects(publish(env, async (url,init) => {
    const published = url.endsWith('/publish')
    if (!published) original = JSON.parse(init.body).files
    const files = original.map(f => ({...f,id:'b'.repeat(64),ready:1,arch:published ? 'arm' : 'x86'}))
    return Response.json({id:'a'.repeat(64),status:published ? 'published' : 'pending',files})
  }), /Platform mismatch/)
  for (const file of original) assert.deepEqual(Object.keys(file).sort(),['bytes','path','sha256'])

  // The public file list must agree with the batch even though signatures cover only bytes.
  let readManifest = false
  await assert.rejects(publish(env,async (url,init) => {
    const response = await fetch(url,init)
    if (init.method==='GET') {
      readManifest = true
      return response
    }
    const batch = await response.json()
    batch.files[0].arch = 'riscv64'
    return Response.json(batch)
  }), /Platform mismatch/)
  assert.ok(readManifest)
}

test().catch(error => { console.error(error.message); process.exitCode = 1 })
