// Run the release binary from an isolated directory and allow only same-origin requests.
const assert = require('node:assert/strict')
const { spawn, execFileSync } = require('node:child_process')
const { once } = require('node:events')
const { copyFileSync, mkdtempSync, readdirSync, rmSync, writeFileSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { join, resolve } = require('node:path')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright-core')

async function verify(browser, origin) {
  const page = await browser.newPage({ locale: 'zh-CN' })
  const errors = []
  page.on('pageerror', e => errors.push(e.message))
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()) })
  page.on('response', r => { if (!r.ok()) errors.push(r.url()) })
  await page.route('**/*', route =>
    new URL(route.request().url()).origin === origin ? route.continue() : route.abort())
  const url = origin + '/?test=1#downloads'
  await page.goto(url)
  assert.equal(await page.locator('header a').count(), 1)
  assert.equal(await page.locator('.brand span').textContent(), '下载目录')
  assert.equal(await page.locator('.empty p').textContent(), '暂无已发布的项目')
  assert.equal(await page.locator('#host').textContent(), new URL(origin).host)
  assert.equal(await page.locator('[download], [hreflang], .directory').count(), 0)
  assert.equal(await page.locator('footer a').getAttribute('href'),
    'https://github.com/Digital-Network-7/DN7-Distribution')
  const cases = [
    [['zh-CN'], 'zh-Hans', '名称'], [['zh-Hant-HK'], 'zh-Hant', '名稱'],
    [['zh-TW'], 'zh-Hant', '名稱'], [['zh-Hans-TW'], 'zh-Hans', '名称'],
    [['xx', 'fr-CA'], 'fr', 'Nom'], [['ja'], 'ja', '名前'], [['de-AT'], 'de', 'Name'],
    [['ar'], 'ar', 'الاسم'], [['es'], 'es', 'Nombre'], [['ko'], 'ko', '이름'],
    [['pt-BR'], 'pt', 'Nome'], [['it'], 'it', 'Nome'], [['nl'], 'nl', 'Naam'],
    [['ru'], 'ru', 'Имя'], [['pl'], 'pl', 'Nazwa'], [['tr'], 'tr', 'Ad'],
    [['hi'], 'hi', 'नाम'], [['id'], 'id', 'Nama'], [['vi'], 'vi', 'Tên'],
    [['th'], 'th', 'ชื่อ'], [['uk'], 'uk', 'Назва'], [['sv'], 'sv', 'Namn'],
    [['xx'], 'en', 'Name'], [[], 'en', 'Name'], [null, 'en', 'Name']
  ]
  await page.setViewportSize({ width: 340, height: 720 })
  for (const [languages, lang, label] of cases) {
    const result = await page.evaluate(languages => {
      Object.defineProperties(navigator, {
        languages: { configurable: true, get: () => languages },
        language: { configurable: true, get: () => languages?.[0] }
      })
      window.dispatchEvent(new Event('languagechange'))
      return [document.documentElement.lang, document.querySelector('.labels span').textContent,
        getComputedStyle(document.body).direction, document.documentElement.scrollWidth <= innerWidth,
        [...document.querySelectorAll('[data-i18n]')].every(e => e.textContent.trim() && !e.textContent.includes('undefined'))]
    }, languages)
    assert.deepEqual(result, [lang, label, lang === 'ar' ? 'rtl' : 'ltr', true, true])
    assert.equal(page.url(), url)
  }
  assert.deepEqual(errors, [])
  const fallback = await browser.newPage({ javaScriptEnabled: false, locale: 'zh-CN' })
  await fallback.goto(origin)
  assert.equal(await fallback.locator('html').getAttribute('lang'), 'en')
  assert.equal(await fallback.locator('.empty p').textContent(), 'No projects published yet')
  console.log('Standalone home, 25 language cases, mobile layout and no-script fallback passed.')
}

async function run() {
  const directory = mkdtempSync(join(tmpdir(), 'distribution-site-'))
  const binary = join(directory, 'dn7-distribution')
  let child, browser, closed
  try {
    copyFileSync(resolve(process.argv[2] || 'target/release/dn7-distribution'), binary)
    writeFileSync(join(directory, 'site.toml'), '[server]\nlisten = "127.0.0.1:0"\n')
    const password = require('node:crypto').randomBytes(24).toString('hex')
    execFileSync(binary, ['init', '--config', 'site.toml'], { cwd: directory, input: password })
    child = spawn(binary, ['serve', '--config', 'site.toml'], { cwd: directory, stdio: ['ignore', 'pipe', 'inherit'] })
    closed = once(child, 'close')
    const output = createInterface({ input: child.stdout })
    const [line] = await Promise.race([
      once(output, 'line', { signal: AbortSignal.timeout(10000) }),
      closed.then(() => { throw Error('Service exited during startup') })
    ])
    assert.match(line, /^Listening on http:\/\/127\.0\.0\.1:\d+$/)
    browser = await chromium.launch({ executablePath: process.env.CHROME_BIN })
    await verify(browser, line.slice('Listening on '.length))
    await require('./test-admin.cjs')(browser, line.slice('Listening on '.length), password)
    assert.deepEqual(readdirSync(directory).sort(), ['data', 'dn7-distribution', 'site.toml'])
    child.kill('SIGTERM')
    assert.deepEqual(await closed, [0, null])
  } finally {
    child?.kill('SIGKILL')
    await browser?.close()
    rmSync(directory, { recursive: true, force: true })
  }
}
run().catch(error => { console.error(error); process.exitCode = 1 })
