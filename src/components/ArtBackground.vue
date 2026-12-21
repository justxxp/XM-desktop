<script setup lang="ts">
// Living artwork background: a small sample of the cover, saturated and upscaled,
// on three slowly drifting layers. Cheap: no live blur filters.
//
// Two variants, chosen in 外观 (`settings.artVariant`), the original one is never
// replaced: `soft` samples 6×6 (flat colour fields), `flow` samples 28×28 and
// tints two of the layers apart, so the cover keeps more of its structure and
// the movement reads as flowing light. Both stay on the same trick: lay the
// layers out tiny and let `scale()` blow them up, so no per-frame rasterising.
//
// Memory: WebKit rasterizes a layer with a running transform animation at its
// laid-out size, so 150vmax layers cost ~100 MB each on a Retina screen (about
// 280 MB for the set, double during a cross-fade). Each layer is therefore laid
// out 1/20 of its visual size and blown up by `scale()`; the GPU does the
// upscaling and the whole set costs a few MB. The blob's soft edge is baked into
// the image instead of a CSS mask, which would need its own full-size buffer.
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { settings } from '../stores/settings'
import { startFlowLight, type FlowLight } from '../lib/flowLight'

const props = defineProps<{ src: string }>()
const layers = ref<({ key: number } & ImgSet)[]>([])
let seq = 0

// 窗口被最小化/切到后台时不值得继续合成：停掉三层动画（比依赖系统节流更确定）
const hidden = ref(false)
const syncHidden = () => (hidden.value = document.hidden)
onMounted(() => {
  syncHidden()
  document.addEventListener('visibilitychange', syncHidden)
})
onBeforeUnmount(() => {
  document.removeEventListener('visibilitychange', syncHidden)
  flow?.stop()
  flow = null
})

type ImgSet = { plain: string; soft: string; warm: string; cool: string }

// ---- flow 变体：canvas 版流光（lib/flowLight.ts），不再走上面这套 img 拼贴 ----
const cvEl = ref<HTMLCanvasElement>()
let flow: FlowLight | null = null
let flowSeq = 0

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const im = new Image()
    im.decoding = 'async'
    im.onload = () => resolve(im)
    im.onerror = () => reject(new Error('cover failed: ' + src))
    im.src = src
  })
}

async function mountFlow(src: string) {
  const key = ++flowSeq
  await nextTick() // immediate watch 跑在挂载之前
  if (key !== flowSeq) return
  try {
    const im = await loadImage(src)
    if (key !== flowSeq) return
    flow?.stop()
    if (!cvEl.value) return
    flow = startFlowLight(cvEl.value, im, {
      animate: () => !hidden.value && settings.animatedBackground,
    })
  } catch {
    /* keep whatever is behind */
  }
}

/** 把 24 位色按 hue 旋转，用来让两层的色调错开（比 CSS hue-rotate 便宜：只做一次）。 */
function shiftHue(r: number, g: number, b: number, deg: number): [number, number, number] {
  if (!deg) return [r, g, b]
  const rad = (deg * Math.PI) / 180
  const cos = Math.cos(rad)
  const sin = Math.sin(rad)
  // YIQ 近似，够便宜也够准
  const y = 0.299 * r + 0.587 * g + 0.114 * b
  const i = 0.596 * r - 0.274 * g - 0.322 * b
  const q = 0.211 * r - 0.523 * g + 0.312 * b
  const ni = i * cos - q * sin
  const nq = i * sin + q * cos
  return [
    y + 0.956 * ni + 0.621 * nq,
    y - 0.272 * ni - 0.647 * nq,
    y - 1.106 * ni + 1.703 * nq,
  ]
}

