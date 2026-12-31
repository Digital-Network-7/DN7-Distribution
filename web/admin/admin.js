'use strict'

const $ = selector => document.querySelector(selector)
const main = $('main')
const dialog = $('dialog')
const escapeHtml = s => String(s ?? '').replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c])
const date = t => t ? new Date(t * 1000).toLocaleString('zh-CN') : '—'
function size(n) {
  const i = Math.min(4, Math.floor(Math.log2(n || 1) / 10))
  return (n / 1024 ** i).toFixed(i ? 1 : 0) + ' ' + ['B','KiB','MiB','GiB','TiB'][i]
}
const paths = {
  calendar: 'M3 6a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v13a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM7 2v5M17 2v5M3 10h18M8 15h2M14 15h2',
  box: 'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5m-9 5v10M7.5 4.5l9 5',
  files: 'M6 2h8l5 5v15H6zM14 2v6h5M9 12h7M9 16h5',
  network: 'M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0M3 12h18M12 3c-5 5-5 13 0 18 5-5 5-13 0-18',
  traffic: 'M2 12h5l3-8 4 16 3-8h5',
  download: 'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',
  upload: 'M12 16V4m-5 5 5-5 5 5M4 16v4h16v-4',
  external: 'M10 5H4v15h15v-6M13 4h7v7m0-7L10 14',
  exit: 'M11 4H4v16h7M9 12h12m-4-4 4 4-4 4',
  edit: 'm4 16 12-12 4 4-12 12H4zM13 7l4 4',
  back: 'M20 12H4m6-6-6 6 6 6',
  next: 'M4 12h16m-6-6 6 6-6 6',
  down: 'm6 9 6 6 6-6',
  refresh: 'M20 5v5h-5M4 19v-5h5M20 10a8 8 0 0 0-14-3M4 14a8 8 0 0 0 14 3',
  descending: 'M4 6h9M4 11h6M4 16h3M17 5v14m-4-4 4 4 4-4',
  ascending: 'M4 6h3M4 11h6M4 16h9M17 19V5m-4 4 4-4 4 4',
  shield: 'M12 2 3 6v5q0 7 9 11 9-4 9-11V6zM8 12l3 3 5-6',
  overview: 'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  projects: 'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM3 10h18',
  keys: 'M14 14a6 6 0 1 0-4-4l-7 7v4h4v-3h3v-2zM16.5 7.5h.1',
  settings: 'M4 7h6m4 0h6M4 17h10m4 0h2M14 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0M18 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
  user: 'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M5 20a7 6 0 0 1 14 0',
  search: 'M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0M15 15l6 6',
  check: 'M5 12l4 4L19 6', plus: 'M12 5v14M5 12h14',
  copy: 'M9 9h11v12H9zM5 16H4V3h11v2',
}
const icon = name => `<svg aria-hidden="true" viewBox="0 0 24 24"><path d="${paths[name]}"/></svg>`
for (const tab of document.querySelectorAll('[data-tab]')) tab.insertAdjacentHTML('afterbegin',icon(tab.dataset.tab))
$('#logout').innerHTML = icon('exit')
const permissionNames = { upload:'上传', publish:'发布', read:'读取清单', delete:'删除版本', classify:'修改版本分类' }
const scope = p => `<bdi>${escapeHtml(p.name)}</bdi> <code>/${escapeHtml(p.slug)}/</code>`
const errorBox = '<p role="alert" class="danger"></p>'

const titles = { overview: '概览', projects: '项目', keys: 'API Key', settings: '设置' }
const states = { enabled: '已启用', pending: '待发布', published: '已发布', removed: '已下架',
  active: '生效中', disabled: '已禁用', revoked: '已撤销', expired: '已过期' }
const empty = text => `<p class="empty">${text}</p>`
const buttonIcons = { idLink:'external', issue:'plus', new:'plus', copy:'copy', edit:'edit', upload:'upload', keyPage:'keys' }
const button = (task, text, kind = '', id = '') =>
  `<button type="button" class="${kind}" data-task="${task}" data-id="${escapeHtml(id)}">${buttonIcons[task] ? icon(buttonIcons[task]) : kind.includes('breadcrumb') ? icon('back') : ''}${escapeHtml(text)}</button>`
const field = (name, label, value = '', attrs = 'required') =>
  `<label>${label}<input name="${name}" value="${escapeHtml(value)}" ${attrs}></label>`
const dropdown = (attrs, options) =>
  `<span class="dropdown"><select ${attrs}>${options}</select>${icon('down')}</span>`
const heading = (title, actions = '', parent = '') =>
  `<div class="row page-heading">
    <div class="crumbs"><a href="/" target="_blank" rel="noopener" title="打开下载站">${icon('network')}<bdi>${escapeHtml(location.host)}</bdi></a>
    <span>/</span>${parent ? parent + '<span>/</span>' : ''}<h1>${escapeHtml(title)}</h1></div>
    <div class="actions">${actions}</div></div>`
const row = (left, right) =>
  `<div class="row list"><div>${left}</div><div class="actions">${right}</div></div>`
const quotaBadge = p => p.limit_bytes > 0 && p.used_bytes > p.limit_bytes
  ? '<span class="badge warning">已超限</span>' : ''
const badge = status => `<span class="badge ${status}">${states[status]}</span>`

let lastProject, current, projects, keys, selected, timer, generation = 0
const activity = activityMarker(fn => setTimeout(fn, 0))
let identity, blocked = false
const watcher = identityMonitor(
  (path, signal) => api(path, undefined, 'GET', signal),
  me => {
    if (identity && me.id !== identity.id) return location.replace('/admin/')
    renderIdentity(me)
    if ($('#id-account')) renderAccount()
  },
  e => suspend(e.status || 503)
)
for (const event of ['click', 'submit', 'change', 'keydown']) {
  document.addEventListener(event, activity.record, true)
}
const resume = () => {
  if (document.hidden || blocked) watcher.stop()
  else if (identity) watcher.start(true, !identity.debug)
}
document.addEventListener('visibilitychange', resume)
window.addEventListener('focus', resume)
window.addEventListener('pagehide', watcher.stop)
window.addEventListener('pageshow', e => { if (e.persisted) resume() })
function suspend(status) {
  if (blocked) return
  blocked = true
  watcher.stop()
  identity = null
  clearConsole()
  const [title, detail] = ({
    401: ['登录已失效','请重新使用 DN7 ID 登录。'],
    403: ['无管理权限','此账号当前没有分发站管理权限，请联系管理员。']
  })[status] || ['认证服务暂不可用','暂时无法核实管理员身份，请稍后重试。公开下载不受影响。']
  document.title = title + ' · DN7'
  main.innerHTML = `<section class="identity-error"><small>DN7 Distribution · ${status}</small>
    <h1>${title}</h1><p>${detail}</p><div class="actions"><a href="/">返回首页</a>
    ${status === 403 ? '' : '<a href="/admin/oidc/login">重新登录</a>'}</div></section>`
}
function avatar(me) {
  const name = me.nickname || me.username
  const image = me.picture ? `<img src="${escapeHtml(me.picture)}" alt="" referrerpolicy="no-referrer">` : ''
  return `<span class="avatar">${escapeHtml([...name][0]?.toUpperCase())}${image}</span>`
}
function renderIdentity(me) {
  const accessChanged = identity && canDelegate(identity) !== canDelegate(me)
  identity = me
  const name = me.nickname || me.username
  const label = 'DN7-ID ' + me.id
  $('#profile').setAttribute('aria-label', `${name}，${label}，DN7 ID 账号中心`)
  $('#profile').innerHTML = `${avatar(me)}
    <span><bdi>${escapeHtml(name)}</bdi><small>${escapeHtml(label)}</small></span>`
  $('#profile img')?.addEventListener('error', e => e.target.remove(), {once:true})
  $('#debug-mode').hidden = !me.debug
  const exit = me.debug ? '退出调试' : '全域退出'
  $('#logout').setAttribute('aria-label', exit)
  $('#logout').title = exit
  if (accessChanged && $('#settings')) {
    $('#access-card')?.remove()
    if (canDelegate(me)) accessSettings()
  }
}
function renderAccount() {
  const me = identity
  const links = me.debug
    ? `<p class="debug-notice">${icon('shield')}本地调试仅限系统管理员。退出调试不会影响正式登录。</p>`
    : `<div class="row list"><div><h3>个人资料</h3><p>在 DN7 ID 修改头像和昵称。</p></div>
        ${button('idLink','修改资料','','profile')}</div>
       <div class="row list"><div><h3>账号安全</h3><p>在 DN7 ID 管理登录方式和二次验证。</p></div>
        ${button('idLink','安全设置','','security')}</div>`
  $('#settings-body').innerHTML = `<section id="id-account">
    <div class="row"><div class="id-profile">${avatar(me)}
      <div><h2><bdi>${escapeHtml(me.nickname || me.username)}</bdi></h2>
        <p>DN7-ID <bdi>${escapeHtml(me.id)}</bdi></p></div></div>
      <span class="badge enabled">${me.is_system_admin ? '系统管理员' : '身份组授权'}</span></div>
    ${links}</section>`
  $('#id-account img')?.addEventListener('error', e => e.target.remove(), {once:true})
}

