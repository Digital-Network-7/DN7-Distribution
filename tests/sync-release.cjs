'use strict'
const { test } = require('node:test')
const assert = require('node:assert/strict')
const { createHash } = require('node:crypto')
const { readFile, readdir } = require('node:fs/promises')
const { join } = require('node:path')
const sync = require('../scripts/sync-release.cjs')

const env = {
  GH_TOKEN:'github-test', DN7_DISTRIBUTION_KEY:'dist-test',
  DN7_PUBLIC_KEY:'a'.repeat(64), RELEASE_TAG:'v1.2.3'
}
const repo = 'Digital-Network-7/DN7-Distribution'
function github(change = () => {}) {
  const files = new Map()
  return async (url, options) => {
    if (files.has(url)) {
      assert.equal(options.headers, undefined)
      return new Response(files.get(url))
    }
    const tag = url.split('/').pop()
    assert.equal(url, 'https://api.github.com/repos/' + repo + '/releases/tags/' + tag)
    assert.equal(options.headers.Authorization, 'Bearer ' + env.GH_TOKEN)
    assert.equal(options.redirect, 'error')
    const assets = ['aarch64', 'x86_64'].map(arch => {
      const name = 'dn7-distribution-' + tag + '-linux-' + arch
      const browser_download_url = 'https://github.com/' + repo + '/releases/download/' + tag + '/' + name
      const data = Buffer.from(name + '\0')
      files.set(browser_download_url, data)
      const digest = 'sha256:' + createHash('sha256').update(data).digest('hex')
      return { name, browser_download_url, digest, size:data.length, state:'uploaded' }
    })
    const body = assets.map(a => a.digest.slice(7) + '  ' + a.name).join('\r\n')
    const release = {tag_name:tag, published_at:'2026-01-01', draft:false, assets, body}
    change(release)
    return Response.json(release)
  }
}

test('backfill mirrors only the two originals per tag in file order and removes staging files', async () => {
  const versions = []
  const dirs = []
  await sync({...env,BACKFILL:'true'}, github(r => {
    r.assets.push({name:'extra'})
    delete r.assets[1].digest
  }), async input => {
    const dir = input.GITHUB_WORKSPACE
    dirs.push(dir)
    const tag = input.INPUT_VERSION
    versions.push(tag)
    assert.equal(input.INPUT_SERVER, 'https://dist.dn7.cn')
    assert.equal(input['INPUT_EXPECTED-PROJECT'], 'dn7-distribution')
    assert.equal(input['INPUT_API-KEY'], env.DN7_DISTRIBUTION_KEY)
    assert.equal(input['INPUT_PUBLIC-KEY'], env.DN7_PUBLIC_KEY)
    assert.equal(input.GH_TOKEN, undefined)
    assert.equal(input.INPUT_CHANNEL, '')
    const expected = ['aarch64','x86_64'].map(arch => 'dn7-distribution-' + tag + '-linux-' + arch)
    assert.deepEqual(input.INPUT_FILES.split('\n').sort(), expected)
    assert.deepEqual((await readdir(dir)).sort(), expected)
    for (const name of expected) assert.deepEqual(await readFile(join(dir,name)), Buffer.from(name + '\0'))
  })
  const list = await readFile(join(__dirname,'../.github/distribution-backfill.txt'), 'utf8')
  assert.deepEqual(versions,list.trim().split(/\s+/))
  for (const dir of dirs) await assert.rejects(readdir(dir), {code:'ENOENT'})
})

test('single GitHub prerelease can use asset digests and is cleaned up on failure', async () => {
  let dir
  await assert.rejects(sync(env, github(r => { r.prerelease=true; r.body=null }), async input => {
    assert.equal(input.INPUT_VERSION, env.RELEASE_TAG)
    assert.equal(input.INPUT_CHANNEL, 'preview')
    dir = input.GITHUB_WORKSPACE
    throw Error('upload failed')
  }), /upload failed/)
  await assert.rejects(readdir(dir), {code:'ENOENT'})
})

test('invalid tag and missing key stop before contacting GitHub', async () => {
  await assert.rejects(sync({...env,RELEASE_TAG:'../main'},assert.fail), /Invalid release tag/)
  await assert.rejects(sync({...env,DN7_DISTRIBUTION_KEY:''},assert.fail), /Missing GitHub/)
})

test('unpublished, incomplete or inconsistent releases never reach the distribution API', async () => {
  for (const [change, reason] of [
    [r => r.draft=true, /published release/],
    [r => r.tag_name='v9.0.0', /published release/],
    [r => r.assets.shift(), /Missing or duplicate/],
    [r => r.assets.push(r.assets[0]), /Missing or duplicate/],
    [r => r.assets[0].browser_download_url+='-other', /Unexpected asset URL/],
    [r => r.assets[0].digest='sha256:'+'0'.repeat(64), /digest mismatch/],
    [r => { r.body=''; delete r.assets[0].digest }, /Missing release SHA-256/],
    [r => { r.body=''; r.assets[0].digest='sha256:'+'0'.repeat(64) }, /verification failed/],
    [r => r.assets[0].size++, /verification failed/]
  ]) await assert.rejects(sync(env,github(change),assert.fail),reason)
})