function load(src: string, variant: 'soft' | 'flow'): Promise<ImgSet> {
  return new Promise((resolve, reject) => {
    const im = new Image()
    im.onload = () => {
      const flow = variant === 'flow'
      const n = flow ? 28 : 6
      const tiny = document.createElement('canvas')
      tiny.width = tiny.height = n
      const t = tiny.getContext('2d', { willReadFrequently: true })!
      t.drawImage(im, 0, 0, n, n)
      const d = t.getImageData(0, 0, n, n)
      // 流光的副本：同样的像素，色相往两侧偏，叠起来才有"光在游走"
      const warm = new ImageData(new Uint8ClampedArray(d.data), n, n)
      const cool = new ImageData(new Uint8ClampedArray(d.data), n, n)
      for (let i = 0; i < d.data.length; i += 4) {
        // Push saturation up and keep things in a mid brightness band.
        // flow 走 CyShineMusic 的 2.5 饱和 + 压暗，否则大面积高饱和会过曝。
        const r = d.data[i], g = d.data[i + 1], b = d.data[i + 2]
        const avg = (r + g + b) / 3
        const k = flow ? 2.5 : 1.75
        const lo = flow ? 44 : 70
        const hi = flow ? 118 : 150
        const apply = (px: Uint8ClampedArray, deg: number) => {
          const [sr, sg, sb] = shiftHue(r, g, b, deg)
          const a2 = (sr + sg + sb) / 3
          let nr = a2 + (sr - a2) * k, ng = a2 + (sg - a2) * k, nb = a2 + (sb - a2) * k
          const l = (nr + ng + nb) / 3
          const target = Math.min(hi, Math.max(lo, l))
          const f = l > 0 ? target / l : 1
          nr *= f; ng *= f; nb *= f
          px[i] = Math.max(0, Math.min(255, nr))
          px[i + 1] = Math.max(0, Math.min(255, ng))
          px[i + 2] = Math.max(0, Math.min(255, nb))
        }
        apply(d.data, 0)
        apply(warm.data, flow ? 30 : 0)
        apply(cool.data, flow ? -36 : 0)
      }
      t.putImageData(d, 0, 0)
      const px = flow ? 112 : 64
      const render = (data: ImageData, blob: boolean) => {
        const src2 = document.createElement('canvas')
        src2.width = src2.height = n
        src2.getContext('2d')!.putImageData(data, 0, 0)
        const out = document.createElement('canvas')
        out.width = out.height = px
        const o = out.getContext('2d')!
        o.imageSmoothingEnabled = true
        o.imageSmoothingQuality = 'high'
        o.drawImage(src2, 0, 0, px, px)
        if (blob) {
          // Soft blob: the old `radial-gradient(closest-side, #000 35%, transparent)`
          // mask, baked into the pixels so the <img> needs no CSS mask.
          const g = o.createRadialGradient(px / 2, px / 2, 0, px / 2, px / 2, px / 2)
          g.addColorStop(0.35, '#000')
          g.addColorStop(1, 'rgba(0,0,0,0)')
          o.globalCompositeOperation = 'destination-in'
          o.fillStyle = g
          o.fillRect(0, 0, px, px)
        }
        return out.toDataURL('image/png')
      }
      try {
        const plain = render(d, false)
        resolve({
          plain,
          soft: render(d, true),
          warm: render(warm, true),
          cool: render(cool, true),
        })
      } catch (e) {
        reject(e)
      }
    }
    im.onerror = reject
    im.src = src
  })
}

watch(
  () => [props.src, settings.artVariant] as const,
  async ([src, variant]) => {
    if (!src) return
    if (variant === 'flow') {
      layers.value = []
      void mountFlow(src)
      return
    }
    flow?.stop()
    flow = null
    const key = ++seq
    try {
      const imgs = await load(src, settings.artVariant)
      if (key !== seq) return
      layers.value = [...layers.value.slice(-1), { key, ...imgs }]
      setTimeout(() => {
        if (layers.value.length > 1) layers.value = layers.value.slice(-1)
      }, 1400)
    } catch {
      /* keep the previous background */
    }
  },
  { immediate: true },
)
</script>

<template>
  <div class="bg" :class="{ still: !settings.animatedBackground, hidden }">
    <!-- 流光：极低分辨率 + 大模糊 + 拖影的 canvas，见 lib/flowLight.ts -->
    <canvas v-if="settings.artVariant === 'flow'" ref="cvEl" class="flowcv" aria-hidden="true" />
    <TransitionGroup v-else name="fade">
      <div v-for="l in layers" :key="l.key" class="set">
        <img class="layer a" :src="l.plain" alt="" draggable="false" />
        <img class="layer b" :src="l.soft" alt="" draggable="false" />
        <img class="layer c" :src="l.soft" alt="" draggable="false" />
      </div>
    </TransitionGroup>
    <div class="shade" :class="{ flow: settings.artVariant === 'flow' }" />
  </div>
</template>