let catalog = {...catalogDefaults}
function notify(text) {
  clearTimeout(timer)
  const output = $('output')
  output.textContent = text
  output.hidden = false
  timer = setTimeout(() => { output.hidden = true }, 4200)
}
function error(e) {
  if (blocked) return
  if (dialog.open) dialog.querySelector('[role=alert]').textContent = e.message
  else notify(e.message)
}
async function api(path, data, method = data === undefined ? 'GET' : 'POST', signal) {
  if (blocked) throw Error('管理会话已暂停')
  const raw = data instanceof File
  const headers = { 'X-DN7-Admin': '1', 'Content-Type': raw ? 'application/octet-stream' : 'application/json' }
  if (activity.take(path)) headers['X-DN7-Activity'] = '1'
  const response = await fetch('/admin/api' + path, {
    method, headers, signal, redirect: 'error', referrerPolicy: 'strict-origin',
    body: raw ? data : JSON.stringify(data)
  })
  if (blocked) throw Error('管理会话已暂停')
  if (!response.ok) {
    if (response.status === 403 && path === '/settings/access') {
      // A former system administrator may still have access through a group.
      resume()
      throw Object.assign(Error('当前账号无权修改后台访问权限。'), {status: 403})
    }
    if ([401,403,503].includes(response.status)) {
      const e = Object.assign(Error('无法核实管理权限'), {status: response.status})
      if (!signal) suspend(e.status)
      throw e
    }
    if (response.status === 422 && path === '/settings/access') throw Error('身份组目录已变更，请点击“刷新身份组”后重新确认。')
    if (response.status===413 && path.endsWith('/storage')) throw Error('上限过低，无法在保留受保护版本和未完成批次的情况下满足此策略')
    if (response.status === 409 && method === 'DELETE' && path.startsWith('/projects/')) {
      throw Error('项目已变更，请刷新页面后重新确认。')
    }
    if (response.status===409 && path.endsWith('/storage')) throw Error('项目状态已变化，请重新预览删除清单')
    if (response.status === 409 && path.endsWith('/discard')) throw Error('批次状态已变更，请刷新版本记录')
    if (response.status === 409 && path === '/releases') {
      throw Error('版本号已占用。若有待发布批次，请刷新版本记录，确认无需续传后再丢弃。')
    }
    if (response.status === 422 && path === '/settings/proxy') {
      const reason = (await response.json().catch(()=>({}))).error
      const errors = {
        proxy_header:'请输入有效的请求头名称',proxy_network:'请填写 1–128 个有效的 IP 或 CIDR 网络地址，不能信任所有来源' }
      throw Error(errors[reason] || '请检查代理配置')
    }
    const messages = { 404: '记录不存在或项目已停用',
      409: '标识已占用、版本冲突或文件尚未传完', 413: '清单、文件或项目存储超限',
      422: '请检查输入格式、文件路径与内容', 429: '操作过于频繁，请稍后重试', 507: '存储空间不足' }
    throw Error(messages[response.status] || '请求失败 · HTTP ' + response.status)
  }
  return response.json()
}
function form(node, fn) {
  node.onsubmit = async e => {
    e.preventDefault()
    const submit = node.querySelector('[type=submit]')
    if (submit.disabled) return
    const feedback = node.querySelector('[role=alert]')
    if (feedback) feedback.textContent = ''
    submit.disabled = true
    try {
      const data = new FormData(node)
      await fn(Object.fromEntries(data), data)
    } catch (e) {
      if (feedback?.isConnected) feedback.textContent = e.message
      else error(e)
    } finally { submit.disabled = false }
  }
}
function close() { dialog.close(); dialog.replaceChildren() }
dialog.oncancel = e => {
  e.preventDefault()
  $('dialog [data-task=close]')?.click()
}
function modal(title, html, label, fn, destructive = false) {
  close()
  dialog.innerHTML = `<h2 id="dialog-title">${escapeHtml(title)}</h2><form>${html}
    <p role="alert" class="danger"></p><div class="actions">
    ${button('close', label ? '取消' : '关闭')}
    ${label ? `<button type="submit" class="${destructive ? 'destructive' : 'primary'}">${label}</button>` : ''}</div></form>`
  if (fn) form($('dialog form'), fn)
  else $('dialog form').onsubmit = e => e.preventDefault()
  const cancel = $('dialog [data-task=close]')
  cancel.onclick = close
  dialog.showModal()
  return cancel
}
function clearConsole() {
  trends.disconnect()
  generation++
  document.title = '管理员登录 · DN7'
  $('output').hidden = true
  close()
  selected = projects = keys = current = null
  lastProject = ''
  $('#debug-mode').hidden = true
  catalog = {...catalogDefaults}
  document.body.classList.remove('signed-in')
  $('nav').hidden = $('#identity').hidden = true
  $('#profile').replaceChildren()
  $('#profile').removeAttribute('aria-label')
  main.replaceChildren()
}
function enter(me) {
  if (me.mode !== 'dn7_id') return suspend(401)
  renderIdentity(me)
  if (!me.debug && !document.hidden) watcher.start(false)
  return restorePage()
}

// Restore navigation, list filters and chart controls only. Never save account or key fields.
function remember(tab, slug, replace = false) {
  const previous = history.state
  const same = previous?.tab === tab && previous.slug === slug
  const state = { tab, slug, lastProject, catalog:{...catalog}, periods:{...trends.selections} }
  if (replace || same) history.replaceState(state, '')
  else history.pushState(state, '')
  if (!same) window.scrollTo(0, 0)
}

function restorePage() {
  const state = history.state
  const tab = Object.hasOwn(titles, state?.tab) ? state.tab : 'overview'
  lastProject = state?.lastProject
  catalog = {...catalogDefaults,...state?.catalog}
  return show(tab, state?.slug, true)
}

window.addEventListener('popstate', () => {
  if (!identity) return
  close()
  restorePage().catch(error)
})

