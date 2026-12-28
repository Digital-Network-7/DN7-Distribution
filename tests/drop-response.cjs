// Discard real successful responses once to exercise stream recreation and batch idempotency.
const publish = require('../action/publish.cjs')
const discarded = new Set()
publish(process.env, async (url, init) => {
  const response = await fetch(url, init)
  if (init.method==='GET' && init.headers?.Authorization) throw new Error('Unexpected credential')
  if (response.ok && !discarded.has(url)) {
    discarded.add(url)
    await response.arrayBuffer()
    throw new Error('Simulated connection loss')
  }
  return response
}).then(() => {
  if (discarded.size !== (process.env['INPUT_REPLACE-PENDING'] === 'true' ? 7 : 6)) process.exitCode = 1
}).catch(() => { process.exitCode = 1 })
