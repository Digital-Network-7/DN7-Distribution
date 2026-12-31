'use strict'

const systems = ['linux','windows','macos','android','ios','freebsd','openbsd','netbsd','dragonfly','solaris','illumos','aix','haiku']
const cpus = ['x86_64','aarch64','x86','arm','riscv64','riscv32','loongarch64','powerpc','powerpc64','s390x','mips','mips64','wasm32','wasm64','sparc64']

// The explorer can request only the same three public JSON routes as an updater.
function publicQuery({project, channel, version, os, arch, installed_sha256}) {
  if (!project || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(project) || project.endsWith('-') ||
      ['admin','assets','api','healthz'].includes(project)) return null
  let path = '/' + project + '/'
  if (channel === 'version') {
    if (!version || !/^[a-zA-Z0-9_+-][a-zA-Z0-9._+-]{0,127}$/.test(version) ||
        /^(latest|preview)(\.|$)/i.test(version)) return null
    path += encodeURIComponent(version) + '/manifest.json'
  } else if (channel === 'latest' || channel === 'preview') path += channel + '.json'
  else return null
  if ((os && !systems.includes(os)) || (arch && !cpus.includes(arch)) ||
      (installed_sha256 && !/^[a-f0-9]{64}$/.test(installed_sha256))) return null
  const params = new URLSearchParams()
  if (os) params.set('os', os)
  if (arch) params.set('arch', arch)
  if (installed_sha256) params.set('installed_sha256', installed_sha256)
  return path + (params.size ? '?' + params : '')
}

async function queryMetadata(values, signal) {
  const url = publicQuery(values)
  if (!url) throw Error('Invalid query')
  const response = await fetch(url, {
    method:'GET', credentials:'omit', mode:'same-origin', redirect:'error', cache:'no-store', signal
  })
  const status = response.status
  if (status !== 200) return {status}
  const json = await response.json()
  return {status, json}
}