async function show(tab, slug, replace = false) {
  const id = ++generation
  const project = slug && encodeURIComponent(slug)
  const requests = {
    overview: ['/overview'],
    settings: slug === 'account' ? ['/me'] : ['/settings','/settings/proxy'],
    projects: project ? ['/projects','/releases?project='+project,'/projects/'+project+'/pointers'] : ['/projects'],
    keys: ['/projects','/keys']
  }
  const data = await Promise.all(requests[tab].map(p => api(p)))
  if (id !== generation) return
  trends.disconnect()
  current = tab
  document.body.classList.add('signed-in')
  $('nav').hidden = $('#identity').hidden = false
  for (const el of document.querySelectorAll('[data-tab]'))
    el.setAttribute('aria-current', el.dataset.tab === tab ? 'page' : 'false')

  if (tab === 'overview') {
    slug = undefined
    overview(data[0])
  } else if (tab === 'settings') {
    slug = slug === 'account' ? 'account' : undefined
    if (slug) renderIdentity(data[0])
    settings(data[0], !!slug, data[1])
  } else {
    projects = data[0]
    if (lastProject && !projects.some(p => p.slug === lastProject)) lastProject = undefined
    if (tab === 'keys') slug ||= lastProject
    selected = projects.find(p => p.slug === slug)
    if (tab === 'projects') {
      projectPage(data[1],data[2])
    } else {
      keys = data[1]
      selected ||= projects.find(p => p.enabled) || projects[0]
      keyPage()
    }
    slug = selected?.slug
    if (slug) lastProject = slug
  }
  document.title = $('main h1').textContent + ' · DN7 分发管理'
  remember(tab,slug,replace)
}
const tile = name => `<span class="tile ${name}">${icon(name)}</span>`
const outside = (url, text) => `<a class="outside" href="${escapeHtml(url)}" target="_blank" rel="noopener">${escapeHtml(text)}${icon('external')}</a>`

function overview(o) {
  const metrics = [
    ['projects','项目数',o.projects], ['files','文件数',o.files],
    ['download','下载次数',o.downloads, '完整文件下载次数'],
    ['network','独立下载 IP 数',o.unique_ips, '完整下载后按 IP 去重，间隔满 90 天再次下载会重新计数'],
    ['traffic','下载流量',size(o.traffic)]
  ]
  main.innerHTML = heading(titles.overview, `${outside('/','打开下载站')}
    <button type="button" data-task="reloadOverview" aria-label="刷新概览" title="刷新概览">${icon('refresh')}</button>`) +
    `<section class="metrics" aria-label="站点统计">${metrics.map(([symbol,label,value,info]) =>
      `<div class="metric metric-${symbol}" title="${info ? info + ' · 自 ' + date(o.counting_since) + ' 起' : label}"><p>${icon(symbol)}${label}</p><b>${value.toLocaleString('zh-CN')}</b></div>`).join('')}</section>
    <div class="dashboard"></div><section id="ranking"></section>`
  trends.mount($('.dashboard'), o.days)
  trends.ranking($('#ranking'), o)
}

function projectList() {
  const state = catalog
  main.innerHTML = heading(titles.projects,button('new','新建项目','primary')) + `<section class="catalog">
    <div class="section-head"><h2>全部项目 <span class="count" aria-live="polite"></span></h2>
      <div class="filters">
        <label class="search">${icon('search')}<input type="search" placeholder="搜索目录路径或描述" aria-label="搜索项目"></label>
        ${dropdown('aria-label="项目状态" id="filter-state"',`
          <option value="all">全部状态</option><option value="enabled">已启用</option><option value="disabled">已停用</option>`)}
        <div class="sort">${dropdown('aria-label="排序依据" id="order-by"',`
          <option value="name">描述</option><option value="updated">更新时间</option><option value="downloads">下载次数</option>`)}
          <button type="button" id="direction"></button></div>
      </div></div>
    <div class="project-line captions"><span>项目目录 / 描述</span><span>状态</span><span>版本数</span><span>下载次数</span>
      <span>更新时间</span><span>操作</span></div>
    <div class="results"></div>
    <div class="pagination">
      <div>${dropdown('id="page-size" aria-label="每页项目数"', pageSizes.map(n => `<option value="${n}">每页 ${n} 个</option>`).join(''))}
        <span aria-live="polite"></span></div>
      <div class="pages" role="group" aria-label="项目分页"></div>
    </div></section>`
  const search = $('.catalog input')
  const filter = $('#filter-state')
  const order = $('#order-by')
  const direction = $('#direction')
  const limit = $('#page-size')
  search.value = state.query
  filter.value = state.status
  order.value = state.order
  limit.value = state.pageSize
  function render() {
    const { page, pages, start, total, items:pageItems } = catalogPage(projects, state)
    state.page = page
    const desc = state.desc ? '降序' : '升序'
    direction.title = '当前按'+order.selectedOptions[0].textContent+desc+'，点击切换'
    direction.setAttribute('aria-label',state.desc ? '切换为升序' : '切换为降序')
    direction.innerHTML = icon(state.desc ? 'descending' : 'ascending')
    $('.catalog .count').textContent = total
    $('.catalog .captions').hidden = !total
    $('.results').innerHTML = pageItems.map(p => `<div class="project-line item">
      <div class="project-name">${tile('projects')}<div>${button('open',p.slug + '/','title',p.slug)} ${quotaBadge(p)}
        <p><bdi>${escapeHtml(p.name)}</bdi></p></div></div>
      ${badge(p.enabled ? 'enabled' : 'disabled')}
      <span class="versions">${p.versions}</span><span class="total-downloads">${p.downloads.toLocaleString('zh-CN')}</span>
      <time title="${date(p.last_update)}">${new Date(p.last_update*1000).toLocaleDateString('zh-CN')}</time>
      <div class="actions">${button('keyPage','Key','link',p.slug)}${button('open','管理','link',p.slug)}</div>
    </div>`).join('') || empty(projects.length ? '没有匹配的项目' : '暂无项目，创建项目后即可上传文件。')
    $('.pagination').hidden = !total
    $('.pagination [aria-live]').textContent = `${start+1}–${start+pageItems.length} / ${total}`
    const pageButton = (n,text,label) => `<button type="button" data-page="${n}" aria-label="${label}"
      ${n===state.page ? 'aria-current="page"' : ''} ${n<1 || n>pages ? 'disabled' : ''}>${text}</button>`
    const first = Math.max(1,Math.min(state.page-2,pages-4))
    $('.pages').innerHTML = pageButton(state.page-1,icon('back'),'上一页') +
      Array.from({length:Math.min(5,pages)},(_,i)=>pageButton(first+i,first+i,'第 '+(first+i)+' 页')).join('') +
      pageButton(state.page+1,icon('next'),'下一页')
  }
  function update(page=1) {
    state.page = page
    render()
    history.replaceState({...history.state,catalog:{...state}},'')
  }
  search.oninput = () => { state.query=search.value; update() }
  filter.onchange = () => { state.status=filter.value; update() }
  order.onchange = () => { state.order=order.value; state.desc=order.value !== 'name'; update() }
  direction.onclick = () => { state.desc=!state.desc; update() }
  limit.onchange = () => { state.pageSize=Number(limit.value); update() }
  $('.pages').onclick = e => {
    const b = e.target.closest('button')
    if (!b || b.disabled || b.hasAttribute('aria-current')) return
    update(Number(b.dataset.page))
    $('.catalog .section-head').scrollIntoView({block:'start'})
  }
  render()
}

