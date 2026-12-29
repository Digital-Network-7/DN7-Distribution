'use strict'
const { createReadStream } = require('node:fs')
const { appendFile, realpath, glob, lstat } = require('node:fs/promises')
const { createHash, createPublicKey, verify } = require('node:crypto')
const path = require('node:path')
const { setTimeout: pause } = require('node:timers/promises')

// Never forward raw exceptions, server bodies, input strings or secret values to the runner.
class PublishError extends Error {}
function check(valid, message) {
  if (!valid) throw new PublishError(message)
}
async function collect(workspace, input) {
  const root = await realpath(workspace)
  const patterns = input.split(/\r?\n/).map(s => s.trim().replace(/^\.\//,'')).filter(Boolean)
  check(patterns.length, 'No file patterns')
  let base
  const files = new Set()
  for (const pattern of patterns) {
    const parts = pattern.split('/')
    check(!/[:\\]/.test(pattern) && parts.every(p => p && !p.startsWith('.')), 'Invalid relative file pattern')
    const prefix = []
    for (const part of parts.slice(0,-1)) {
      if (/[*?[\]{}()]/.test(part)) break
      prefix.push(part)
    }
    if (!base) base = prefix
    else while (base.some((dir,i) => prefix[i] !== dir)) base.pop()
    for await (const file of glob(pattern, { cwd:root, followSymlinks:false })) {
      const source = path.resolve(root,file)
      const rel = path.relative(root,source)
      check(!path.isAbsolute(rel) && rel.split(path.sep).every(s => !s.startsWith('.')) &&
        await realpath(source) === source, 'Files must be regular workspace files without symlinks')
      const st = await lstat(source)
      if (st.isDirectory()) continue
      check(st.isFile() && st.size <= 64 * 1024 ** 3, 'Invalid file type or size')
      files.add(source)
      check(files.size <= 4096, 'Too many files')
    }
  }
  check(files.size, 'No artifacts matched')
  const entries = new Map()
  for (const source of [...files].sort()) {
    const name = path.relative(path.join(root,...base),source).split(path.sep).join('/')
    const hash = createHash('sha256')
    let bytes = 0
    for await (const part of createReadStream(source)) {
      hash.update(part)
      bytes += part.length
    }
    entries.set(name, { source, path:name, bytes, sha256:hash.digest('hex') })
  }
  return entries
}

const platforms = {
  os: ['windows','linux','macos','android','ios','freebsd','openbsd','netbsd','dragonfly',
    'solaris','illumos','aix','haiku'],
  arch: ['x86_64','aarch64','x86','arm','riscv64','riscv32','loongarch64','powerpc',
    'powerpc64','s390x','mips','mips64','wasm32','wasm64','sparc64']
}

function applyPlatforms(entries, input) {
  if (!input) return
  let overrides
  try { overrides = JSON.parse(input) }
  catch { throw new PublishError('Invalid platforms JSON') }
  const object = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  check(object(overrides), 'Invalid platforms input: expected a JSON object')
  for (const [name,fields] of Object.entries(overrides)) {
    const entry = entries.get(name)
    check(entry, 'Invalid platforms path: expected a release-relative file path')
    check(object(fields), 'Invalid platforms entry: expected an object with os or arch')
    for (const [field,value] of Object.entries(fields)) {
      check(Object.hasOwn(platforms,field) && (value===null || platforms[field].includes(value)),
        'Invalid platforms field or value')
      entry[field] = value
    }
  }
}

// Only the first response can fill in omitted fields. A legacy server may omit both.
function verifyFiles(files, expected, allowInference = false) {
  check(Array.isArray(files) && files.length===expected.size, 'Manifest mismatch')
  const actual = new Map()
  for (const file of files) {
    const entry = expected.get(file?.path)
    check(entry && !actual.has(file.path) && file.bytes===entry.bytes && file.sha256===entry.sha256,
      'Manifest mismatch')
    for (const field of Object.keys(platforms)) {
      check((allowInference && entry[field]===undefined) || entry[field]===file[field], 'Platform mismatch')
    }
    actual.set(file.path,file)
  }
  return actual
}

const encode = value => encodeURIComponent(value).replace(/[!'()*]/g,
  c => '%' + c.charCodeAt(0).toString(16).toUpperCase())

async function readManifest(url, request, sleep) {
  // Fetch the public file list once, without the project credential.
  for (let i=0;i<4;i++) {
    try {
      const res = await request(url,{method:'GET',redirect:'manual',cache:'no-store'})
      if (res.status===200) return await res.json()
      await res.body?.cancel()
      if (res.status===429) await sleep(5000 * 2 ** i)
    } catch { /* retry without exposing server data */ }
    if (i<3) await sleep(400 * 2 ** i)
  }
  throw new PublishError('Could not download the public file list')
}

async function verifyPublication(batch, batchFiles, pinned, request, origin, sleep) {
  const trusted = batch.signing_key
  const raw = pinned || trusted?.public_key
  check(typeof raw==='string' && /^[a-f0-9]{64}$/.test(raw) && trusted?.public_key===raw,
    'Missing or unexpected signing key')
  const bytes = Buffer.from(raw,'hex')
  const id = createHash('sha256').update(bytes).digest('hex')
  check(trusted.key_id===id && trusted.algorithm==='Ed25519' && trusted.format===1,
    'Invalid signing key metadata')
  const key = createPublicKey({format:'jwk',key:{kty:'OKP',crv:'Ed25519',x:bytes.toString('base64url')}})
  const base = '/' + batch.project + '/' + encode(batch.version) + '/'
  const doc = await readManifest(origin+base+'manifest.json',request,sleep)
  check(doc?.type!=='manifest', 'Upgrade the distribution server to file signatures and rerun this job')
  check(doc?.version===batch.version, 'Public version mismatch')
  check(Array.isArray(doc.files) && doc.files.length===batchFiles.size, 'Manifest mismatch')

  // Bind every returned URL to one local artifact, independent of response order.
  const expected = new Map()
  for (const file of batchFiles.values()) {
    expected.set(base+file.path.split('/').map(encode).join('/'),file)
  }
  for (const file of doc.files) {
    const entry = expected.get(file?.url)
    check(entry && file.bytes===entry.bytes && file.sha256===entry.sha256, 'Manifest mismatch')
    expected.delete(file.url)
    for (const field of Object.keys(platforms)) {
      check(Object.hasOwn(file,field) && file[field]===entry[field], 'Platform mismatch')
    }
    const sig = file.signature
    const signature = typeof sig==='string' && sig.length===88 && Buffer.from(sig,'base64')
    check(signature && signature.length===64 && signature.toString('base64')===sig &&
      verify(null,Buffer.from(entry.sha256,'hex'),key,signature), 'File signature verification failed')
  }
}

async function publish(env, request = fetch, sleep = pause) {
  const server = new URL(env.INPUT_SERVER)
  const expectedProject = env['INPUT_EXPECTED-PROJECT']
  const key = env['INPUT_API-KEY']
  const version = env.INPUT_VERSION
  const channel = env.INPUT_CHANNEL || undefined
  check(!channel || ['stable','preview','none'].includes(channel), 'Invalid channel')
  check(server.protocol === 'https:' && !server.username && !server.password &&
    server.pathname === '/' && !server.search && !server.hash, 'Use an HTTPS origin')
  check(key && version, 'A project key and version are required')
  const entries = await collect(env.GITHUB_WORKSPACE, env.INPUT_FILES || 'dist/**')
  applyPlatforms(entries,env.INPUT_PLATFORMS)
  const files = [...entries.values()].map(({path,bytes,sha256,os,arch}) => ({path,bytes,sha256,os,arch}))
  const validId = id => typeof id === 'string' && /^[a-f0-9]{64}$/.test(id)
  async function api(suffix, entry) {
    let delay = 0
    for (let attempt = 0; attempt < 4; attempt++) {
      if (delay) await sleep(delay)
      delay = 400 * 2 ** attempt
      const stream = entry && createReadStream(entry.source)
      try {
        const response = await request(server.origin + '/api/v1/releases' + suffix, {
          method: entry ? 'PUT' : 'POST', redirect: 'manual', duplex:'half',
          headers: { Authorization:'Bearer ' + key, ...(entry
            ? { 'Content-Length': String(entry.bytes), 'Content-Type':'application/octet-stream' }
            : { 'Content-Type':'application/json' }) },
          body: stream || JSON.stringify(suffix ? {} : { version,files,channel })
        })
        if (response.ok) {
          const value = await response.json()
          if (expectedProject && (!suffix || suffix.endsWith('/publish'))) {
            check(value.project === expectedProject, 'The key belongs to another project')
          }
          return value
        }
        if (!suffix && response.status === 409) {
          const conflict = await response.json().catch(() => null)
          check(conflict?.error === 'pending_manifest_conflict' && validId(conflict.pending_id),
            'HTTP 409: Version occupied. Ask an administrator to check for a pending batch.')
          return { conflict: conflict.pending_id }
        }
        await response.body?.cancel()
        if (response.status === 429) {
          const hint = response.headers.get('Retry-After') || ''
          const ms = /^\d+$/.test(hint) ? Number(hint) * 1000 : Date.parse(hint) - Date.now()
          delay = Math.min(120000, Math.max(5000 * 2 ** attempt, ms || 0))
        }
        // The first discard may have succeeded even if its response was lost.
        if (response.status === 404 && suffix.endsWith('/discard')) return
        if (![408,429,500,502,503,504].includes(response.status) || attempt === 3)
          throw new PublishError('Server returned HTTP ' + response.status)
      } catch (e) {
        if (e instanceof PublishError) throw e
        if (attempt === 3) throw new PublishError('Transfer failed after four attempts')
      } finally { stream?.destroy() }
    }
  }
  let batch = await api('')
  if (batch.conflict) {
    check(env['INPUT_REPLACE-PENDING'] === 'true',
      'HTTP 409: Pending artifacts changed. Discard the batch or set replace-pending to true.')
    await api('/' + batch.conflict + '/discard')
    batch = await api('')
    check(!batch.conflict, 'HTTP 409: A concurrent job started another batch')
  }
  check(validId(batch.id), 'Invalid release response')
  let batchFiles = verifyFiles(batch.files,entries,true)
  if (batch.status === 'pending') {
    for (const f of batch.files) {
      check(validId(f.id), 'Invalid file ID')
      if (!f.ready) await api('/' + batch.id + '/files/' + f.id, entries.get(f.path))
    }
    batch = await api('/' + batch.id + '/publish')
    batchFiles = verifyFiles(batch.files,batchFiles)
  }
  check(batch.status === 'published' && batch.version===version &&
    ['stable','preview','none'].includes(batch.channel) && (!channel || batch.channel===channel) &&
    typeof batch.project==='string' && /^[a-z0-9-]+$/.test(batch.project) &&
    /^[A-Za-z0-9_+.-]+$/.test(version) && batch.url === '/' + batch.project + '/' + version + '/',
    'Release not confirmed')
  await verifyPublication(batch,batchFiles,env['INPUT_PUBLIC-KEY'],request,server.origin,sleep)
  const url = server.origin + batch.url
  if (env.GITHUB_OUTPUT) await appendFile(env.GITHUB_OUTPUT,'url=' + url + '\n')
  console.log('Published ' + files.length + ' file(s) at ' + url)
}

if (require.main === module) publish(process.env).catch(e => {
  console.error(e instanceof PublishError ? e.message : 'Check the server URL, TLS and artifact inputs')
  process.exitCode = 1
})
module.exports = publish
module.exports.PublishError = PublishError
