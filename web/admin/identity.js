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

if (typeof module !== 'undefined') module.exports = {activityMarker, identityMonitor, canDelegate, groupSelection}