const channelNames = {stable:'正式版',preview:'预览版',none:'未分类'}
function channelSelect(value='') {
  const options = Object.entries(channelNames).map(([k,v]) =>
    `<option value="${k}" ${value===k?'selected':''}>${v} · ${k}</option>`).join('')
  return `<label>版本分类${dropdown('name="channel"', (value ? '' : '<option value="">按版本号自动判断</option>') + options)}</label>`
}
function pointerCards(p,info) {
  return '<div class="pointer-grid">'+['latest','preview'].map(name=>{
    const {target,locked}=info[name]
    const warning=name==='preview' && locked && locked!==target
    const link='/'+p.slug+'/'+name+'/'
    return `<section><div class="row"><h2>${icon('box')} ${name} <span class="badge">${locked?'手动':'自动'}</span></h2>
      ${button('pointer','设置 '+name,'link',name)}</div>
      <strong>${escapeHtml(target || '暂无版本')}</strong>
      <p>${target && p.enabled ? outside(link,link) : link}</p>
      ${warning?`<p class="warning">锁定版本已落后于 latest，当前按 latest 生效</p><p>锁定于 ${escapeHtml(locked)}</p>`:''}</section>`
  }).join('')+'</div>'
}
function projectPage(versions,pointers) {
  const p = selected
  if (!p) return projectList()
  main.innerHTML = heading(p.slug, button('edit','编辑项目') + button('keyPage','管理 Key','',p.slug) +
      (p.enabled ? button('upload','手动发布','primary') : ''),button('back','项目','link')) +
    `<div class="project-meta"><bdi>${escapeHtml(p.name)}</bdi>${badge(p.enabled ? 'enabled' : 'disabled')}
      ${p.enabled ? outside('/'+p.slug+'/', '/'+p.slug+'/') : `<code>/${p.slug}/</code>`}</div>
    ${pointerCards(p,pointers)}
    <section class="row storage"><div><h2>项目存储 ${quotaBadge(p)}</h2><p>${size(p.used_bytes)} / ${p.limit_bytes?size(p.limit_bytes):'不限'} · ${p.policy==='auto'?'自动删除旧版本':'超限拒绝'}</p></div>
      ${p.limit_bytes?`<progress value="${p.used_bytes}" max="${p.limit_bytes}" aria-label="项目存储占用"></progress>`:''}
      ${button('storage','设置上限')}</section>
    <section class="versions-panel"><div class="section-head"><h2>版本记录 <span class="count">${versions.length}</span></h2></div>
      ${versions.map(r => row(`<div class="project-name">${tile('box')}<div>
        <b>${escapeHtml(r.version)}</b><p>${channelNames[r.channel]} · ${r.files} 个文件 · ${size(r.bytes)} · ${date(r.updated)}</p></div></div>`,
        badge(r.status) + (r.status==='published' ? button('classify','分类','',r.id)+button(r.keep?'unkeep':'keep',r.keep?'取消保留':'保留',r.keep?'primary':'',r.id) : '') + button('detail','文件','',r.id) +
        (r.status === 'pending' ? button('discard','丢弃批次','danger',r.id) :
          r.status === 'published' ? button('remove','下架删除','danger',r.id) : ''))
      ).join('') || empty('暂无版本')}</section>`
}
function editProject(p) {
  modal(p ? '编辑项目' : '新建项目', (p ? '' : field('slug','目录路径','','required maxlength=64 placeholder="例如 my-app" pattern="[a-z0-9][a-z0-9\\-]*" title="小写字母、数字和短横线，不能以短横线开头或结尾"')) +
    field('name','描述',p?.name) +
    (p ? `<label><input name="enabled" type="checkbox" ${p.enabled ? 'checked' : ''}> 启用项目</label><p>停用后隐藏目录和下载链接，暂停发布。</p>` : ''),
    p ? '保存项目' : '创建项目', async data => {
      if (p) await api('/projects/' + p.slug, { ...data, enabled: !!data.enabled },'PUT')
      else await api('/projects',data)
      close()
      await show(current === 'keys' ? 'keys' : 'projects',p?.slug || data.slug)
    })
  if (p) $('dialog .actions').insertAdjacentHTML('afterbegin',button('deleteProject','删除项目','danger',p.slug))
}
function deleteProject(p) {
  modal('确认删除项目', `<p class="target">${scope(p)}</p>
    <p class="danger">将永久删除此项目的所有版本、文件、待发布批次、版本指针、API Key 和项目下载统计。下载链接将立即失效。此操作不可恢复。</p>` +
    field('confirm',`请输入目录路径 <code>${escapeHtml(p.slug)}</code> 确认`,'','required autocomplete="off" autocapitalize="none" spellcheck="false"'),
    '确认删除', async ({confirm}) => {
      if (confirm !== p.slug || selected !== p) throw Error('目录路径与当前项目不匹配')
      cancel.disabled = input.readOnly = true
      try {
        await api('/projects/'+encodeURIComponent(p.slug),{confirm, created_id:p.created_id},'DELETE')
      } finally { cancel.disabled = input.readOnly = false }
      if (selected !== p) return
      close()
      selected = lastProject = keys = undefined
      await show('projects',undefined,true)
      notify('项目已删除')
    }, true)
  const input = $('dialog [name=confirm]')
  const cancel = $('dialog [data-task=close]')
  const submit = $('dialog [type=submit]')
  submit.disabled = true
  input.oninput = () => { submit.disabled = input.value !== p.slug }
}
const systems = {
  windows:'Windows', linux:'Linux', macos:'macOS', android:'Android', ios:'iOS', freebsd:'FreeBSD',
  openbsd:'OpenBSD', netbsd:'NetBSD', dragonfly:'DragonFly BSD', solaris:'Solaris', illumos:'illumos',
  aix:'AIX', haiku:'Haiku'
}
const architectures = ['x86_64','aarch64','x86','arm','riscv64','riscv32','loongarch64',
  'powerpc','powerpc64','s390x','mips','mips64','wasm32','wasm64','sparc64']
