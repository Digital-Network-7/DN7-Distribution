const assert = require('node:assert/strict')
const publish = require('../action/publish.cjs')
const waits = []
publish(process.env, async () => {
  const hint = ['', '12', '900'][waits.length] || ''
  return new Response('', {status:429, headers:{'Retry-After':hint}})
}, async delay => { waits.push(delay) }).then(
  () => { process.exitCode = 1 },
  e => {
    assert.match(e.message,/HTTP 429/)
    assert.deepEqual(waits,[5000,12000,120000])
  }
)
