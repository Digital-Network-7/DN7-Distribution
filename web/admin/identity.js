'use strict'

// Only the first foreground request in the same trusted event dispatch counts.
function activityMarker(later = queueMicrotask) {
  let pending = false
  return {
    record(event) {
      if (!event.isTrusted) return
      pending = true
      later(() => { pending = false })
    },
    take(path) {
      if (!pending || path === '/me' || path === '/changes') return false
      pending = false
      return true
    }
  }
}

// One outstanding wait per visible page. Resuming also covers missed messages.
function identityMonitor(read, refresh, failed) {
  let active
  function stop() {
    active?.abort()
    active = undefined
  }
  async function start(recheck, watch = true) {
    stop()
    active = new AbortController()
    const {signal} = active
    try {
      while (!signal.aborted) {
        if (recheck) {
          const profile = await read('/me', signal)
          if (signal.aborted) return
          refresh(profile)
          if (signal.aborted) return
        }
        if (!watch) return
        const result = await read('/changes', signal)
        recheck = result.changed
      }
    } catch (err) {
      if (!signal.aborted) failed(err)
    }
  }
  return {start, stop}
}

function canDelegate(me) {
  return me?.is_system_admin === true && me.debug === false
}

function groupSelection({items, groups}, edits = new Map()) {
  const chosen = new Set(groups)
  const available = new Set(items.map(item => item.id))
  const stale = groups.filter(id => !available.has(id)).length
  const options = items.map(({id,name}) => ({id, name, selected:edits.get(id) ?? chosen.has(id)}))
  return { items:options, groups, stale }
}

// Keep third-party scripts out of the authenticated console. The DN7 ID
// frame owns the confirmation button. Its parent sends only the handshake.
function logoutReceipt(ticket, host, signal, onReady) {
  return new Promise((resolve, reject) => {
    const issuer = 'https://id.dn7.cn'
    const opaque = s => typeof s === 'string' && /^[A-Za-z0-9_-]{43}$/.test(s)
    const {request} = ticket
    const failed = Error('无法打开 DN7 ID 确认窗口，请重试。')
    if (signal.aborted) return resolve(null)
    if (ticket.origin !== location.origin || ticket.action !== 'logout' || !opaque(request) ||
        ticket.frame !== issuer + '/embed/logout?request=' + request) return reject(failed)
    const frame = document.createElement('iframe')
    frame.title = 'DN7 ID 全域退出确认'
    frame.src = ticket.frame
    frame.referrerPolicy = 'no-referrer'
    frame.height = '392'
    let ready = false, retry, closed = false
    let timer = setTimeout(() => finish(failed), 15000)
    const cancel = () => finish(null)
    function finish(result) {
      if (closed) return
      closed = true
      clearInterval(retry)
      clearTimeout(timer)
      signal.removeEventListener('abort', cancel)
      window.removeEventListener('message', receive)
      frame.remove()
      if (result instanceof Error) reject(result)
      else resolve(result)
    }
    function receive(event) {
      const data = event.data
      if (event.origin !== issuer || !event.source || event.source !== frame.contentWindow ||
          data?.request !== request) return
      if (!ready) {
        if (data.type !== 'dn7:ready') return
        ready = true
        clearInterval(retry)
        clearTimeout(timer)
        timer = setTimeout(() => finish(Error('退出确认已过期，请重新操作。')), 300000)
        onReady?.()
        frame.focus?.()
        return
      }
      switch (data.type) {
        case 'dn7:resize':
          if (Number.isInteger(data.height) && data.height > 0 && data.height <= 4096)
            frame.height = String(data.height)
          break
        case 'dn7:cancel': cancel(); break
        case 'dn7:denied': finish(Error('DN7 ID 登录状态已变更，请重新核实账号。')); break
        case 'dn7:fallback': finish(failed); break
        case 'dn7:complete':
          if (opaque(data.receipt)) finish({request, receipt:data.receipt})
      }
    }
    const init = () => frame.contentWindow?.postMessage({type:'dn7:init', request}, issuer)
    frame.addEventListener('load', () => {
      if (ready || closed) return
      clearInterval(retry)
      retry = setInterval(init, 500)
      init()
    })
    frame.addEventListener('error', () => finish(failed))
    window.addEventListener('message', receive)
    signal.addEventListener('abort', cancel)
    host.replaceChildren(frame)
  })
}

if (typeof module !== 'undefined') module.exports = {activityMarker, identityMonitor, canDelegate, groupSelection, logoutReceipt}