function platformFields(file = {}) {
  const select = (name, label, values) => {
    const value = file[name] === null ? 'none' : file[name] || 'auto'
    const options = [['auto','自动识别'],['none','清空'],...values].map(([key,text]) =>
      `<option value="${key}" ${key === value ? 'selected' : ''}>${text}</option>`).join('')
    return `<label>${label}${dropdown('name="'+name+'"',options)}</label>`
  }
  return `<div class="platform-fields">${select('os','系统',Object.entries(systems))}
    ${select('arch','架构',architectures.map(a => [a,a]))}</div>`
}
function platformData(os, arch) {
  const choice = value => value === 'auto' ? undefined : value === 'none' ? null : value
  return { os:choice(os), arch:choice(arch) }
}
function releaseFiles(r, focus) {
  const published = r.status === 'published'
  const directory = selected.enabled && published ? outside(r.url,'打开下载目录') : ''
  modal(r.version, directory + r.files.map((f,i) => `<div class="list">
    <div class="file-heading"><b id="file-${i}"><bdi>${escapeHtml(f.path)}</bdi></b>
      ${published ? `<button type="button" class="link" aria-describedby="file-${i}" data-edit-file="${i}">${icon('edit')}编辑</button>` : ''}</div>
    <p class="file-platform">系统 ${escapeHtml(systems[f.os] || '未指定')} · 架构 ${escapeHtml(f.arch || '未指定')}</p>
    <p>${size(f.bytes)} · ${f.ready ? '已接收' : '未存储'} · SHA-256</p><code>${escapeHtml(f.sha256)}</code></div>`).join(''))
  for (const edit of dialog.querySelectorAll('[data-edit-file]')) {
    const file = r.files[edit.dataset.editFile]
    edit.onclick = () => editPlatform(r,file)
    if (file.id === focus) edit.focus()
  }
}
function editPlatform(r,file) {
  const cancel = modal('编辑文件平台', `<p class="target"><bdi>${escapeHtml(file.path)}</bdi></p>
    ${platformFields(file)}<p>自动识别会按文件名重新判断，清空后该项留空。</p>`,
    '保存平台', async ({os,arch}) => {
      cancel.disabled = true
      try {
        const result = await api('/releases/'+r.id+'/files/'+file.id+'/platform',platformData(os,arch),'PUT')
        if (cancel.isConnected) releaseFiles(result,file.id)
      } finally { cancel.disabled = false }
    })
  cancel.onclick = () => releaseFiles(r,file.id)
}
const uploadPath = file => file.webkitRelativePath?.split('/').slice(1).join('/') || file.name
function uploadPlatforms() {
  const panel = $('#upload-platforms')
  const inputs = [...dialog.querySelectorAll('input[type=file]')]
  let initialized = false
  function update() {
    if (!panel.isConnected) return
    panel.hidden = !inputs.some(input => input.files.length)
    // Keep both lists aligned with FormData even if one source changes while collapsed.
    if (!initialized && !panel.open) return
    initialized = true
    for (const input of inputs) {
      const list = $('#'+input.name+'-platforms')
      if (list.childElementCount) continue
      list.innerHTML = Array.from(input.files, file => {
        const path = escapeHtml(uploadPath(file))
        return `<div class="list" role="group" aria-label="${path}"><bdi>${path}</bdi>${platformFields()}</div>`
      }).join('')
    }
  }
  panel.ontoggle = update
  for (const input of inputs) input.onchange = () => {
    $('#'+input.name+'-platforms').replaceChildren()
    update()
  }
}
async function upload() {
  const project = selected.slug
  modal('手动发布',`<p class="target">所属项目　${scope(selected)}</p>` + field('version','版本号，例如 v1.0.0') + channelSelect() +
    field('files','选择文件（可多选）','','type=file multiple') +
    field('folder','或选择目录（保留内部层级）','','type=file webkitdirectory multiple') +
    `<details id="upload-platforms" hidden><summary>系统与架构（选填）</summary>
      <p>默认按文件名自动识别，选择“清空”可留空。</p>
      <div id="files-platforms"></div><div id="folder-platforms"></div></details>
    <p id="progress">文件全部校验成功后才公开。重试时请保持版本、文件和平台设置一致。</p>`, '确认发布', async ({version,channel},data) => {
      const pending = [...data.getAll('files'), ...data.getAll('folder')].filter(f => f.name)
      if (!pending.length) throw Error('请选择文件或目录')
      if (!crypto.subtle) throw Error('手动发布需要 HTTPS 或本机回环地址')
      const progress = $('#progress')
      const files = [], blobs = new Map()
      const os = data.getAll('os'), arch = data.getAll('arch')
      for (const [i,f] of pending.entries()) {
        progress.textContent = '正在校验 · ' + f.name
        if (f.size > 512 * 1024 ** 2) throw Error('浏览器单文件上限 512 MiB，大文件请用 Action 或 API')
        const path = uploadPath(f)
        const digest = await crypto.subtle.digest('SHA-256', await f.arrayBuffer())
        const sha256 = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2,'0')).join('')
        files.push({ path, bytes: f.size, sha256, ...platformData(os[i],arch[i]) })
        blobs.set(path, f)
      }
      if (!progress.isConnected) return
      const batch = await api('/releases',{ project, version, files, channel:channel || undefined })
      const base = '/releases/' + batch.id
      for (const file of batch.files) {
        if (!progress.isConnected) return
        if (file.ready) continue
        progress.textContent = '正在上传 · ' + file.path
        await api(base + '/files/' + file.id, blobs.get(file.path),'PUT')
      }
      if (!progress.isConnected) return
      progress.textContent = '正在提交版本…'
      await api(base + '/publish',{})
      if (!progress.isConnected) return
      close()
      await show('projects', project)
    })
  uploadPlatforms()
}
function keyPage() {
  main.innerHTML = heading(titles.keys)
  if (!selected) {
    main.innerHTML += `<section class="placeholder"><span class="symbol">${icon('projects')}</span>
      <h2>先创建一个项目</h2><p>每把 Key 只属于一个项目。</p>${button('new','新建项目','primary')}</section>`
    return
  }
  main.insertAdjacentHTML('beforeend', `<div class="key-layout">
    <section class="picker" aria-labelledby="pick-title">
      <div class="picker-title"><h2 id="pick-title">选择项目</h2><span class="count">${projects.length}</span></div>
      <label class="search">${icon('search')}<input type="search" placeholder="搜索目录路径或描述" aria-label="搜索项目"></label>
      <div id="project-list">${projects.map(x => `<button data-task="selectProject" data-id="${x.slug}"
        aria-pressed="${x === selected}">${icon('projects')}<span><code>${escapeHtml(x.slug)}/</code><bdi>${escapeHtml(x.name)}</bdi>${x.enabled ? '' : '<small>已停用</small>'}</span>
        ${icon('check')}</button>`).join('')}
      <p hidden id="no-project">没有匹配的项目</p></div>
      ${button('new','新建项目','create-project')}
    </section>
    <div id="key-detail"></div>
    <section id="select-hint" class="placeholder" hidden><span class="symbol">${icon('projects')}</span>
      <h2>请选择项目</h2><p>选择搜索结果中的项目，或清空搜索返回当前项目。</p></section>
  </div>`)
  $('.search input').oninput = e => {
    const q = e.target.value.trim().toLocaleLowerCase()
    const options = document.querySelectorAll('#project-list button')
    for (const option of options) option.hidden = !option.textContent.toLocaleLowerCase().includes(q)
    $('#no-project').hidden = [...options].some(b => !b.hidden)
    const filtered = $('#project-list [aria-pressed=true]').hidden
    $('#key-detail').hidden = filtered
    $('#select-hint').hidden = !filtered
  }
  keyDetail()
  const active = $('#project-list [aria-pressed=true]')
  $('#project-list').scrollTop = active.offsetTop - 4
}

function selectProject(slug) {
  const project = projects.find(x => x.slug === slug)
  if (!project) return
  selected = project
  lastProject = slug
  remember('keys', slug)
  for (const el of document.querySelectorAll('#project-list button'))
    el.setAttribute('aria-pressed', String(el.dataset.id === slug))
  keyDetail()
}

function keyRow(k) {
  const state = k.status === 'active' && k.expires && k.expires * 1000 <= Date.now() ? 'expired' : k.status
  const permissions = k.permissions.split(',').map(p => `<span>${permissionNames[p]}</span>`).join('')
  return `<div class="key-row">
    <div class="key-meta">${icon('keys')}<b>${escapeHtml(k.name)}</b>${badge(state)}
      <code>${escapeHtml(k.prefix)}…</code></div>
    <div class="permissions">${permissions}</div>
    <div class="key-foot"><p>最近使用 ${k.used ? date(k.used) : '暂无'} · ${k.expires ? date(k.expires) + ' 到期' : '长期有效'}</p>
    ${state === 'revoked' ? '' : `<div class="actions">
      ${state === 'active' ? button('disable','禁用','',k.id) : state === 'disabled' ? button('enable','启用','',k.id) : ''}
      ${selected.enabled ? button('rotate','轮换','',k.id) : ''}${button('revoke','撤销','danger',k.id)}</div>`}
    </div></div>`
}

