// 液态玻璃：给 WebView 一个「边缘折射」的玻璃面板。
//
// 原理：`backdrop-filter: url(#filter)` 在 Chromium 系 WebView（Windows 的
// WebView2、Android 的 System WebView）里可用，所以把背后内容交给一个
// feDisplacementMap 做位移，就得到「背景在玻璃边缘被推开/放大」的透镜感。
// 位移图在这里用 canvas 按「到边框的距离」算：中间不动，越靠边偏移越大，
// 方向沿最近的边（角上取对角线，近似圆角径向）。
//
// 和 CyShineMusic 的 GLSL（prism_ui/shaders/liquid_glass.frag）比，少的是
// 超椭圆法线级的精确折射和色散，多了零依赖、纯 CSS 触发。不支持该特性的
// 内核会直接忽略 url()，退化成普通磨砂（见 base.css 里的 @supports）。

const SIZE = 256
const BEVEL = 34
const STRENGTH = 70

let installed = false

function buildMap(): string {
  const c = document.createElement('canvas')
  c.width = c.height = SIZE
  const ctx = c.getContext('2d')!
  const img = ctx.createImageData(SIZE, SIZE)
  const d = img.data
  for (let y = 0; y < SIZE; y++) {
    for (let x = 0; x < SIZE; x++) {
      const dist = Math.min(x, y, SIZE - 1 - x, SIZE - 1 - y)
      let dx = 0
      let dy = 0
      if (dist < BEVEL) {
        const t = 1 - dist / BEVEL
        const near: [number, number][] = []
        if (x === dist) near.push([-1, 0])
        if (SIZE - 1 - x === dist) near.push([1, 0])
        if (y === dist) near.push([0, -1])
        if (SIZE - 1 - y === dist) near.push([0, 1])
        let nx = 0
        let ny = 0
        for (const [a, b] of near) {
          nx += a
          ny += b
        }
        const n = Math.hypot(nx, ny) || 1
        const amp = t * t * STRENGTH
        dx = (nx / n) * amp
        dy = (ny / n) * amp
      }
      const i = (y * SIZE + x) * 4
      d[i] = Math.max(0, Math.min(255, 128 + (dx / STRENGTH) * 127))
      d[i + 1] = Math.max(0, Math.min(255, 128 + (dy / STRENGTH) * 127))
      d[i + 2] = 128
      d[i + 3] = 255
    }
  }
  ctx.putImageData(img, 0, 0)
  return c.toDataURL('image/png')
}

/** 注入一次位移图滤镜，CSS 里用 `url(#xm-liquid)` 引用。 */
export function installLiquidGlassFilter() {
  if (installed || typeof document === 'undefined') return
  installed = true
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('width', '0')
  svg.setAttribute('height', '0')
  svg.setAttribute('aria-hidden', 'true')
  svg.setAttribute('style', 'position:absolute;width:0;height:0;pointer-events:none')
  svg.innerHTML = `<filter id="xm-liquid" x="-10%" y="-10%" width="120%" height="120%" color-interpolation-filters="sRGB">
    <feImage href="${buildMap()}" result="m" preserveAspectRatio="none"/>
    <feDisplacementMap in="SourceGraphic" in2="m" scale="56" xChannelSelector="R" yChannelSelector="G"/>
  </filter>`
  document.body.appendChild(svg)
}
