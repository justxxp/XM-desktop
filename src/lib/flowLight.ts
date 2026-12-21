// 流光背景 —— 照 CyShineMusic 的 flowing_light_pipeline.dart / flowing_light_spec.dart 移植。
//
// 之前这层是「三张 112px 的封面副本用 CSS `scale(19~22)` 放大 + 各自 rotate」：
// 源图被放大二十倍、每帧还要重采样一个不断变化的缩放比，GPU 双线性插值的噪声在
// 大面积上就成了肉眼可见的高频闪烁。
//
// CY 的做法是反着来，四个关键点：
//   1. 缓冲极低分辨率：视口 / 20（高 DPR 时 / 32），另加 58px 边 —— 一帧只有几万像素；
//   2. 封面的三份拷贝各自绕自身中心旋转，周期 100s / 70s / 40s、方向两负一正，
//      互不整除（最小公倍数 1400s），所以看不出循环；第 2、3 份还带固定的缓冲单位偏移，
//      第 3 份额外绕缓冲中心再转一次（于是它在公转）；
//   3. 整层过一道 sigma≈10.6 的高斯模糊（radius 25 的 AOSP 换算），把采样噪声抹平；
//   4. 每帧把上一帧以 alpha 64/255 叠回来（feedback），运动就有拖影，不会读成抖动。
// 再加上 24fps（42ms）的节流，整体就是缓慢的光在流，不会有高频闪。

const FRAME_MS = 42
/** 视口 / 12：CY 是 /20~32，那样在 1420 宽的窗口上只剩 71px，糊到看不出光在动；
    这里取一个还能看见结构的档位，一帧也就一万像素出头。 */
// CY 是 1.3，但它的平移量会让图边露出来；放大到 2.4 就没有硬边了，代价为 0
const COVER_SCALE = 1.45
const SATURATION = 2.5
/** radius 25 → sigma（AOSP rsCpuIntrinsicBlur: sigma = 0.4*r + 0.6）。 */
const BLUR_SIGMA = 0.4 * 25 + 0.6
const FEEDBACK_ALPHA = 64 / 255
const MARGIN = 58
/** 三份拷贝的偏移（缓冲单位）与旋转周期，全部照抄。 */
const LAYER2 = { x: -0.95, y: -0.7 }
const LAYER3 = { x: -0.5, y: 0.7 }
const PERIODS = [100_000, 70_000, 40_000]
/** 深色 scrims：先把画面压暗，模糊采样时边缘才不会发亮。 */
const SCRIMS = ['rgba(0,0,0,0.22)', 'rgba(0,0,0,0.06)']
/** 三层的色相错开，叠起来才有两种颜色的光在不同地方游走。 */
const HUES = [0, 10, -18]
/** 三层亮度错开，叠起来才有前后景，而不是糊成一片平均值。 */
const GAINS = [1, 0.82, 1.18]

function compScale(_dpr: number): number {
  return 12
}

function phase(ms: number, period: number): number {
  return (ms % period) / period
}

function make2d(w: number, h: number): [HTMLCanvasElement, CanvasRenderingContext2D] {
  const c = document.createElement('canvas')
  c.width = Math.max(1, Math.round(w))
  c.height = Math.max(1, Math.round(h))
  return [c, c.getContext('2d', { alpha: true })!]
}

/** 封面平均色，做底：模糊层不透明才不会让四周透黑。 */
function averageColor(art: HTMLImageElement): string {
  const [c, x] = make2d(1, 1)
  try {
    x.drawImage(art, 0, 0, 1, 1)
    // 远程封面会被 CORS 污染，读不到就退回一个中性深色
    const d = x.getImageData(0, 0, 1, 1).data
    if (!d[3]) return 'rgb(40,36,46)'
    return `rgb(${d[0]},${d[1]},${d[2]})`
  } catch {
    return tintFallback()
  }
}

export type FlowLight = { stop: () => void }

/**
 * 在 `host` 上画流光。`host` 的低分辨率画布由本函数负责设置尺寸，
 * 可见尺寸的变化（窗口缩放）会自己跟。
 */
/** 拿不到封面像素（远程图会被 CORS 污染）时，用磨砂取色算好的主色相当底。 */
function tintFallback(): string {
  const cs = getComputedStyle(document.documentElement)
  const h = cs.getPropertyValue('--tint-h').trim()
  const sat = cs.getPropertyValue('--tint-s').trim() || '45%'
  return h ? `hsl(${h} ${sat} 24%)` : 'rgb(40,36,46)'
}