function keyDetail() {
  const p = selected
  lastProject = p.slug
  $('#key-detail').hidden = false
  $('#select-hint').hidden = true
  const list = keys.filter(k => k.project === p.slug)
  $('#key-detail').innerHTML = `<section class="key-panel">
    <div class="row"><div><h2>${scope(p)}</h2><p>项目密钥 · ${list.length} 把</p></div>
      ${p.enabled ? button('issue','新建 Key','primary') : badge('disabled')}</div>
    ${p.enabled ? '' : '<p class="warning">项目已停用，所有 Key 暂停使用。重新启用项目后可继续签发。</p>'}
    ${list.map(keyRow).join('') || `<div class="placeholder"><span class="symbol">${icon('keys')}</span>
       <h3>暂无 API Key</h3></div>`}
    </section>`
}
function issue(old) {
  const target = selected
  const project = target.slug
  const permissions = old?.permissions.split(',') || ['upload','publish']
  modal(old ? '轮换 Key' : '新建 Key', `<p class="target">所属项目　${scope(target)}</p>` + field('name','名称',old ? old.name + ' 2' : '') +
    field('expires','到期时间（本地时间，留空长期有效）','','type=datetime-local') +
    `<div class="grid">${Object.entries(permissionNames).map(([k,v]) =>
      `<label><input type="checkbox" name="permissions" value="${k}" ${permissions.includes(k) ? 'checked' : ''}> ${v}</label>`
    ).join('')}</div>
    <p>“修改版本分类”可调整本项目所有已发布版本，可能改变 latest 和 preview 的下载目标。</p>` + (old ? '<p>更新 GitHub Secret 并确认新 Key 可用后，请撤销旧 Key。</p>' : ''),
    '生成 Key', async ({name,expires},data) => {
      const selectedPermissions = data.getAll('permissions')
      const result = await api('/keys', { project, name, expires: expires ? Date.parse(expires) / 1000 : null,
        permissions: selectedPermissions })
      const canPublish = selectedPermissions.includes('upload') && selectedPermissions.includes('publish')
      const secretName = canPublish ? 'DN7_DISTRIBUTION_KEY' : selectedPermissions.includes('classify') ? 'DN7_CLASSIFY_KEY' : ''
      const hint = secretName ? `请存入仓库的 <code>${secretName}</code> Secret。` : '请妥善保存。'
      modal('请立即保存 Key', `<p class="target">所属项目　${scope(target)}</p><p>明文仅显示一次。${hint}</p>` +
        '<textarea rows="3" id="secret" aria-label="项目密钥" readonly></textarea>' +
        button('copy','复制 Key','','secret'))
      $('dialog [data-task=close]').textContent = '已保存'
      $('#secret').value = result.key
      await show('keys',project)
    })
}
function settings(s, account, proxy) {
  main.innerHTML = heading(titles.settings) + `<div class="settings-layout">
    <div class="tabs" role="group" aria-label="设置分类">
      <button data-task="site" aria-pressed="${!account}">${icon('settings')}站点设置</button>
      <button data-task="account" aria-pressed="${account}">${icon('user')}账号中心</button>
    </div><div id="settings-body"></div></div>`
  if (account) return renderAccount()
  const labels = {site:'下载站', proxy:'可信代理', limits:'下载限制', api_limits:'公开 API 限流'}
  const card = (id,symbol,body) => `<details id="${id}-card" ${id === 'site' ? 'open' : ''}>
    <summary>${icon(symbol)}<span>${labels[id]}</span><span class="card-status"></span>${icon('down')}</summary>
    <form method="post">${body}${errorBox}
      <div class="save"><button type="submit" class="primary">${icon('check')}保存${labels[id]}</button></div>
    </form></details>`
  const siteFields = `<div class="grid">${field('title','站点名称',s.title)}
    ${field('footer','页脚',s.footer,'')}
    ${field('logo','Logo 地址（留空使用默认图标）',s.logo,'type=url')}</div>`
  const limitField = (name,label,unit,min=0,max=1000000) =>
    `<label>${label}<span class="limit-field">
      <input name="${name}" value="${s[name]}" required type="number" min="${min}" max="${max}">
      <span>${unit}</span></span></label>`
  const limitFields = `<div class="grid limits">
    ${limitField('max_connections','全站并发（0 为不限）','个',0,10000)}
    ${limitField('mbps','全站带宽','Mbps')}
    ${limitField('per_ip','单 IP 并发','个',1,10000)}
    ${limitField('ip_mbps','单 IP 带宽','Mbps')}
    ${limitField('connection_mbps','单连接带宽','Mbps')}</div>`
  const apiFields = `<div class="grid api-limits">
    ${limitField('api_rps','全站速率','次/秒')}
    ${limitField('api_ip_rps','单 IP 速率','次/秒')}
    ${limitField('api_ip_burst','单 IP 突发容量','次',1)}</div>
    <small>版本查询与公钥请求共享限额。速率设为 0 表示不限。</small>`
  const proxyFields = `<div id="proxy-addresses">
    <div class="ip-head"><b>当前请求</b><button type="button" class="link">${icon('refresh')}重新检测</button></div>
    <div aria-live="polite" aria-atomic="true">
      <dl><div><dt>识别到的客户端 IP</dt><dd>—</dd></div><div><dt>直连 IP</dt><dd>—</dd></div></dl>
      <p>正在检测…</p>
    </div></div>
    <label class="proxy-toggle"><input type="checkbox" name="enabled">启用可信代理</label>
    <p class="proxy-note">检测使用已保存的配置。无法识别时使用直连 IP，下载站仍可访问。</p>
    <fieldset><div class="grid">
      <div><label>可信代理 IP 或网段<textarea name="trusted_proxies" rows="4" spellcheck="false"
        required placeholder="127.0.0.1&#10;::1&#10;192.168.1.0/24"></textarea></label>
        <small>每行一个 IPv4、IPv6 地址或 CIDR 网段。</small></div>
      <div><label>客户端 IP 请求头<select name="real_ip_header">
        <option>X-Real-IP</option><option>X-Forwarded-For</option><option>CF-Connecting-IP</option>
        <option value="custom">自定义请求头</option></select></label>
        <label class="custom-header">自定义请求头<input name="custom" maxlength="80" placeholder="例如 X-Client-IP"></label>
        <small class="proxy-help"></small></div>
    </div></fieldset>`
  $('#settings-body').insertAdjacentHTML('beforeend', `<div id="settings">
    ${card('site','external',siteFields)}
    ${card('proxy','network',proxyFields)}
    ${card('limits','download',limitFields)}
    ${card('api_limits','code',apiFields)}
  </div>`)
  const {api_ip_rps: ipRate, api_ip_burst: burst} = $('#api_limits-card form').elements
  const syncBurst = () => { burst.disabled = ipRate.valueAsNumber === 0 }
  ipRate.oninput = syncBurst
  syncBurst()
  const summary = () => {
    const rate = (value, unit) => value ? value+' '+unit : '不限速'
    $('#limits-card .card-status').textContent = '全站 '+rate(s.mbps,'Mbps')+' · 单 IP '+rate(s.ip_mbps,'Mbps')
    $('#api_limits-card .card-status').textContent = '全站 '+rate(s.api_rps,'次/秒')+' · 单 IP '+rate(s.api_ip_rps,'次/秒')
  }
  summary()
  for (const id of ['site','limits','api_limits']) {
    const node = $('#'+id+'-card form')
    form(node, async data => {
      if (id === 'api_limits' && burst.disabled) data.api_ip_burst = s.api_ip_burst
      if (id !== 'site') for (const k in data) data[k] = Number(data[k])
      await api('/settings',{card:id,...data},'PATCH')
      if (!node.isConnected) return
      Object.assign(s,data)
      if (id === 'api_limits' && burst.disabled) burst.value = s.api_ip_burst
      summary()
      notify(labels[id]+'已保存')
    })
  }
  proxyForm(proxy)
  if (canDelegate(identity)) accessSettings()
}