function guide() {
  const $ = selector => document.querySelector(selector)
  const all = selector => [...document.querySelectorAll(selector)]
  const t = (zh, en) => document.documentElement.lang === 'zh-CN' ? zh : en
  const title = document.title
  const originals = new Map(all('[data-zh]').map(el => [el, el.textContent]))
  function translate() {
    document.title = t(title.replace(/^API Docs/, 'API 文档'), title)
    // Only change the label. Captions also contain a copy button.
    for (const [el, en] of originals) el.firstChild.data = t(el.dataset.zh, en)
  }
  for (const el of all('[data-origin]')) el.textContent = location.origin
  for (const el of all('[data-https]')) {
    el.textContent = location.protocol === 'https:' ? location.origin : 'https://dist.example.org'
  }
  const copy = (button, read) => {
    let reset
    button.onclick = async () => {
      clearTimeout(reset)
      try {
        await navigator.clipboard.writeText(read().textContent)
        button.textContent = t('已复制','Copied')
      } catch {
        const range = document.createRange()
        range.selectNodeContents(read())
        const selection = window.getSelection()
        selection.removeAllRanges()
        selection.addRange(range)
        button.textContent = t('已选中，请手动复制','Select & copy')
      }
      reset = setTimeout(() => { button.textContent = t(button.dataset.zh, originals.get(button)) }, 2100)
    }
  }
  for (const sample of all('.sample')) {
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = 'Copy'
    button.dataset.zh = '复制'
    originals.set(button, button.textContent)
    sample.querySelector('figcaption').append(button)
    copy(button, () => sample.querySelector('code'))
  }

  translate()
  // Keep document links useful without JS. With JS, search covers every method and path.
  const links = all('.contents a')
  const sections = links.map(a => document.getElementById(a.hash.slice(1)))
  let pending = false
  const current = () => {
    pending = false
    const top = $('header').getBoundingClientRect().bottom + 60
    let index = 0
    sections.forEach((section,i) => { if (section.getBoundingClientRect().top <= top) index = i })
    if (window.scrollY + innerHeight >= document.documentElement.scrollHeight - 2) index = links.length - 1
    links.forEach((link,i) => {
      if (i === index) link.setAttribute('aria-current','location')
      else link.removeAttribute('aria-current')
    })
    $('#section-select').selectedIndex = index
  }
  const track = () => {
    if (pending) return
    pending = true
    requestAnimationFrame(current)
  }
  const jump = $('#section-select')
  for (const link of links) jump.add(new Option(link.textContent,link.hash))
  jump.onchange = () => { location.hash = jump.value }
  addEventListener('scroll',track,{passive:true})
  addEventListener('resize',track)
  track()
  const search = $('#doc-search'), results = $('#matches')
  const entries = [...sections, ...all('.endpoints > div')]
  const searchIndex = () => entries.map(el => {
    const heading = el.querySelector('dt,h2,h1')
    const label = heading.textContent.trim()
    return {label, id:el.id, text:(el.matches('section') ? label : el.textContent).toLowerCase()}
  })
  let items = searchIndex()
  const resetSearch = () => {
    search.value = ''
    results.hidden = true
  }
  function find() {
    const q = search.value.toLowerCase().trim()
    if (!q) return resetSearch()
    results.replaceChildren()
    const words = q.split(/\s+/)
    for (const entry of items) {
      if (!words.every(w => entry.text.includes(w))) continue
      const a = document.createElement('a')
      a.href = '#' + entry.id
      a.textContent = entry.label
      a.onclick = resetSearch
      results.append(a)
    }
    if (!results.childElementCount) results.textContent = t('没有匹配的接口','No matching endpoints')
    results.hidden = false
  }
  search.oninput = find
  window.addEventListener('languagechange', () => {
    translate()
    links.forEach((link,i) => { jump.options[i].text = link.textContent })
    items = searchIndex()
    if (search.value) find()
    track()
  })
  search.onkeydown = event => {
    if (event.key === 'Escape') resetSearch()
    if (event.key === 'Enter' && !results.hidden) results.querySelector('a')?.click()
  }
  document.addEventListener('click',event=>{
    if (!event.target.closest('.lookup')) resetSearch()
  })

  const form = $('#explorer'), output = $('#response'), status = $('#result')
  const path = $('#request-path'), send = $('#query'), copyUrl = $('#copy-url')
  const fields = form.elements
  for (const [field, choices] of [['os',systems],['arch',cpus]]) {
    for (const value of choices) fields[field].add(new Option(value,value))
    $('[data-list=' + field + ']').textContent = choices.join(' · ')
  }
  const values = () => Object.fromEntries(new FormData(form))
  let job
  function preview() {
    job?.abort()
    job = null
    fields.version.disabled = fields.channel.value !== 'version'
    $('#version-field').hidden = fields.version.disabled
    const url = publicQuery(values())
    path.textContent = url ? location.origin + url : t('请检查项目、版本号或摘要。','Check the project, version or digest.')
    send.disabled = copyUrl.disabled = !url
    output.hidden = true
    output.textContent = status.textContent = ''
  }
  form.oninput = preview
  form.onsubmit = async event => {
    event.preventDefault()
    if (send.disabled) return
    const controller = job = new AbortController()
    const timer = setTimeout(() => controller.abort(), 12000)
    send.disabled = true
    output.hidden = true
    status.textContent = t('正在查询…','Checking…')
    try {
      const answer = await queryMetadata(values(),controller.signal)
      if (job !== controller) return
      const labels = {
        200:t('查询成功','OK'), 204:t('文件摘要一致，无需下载','File matches. No download needed.'),
        404:t('没有匹配的公开文件','No matching public file'), 410:t('版本已下架','Release removed'),
        422:t('请核对查询参数','Check query parameters'), 429:t('请求过于频繁，请稍后重试','Rate limited. Try again later.')
      }
      status.textContent = 'HTTP ' + answer.status + ' · ' + (labels[answer.status] || t('查询失败','Request failed'))
      if (answer.status === 200) {
        const body = JSON.stringify(answer.json,null,2)
        output.textContent = body.length > 32000 ? body.slice(0,32000) + t('\n… 仅预览前 32,000 字符','\n… Preview limited to 32,000 characters') : body
        output.hidden = false
      }
    } catch {
      if (job === controller) status.textContent = t('查询失败，请检查网络后重试。','Check your connection and try again.')
    } finally {
      clearTimeout(timer)
      if (job === controller) send.disabled = false
    }
  }
  copy(copyUrl,() => path)
  preview()
  document.documentElement.classList.add('enhanced')
  const target = document.getElementById(location.hash.slice(1))
  if (target?.matches('section,.endpoints > div')) target.scrollIntoView()
}

if (typeof module !== 'undefined') module.exports = {publicQuery, queryMetadata}
else guide()
