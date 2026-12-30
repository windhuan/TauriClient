import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'

const source = (name) => readFileSync(new URL(`../src-tauri/inject/${name}`, import.meta.url), 'utf8')

/** 在模拟的浏览器环境里运行注入脚本。`replies` 按命令名提供返回值或函数。 */
function load(name, { env = { fullscreen: false }, replies = {}, opener, label = 'main-0' } = {}) {
  const calls = []
  let now = 0
  let closed = 0
  const document = new EventTarget()
  const window = new EventTarget()
  const navigator = {}
  Object.assign(window, {
    top: window,
    opener,
    close: () => closed++,
    navigator,
    __TAURI_INTERNALS__: {
      async invoke(cmd, args) {
        calls.push([cmd, args])
        const reply = replies[cmd]
        return typeof reply === 'function' ? reply(args) : reply
      }
    }
  })
  const run = (file, options) =>
    new Function('window', 'document', 'navigator', 'performance', `(${source(file)})(${JSON.stringify(options)})`)(
      window,
      document,
      navigator,
      { now: () => now }
    )
  run('ipc.js', { label, shared: Boolean(opener) })
  run(name, env)
  document.dispatchEvent(new Event('DOMContentLoaded'))
  return {
    window,
    serial: navigator.serial,
    closed: () => closed,
    called: (cmd) =>
      calls.filter(([c, args]) => c === cmd && args).map(([, { target, ...args }]) => args),
    advance: (ms) => (now += ms),
    press(code, modifiers = {}) {
      const event = Object.assign(new Event('keydown', { cancelable: true }), { code, ...modifiers })
      window.dispatchEvent(event)
      return event.defaultPrevented
    }
  }
}

const ports = [
  { portId: 'COM1', portName: 'COM1', displayName: 'COM1' },
  { portId: 'COM3', portName: 'COM3', displayName: 'CH340', vendorId: '6790', productId: '29987' }
]

test('连按三次 Esc 才退出全屏，长按和间隔过长不算', () => {
  const page = load('bridge.js', { env: { fullscreen: true } })
  const exits = () => page.called('set_fullscreen').length
  page.press('Escape')
  for (let i = 0; i < 5; i++) page.press('Escape', { repeat: true })
  page.press('Escape')
  assert.equal(exits(), 0)
  page.advance(1500)
  page.press('Escape')
  page.press('Escape')
  assert.equal(exits(), 0)
  assert.equal(page.press('Escape'), false, 'Esc 必须留给网页')
  assert.deepEqual(page.called('set_fullscreen'), [{ on: false }])
})

test('sendSync 同步返回全屏状态，未知通道报错', () => {
  const { window, called } = load('bridge.js')
  const { sendSync } = window.ipcRenderer
  assert.equal(sendSync('isFullScreen'), false)
  assert.equal(sendSync('launchFullScreen'), true)
  assert.equal(sendSync('isFullScreen'), true)
  assert.equal(sendSync('exitFullScreen'), true)
  assert.deepEqual(called('set_fullscreen'), [{ on: true }, { on: false }])
  window.__WEBCLIENT__.setFullscreen(true)
  assert.equal(sendSync('isFullScreen'), true)
  assert.throws(() => sendSync('toString'), /unsupported/)
})

test('Ctrl+F 仅在客户端自带查找条时拦截', () => {
  const ctrl = { ctrlKey: true }
  assert.equal(load('bridge.js').press('KeyF', ctrl), false)
  const linux = load('bridge.js', { env: { find: true } })
  assert.equal(linux.press('KeyF', ctrl), true)
  assert.equal(linux.called('open_find').length, 1)
  assert.equal(linux.press('KeyP', ctrl), true)
  assert.equal(linux.called('open_settings').length, 1)
})

test('网页消息不能触发未定义的动作', () => {
  const page = load('bridge.js')
  const send = (action) =>
    page.window.dispatchEvent(new MessageEvent('message', { data: { __webclientAction: action } }))
  send('constructor')
  send('fullscreen')
  assert.equal(page.called('set_fullscreen').length, 1)
})

test('查询模式写回网页变量且不授权串口', async () => {
  const { window, serial, called } = load('serial.js', { replies: { serial_list: ports } })
  window._requestSerialPortInfo_index = 0
  await assert.rejects(serial.requestPort(), { name: 'NotFoundError' })
  assert.equal(window._requestSerialPortInfo_ret.portId, 'COM1')
  assert.deepEqual(window._requestSerialPortInfo_retPorts, ports)

  window._requestSerialPortInfo_vendorId = 6790
  window._requestSerialPortInfo_productId = '29987'
  await assert.rejects(serial.requestPort())
  assert.equal(window._requestSerialPortInfo_retPorts_index, 1)

  window._requestSerialPortInfo_productId = '1'
  await assert.rejects(serial.requestPort())
  assert.equal(window._requestSerialPortInfo_retPorts_index, -1)
  assert.equal(window._requestSerialPortInfo_ret, undefined)
  assert.equal(called('serial_choose').length, 0)
})