// Only production system administrators can request the group directory.
function accessSettings() {
  $('#settings').insertAdjacentHTML('beforeend', `<details id="access-card">
    <summary>${icon('shield')}<span>后台访问权限</span><span class="card-status">仅系统管理员可修改</span>${icon('down')}</summary>
    <div class="directory-state" role="status">正在从 DN7 ID 读取身份组…</div>
  </details>`)
  const card = $('#access-card')
  const edits = new Map()
  let pending = false
  async function loadGroups() {
    if (pending || !card.open || card.querySelector('form')) return
    pending = true
    const state = card.querySelector('.directory-state')
    state.hidden = false
    state.textContent = '正在从 DN7 ID 读取身份组…'
    try {
      const {items,groups,stale} = groupSelection(await api('/settings/access'), edits)
      if (!card.isConnected) return
      const options = items.map(({id,name,selected}) =>
        `<label class="group-option"><input type="checkbox" value="${escapeHtml(id)}" ${selected?'checked':''}>
         <bdi>${escapeHtml(name)}</bdi></label>`).join('')
      state.hidden = true
      card.insertAdjacentHTML('beforeend', `<form method="post">
        <p>系统管理员始终可以进入，只有他们能修改此设置。其他用户（包括 DN7-ID 管理员）须属于至少一个已选组。留空时仅系统管理员可进入。</p>
        ${stale ? `<p class="warning">有 ${stale} 个已授权组不在当前目录中，保存后将移除。</p>` : ''}
        <fieldset class="group-picker" aria-labelledby="group-label">
          <div class="row"><h3 id="group-label">允许访问的身份组</h3>
            <button type="button" class="refresh-groups">${icon('refresh')}刷新身份组</button></div>
          <label class="search">${icon('search')}<input type="search" aria-label="搜索身份组" placeholder="搜索身份组名称"></label>
          <div class="group-options">${options}<p class="empty" hidden>没有匹配的身份组</p></div>
        </fieldset>
        ${errorBox}<div class="save"><span role="status"></span>
          <button type="submit" class="primary">${icon('check')}保存访问权限</button></div>
      </form>`)
      const node = card.querySelector('form')
      const boxes = [...node.querySelectorAll('input[type=checkbox]')]
      const selectedIds = () => boxes.filter(el => el.checked).map(el => el.value)
      const count = n => n ? `系统管理员和 ${n} 个身份组` : '仅系统管理员'
      const summary = card.querySelector('.card-status')
      summary.textContent = count(groups.length)
      const update = () => { node.querySelector('[role=status]').textContent = count(selectedIds().length) }
      let baseline = new Set(groups)
      node.querySelector('.group-options').onchange = ({target}) => {
        if (target.checked === baseline.has(target.value)) edits.delete(target.value)
        else edits.set(target.value, target.checked)
        update()
      }
      node.querySelector('.refresh-groups').onclick = () => {
        node.remove()
        loadGroups()
      }
      update()
      const search = node.querySelector('input[type=search]')
      search.oninput = () => {
        const q = search.value.trim().toLocaleLowerCase()
        for (const box of boxes) box.parentElement.hidden = !box.parentElement.textContent.toLocaleLowerCase().includes(q)
        node.querySelector('.empty').hidden = boxes.some(box => !box.parentElement.hidden)
      }
      search.onkeydown = e => { if (e.key === 'Enter') e.preventDefault() }
      search.oninput()
      form(node, async () => {
        const groups = selectedIds()
        const picker = node.querySelector('fieldset')
        picker.disabled = true
        try {
          const saved = await api('/settings/access', {groups}, 'PUT')
          if (!node.isConnected) return
          edits.clear()
          baseline = new Set(saved.groups)
          summary.textContent = count(saved.groups.length)
          node.querySelector('.warning')?.remove()
          notify('后台访问权限已保存')
        } finally { picker.disabled = false }
      })
    } catch (err) {
      if (blocked || !state.isConnected) return
      state.textContent = err.message
      const retry = document.createElement('button')
      retry.textContent = '重试'
      retry.onclick = loadGroups
      state.append(retry)
    } finally { pending = false }
  }
  card.ontoggle = loadGroups
}


