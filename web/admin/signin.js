// The guest page contains no console data. Identity challenges stay inside DN7 ID.
;(async () => {
  'use strict'
  const byId = id => document.getElementById(id)
  const dialog = byId('signin')
  const alternate = byId('alternate')
  const scheme = matchMedia('(prefers-color-scheme: dark)')
  const theme = () => ({
    '--dn7-accent': scheme.matches ? '#2465cd' : '#185dcc',
    '--dn7-surface': scheme.matches ? '#1b2533' : '#f5f7f9',
    '--dn7-text': scheme.matches ? '#e9eff9' : '#182131',
    '--dn7-radius': '8px', '--dn7-gap': '14px', '--dn7-font-size': '16px'
  })
  let leaving = false, changed = false, expired = false, submitted = false
  function go(path) {
    if (!leaving) {
      leaving = true
      location.replace(path)
    }
  }
  function feedback(title, detail) {
    byId('title').textContent = title
    byId('detail').textContent = detail
  }
  function fallback() {
    if (!submitted && !changed) go('/admin/oidc/login')
  }
  async function post(path, body) {
    const response = await fetch('/admin/oidc/browser/' + path, {
      method: 'POST', headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(body), credentials: 'same-origin', referrerPolicy: 'strict-origin',
      cache: 'no-store', redirect: 'error', signal: AbortSignal.timeout(15000)
    })
    if (response.status === 204) return {status: 'complete'}
    if (response.status === 403) return {error: 'access_denied'}
    if (response.status === 409) {
      changed = true
      return {error: 'interaction_required'}
    }
    if (response.status === 401) {
      expired = true
      return {error: 'login_required'}
    }
    if (!response.ok) throw new Error('DN7 ID unavailable')
    return response.json()
  }
  let result
  try {
    const client = window.DN7ID.create({
      container: byId('form'), theme: theme(), fallback,
      start: data => post('start', data),
      complete: ({request, receipt}) => {
        submitted = true
        return post('complete', {request, receipt})
      },
      onOpen() {
        feedback('使用 DN7 ID 登录', '请在登录窗口中完成身份验证。')
        dialog.showModal()
      },
      onClose() {
        if (dialog.open) dialog.close()
      }
    })
    const cancel = () => client.close()
    byId('cancel').addEventListener('click', cancel)
    dialog.addEventListener('cancel', e => { e.preventDefault(); cancel() })
    scheme.addEventListener('change', () => client.setTheme(theme()))
    window.addEventListener('pagehide', () => client.destroy(), {once: true})
    result = (await client.init({protected: true})).status
  } catch {
    if (!submitted) return fallback()
    result = 'failed'
  }
  if (leaving || result === 'fallback') return
  if (changed) {
    feedback('登录状态已变化', '其他页面已完成登录，请重新打开管理后台。')
    alternate.href = '/admin/'
    alternate.textContent = '打开管理后台'
  } else if (result === 'complete') {
    go('/admin/')
  } else if (result === 'access_denied') {
    feedback('无管理权限', '此账号当前没有分发站管理权限，请联系管理员。')
    alternate.hidden = true
  } else if (result === 'cancelled') {
    feedback('已取消登录', '你可以返回下载站，或前往 DN7 ID 重新登录。')
  } else if (expired || result === 'login_required' || result === 'interaction_required') {
    feedback('登录请求已失效', '请重新使用 DN7 ID 登录。')
  } else {
    feedback('认证服务暂不可用', '请稍后重试。公开下载不受影响。')
  }
})()
