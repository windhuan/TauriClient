(function (env) {
  const isTop = window.top === window
  const report = (e) => console.error('[WebClient]', e)

  // ---- 快捷键 ----

  // 用 code 判断字母键，非拉丁键盘布局下 key 不是字母。
  function actionOf(e) {
    if (!e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
      if (e.code === 'F11') return 'fullscreen'
      if (e.code === 'Escape') return 'escape'
      if (e.code === 'F12') return 'ignore'
    }
    if (!e.ctrlKey) return
    if (e.altKey && e.shiftKey && e.code === 'F12') return 'devtools'
    if (e.altKey) return
    // 浏览器内核自带的开发者工具快捷键，只保留上面的组合键。
    if (e.shiftKey) return ['KeyI', 'KeyJ', 'KeyC'].includes(e.code) ? 'ignore' : undefined
    if (e.code === 'KeyP') return 'settings'
    if (e.code === 'KeyF' && env.find) return 'find'
  }

  let run = (action) => window.top.postMessage({ __webclientAction: action }, '*')

  window.addEventListener(
    'keydown',
    (e) => {
      const action = actionOf(e)
      if (!action) return
      // Esc 仍要留给网页，例如关闭弹窗。
      if (action !== 'escape') {
        e.preventDefault()
        e.stopImmediatePropagation()
      }
      if (!e.repeat && action !== 'ignore') run(action)
    },
    true
  )

  if (!isTop) return

  const client = window.__WEBCLIENT__
  const invoke = (cmd, args) => client.invoke(cmd, args)
  let fullscreen = env.fullscreen
  let escapes = 0
  let lastEscape = -Infinity

  function setFullscreen(on) {
    fullscreen = on
    invoke('set_fullscreen', { on }).catch(report)
    return true
  }

  const actions = {
    fullscreen: () => setFullscreen(!fullscreen),
    settings: () => invoke('open_settings').catch(report),
    devtools: () => invoke('open_devtools').catch(report),
    find: () => invoke('open_find').catch(report),
    escape() {
      const now = performance.now()
      escapes = now - lastEscape <= 1000 ? escapes + 1 : 1
      lastEscape = now
      if (escapes < 3) return
      escapes = 0
      if (fullscreen) setFullscreen(false)
    }
  }
  run = (action) => actions[action]()

  window.addEventListener(
    'message',
    (e) => {
      const action = e.data && e.data.__webclientAction
      if (typeof action !== 'string') return
      e.stopImmediatePropagation()
      if (Object.hasOwn(actions, action)) run(action)
    },
    true
  )

  // ---- 供客户端推送状态 ----

  client.setFullscreen = (on) => (fullscreen = on)

  // 页面窗口的标识以 main- 开头，其余是网页打开的子窗口。
  const isRoot = () => client.label.startsWith('main-')

  // 页面窗口调用 window.close() 时，与点击关闭按钮一样处理。
  const close = window.close
  window.close = () => {
    if (isRoot() && !window.opener) invoke('close_client').catch(report)
    else close.call(window)
  }

  // ---- window.ipcRenderer ----

  const sync = {
    isFullScreen: () => fullscreen,
    launchFullScreen: () => setFullscreen(true),
    exitFullScreen: () => setFullscreen(false)
  }

  // 客户端不再发送事件，监听接口只为兼容旧网页而保留。
  const ignore = function () {
    return this
  }

  window.ipcRenderer = {
    sendSync(channel) {
      if (Object.hasOwn(sync, channel)) return sync[channel]()
      throw new Error(`WebClient: unsupported channel "${channel}"`)
    },
    on: ignore,
    once: ignore,
    addListener: ignore,
    off: ignore,
    removeListener: ignore,
    removeAllListeners: ignore
  }

  document.addEventListener('DOMContentLoaded', () => {
    // 初始值可能已过期：全屏状态会在页面跳转期间变化。
    invoke('is_fullscreen').then((on) => (fullscreen = on), () => {})
    if (isRoot()) window._allowRequestSerialPortInfo = true
    // 子窗口的真实标识由客户端在页面开始加载时告知，稍等再读取。
    if (window.name === 'modal') setTimeout(() => invoke('make_modal').catch(report))
  })
})
