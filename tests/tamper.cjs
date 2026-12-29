'use strict'
const assert = require('node:assert/strict')
const publish = require('../action/publish.cjs')

// The real two-file release already exists. Change one response field at a time.
async function test() {
  const env = {...process.env,GITHUB_OUTPUT:''}
  for (const [change, error] of [
    [doc => doc.version='v2', /version mismatch/],
    [doc => doc.files.pop(), /Manifest mismatch/],
    [doc => doc.files[1]=doc.files[0], /Manifest mismatch/],
    [doc => doc.files[0].url='/other/v1/linux/app', /Manifest mismatch/],
    [doc => doc.files[0].bytes++, /Manifest mismatch/],
    [doc => doc.files[0].sha256='a'.repeat(64), /Manifest mismatch/],
    [doc => doc.files[0].arch='aarch64', /Platform mismatch/],
    [doc => delete doc.files[0].os, /Platform mismatch/],
    [doc => delete doc.files[0].signature, /File signature verification failed/],
    [doc => doc.files[0].signature+='!', /File signature verification failed/],
    [doc => doc.files[1].signature=doc.files[0].signature, /File signature verification failed/],
    [doc => doc.type='manifest', /upgrade.*rerun/i]
  ]) {
    let reads = 0
    await assert.rejects(publish(env,async (url,init) => {
      const response = await fetch(url,init)
      if (init.method!=='GET') return response
      reads++
      assert.ok(url.endsWith('/xxx/v1/manifest.json'))
      assert.equal(init.headers?.Authorization,undefined)
      const doc = await response.json()
      change(doc)
      return Response.json(doc)
    },async () => {}),error)
    assert.equal(reads,1)
  }
}

test().catch(error => { console.error(error.message); process.exitCode = 1 })