function proxyForm(proxy) {
  const card = $('#proxy-card')
  const node = card.querySelector('form')
  const {enabled, real_ip_header, custom, trusted_proxies} = node.elements
  const addresses = node.querySelector('#proxy-addresses')
  const [client,direct] = addresses.querySelectorAll('dd')
  const reason = addresses.querySelector('p')
  const refresh = addresses.querySelector('button')
  const sources = {
    disabled:'可信代理未启用', untrusted:'直连 IP 不在可信代理名单中',
    missing:'未收到代理请求头', invalid:'代理请求头格式无效',
    forwarded:'已采用代理请求头', unavailable:'代理配置暂不可用'
  }
  let request = 0
  async function inspect() {
    const id = ++request
    refresh.disabled = true
    reason.textContent = '正在检测…'
    reason.className = ''
    client.textContent = direct.textContent = '—'
    try {
      const result = await api('/settings/proxy/status')
      if (id !== request) return
      client.textContent = result.client_ip
      direct.textContent = result.direct_ip
      reason.textContent = sources[result.source] || '使用直连 IP'
      reason.className = result.source === 'forwarded' ? 'forwarded' : ''
    } catch (e) {
      if (id === request) reason.textContent = '检测失败，'+e.message
    } finally {
      if (id === request) refresh.disabled = false
    }
  }
  refresh.onclick = inspect
  card.ontoggle = () => { if (card.open) inspect() }
  function update() {
    node.querySelector('fieldset').disabled = !enabled.checked
    custom.required = real_ip_header.value === 'custom'
    custom.parentElement.hidden = !custom.required
    node.querySelector('.proxy-help').textContent = real_ip_header.value === 'X-Forwarded-For'
      ? '从右向左跳过可信代理，使用第一个不在名单中的 IP。'
      : '请让代理覆盖此请求头，仅传入一个客户端 IP。'
  }
  function load(values) {
    enabled.checked = values.enabled
    real_ip_header.value = values.real_ip_header
    if (!real_ip_header.value) real_ip_header.value='custom'
    custom.value = real_ip_header.value === 'custom' ? values.real_ip_header : ''
    trusted_proxies.value = values.trusted_proxies.join('\n')
    update()
  }
  function status() {
    card.querySelector('.card-status').innerHTML = proxy.enabled ? badge('enabled') : '<span class="badge">未启用</span>'
  }
  enabled.onchange = real_ip_header.onchange = update
  load(proxy)
  status()
  form(node, async () => {
    const values = enabled.checked ? {
      enabled: true,
      trusted_proxies: trusted_proxies.value.split(/[\n,，]/).map(v=>v.trim()).filter(Boolean),
      real_ip_header: real_ip_header.value === 'custom' ? custom.value.trim() : real_ip_header.value
    } : {...proxy,enabled:false}
    proxy = await api('/settings/proxy',values,'PUT')
    status()
    notify('可信代理已保存')
    if (card.isConnected && card.open) await inspect()
  })
}
async function action(task,id) {
  switch (task) {
    case 'new': return editProject()
    case 'keep': case 'unkeep': {
      const slug=selected.slug
      await api('/releases/'+id+'/keep',{keep:task==='keep'},'PUT')
      if(selected?.slug===slug) await show('projects',slug)
      return
    }
    case 'storage': {
      const p=selected, url='/projects/'+p.slug+'/storage'
      modal('项目存储',`<p>已占用 ${size(p.used_bytes)}，包含未完成批次声明的大小。</p>
        <label>存储上限（0 为不限）<span class="limit-field"><input name="limit" type="number" required min="0" step="any"
        value="${p.limit_bytes/1048576}"><span>MiB</span></span></label>
        <label>超限策略${dropdown('name="policy"',`<option value="reject">超限拒绝</option><option value="auto" ${p.policy==='auto'?'selected':''}>自动删除旧版本</option>`)}</label>
        <p>自动删除会保护指针目标、手动锁定和保留的版本，以及最近发布的一个版本。</p>`,
        '预览变更',async ({limit,policy})=>{
          const data={limit_bytes:Math.ceil(Number(limit)*1048576),policy}
          const {confirm,remove}=await api(url,data,'PUT')
          if(p!==selected || !dialog.open) return
          const over=policy==='reject' && data.limit_bytes>0 && p.used_bytes>data.limit_bytes
          modal('确认存储策略',`<p>${data.limit_bytes?size(data.limit_bytes):'不限'} · ${policy==='auto'?'自动删除旧版本':'超限拒绝'}</p>`+
            (over?'<p class="warning">当前用量已超限，现有文件保留。用量降至上限以内前将拒绝新发布。</p>':'')+
            (remove.length?`<p class="danger">将永久删除以下版本，版本号无法复用。</p>`+
            remove.map(v=>`<p class="target">${escapeHtml(v.version)} · ${size(v.bytes)}</p>`).join(''):'<p>本次不会删除版本。</p>'),
            remove.length?'确认删除并保存':'保存策略',async ()=>{
              await api(url,{...data,confirm},'PUT')
              close()
              await show('projects',p.slug)
            },Boolean(remove.length))
        })
      return
    }
    case 'pointer': {
      const p=selected
      const url='/projects/'+p.slug+'/pointers'
      const {choices,locked}=(await api(url))[id]
      if(p!==selected) return
      const options = choices.map(v=>`<option ${v===locked?'selected':''}>${escapeHtml(v)}</option>`).join('')
      modal('设置 '+id,`<label>指向版本${dropdown('name="version"', '<option value="">自动选择</option>'+options)}</label>
        <p>${id==='latest'?'仅正式版可选。':'可选正式版和预览版，实际生效版本不会低于 latest。'}仅列出符合 SemVer 的版本。</p>`,
        '保存指针',async ({version})=>{
          await api(url+'/'+id,{version:version||null},'PUT')
          close()
          await show('projects',p.slug)
        })
      return
    }
    case 'reloadOverview': return show('overview', undefined, true)
    case 'edit': return editProject(selected)
    case 'deleteProject':
      if (selected?.slug === id) deleteProject(selected)
      return
    case 'open': case 'back': return show('projects', id)
    case 'site': return show('settings')
    case 'account': return show('settings','account')
    case 'idLink': {
      const {url} = await api('/account-link', {section:id})
      location.assign(url)
      return
    }
    case 'selectProject': return selectProject(id)
    case 'keyPage': return show('keys',id)
    case 'issue': return issue()
    case 'rotate': return issue(keys.find(k => k.id === id))
    case 'copy': {
      const input = document.getElementById(id)
      try { await navigator.clipboard.writeText(input.value) }
      catch {
        input.select()
        throw Error('已选中，请手动复制')
      }
      if (dialog.open) $('dialog [role=alert]').textContent = '已复制'
      else notify('已复制')
      return
    }
    case 'revoke': {
      const key = keys.find(k => k.id === id && k.project === selected.slug)
      if (!key) return
      return modal('撤销 API Key', `<p class="target">${scope(selected)}</p>
        <p><b>${escapeHtml(key.name)}</b> · <code>${escapeHtml(key.prefix)}…</code></p>
        <p>撤销后，使用这把 Key 的自动发布任务将立即失效。此操作无法撤销。</p>`,
        '确认撤销', async () => {
          await api('/keys/' + id, {action:'revoke'})
          close()
          await show('keys',key.project)
        }, true)
    }
    case 'disable': case 'enable':
      await api('/keys/' + id, {action:task})
      if (current === 'keys') return show('keys',selected.slug)
      return
    case 'upload': return upload()
    case 'classify': case 'detail': case 'discard': case 'remove': {
      const page = generation
      const r = await api('/releases/' + id)
      if (page !== generation) return
      const path = '/' + r.project + '/' + r.version + '/'
      if (task === 'classify') {
        return modal('修改版本分类',`<p class="target">${escapeHtml(path)}</p>`+channelSelect(r.channel),'保存分类',async data=>{
          await api('/releases/'+id+'/channel',data,'PUT')
          close()
          await show('projects',r.project)
        })
      }
      if (task === 'discard') {
        if (r.status !== 'pending') return show('projects',r.project)
        return modal('丢弃待发布批次', `<p class="target"><code>${escapeHtml(path)}</code></p>
          <p>将清除本批次已上传的文件，立即释放版本号。正在上传的任务将无法继续。</p>`,
          '确认丢弃', async () => {
            await api('/releases/' + id + '/discard',{})
            close()
            await show('projects',r.project)
          }, true)
      }
      if (task === 'remove') {
        return modal('下架并删除版本', `<p class="target"><code>${escapeHtml(path)}</code></p>
          <p>此版本包含 ${r.files.length} 个文件。确认后，下载链接将立即失效，版本号无法复用。</p>`,
          '确认下架删除', async () => {
            await api('/releases/' + id,undefined,'DELETE')
            close()
            await show('projects',r.project)
          }, true)
      }
      return releaseFiles(r)
    }
  }
}
document.addEventListener('click', e => {
  const b = e.target.closest('button')
  if (b?.dataset.tab) show(b.dataset.tab).catch(error)
  if (b?.dataset.task) action(b.dataset.task,b.dataset.id).catch(error)
})
const exitSheet = $('#logout-sheet')
const exitBody = $('#logout-content')
const exitCancel = $('#logout-cancel')
const exitProceed = $('#logout-proceed')
let exiting
function finishExit(url) {
  blocked = true
  watcher.stop()
  exitSheet.close()
  clearConsole()
  history.replaceState(null,'')
  location.replace(url)
}
function cancelExit() {
  if (exitCancel.disabled) return
  exiting?.abort()
  exiting = null
  exitSheet.close()
  exitBody.replaceChildren()
  if (!blocked) resume()
}
exitSheet.oncancel = e => { e.preventDefault(); cancelExit() }
exitCancel.onclick = cancelExit
function exitPrompt(message, label, proceed) {
  exitBody.textContent = message
  exitCancel.hidden = exitProceed.hidden = false
  exitProceed.textContent = label
  exitProceed.onclick = proceed
  exitCancel.focus()
}
async function standaloneExit() {
  exitProceed.disabled = exitCancel.disabled = true
  try {
    const result = await api('/logout',{})
    finishExit(result.url)
  } catch (e) {
    exitSheet.close()
    error(e)
  } finally {
    exitProceed.disabled = exitCancel.disabled = false
  }
}
$('#logout').onclick = async () => {
  if (!identity || blocked || exitSheet.open) return
  exitCancel.hidden = false
  exitBody.textContent = '正在连接 DN7 ID…'
  exitProceed.hidden = true
  exitSheet.showModal()
  if (identity.debug) {
    return exitPrompt('退出本地调试？正式环境的登录不受影响。','退出调试',standaloneExit)
  }
  const controller = exiting = new AbortController()
  const {signal} = controller
  try {
    const ticket = await api('/logout?mode=embed', {})
    if (signal.aborted) return
    if (ticket.url) {
      return exitPrompt('此站点需要在 DN7 ID 页面确认全域退出。', '前往 DN7 ID 确认', () => finishExit(ticket.url))
    }
    const receipt = await logoutReceipt(ticket, exitBody, signal, () => { exitCancel.hidden = true })
    if (signal.aborted) return
    if (!receipt) return cancelExit()
    watcher.stop()
    exitCancel.disabled = true
    exitBody.textContent = '正在完成全域退出…'
    const response = await fetch('/admin/oidc/logout/complete', {
      method:'POST', credentials:'same-origin', redirect:'error', referrerPolicy:'strict-origin',
      headers:{'Content-Type':'application/json'}, body:JSON.stringify(receipt), signal:AbortSignal.timeout(10000)
    })
    if (response.status !== 204) throw Object.assign(Error('未能核实退出结果'), {status:response.status})
    finishExit('/')
  } catch (e) {
    if (signal.aborted) return
    if (exitCancel.disabled || blocked) {
      exitSheet.close()
      suspend(e.status || 503)
    } else {
      exitPrompt(e.message || '无法加载退出确认。', '前往 DN7 ID 确认', standaloneExit)
    }
  }
}
api('/me').then(enter).catch(e => {
  if (!identity) suspend(e.status || 503)
  else error(e)
})
