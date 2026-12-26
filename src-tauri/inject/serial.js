// 用客户端的串口能力实现 navigator.serial（Web Serial API）。
(function () {
  const define = (serial) =>
    Object.defineProperty(navigator, 'serial', { configurable: true, get: () => serial })

  if (window.top !== window) {
    // 同源 iframe 直接使用顶层页面的实现；跨源时访问会抛错。
    try {
      if (window.top.navigator.serial) define(window.top.navigator.serial)
    } catch {}
    return
  }

  const invoke = (cmd, args) => window.__WEBCLIENT__.invoke(cmd, args)
  const fail = (name, message) => new DOMException(String(message), name)

  class SerialPort extends EventTarget {
    #info
    #id = null
    #opening = false
    #readable = null
    #writable = null
    #pendingRead = null
    onconnect = null
    ondisconnect = null

    constructor(info) {
      super()
      this.#info = info
    }

    get connected() {
      return known.get(this.#info.portId) === this
    }

    getInfo() {
      const { vendorId, productId } = this.#info
      return vendorId === undefined
        ? {}
        : { usbVendorId: Number(vendorId), usbProductId: Number(productId) }
    }

    async open(options) {
      const {
        baudRate,
        dataBits = 8,
        stopBits = 1,
        parity = 'none',
        bufferSize = 255,
        flowControl = 'none'
      } = options ?? {}
      if (!Number.isInteger(baudRate) || baudRate <= 0) throw new TypeError('Invalid baudRate')
      if (![7, 8].includes(dataBits)) throw new TypeError('Invalid dataBits')
      if (![1, 2].includes(stopBits)) throw new TypeError('Invalid stopBits')
      if (!['none', 'even', 'odd'].includes(parity)) throw new TypeError('Invalid parity')
      if (!['none', 'hardware'].includes(flowControl)) throw new TypeError('Invalid flowControl')
      if (!(bufferSize > 0)) throw new TypeError('Invalid bufferSize')
      if (this.#opening || this.#id !== null) {
        throw fail('InvalidStateError', 'The port is already open.')
      }
      this.#opening = true
      try {
        this.#id = await invoke('serial_open', {
          portId: this.#info.portId,
          options: { baudRate, dataBits, stopBits, parity, flowControl }
        })
      } catch (e) {
        throw fail('NetworkError', `Failed to open serial port: ${e}`)
      } finally {
        this.#opening = false
      }
    }

    get readable() {
      if (this.#id === null || this.#readable) return this.#readable
      const id = this.#id
      let cancelled = false
      this.#readable = new ReadableStream({
        pull: async (controller) => {
          // 流被取消时请求仍在等待数据；保留它，由下一个读取流接手，避免丢数据。
          this.#pendingRead ??= invoke('serial_read', { id })
          let data, error
          try {
            data = new Uint8Array(await this.#pendingRead)
          } catch (e) {
            error = e
          }
          if (cancelled || this.#id !== id) return
          this.#pendingRead = null
          if (error === undefined && data.length) {
            controller.enqueue(data)
            return
          }
          this.#readable = null
          controller.error(fail('NetworkError', error ?? 'The port was closed.'))
        },
        cancel: () => {
          cancelled = true
          if (this.#id === id) this.#readable = null
        }
      })
      return this.#readable
    }

    get writable() {
      if (this.#id === null || this.#writable) return this.#writable
      const id = this.#id
      const release = () => {
        if (this.#id === id) this.#writable = null
      }
      this.#writable = new WritableStream({
        write: async (chunk) => {
          const bytes = ArrayBuffer.isView(chunk)
            ? new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength)
            : new Uint8Array(chunk)
          try {
            await invoke('serial_write', { id, data: Array.from(bytes) })
          } catch (e) {
            release()
            throw fail('NetworkError', e)
          }
        },
        close: release,
        abort: release
      })
      return this.#writable
    }

    async close() {
      if (this.#id === null) throw fail('InvalidStateError', 'The port is already closed.')
      if (this.#readable?.locked || this.#writable?.locked) {
        throw new TypeError('Cannot close the port while a stream is locked.')
      }
      const [id, readable, writable] = [this.#id, this.#readable, this.#writable]
      this.#id = this.#readable = this.#writable = null
      this.#pendingRead?.catch(() => {})
      this.#pendingRead = null
      await Promise.allSettled([readable?.cancel(), writable?.abort()])
      await invoke('serial_close', { id })
    }

    abandon() {
      if (this.#id !== null) invoke('serial_close', { id: this.#id }).catch(() => {})
      this.#id = null
    }

    #requireOpen() {
      if (this.#id === null) throw fail('InvalidStateError', 'The port is not open.')
      return this.#id
    }

    async setSignals(signals = {}) {
      const id = this.#requireOpen()
      const { dataTerminalReady, requestToSend, break: brk } = signals
      await invoke('serial_set_signals', {
        id,
        signals: { dataTerminalReady, requestToSend, break: brk }
      }).catch((e) => {
        throw fail('NetworkError', e)
      })
    }

    async getSignals() {
      const id = this.#requireOpen()
      return invoke('serial_get_signals', { id }).catch((e) => {
        throw fail('NetworkError', e)
      })
    }

    async forget() {
      if (this.#id !== null) await this.close()
      known.delete(this.#info.portId)
    }
  }

  // 子窗口可能借用打开者的通道，客户端无法得知它已关闭，因此离开时主动释放。
  window.addEventListener('pagehide', () => {
    for (const port of known.values()) port.abandon()
  })

  // 同一设备始终对应同一个 SerialPort 对象。
  const known = new Map()

  function toPort(info) {
    if (!known.has(info.portId)) known.set(info.portId, new SerialPort(info))
    return known.get(info.portId)
  }

  const list = () =>
    invoke('serial_list').catch((e) => {
      throw fail('NetworkError', e)
    })

  function matches(info, { usbVendorId, usbProductId }) {
    return (
      (usbVendorId === undefined || Number(info.vendorId) === usbVendorId) &&
      (usbProductId === undefined || Number(info.productId) === usbProductId)
    )
  }

  // 查询模式：只把串口信息写回网页变量，不授权串口。
  function answerQuery(ports) {
    const vendorId = window._requestSerialPortInfo_vendorId
    const productId = window._requestSerialPortInfo_productId
    let index = Number(window._requestSerialPortInfo_index)
    if (vendorId && productId) {
      index = ports.findIndex(
        (p) => p.vendorId === String(vendorId) && p.productId === String(productId)
      )
    }
    window._requestSerialPortInfo_retPorts = ports
    window._requestSerialPortInfo_retPorts_index = index
    window._requestSerialPortInfo_ret = ports[index]
  }

  let watching = null

  // 仅在网页监听插拔事件时才轮询。
  function watch() {
    watching ??= (async () => {
      let previous = new Map((await list().catch(() => [])).map((p) => [p.portId, p]))
      setInterval(async () => {
        const ports = await list().catch(() => null)
        if (!ports) return
        const current = new Map(ports.map((p) => [p.portId, p]))
        for (const [id, info] of current) if (!previous.has(id)) notify('connect', toPort(info))
        for (const [id, info] of previous) {
          if (current.has(id)) continue
          const port = toPort(info)
          known.delete(id)
          notify('disconnect', port)
        }
        previous = current
      }, 2000)
    })()
  }

  function notify(type, port) {
    for (const target of [port, serial]) {
      const event = new Event(type)
      // 规范中事件由端口冒泡到 serial，target 始终是端口。
      Object.defineProperty(event, 'target', { value: port })
      Object.defineProperty(event, 'port', { value: port })
      target[`on${type}`]?.(event)
      target.dispatchEvent(event)
    }
  }

  class Serial extends EventTarget {
    #handlers = { connect: null, disconnect: null }

    get onconnect() {
      return this.#handlers.connect
    }
    set onconnect(handler) {
      this.#handlers.connect = handler
      watch()
    }
    get ondisconnect() {
      return this.#handlers.disconnect
    }
    set ondisconnect(handler) {
      this.#handlers.disconnect = handler
      watch()
    }

    addEventListener(...args) {
      super.addEventListener(...args)
      watch()
    }

    // 旧客户端对所有设备自动授权，因此返回全部串口。
    async getPorts() {
      return (await list()).map(toPort)
    }

    async requestPort({ filters = [] } = {}) {
      const all = await list()
      const ports = filters.length ? all.filter((p) => filters.some((f) => matches(p, f))) : all
      if (window._requestSerialPortInfo_index != null) {
        answerQuery(ports)
        throw fail('NotFoundError', 'No port selected by the user.')
      }
      const id = await invoke('serial_choose', { allowed: ports.map((p) => p.portId) })
      const chosen = ports.find((p) => p.portId === id)
      if (!chosen) throw fail('NotFoundError', 'No port selected by the user.')
      return toPort(chosen)
    }
  }

  const serial = new Serial()
  define(serial)
  window.Serial = Serial
  window.SerialPort = SerialPort
})
