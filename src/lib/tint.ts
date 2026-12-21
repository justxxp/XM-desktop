// 封面取色：给磨砂玻璃一个"会跟着封面变"的底色。
//
// 只在换歌 / 换封面时跑一次（8×8 采样，几百微秒），不常驻、不每帧算，
// 所以对启动和日常占用没有影响。取色结果是三个 CSS 变量：
//   --tint-h  主色相（0–360）
//   --tint-h2 副色相（+40°，让背景有两个色区的层次）
//   --tint-s  饱和度（夹在 35%–78%，太灰或太艳都不好看）
// 具体落到哪个面板由 base.css 的 `[data-tint='1']` 段决定。

let lastUrl = ''

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  const rn = r / 255
  const gn = g / 255
  const bn = b / 255
  const max = Math.max(rn, gn, bn)
  const min = Math.min(rn, gn, bn)
  const l = (max + min) / 2
  if (max === min) return [0, 0, l]
  const d = max - min
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min)
  let h: number
  if (max === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60
  else if (max === gn) h = ((bn - rn) / d + 2) * 60
  else h = ((rn - gn) / d + 4) * 60
  return [h, s, l]
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v))

/** 采样一张封面，把主色写进根元素的 CSS 变量。同一张图不会重复采样。 */
export function applyCoverTint(url: string | null | undefined) {
  if (!url || url === lastUrl || typeof document === 'undefined') return
  lastUrl = url
  const im = new Image()
  im.crossOrigin = 'anonymous'
  im.onload = () => {
    try {
      const n = 8
      const c = document.createElement('canvas')
      c.width = c.height = n
      const ctx = c.getContext('2d', { willReadFrequently: true })!
      ctx.drawImage(im, 0, 0, n, n)
      const d = ctx.getImageData(0, 0, n, n).data
      // 打分：饱和度越高越像"主色"，但要避开接近纯白/纯黑的像素
      let best = { score: -1, r: 220, g: 220, b: 228 }
      for (let i = 0; i < d.length; i += 4) {
        const r = d[i]
        const g = d[i + 1]
        const b = d[i + 2]
        const max = Math.max(r, g, b)
        const min = Math.min(r, g, b)
        const l = (max + min) / 510
        const s = max === min ? 0 : (max - min) / (255 - Math.abs(2 * l * 255 - 255) || 1)
        const score = s * (1 - Math.abs(l - 0.55) * 1.5)
        if (score > best.score) best = { score, r, g, b }
      }
      const [h, s] = rgbToHsl(best.r, best.g, best.b)
      const root = document.documentElement
      root.style.setProperty('--tint-h', String(Math.round(h)))
      root.style.setProperty('--tint-h2', String(Math.round((h + 42) % 360)))
      root.style.setProperty('--tint-s', `${Math.round(clamp(s, 0.35, 0.78) * 100)}%`)
    } catch {
      /* 取不到色就保持上一组变量，界面不受影响 */
    }
  }
  im.src = url
}
