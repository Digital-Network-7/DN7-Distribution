'use strict'

// Day numbers already represent the station's calendar (UTC+8).
const trends = (() => {
  const periods = [7,14,30]
  const panels = [
    { id:'download', title:'下载次数', series:[
      { name:'每日下载', key:'downloads', color:'var(--downloads)' },
      { name:'独立下载 IP 数', key:'unique_ips', color:'var(--ips)' }
    ] },
    { id:'traffic', title:'下载流量', series:[
      { name:'每日下载流量', key:'traffic', color:'var(--traffic)' }
    ] }
  ]
  const date = day => new Date(day * 86400000).toISOString().slice(0,10)
  const shortDate = day => date(day).slice(5).replace('-', '/')
  const format = (v,key) => v == null ? '暂无记录' : key === 'traffic' ? size(v) : v.toLocaleString('zh-CN')
  const observers = []
  const selections = {}
  function disconnect() {
    for (const observer of observers) observer.disconnect()
    observers.length = 0
  }
  const rangeButtons = title => `<div role="group" aria-label="${title}时间范围">${periods.map(n =>
          `<button type="button" data-days="${n}">${n}天</button>`).join('')}</div>`
  function mount(container, days) {
    for (const panel of panels) {
      const { id, title, series } = panel
      const root = document.createElement('section')
      root.id = id + '-chart'
      root.className = 'chart'
      root.innerHTML = `<div class="chart-head"><h2>${title}</h2>
        ${rangeButtons(title)}</div>
        <div class="chart-meta"><strong class="period-total"></strong><div class="legend">${series.map(line => `<span>${line.name}</span>`).join('')}</div></div>
        <div class="plot" tabindex="0" role="group" aria-label="${title}，按左右方向键查看每日数据"></div>
        <span class="sr-only" aria-live="polite"></span>
        <div class="sr-only"><table><caption>${title}（北京时间）</caption>
          <thead><tr><th>日期</th>${series.map(line => `<th>${line.name}</th>`).join('')}</tr></thead>
          <tbody></tbody></table></div>`
      container.append(root)
      const plot = root.querySelector('.plot')
      let data
      function select(daysCount) {
        selections[id] = daysCount
        data = days.slice(-daysCount)
        const sum = data.reduce((total,day) => total + (day[series[0].key] ?? 0),0)
        root.querySelector('.period-total').textContent = format(sum,series[0].key)
        for (const b of root.querySelectorAll('button'))
          b.setAttribute('aria-pressed', String(Number(b.dataset.days) === daysCount))
        root.querySelector('tbody').innerHTML = data.map(d =>
          `<tr><th>${date(d.day)}</th>${series.map(s => `<td>${format(d[s.key],s.key)}</td>`).join('')}</tr>`
        ).join('')
        draw(plot, panel, data)
      }
      root.querySelector('[role=group]').onclick = e => {
        if (!e.target.dataset.days) return
        select(Number(e.target.dataset.days))
        history.replaceState({...history.state, periods:{...selections}},'')
      }
      const saved = history.state?.periods?.[id]
      select(periods.includes(saved) ? saved : selections[id] || 7)
      const observer = new ResizeObserver(() => draw(plot, panel, data))
      observers.push(observer)
      observer.observe(plot)
    }
  }

  // Interpolate with slope-limited tangents. Extrema stay on measured days.
  function curve(points) {
    const deltas = points.slice(1).map(([,y],i) => y-points[i][1])
    const slope = i => {
      const a = deltas[i-1], b = deltas[i]
      if (!i) return b
      if (i === deltas.length) return a
      return a*b > 0 ? 2*a*b/(a+b) : 0
    }
    return points.reduce((path,[x,y],i) => {
      if (!i) return `M${x},${y}`
      const [px,py] = points[i-1], step = (x-px)/3
      return path+` C${px+step},${py+slope(i-1)/3} ${x-step},${y-slope(i)/3} ${x},${y}`
    },'')
  }

  function draw(plot, {id,series}, data) {
    const width = plot.clientWidth
    if (!width) return
    const n = data.length
    const max = Math.max(1,...data.flatMap(d => series.map(s => d[s.key] || 0)))
    const unit = id === 'traffic' ? Math.min(4, Math.floor(Math.log2(max) / 10)) : 0
    const divisor = 1024 ** unit
    const raw = max / divisor / 4
    const power = 10 ** Math.floor(Math.log10(raw))
    const nice = [1,2,2.5,5,10].find(k => k * power >= raw) * power
    const step = id === 'traffic' && unit ? nice : Math.ceil(nice)
    const suffix = id === 'traffic' ? ' ' + ['B','KiB','MiB','GiB','TiB'][unit] : ''
    const label = tick => (tick * step).toLocaleString('zh-CN',{maximumFractionDigits:2}) + (tick ? suffix : '')
    const left = Math.max(26,...[1,2,3,4].map(t => label(t).length * 7 + 8))
    const right = width - 21, top = 14, bottom = 184
    const x = i => left + (right-left) * i / (n-1)
    const y = v => bottom - (bottom-top) * v / (4*step*divisor)
    const minGap = Math.ceil(46 * (n-1) / (right-left))
    const ticks = Math.max(1,Math.floor((n-1)/minGap))
    const start = data.findIndex(d => d.downloads !== null)
    let svg = ''
    for (let i=0;i<=4;i++) {
      const h = y(i*step*divisor)
      svg += `<line x1="${left}" y1="${h}" x2="${right}" y2="${h}" class="guide"/>
        <text x="${left-8}" y="${h+4}" text-anchor="end">${label(i)}</text>`
    }
    for (let i=0;i<=ticks;i++) {
      const j = Math.round(i*(n-1)/ticks)
      svg += `<text x="${x(j)}" y="210" text-anchor="middle">${shortDate(data[j].day)}</text>`
    }
    if (start > 0 && x(start)-left > 124)
      svg += `<text x="${(left+x(start))/2}" y="79" text-anchor="middle">${shortDate(data[start].day)} 开始统计</text>`
    if (start >= 0) series.forEach(({key,color}, index) => {
      const points = data.slice(start).map((d,i) => [x(start+i),y(d[key])])
      const path = curve(points)
      if (index === 0 && points.length > 1) {
        svg += `<defs><linearGradient id="${id}-fill" x1="0" x2="0" y1="0" y2="1">
          <stop stop-color="${color}" stop-opacity=".21"/><stop offset="1" stop-color="${color}" stop-opacity=".01"/>
          </linearGradient></defs><path d="${path} L${right},${bottom} L${x(start)},${bottom} Z" fill="url(#${id}-fill)" stroke="none"/>`
      }
      svg += `<path class="series" stroke="${color}" stroke-width="${index ? 2 : 2.6}" stroke-linecap="round" d="${path}"/>`
      points.forEach(([cx,cy], i) => {
        if (n > 7 && points.length > 2 && i !== points.length-1) return
        const overlap = series.length === 2 && data[start+i].downloads === data[start+i].unique_ips
        svg += `<circle cx="${cx}" cy="${cy}" r="${overlap && !index ? 5 : 3}" stroke="${color}" fill="var(--panel)" stroke-width="2"/>`
      })
    })
    plot.innerHTML = `<svg viewBox="0 0 ${width} 220" aria-hidden="true">${svg}<g class="cursor"></g></svg>`
    const cursor = plot.querySelector('.cursor')
    let active = n-1
    function inspect(i) {
      active = Math.max(0,Math.min(n-1,i))
      const d = data[active]
      const w = Math.min(width-4,191)
      const dx = Math.max(1,Math.min(width-w-1,x(active) + (x(active) < width/2 ? 10 : -w-10)))
      cursor.innerHTML = `<line class="crosshair" x1="${x(active)}" y1="${top}" x2="${x(active)}" y2="${bottom}"/>
        <g transform="translate(${dx},6)"><rect width="${w}" height="${35+23*series.length}" rx="8"/>
        <text x="12" y="21">${date(d.day)}</text>${series.map(({key,name,color},j) =>
          `<circle cx="14" cy="${40+23*j}" r="3.5" fill="${color}"/>
           <text x="24" y="${44+23*j}">${name}</text>
           <text x="${w-12}" text-anchor="end" y="${44+23*j}">${format(d[key],key)}</text>`).join('')}</g>`
      plot.nextElementSibling.textContent = date(d.day) + series.map(s => ' ' + s.name + ' ' + format(d[s.key],s.key)).join('')
    }
    if (document.activeElement === plot) inspect(active)
    function point(e) {
      const offset = e.clientX - plot.getBoundingClientRect().left
      inspect(Math.round((offset-left)*(n-1)/(right-left)))
    }
    plot.onpointerdown = plot.onpointermove = point
    plot.onpointerleave = e => { if (e.pointerType !== 'touch') cursor.replaceChildren() }
    plot.onfocus = () => inspect(active)
    plot.onblur = () => cursor.replaceChildren()
    plot.onkeydown = e => {
      if (e.key === 'Escape') cursor.replaceChildren()
      if (!['ArrowLeft','ArrowRight'].includes(e.key)) return
      e.preventDefault()
      inspect(active + (e.key === 'ArrowRight' ? 1 : -1))
    }
  }
  function sparkline(values, metric) {
    const max = Math.max(1,...values)
    const y = v => 23 - v * 21 / max
    const points = values.map((v,i) => [1 + i * 105 / Math.max(1,values.length-1), y(v)])
    const [cx,cy] = points.at(-1)
    const label = values.map(v => format(v,metric)).join('、')
    return `<svg class="spark" viewBox="0 0 110 26" role="img" aria-label="每日数据 ${label}">
      <title>${label}</title><polyline points="${points.join(' ')}"/><circle cx="${cx}" cy="${cy}" r="2"/></svg>`
  }

  function ranking(root, o) {
    const saved = history.state?.periods || selections
    selections.rank = periods.includes(saved.rank) ? saved.rank : 7
    selections.order = saved.order === 'traffic' ? 'traffic' : 'downloads'
    root.innerHTML = `<div class="chart-head">
      <h2>热门项目 <span class="count">Top 5</span></h2>
      <div class="rank-options"><select aria-label="排名依据">
        <option value="downloads">按下载次数</option><option value="traffic">按下载流量</option>
      </select>${rangeButtons('热门项目')}</div></div>
      <div class="ranking-body" aria-live="polite"></div>`
    const order = root.querySelector('select')
    order.value = selections.order
    function render() {
      const { rank, order:metric } = selections
      for (const b of root.querySelectorAll('[data-days]'))
        b.setAttribute('aria-pressed',String(Number(b.dataset.days) === rank))
      const days = o.days.slice(-rank).filter(d => d.downloads !== null)
      const total = days.reduce((n,d) => n + d.project_downloads,0)
      const rows = new Map()
      for (const d of o.project_days) {
        if (!days.length || d.day < days[0].day) continue
        if (!rows.has(d.project)) rows.set(d.project, {
          name:d.name, slug:d.project, downloads:0, traffic:0, series:Array(days.length).fill(0)
        })
        const item = rows.get(d.project)
        item.downloads += d.downloads
        item.traffic += d.traffic
        item.series[d.day-days[0].day] = d[metric]
      }
      // The API returns slug order, the tie breaker for both metrics.
      const top = [...rows.values()].filter(r => r[metric] > 0).sort((a,b) => b[metric]-a[metric]).slice(0,5)
      const body = root.querySelector('.ranking-body')
      if (!top.length) {
        body.innerHTML = empty('所选时段暂无' + (metric === 'traffic' ? '下载流量' : '完整下载记录'))
        return
      }
      body.innerHTML = `<div class="rank-line rank-head"><span>#</span><span>项目</span><span>下载次数</span>
        <span title="占同期已归属项目的下载次数">下载占比</span><span>下载流量</span>
        <span>${metric === 'traffic' ? '流量' : '下载'}趋势</span></div>` +
        top.map((p,i) => {
          const ratio = total ? p.downloads / total : 0
          const share = !total ? '—' : ratio > 0 && ratio < .001 ? '<0.1%' :
            ratio.toLocaleString('zh-CN',{style:'percent',maximumFractionDigits:1})
          return `<div class="rank-line rank-item">
            <b class="position">${i+1}</b><div class="rank-project">
            ${button('open',p.name,'title',p.slug)} <code>/${escapeHtml(p.slug)}/</code></div>
            <span class="rank-number">${format(p.downloads,'downloads')}</span>
            <span class="rank-share"><svg aria-hidden="true" viewBox="0 0 100 6" preserveAspectRatio="none">
              <rect width="100" height="6" rx="3"/><rect width="${100*ratio}" height="6" rx="3"/></svg>${escapeHtml(share)}</span>
            <span class="rank-bytes">${size(p.traffic)}</span>${sparkline(p.series,metric)}</div>`
        }).join('') +
        (days.length < rank ? `<small>统计始于 ${date(days[0].day)}，占比按同期已归属项目的下载次数计算。</small>` : '')
    }
    function change() {
      history.replaceState({...history.state,periods:{...selections}},'')
      render()
    }
    order.onchange = () => { selections.order = order.value; change() }
    root.querySelector('[role=group]').onclick = e => {
      if (!e.target.dataset.days) return
      selections.rank = Number(e.target.dataset.days)
      change()
    }
    render()
  }

  return { mount, disconnect, selections, ranking }
})()
