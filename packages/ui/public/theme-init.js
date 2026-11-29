(function () {
  try {
    var saved = JSON.parse(localStorage.getItem('symbio.appearance') || '{}')
    var mode = saved.theme || 'light'
    var dark =
      mode === 'dark' ||
      (mode === 'auto' && window.matchMedia('(prefers-color-scheme: dark)').matches)
    document.documentElement.setAttribute('data-theme', dark ? 'dark' : 'light')
  } catch (e) {
    document.documentElement.setAttribute('data-theme', 'light')
  }
})()
