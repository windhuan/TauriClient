// 本地小窗口共用：调用客户端、填充文案、Esc 关闭。
const { invoke, metadata } = window.__TAURI_INTERNALS__
const $ = (id) => document.getElementById(id)
const closeWindow = () =>
  invoke('plugin:window|close', { label: metadata.currentWindow.label })

for (const element of document.querySelectorAll('[data-t]')) {
  element.textContent = window.T[element.dataset.t]
}
window.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closeWindow()
})