export function startFlowLight(
  host: HTMLCanvasElement,
  art: HTMLImageElement,
  opts: { animate?: () => boolean } = {},
): FlowLight {
  const base = averageColor(art)
  const octx = host.getContext('2d', { alpha: false })!

  // 缓冲（含 margin）与显示画布（裁掉 margin 后的可见区），都是低分辨率
  let [buf, bctx] = make2d(1, 1)
  let [disp, dctx] = make2d(1, 1)
  let [hist, hctx] = make2d(1, 1)
  let visW = 1
  let visH = 1
  let cropX = 0
  let cropY = 0

  function layout() {
    const dpr = window.devicePixelRatio || 1
    const s = compScale(dpr)
    const hostW = host.clientWidth || window.innerWidth
    const hostH = host.clientHeight || window.innerHeight
    visW = Math.max(1, Math.round(hostW / s))
    visH = Math.max(1, Math.round(hostH / s))
    const bw = Math.round(visW + MARGIN)
    const bh = Math.round(visH + MARGIN)
    if (buf.width !== bw || buf.height !== bh) {
      ;[buf, bctx] = make2d(bw, bh)
      ;[disp, dctx] = make2d(visW, visH)
      ;[hist, hctx] = make2d(visW, visH)
      cropX = (bw - visW) / 2
      cropY = (bh - visH) / 2
      host.width = visW
      host.height = visH
    }
  }

  function rotateAbout(ctx: CanvasRenderingContext2D, deg: number, x: number, y: number) {
    ctx.translate(x, y)
    ctx.rotate((deg * Math.PI) / 180)
    ctx.translate(-x, -y)
  }

  function drawCopy(ctx: CanvasRenderingContext2D, clock: number, index: 0 | 1 | 2) {
    const w = buf.width
    const h = buf.height
    const side = Math.max(w, h) * COVER_SCALE
    const scale = side / (art.height || art.width || 1)
    const left = -(side - w) / 2
    const top = -(side - h) / 2
    const pivot = side / 2
    const angle = (index === 1 ? -1 : index === 2 ? -1 : 1) * 360 * phase(clock, PERIODS[index])
    ctx.save()
    if (index === 2) rotateAbout(ctx, -360 * phase(clock, PERIODS[2]), w / 2, h / 2)
    // 偏移按 0.55 收一点：留出层间的错位感，又不至于把图边露出来
    ctx.translate(
      left + w * 0.35 * (index === 1 ? LAYER2.x : index === 2 ? LAYER3.x : 0),
      top + h * 0.35 * (index === 1 ? LAYER2.y : index === 2 ? LAYER3.y : 0),
    )
    rotateAbout(ctx, angle, pivot, pivot)
    ctx.scale(scale, scale)
    ctx.drawImage(art, 0, 0)
    ctx.restore()
  }

  function render(clock: number) {
    const w = buf.width
    const h = buf.height
    bctx.setTransform(1, 0, 0, 1, 0, 0)
    bctx.globalAlpha = 1
    bctx.globalCompositeOperation = 'source-over'
    bctx.clearRect(0, 0, w, h)
    // 先铺不透明的底，模糊采样时边缘才不会渗进透明黑
    bctx.fillStyle = base
    bctx.fillRect(0, 0, w, h)
    for (const i of [0, 1, 2] as const) {
      bctx.filter =
        `saturate(${SATURATION}) brightness(${GAINS[i]})` +
        (HUES[i] ? ` hue-rotate(${HUES[i]}deg)` : '')
      drawCopy(bctx, clock, i)
    }
    bctx.filter = 'none'
    for (const c of SCRIMS) {
      bctx.fillStyle = c
      bctx.fillRect(0, 0, w, h)
    }

    // 整层模糊后裁出可见区
    dctx.setTransform(1, 0, 0, 1, 0, 0)
    dctx.globalAlpha = 1
    dctx.filter = `blur(${BLUR_SIGMA}px)`
    dctx.clearRect(0, 0, visW, visH)
    dctx.drawImage(buf, cropX, cropY, visW, visH, 0, 0, visW, visH)
    dctx.filter = 'none'

    // feedback：上一帧留一点点，运动才有拖影
    dctx.globalAlpha = FEEDBACK_ALPHA
    dctx.drawImage(hist, 0, 0)
    dctx.globalAlpha = 1
    hctx.clearRect(0, 0, visW, visH)
    hctx.drawImage(disp, 0, 0)

    // 最后一步：低分辨率结果交给页面，CSS 负责放大到满屏
    octx.setTransform(1, 0, 0, 1, 0, 0)
    octx.clearRect(0, 0, visW, visH)
    octx.drawImage(disp, 0, 0)
  }

  layout()
  const t0 = performance.now()
  let raf = 0
  let last = 0
  let stopped = false

  const tick = (now: number) => {
    if (stopped) return
    raf = requestAnimationFrame(tick)
    // 背景静止（外观里关掉动态背景）或窗口在后台时，一帧都不画
    if (opts.animate && !opts.animate()) return
    if (now - last < FRAME_MS) return
    last = now
    render(now - t0)
  }
  render(0)
  raf = requestAnimationFrame(tick)

  const onResize = () => {
    layout()
    render(performance.now() - t0)
  }
  window.addEventListener('resize', onResize)

  return {
    stop() {
      stopped = true
      cancelAnimationFrame(raf)
      window.removeEventListener('resize', onResize)
    },
  }
}
