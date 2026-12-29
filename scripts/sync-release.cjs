'use strict'

const { createHash } = require('node:crypto')
const { mkdtemp, readFile, rm, writeFile } = require('node:fs/promises')
const { tmpdir } = require('node:os')
const { join } = require('node:path')
const publish = require('../action/publish.cjs')

const repo = 'Digital-Network-7/DN7-Distribution'
const project = 'dn7-distribution'
const server = 'https://dist.dn7.cn'

class SyncError extends Error {}
function check(value, message) {
  if (!value) throw new SyncError(message)
}

async function download(tag, directory, token, request) {
  const response = await request('https://api.github.com/repos/' + repo + '/releases/tags/' + tag, {
    headers: { Authorization:'Bearer ' + token, Accept:'application/vnd.github+json' },
    redirect:'error', signal:AbortSignal.timeout(30000)
  })
  check(response.ok, 'GitHub Release lookup failed: HTTP ' + response.status)
  const release = await response.json()
  check(release.tag_name === tag && !release.draft && release.published_at, 'Expected a published release')
  const names = ['x86_64', 'aarch64'].map(arch => project + '-' + tag + '-linux-' + arch)
  for (const name of names) {
    const assets = release.assets.filter(file => file.name === name)
    check(assets.length === 1 && assets[0].state === 'uploaded', 'Missing or duplicate Linux asset')
    const asset = assets[0]
    const url = 'https://github.com/' + repo + '/releases/download/' + tag + '/' + name
    check(asset.browser_download_url === url, 'Unexpected asset URL')
    const hashes = (release.body || '').split(/\r?\n/).map(line => line.trim().split(/\s+/))
      .filter(parts => parts.length === 2 && parts[1] === name)
    check(hashes.length <= 1, 'Ambiguous release SHA-256')
    const digest = hashes[0]?.[0] ?? asset.digest?.slice('sha256:'.length)
    check(/^[0-9a-f]{64}$/.test(digest), 'Missing release SHA-256')
    check(!asset.digest || asset.digest === 'sha256:' + digest, 'GitHub asset digest mismatch')
    // The public download and any CDN redirects receive neither credential.
    const file = await request(url, { signal:AbortSignal.timeout(120000) })
    check(file.ok, 'GitHub asset download failed: HTTP ' + file.status)
    const data = Buffer.from(await file.arrayBuffer())
    check(data.length > 0 && data.length === asset.size &&
      createHash('sha256').update(data).digest('hex') === digest, 'Release asset verification failed')
    await writeFile(join(directory, name), data, {flag:'wx'})
    console.log('Verified ' + name + ' ' + digest)
  }
  return { names, prerelease:release.prerelease }
}

async function sync(env, request = fetch, upload = publish) {
  const tags = env.BACKFILL === 'true'
    ? (await readFile(join(__dirname, '../.github/distribution-backfill.txt'), 'utf8')).trim().split(/\s+/)
    : [env.RELEASE_TAG]
  check(env.GH_TOKEN && env.DN7_DISTRIBUTION_KEY && /^[0-9a-f]{64}$/.test(env.DN7_PUBLIC_KEY || ''),
    'Missing GitHub token, distribution secret or trusted public key')
  check(tags.every(tag => typeof tag === 'string' && /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(tag)), 'Invalid release tag')
  for (const tag of tags) {
    const dir = await mkdtemp(join(tmpdir(), 'dn7-release-'))
    try {
      const {names, prerelease} = await download(tag, dir, env.GH_TOKEN, request)
      await upload({
        GITHUB_WORKSPACE:dir, INPUT_SERVER:server, INPUT_VERSION:tag,
        INPUT_FILES:names.join('\n'), INPUT_CHANNEL:prerelease ? 'preview' : '',
        'INPUT_API-KEY':env.DN7_DISTRIBUTION_KEY, 'INPUT_PUBLIC-KEY':env.DN7_PUBLIC_KEY,
        'INPUT_EXPECTED-PROJECT':project
      })
    } finally {
      await rm(dir, {recursive:true, force:true})
    }
  }
}

if (require.main === module) sync(process.env).catch(error => {
  const known = error instanceof SyncError || error instanceof publish.PublishError
  console.error('Release sync failed: ' + (known ? error.message : 'Check network, TLS and artifact inputs'))
  process.exitCode = 1
})
module.exports = sync
