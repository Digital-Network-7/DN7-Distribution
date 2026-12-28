const publish = require('../action/publish.cjs')
publish(process.env, async (url,init) => {
  const response = await fetch(url,init)
  if (url.endsWith('/manifest.json')) return new Response(await response.text()+' ')
  return response
}).catch(e => {
  if (e.message==='Manifest signature verification failed') process.exitCode = 1
})
