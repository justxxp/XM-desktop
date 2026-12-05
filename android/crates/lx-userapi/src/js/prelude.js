// Sandbox glue for LX Music custom sources, mirroring LX desktop's
// src/main/modules/userApi/renderer/preload.js on top of a few Rust natives.
// Runs before the user script. `__native` and `__lx_meta` are set by Rust.
(() => {
  'use strict'
  const N = globalThis.__native
  const META = JSON.parse(globalThis.__lx_meta)
  delete globalThis.__native
  delete globalThis.__lx_meta
  const B = globalThis.Buffer

  const toBuf = (v, enc) => (B.isBuffer(v) ? v : (v instanceof Uint8Array || Array.isArray(v)) ? B.from(v) : B.from(String(v ?? ''), enc))
  const b64 = v => toBuf(v).toString('base64')
  const unb64 = s => B.from(s, 'base64')
  const errMsg = e => (e && e.message != null ? String(e.message) : String(e))

  // ---- console / environment -------------------------------------------------
  const fmt = args => args.map(a => {
    if (typeof a === 'string') return a
    try { return JSON.stringify(a) } catch (_) { return String(a) }
  }).join(' ')
  globalThis.console = {
    log: (...a) => N.log('log', fmt(a)),
    info: (...a) => N.log('info', fmt(a)),
    debug: (...a) => N.log('debug', fmt(a)),
    warn: (...a) => N.log('warn', fmt(a)),
    error: (...a) => N.log('error', fmt(a)),
    group() {}, groupEnd() {}, time() {}, timeEnd() {}, trace() {},
  }
  globalThis.window = globalThis
  globalThis.self = globalThis
  globalThis.atob = s => B.from(String(s), 'base64').toString('binary')
  globalThis.btoa = s => B.from(String(s), 'binary').toString('base64')
  globalThis.TextEncoder ??= class TextEncoder {
    get encoding() { return 'utf-8' }
    encode(s = '') { return new Uint8Array(B.from(String(s), 'utf8')) }
  }
  globalThis.TextDecoder ??= class TextDecoder {
    constructor(enc = 'utf-8') { this.enc = String(enc).toLowerCase().replace('-', '') }
    decode(buf) { return buf == null ? '' : B.from(buf.buffer ? new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength) : buf).toString(this.enc === 'utf8' ? 'utf8' : 'latin1') }
  }
  globalThis.queueMicrotask ??= fn => { Promise.resolve().then(fn) }

  // ---- timers ----------------------------------------------------------------
  let timerSeq = 0
  const timers = new Map()
  const addTimer = (fn, ms, args, repeat) => {
    const id = ++timerSeq
    const delay = Math.max(0, Number(ms) || 0)
    timers.set(id, { fn, args, repeat: repeat ? Math.max(1, delay) : null })
    N.setTimer(id, delay)
    return id
  }
  globalThis.setTimeout = (fn, ms, ...args) => addTimer(fn, ms, args, false)
  globalThis.setInterval = (fn, ms, ...args) => addTimer(fn, ms, args, true)
  globalThis.setImmediate = (fn, ...args) => addTimer(fn, 0, args, false)
  globalThis.clearTimeout = globalThis.clearInterval = globalThis.clearImmediate = id => { timers.delete(id) }
  const fireTimer = id => {
    const t = timers.get(id)
    if (!t) return
    if (t.repeat == null) timers.delete(id)
    else N.setTimer(id, t.repeat)
    if (typeof t.fn === 'function') t.fn(...t.args)
  }

  // ---- lx.request ------------------------------------------------------------
  let reqSeq = 0
  const pendingHttp = new Map()
  const qs = obj => Object.entries(obj).map(([k, v]) => encodeURIComponent(k) + '=' + encodeURIComponent(v == null ? '' : typeof v === 'object' ? JSON.stringify(v) : v)).join('&')

  function request(url, options, callback) {
    if (typeof options === 'function') { callback = options; options = {} }
    const { method = 'get', timeout, headers, body, form, formData } = options || {}
    const hdrs = {}
    for (const [k, v] of Object.entries(headers || {})) if (v != null) hdrs[k] = String(v)
    const ctKey = Object.keys(hdrs).find(k => k.toLowerCase() === 'content-type')
    const ct = ctKey ? hdrs[ctKey].toLowerCase() : ''
    let data = null
    // needle semantics: strings/buffers as-is; objects as JSON only when the
    // content type says JSON (and never for form/formData), else urlencoded.
    const payload = body != null ? body : (form != null ? form : formData)
    const jsonAllowed = body != null
    if (payload != null && String(method).toLowerCase() !== 'get') {
      if (typeof payload === 'string' || B.isBuffer(payload) || payload instanceof Uint8Array) {
        data = toBuf(payload)
      } else if (jsonAllowed && ct.includes('json')) {
        data = B.from(JSON.stringify(payload))
      } else {
        data = B.from(qs(payload))
        if (!ctKey) hdrs['Content-Type'] = 'application/x-www-form-urlencoded'
      }
    }
    const id = ++reqSeq
    const ctx = this
    pendingHttp.set(id, { cb: typeof callback === 'function' ? callback : () => {}, ctx })
    const t = typeof timeout === 'number' && timeout > 0 ? Math.min(timeout, 60000) : 60000
    N.request(id, String(url), String(method), JSON.stringify(hdrs), data == null ? null : data.toString('base64'), t)
    return () => {
      if (pendingHttp.delete(id)) N.cancel(id)
    }
  }
  const httpDone = (id, status, statusText, headersJson, bodyB64, err) => {
    const p = pendingHttp.get(id)
    if (!p) return
    pendingHttp.delete(id)
    if (err != null) {
      p.cb.call(p.ctx, new Error(err), null, null)
      return
    }
    const raw = unb64(bodyB64)
    let body = raw.toString()
    try { body = JSON.parse(body) } catch (_) {}
    p.cb.call(p.ctx, null, {
      statusCode: status,
      statusMessage: statusText,
      headers: JSON.parse(headersJson),
      bytes: raw.length,
      raw,
      body,
    }, body)
  }

  // ---- events ----------------------------------------------------------------
  const EVENT_NAMES = { request: 'request', inited: 'inited', updateAlert: 'updateAlert' }
  const eventNames = Object.values(EVENT_NAMES)
  const events = { request: null }
  let inited = false
  let alerted = false

  const lx = {
    EVENT_NAMES,
    request,
    send(eventName, data) {
      return new Promise((resolve, reject) => {
        if (!eventNames.includes(eventName)) return reject(new Error('The event is not supported: ' + eventName))
        switch (eventName) {
          case EVENT_NAMES.inited:
            if (inited) return reject(new Error('Script is inited'))
            inited = true
            N.emit('inited', JSON.stringify(data ?? null))
            resolve()
            break
          case EVENT_NAMES.updateAlert:
            if (alerted) return reject(new Error('The update alert can only be called once.'))
            if (!data || typeof data !== 'object') return reject(new Error('parameter format error.'))
            if (!data.log || typeof data.log !== 'string') return reject(new Error('log is required.'))
            alerted = true
            N.emit('updateAlert', JSON.stringify({ log: data.log, updateUrl: data.updateUrl }))
            resolve()
            break
          default:
            reject(new Error('Unknown event name: ' + eventName))
        }
      })
    },
    on(eventName, handler) {
      if (eventName !== EVENT_NAMES.request) return Promise.reject(new Error('The event is not supported: ' + eventName))
      events.request = handler
      return Promise.resolve()
    },
    utils: {
      crypto: {
        aesEncrypt(buffer, mode, key, iv) {
          return unb64(N.aes(String(mode), b64(buffer), b64(key), iv == null || iv === '' ? '' : b64(iv)))
        },
        rsaEncrypt(buffer, key) {
          return unb64(N.rsa(b64(buffer), String(key)))
        },
        randomBytes(size) {
          return unb64(N.randomBytes(Number(size) || 0))
        },
        md5(str) {
          return N.md5(b64(str))
        },
      },
      buffer: {
        from(...args) { return B.from(...args) },
        bufToString(buf, format) { return B.from(buf, 'binary').toString(format) },
      },
      zlib: {
        inflate(buf) {
          return new Promise((resolve, reject) => {
            try { resolve(unb64(N.inflate(b64(buf)))) } catch (e) { reject(new Error(errMsg(e))) }
          })
        },
        deflate(data) {
          return new Promise((resolve, reject) => {
            try { resolve(unb64(N.deflate(b64(data)))) } catch (e) { reject(new Error(errMsg(e))) }
          })
        },
      },
    },
    currentScriptInfo: META,
    version: '2.0.0',
    env: 'desktop',
  }
  Object.freeze(lx.utils)
  globalThis.lx = lx

  const handleRequest = (key, payloadJson) => {
    const data = JSON.parse(payloadJson)
    if (!events.request) return N.respond(key, false, 'Request event is not defined')
    try {
      Promise.resolve(events.request.call(lx, { source: data.source, action: data.action, info: data.info }))
        .then(resp => N.respond(key, true, JSON.stringify(resp === undefined ? null : resp)))
        .catch(err => N.respond(key, false, errMsg(err)))
    } catch (err) {
      N.respond(key, false, errMsg(err))
    }
  }

  // Entry points Rust calls. Kept off the enumerable globals.
  Object.defineProperty(globalThis, '__lx_host', {
    value: Object.freeze({ fireTimer, httpDone, handleRequest }),
    enumerable: false,
  })
})()
