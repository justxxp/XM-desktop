/* 全局悬停提示：全站 82 处 title="" 统一换成自绘浮层。

   原生 title 气泡是系统画的灰白方块 —— 颜色、圆角、字体全不跟主题走，CSS 也改不了。
   这里用事件委托接管：鼠标进入带 title 的元素时，把 title 属性临时摘下来存进
   WeakMap（原生气泡正是因为 title 属性存在才出现，摘掉就不会弹了），离开时再放回去。
   好处是 19 个文件里的 title="" 一行都不用改，以后新加的也自动生效。 */

const DELAY = 380 // 悬停多久才出提示，短了会满屏乱闪

const saved = new WeakMap<HTMLElement, string>()
let box: HTMLElement | null = null
let timer: number | null = null
let pending: HTMLElement | null = null // 正在倒计时的那颗
let shown: HTMLElement | null = null // 当前气泡属于谁

function ensureBox(): HTMLElement {
  if (box && box.isConnected) return box
  box = document.createElement('div')
  box.className = 'xm-tip'
  document.body.appendChild(box)
  return box
}

function place(el: HTMLElement) {
  const b = ensureBox()
  const r = el.getBoundingClientRect()
  b.style.visibility = 'hidden'
  const w = b.offsetWidth
  const h = b.offsetHeight
  const gap = 7
  const vw = document.documentElement.clientWidth
  const vh = document.documentElement.clientHeight
  let x = r.left + r.width / 2 - w / 2
  let y = r.top - h - gap
  if (y < 6) y = r.bottom + gap // 上方放不下就翻到下面
  x = Math.min(Math.max(6, x), vw - w - 6)
  y = Math.min(Math.max(6, y), vh - h - 6)
  b.style.left = `${Math.round(x)}px`
  b.style.top = `${Math.round(y)}px`
  b.style.visibility = ''
}

function show(el: HTMLElement, text: string) {
  const b = ensureBox()
  b.textContent = text
  shown = el
  place(el)
  b.classList.add('on')
}

function hide() {
  if (timer !== null) {
    clearTimeout(timer)
    timer = null
  }
  if (pending) {
    restore(pending)
    pending = null
  }
  if (shown) {
    restore(shown)
    shown = null
  }
  box?.classList.remove('on')
}

/* title 属性放回去：不还的话，之后 Vue 的 patch 认为值没变就不再写入，
   元素上会永久缺一个 title（读 el.title 的代码或无障碍工具就丢了信息）。 */
function restore(el: HTMLElement) {
  const text = saved.get(el)
  if (text && el.isConnected && !el.hasAttribute('title')) el.setAttribute('title', text)
  saved.delete(el)
}

function onOver(e: Event) {
  const t = e.target
  if (!(t instanceof Element)) return hide()
  const el = t.closest('[title]') as HTMLElement | null
  if (!el) return hide()
  if (el === pending || el === shown) return

  const raw = el.getAttribute('title')
  if (raw) {
    saved.set(el, raw)
    el.removeAttribute('title')
  }
  const text = saved.get(el)
  if (!text) return hide()

  hide()
  pending = el
  timer = window.setTimeout(() => {
    timer = null
    pending = null
    // 元素可能已经被卸载，或者鼠标早就走了
    if (!el.isConnected) return
    show(el, text)
  }, DELAY)
}

export function installTips() {
  document.addEventListener('mouseover', onOver, true)
  // 点击、拖拽、滚动、窗口失焦、切页：都不该留着一个气泡
  document.addEventListener('mousedown', hide, true)
  document.addEventListener('wheel', hide, { capture: true, passive: true })
  document.addEventListener('scroll', hide, { capture: true, passive: true })
  document.documentElement.addEventListener('mouseleave', hide)
  window.addEventListener('blur', hide)
  window.addEventListener('resize', hide)
}