<style scoped>
.flowcv {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: block;
}
.bg {
  position: absolute;
  inset: 0;
  overflow: hidden;
  background: #2b2530;
}
.set {
  position: absolute;
  inset: 0;
}
/* Visual sizes are 150/120/90vmax; each box is 1/20 of that, centred on the same
   point, and `spin` scales it back up by 20 (see the note at the top). */
.layer {
  position: absolute;
  display: block;
  max-width: none;
  user-select: none;
  pointer-events: none;
  will-change: transform;
}
.a {
  width: 7.5vmax;
  height: 7.5vmax;
  left: calc(35vmax - 3.75vmax);
  top: calc(20vmax - 3.75vmax);
  animation: spin 70s linear infinite;
}
.b {
  width: 6vmax;
  height: 6vmax;
  left: calc(100vw - 10vmax - 3vmax);
  top: calc(100vh - 5vmax - 3vmax);
  opacity: 0.9;
  animation: spin 48s linear infinite reverse;
}
.c {
  width: 4.5vmax;
  height: 4.5vmax;
  left: calc(20vmax - 2.25vmax);
  top: calc(100vh - 2.25vmax);
  opacity: 0.8;
  animation: spin 36s linear infinite;
  animation-delay: -12s;
}
.still .layer {
  animation: none;
  transform: scale(20);
}
/* 后台/最小化：直接停掉动画，不再逐帧合成 */
.hidden .layer {
  animation-play-state: paused;
  will-change: auto;
}
/* 流光三层：各自错开位置和大小，才能看出"不同颜色的光在不同地方游走"。
   同样是"小尺寸布局 + scale 放大"，运行时不重绘。 */
.f1,
.f2,
.f3 {
  will-change: transform;
}
.f1 {
  width: 8vmax;
  height: 8vmax;
  left: calc(52vw - 4vmax);
  top: calc(48vh - 4vmax);
  animation: flow1 74s linear infinite;
}
.f2 {
  width: 7vmax;
  height: 7vmax;
  left: calc(16vw - 3.5vmax);
  top: calc(14vh - 3.5vmax);
  mix-blend-mode: screen;
  opacity: 0.85;
  animation: flow2 49s ease-in-out infinite alternate;
}
.f3 {
  width: 6vmax;
  height: 6vmax;
  left: calc(88vw - 3vmax);
  top: calc(78vh - 3vmax);
  mix-blend-mode: screen;
  opacity: 0.72;
  animation: flow3 61s ease-in-out infinite alternate;
}
.still .f1,
.still .f2,
.still .f3 {
  animation: none;
}
.still .f1 {
  transform: scale(20);
}
.still .f2 {
  transform: scale(17) translate(-4%, -3%);
}
.still .f3 {
  transform: scale(18) translate(3%, 4%);
}
.shade {
  position: absolute;
  inset: 0;
  background: radial-gradient(ellipse at 30% 40%, rgba(0, 0, 0, 0.05), rgba(0, 0, 0, 0.32));
}
.shade.flow {
  background:
    radial-gradient(ellipse at 42% 34%, rgba(0, 0, 0, 0) 18%, rgba(0, 0, 0, 0.34) 72%),
    linear-gradient(180deg, rgba(6, 8, 16, 0.18), rgba(6, 8, 16, 0.52));
}
@keyframes flow1 {
  from {
    transform: rotate(0deg) scale(19);
  }
  50% {
    transform: rotate(180deg) scale(22);
  }
  to {
    transform: rotate(360deg) scale(19);
  }
}
@keyframes flow2 {
  from {
    transform: translate(-6%, -4%) scale(15) rotate(-12deg);
  }
  to {
    transform: translate(9%, 7%) scale(19) rotate(26deg);
  }
}
@keyframes flow3 {
  from {
    transform: translate(7%, 6%) scale(17) rotate(-22deg);
  }
  to {
    transform: translate(-9%, -7%) scale(21) rotate(8deg);
  }
}
/* scale(1.15 → 1.3 → 1.15) on top of the ×20 blow-up. */
@keyframes spin {
  from {
    transform: rotate(0deg) scale(23);
  }
  50% {
    transform: rotate(180deg) scale(26);
  }
  to {
    transform: rotate(360deg) scale(23);
  }
}
.fade-enter-active {
  transition: opacity 1.2s ease;
}
.fade-enter-from {
  opacity: 0;
}
</style>
