<script setup lang="ts">
/**
 * 柱状音波条（照 CyShineMusic 的 DesktopBottomSpectrum 抄的视觉与包络）：
 * pitch 8px、条宽 4px、圆角 2、两侧 14% 渐隐、最高 28px（总高 52）。
 *
 * 为什么不用 Web Audio 真频谱：`createMediaElementSource` 一旦碰到**跨源且没有
 * CORS** 的音频，会直接把输出变成静音（源站直链就是这样），这是会毁掉播放的
 * 事故级副作用，不能为了看得爽去赌。这里改成"跟节奏模拟"：用播放进度 + 音量
 * 驱动多正弦叠加，再套 CY 那套包络/削顶，视觉上一样有律动，且零风险。
 */
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { now, player } from '../stores/player'
import { settings } from '../stores/settings'

const PITCH = 9
const BAR_W = 5
// 播放页那颗是垫在胶囊下面的背景条：够长才能从胶囊背后穿上去
const MAX_H = 128
const BOX_H = 152
const PAD = 6

const el = ref<HTMLCanvasElement>()
let raf = 0
let last = 0
const levels: number[] = []
const avgs: number[] = []
let seed = 0.7351
const rnd = () => {
  seed = (seed * 9301 + 49297) % 233280
  return seed / 233280
}

function roundRect(g: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  const rr = Math.min(r, w / 2, h / 2)
  g.beginPath()
  g.moveTo(x + rr, y)
  g.arcTo(x + w, y, x + w, y + h, rr)
  g.arcTo(x + w, y + h, x, y + h, rr)
  g.arcTo(x, y + h, x, y, rr)
  g.arcTo(x, y, x + w, y, rr)
  g.closePath()
}

function draw(ts: number) {
  raf = requestAnimationFrame(draw)
  const c = el.value
  if (!c) return
  const dpr = Math.min(2, window.devicePixelRatio || 1)
  const w = c.clientWidth || 300
  if (c.width !== Math.round(w * dpr) || c.height !== Math.round(BOX_H * dpr)) {
    c.width = Math.round(w * dpr)
    c.height = Math.round(BOX_H * dpr)
  }
  const g = c.getContext('2d')
  if (!g) return
  const dt = Math.min(0.05, (ts - last) / 1000 || 0.016)
  last = ts
  g.setTransform(dpr, 0, 0, dpr, 0, 0)
  g.clearRect(0, 0, w, BOX_H)

  const n = Math.max(10, Math.floor(w / PITCH))
  const t = now()
  const playing = player.playing && player.duration > 0
  // 播放中才有能量；暂停时回落到 0，柱子自然落下
  const vol = 0.35 + 0.65 * Math.min(1, Math.max(0, settings.volume))
  const style = getComputedStyle(c)
  const color = style.getPropertyValue('--wave').trim() || '#3481fa'
  g.fillStyle = color

  for (let i = 0; i < n; i++) {
    const f = i / Math.max(1, n - 1) // 0 = 低频（跳得高），1 = 高频（跳得矮）
    let target = 0
    if (playing) {
      const s1 = Math.sin(t * (2.1 + f * 6.5) + i * 0.7)
      const s2 = Math.sin(t * (5.3 + f * 11.0) + i * 1.9)
      const s3 = Math.sin(t * (0.9 + f * 2.2) + i * 0.31)
      const raw = (0.55 + 0.45 * s1) * (0.6 + 0.4 * s2) * (0.78 + 0.22 * s3)
      const noise = (rnd() - 0.5) * 0.12
      target = Math.max(0, raw * (1 - 0.55 * f) + noise) * vol
    }
    // 包络：慢跟随 avg → rise → 快起落（CY 的 averageStep / release / attack）
    const prevAvg = avgs[i] ?? 0
    avgs[i] = prevAvg + (target - prevAvg) * (1 - Math.exp(-dt / 0.85))
    const cur = levels[i] ?? 0
    const rising = target > cur
    const k = rising ? 1 - Math.exp(-dt * 14) : 1 - Math.exp(-dt / 0.18)
    let v = cur + (target - cur) * k
    if (v < 0.003) v = 0
    levels[i] = v

    const x = i * PITCH + PITCH / 2
    const hgt = 2 + v * MAX_H
    // 两侧 14% 宽度渐隐，避免两端像被切断
    const edge = Math.min(i / Math.max(1, n * 0.14), (n - 1 - i) / Math.max(1, n * 0.14), 1)
    g.globalAlpha = Math.max(0, edge) * 0.9
    roundRect(g, x - BAR_W / 2, BOX_H - PAD - hgt, BAR_W, hgt, 2)
    g.fill()
  }
  g.globalAlpha = 1
}

function kick() {
  if (!raf) raf = requestAnimationFrame(draw)
}

onMounted(() => {
  kick()
})
onBeforeUnmount(() => {
  if (raf) cancelAnimationFrame(raf)
  raf = 0
})

// 暂停时把柱子放下去再停 rAF，省电
watch(
  () => player.playing,
  p => {
    if (p) kick()
  },
)
</script>

<template>
  <canvas ref="el" class="spectrum" aria-hidden="true" />
</template>

<style scoped>
.spectrum {
  --wave: var(--accent, #3481fa);
  display: block;
  /* CY 的 DesktopBottomSpectrum 按 pitch 铺满整条可用宽度（
     count = floor(width / pitch)），这里同样交给容器定宽，不再写死 520px。 */
  width: 100%;
  height: 152px;
  pointer-events: none;
}
</style>
