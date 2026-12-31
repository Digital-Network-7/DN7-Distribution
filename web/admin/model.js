'use strict'

const pageSizes = [5, 10, 20, 50]
const catalogDefaults = { query:'', status:'all', order:'updated', desc:true, pageSize:5, page:1 }
const projectNames = new Intl.Collator('zh-CN', { numeric:true, sensitivity:'base' })

function catalogPage(projects, state) {
  const q = state.query.trim().toLocaleLowerCase()
  const list = projects.filter(p => (state.status === 'all' || !!p.enabled === (state.status === 'enabled')) &&
    (p.name+' /'+p.slug+'/').toLocaleLowerCase().includes(q))
  list.sort((a,b) => {
    const byName = projectNames.compare(a.name,b.name)
    const diff = state.order === 'name' ? byName : state.order === 'updated' ?
      a.last_update-b.last_update : a.downloads-b.downloads
    return (state.desc ? -diff : diff) || byName || projectNames.compare(a.slug,b.slug)
  })
  const size = pageSizes.includes(state.pageSize) ? state.pageSize : catalogDefaults.pageSize
  const pages = Math.max(1, Math.ceil(list.length/size))
  const page = Math.max(1, Math.min(state.page,pages))
  const start = (page-1)*size
  return {page, pages, start, items:list.slice(start,start+size), total:list.length}
}

if (typeof module !== 'undefined') module.exports = {catalogPage, catalogDefaults, pageSizes}
