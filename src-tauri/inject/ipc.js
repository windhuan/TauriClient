// 注入脚本共用的客户端调用入口。
(function (env) {
  const internals = window.__TAURI_INTERNALS__
  if (!internals || window.__WEBCLIENT__) return

  // 让 Tauri 改用 postMessage 通道。默认通道依赖请求的 Origin 头，而关闭同源策略后
  // WebKit 不再发送它，所有调用都会被拒绝；网页自身的 CSP 也可能拦截默认通道。
  // Tauri 在首次请求失败后会一直使用 postMessage。
  const { fetch } = window
  window.fetch = () => Promise.reject(new Error('WebClient uses postMessage'))
  internals.invoke('is_fullscreen', { target: env.label }).catch(() => {})
  window.fetch = fetch

  // WebKit 的子窗口沿用打开者的脚本和消息通道，返回值只会送到最初的窗口，因此经由它调用。
  function channel() {
    let owner = window
    try {
      while (env.shared && owner.opener?.__TAURI_INTERNALS__) owner = owner.opener
    } catch {}
    return owner.__TAURI_INTERNALS__
  }

  Object.defineProperty(window, '__WEBCLIENT__', {
    value: {
      label: env.label,
      setFullscreen() {},
      invoke(cmd, args) {
        return channel().invoke(cmd, { ...args, target: this.label })
      }
    }
  })
})
