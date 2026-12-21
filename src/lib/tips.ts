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

function place(el: HTMLElement, ax: number, ay: number) {
  const b = ensureBox()
  const r = el.getBoundingClientRect()
  b.style.visibility = 'hidden'
  const w = b.offsetWidth
  const h = b.offsetHeight
  const gap = 7
  const vw = document.documentElement.clientWidth
  const vh = document.documentElement.clientHeight
  /* 侧栏那条拖拽手柄高七百多像素，按「元素正上方」算出来的位置会落在
     屏幕底部外面（翻到它下方 = 786+7）。凡是比半屏还高的元素，改成挂在
     鼠标位置右下方，跟着指针走。 */
  const tall = r.height > vh * 0.45
  let x = tall ? ax + 14 : r.left + r.width / 2 - w / 2
  let y = tall ? ay + 16 : r.top - h - gap
  if (!tall && y < 6) y = r.bottom + gap // 上方放不下就翻到下面
  x = Math.min(Math.max(6, x), vw - w - 6)
  y = Math.min(Math.max(6, y), vh - h - 6)
  b.style.left = `${Math.round(x)}px`
  b.style.top = `${Math.round(y)}px`
  b.style.visibility = ''
}

function show(el: HTMLElement, text: string, ax: number, ay: number) {
  const b = ensureBox()
  b.textContent = text
  shown = el
  place(el, ax, ay)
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

  const ax = (e as MouseEvent).clientX ?? 0
  const ay = (e as MouseEvent).clientY ?? 0
  hide()
  pending = el
  timer = window.setTimeout(() => {
    timer = null
    pending = null
    // 元素可能已经被卸载，或者鼠标早就走了
    if (!el.isConnected) return
    show(el, text, ax, ay)
  }, DELAY)
}

export function installTips() {
  document.addEventListener('mouseover', onOver, true)
  /* Vue patch 会把 `:title` 重新写回 DOM（换歌换文案时），这种「事后出现」的
     title 不会再触发 mouseover，原生气泡就有概率弹出来 —— 胶囊上那个「一半自绘
     一半原生」的浮窗就是这样。用 MutationObserver 兜底：任何元素一旦冒出 title
     就立刻摘掉并存进 saved，原生 tooltip 永远来不及出现。 */
  new MutationObserver(list => {
    for (const m of list) {
      const el = m.target as HTMLElement
      if (!el || el.nodeType !== 1) continue
      const v = el.getAttribute('title')
      if (!v) continue
      saved.set(el, v)
      el.removeAttribute('title')
    }
  }).observe(document.documentElement, { attributes: true, attributeFilter: ['title'], subtree: true })
  /* 首屏那批 title 是 mount 之前就写进 DOM 的，observer 只盯「变化」抓不到，
     鼠标第一次移上去之前它们一直躺在那里 —— 先扫一遍全摘掉。 */
  const sweep = () => {
    document.querySelectorAll('[title]').forEach(el => {
      if (!(el instanceof HTMLElement)) return
      const v = el.getAttribute('title')
      if (!v) return
      saved.set(el, v)
      el.removeAttribute('title')
    })
  }
  requestAnimationFrame(sweep)
  window.setTimeout(sweep, 600)
  // 点击、拖拽、滚动、窗口失焦、切页：都不该留着一个气泡
  document.addEventListener('mousedown', hide, true)
  document.addEventListener('wheel', hide, { capture: true, passive: true })
  document.addEventListener('scroll', hide, { capture: true, passive: true })
  document.documentElement.addEventListener('mouseleave', hide)
  window.addEventListener('blur', hide)
  window.addEventListener('resize', hide)
}