test('选择模式按条件过滤，取消时报 NotFoundError', async () => {
  let answer = 'COM3'
  const { serial, called } = load('serial.js', {
    replies: { serial_list: ports, serial_choose: () => answer }
  })
  const port = await serial.requestPort({ filters: [{ usbVendorId: 6790 }] })
  assert.deepEqual(called('serial_choose')[0], { allowed: ['COM3'] })
  assert.deepEqual(port.getInfo(), { usbVendorId: 6790, usbProductId: 29987 })
  assert.equal((await serial.getPorts())[1], port, '同一设备应返回同一对象')
  answer = null
  await assert.rejects(serial.requestPort(), { name: 'NotFoundError' })
})

test('读写与重复打开、关闭', async () => {
  const { serial, called } = load('serial.js', {
    replies: {
      serial_list: ports,
      serial_open: 7,
      serial_read: () => Uint8Array.of(1, 2).buffer
    }
  })
  const [port] = await serial.getPorts()
  assert.equal(port.readable, null)
  await assert.rejects(port.open({}), TypeError)
  await port.open({ baudRate: 9600 })
  await assert.rejects(port.open({ baudRate: 9600 }), { name: 'InvalidStateError' })

  const reader = port.readable.getReader()
  assert.deepEqual([...(await reader.read()).value], [1, 2])
  await assert.rejects(port.close(), TypeError)
  await reader.cancel()
  reader.releaseLock()

  const writer = port.writable.getWriter()
  await writer.write(new TextEncoder().encode('hi'))
  writer.releaseLock()
  assert.deepEqual(called('serial_write'), [{ id: 7, data: [104, 105] }])

  await port.close()
  assert.deepEqual(called('serial_close'), [{ id: 7 }])
  assert.equal(port.readable, null)
  await port.open({ baudRate: 9600 })
})

test('取消读取后到达的数据由下一次读取取得', async () => {
  let deliver
  const { serial, called } = load('serial.js', {
    replies: {
      serial_list: ports,
      serial_open: 1,
      serial_read: () => new Promise((resolve) => (deliver = resolve))
    }
  })
  const [port] = await serial.getPorts()
  await port.open({ baudRate: 9600 })
  const first = port.readable.getReader()
  const pending = first.read()
  await tick()
  await first.cancel()
  assert.equal((await pending).done, true)
  const next = port.readable.getReader().read()
  await tick()
  assert.equal(called('serial_read').length, 1, '应复用未完成的读取请求')
  deliver(Uint8Array.of(9).buffer)
  assert.deepEqual([...(await next).value], [9])
})

test('拔出设备时读取报 NetworkError', async () => {
  const { serial } = load('serial.js', {
    replies: {
      serial_list: ports,
      serial_open: 1,
      serial_read: () => Promise.reject('device removed')
    }
  })
  const [port] = await serial.getPorts()
  await port.open({ baudRate: 9600 })
  await assert.rejects(port.readable.getReader().read(), { name: 'NetworkError' })
})

test('共用通道的子窗口经由打开者调用，并带上自己的标识', () => {
  const parent = load('bridge.js')
  const child = load('bridge.js', { opener: parent.window })
  child.window.__WEBCLIENT__.label = 'child-1'
  child.window.ipcRenderer.sendSync('launchFullScreen')
  assert.equal(child.called('set_fullscreen').length, 0)
  assert.deepEqual(parent.called('set_fullscreen'), [{ on: true }])
})

test('离开页面时释放已打开的串口', async () => {
  const { window, serial, called } = load('serial.js', {
    replies: { serial_list: ports, serial_open: 3 }
  })
  const [port] = await serial.getPorts()
  await port.open({ baudRate: 9600 })
  window.dispatchEvent(new Event('pagehide'))
  assert.deepEqual(called('serial_close'), [{ id: 3 }])
})

test('页面窗口 window.close() 交给客户端处理，子窗口直接关闭', () => {
  const main = load('bridge.js')
  main.window.close()
  assert.equal(main.called('close_client').length, 1)
  assert.equal(main.closed(), 0)
  assert.equal(main.window._allowRequestSerialPortInfo, true)
  const orphan = load('bridge.js', { label: 'child-1' })
  orphan.window.close()
  assert.equal(orphan.closed(), 1)
  assert.equal(orphan.window._allowRequestSerialPortInfo, undefined)
  const child = load('bridge.js', { opener: main.window })
  child.window.close()
  assert.equal(child.closed(), 1)
  assert.equal(main.called('close_client').length, 1)
})
