<script setup lang="ts">
// Apple-style lyrics: the active line is anchored about a third down, lines below
// follow with a small stagger, far lines are softly blurred, words light up as sung.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { activeIndex } from '../lib/lyric'
import { dlColorOf } from '../lib/lyricColors'
import { current, now, player, seek } from '../stores/player'
import { settings } from '../stores/settings'

const props = withDefaults(
  defineProps<{
    light?: boolean
    compact?: boolean
    noSeek?: boolean
    scope?: 'main' | 'desktop'
    /** 外部时钟：桌面歌词窗没有音频实例，用插值出来的 60fps 时间喂进来 */
    clock?: () => number
  }>(),
  { light: false, compact: false, noSeek: false, scope: 'main' },
)

const box = ref<HTMLElement>()
const lineEls = ref<HTMLElement[]>([])
const dotsEl = ref<HTMLElement>()
const idx = ref(-1)
const tops = ref<number[]>([])
const dotsTop = ref(0)
const height = ref(600)
const manual = ref(false)
const manualOffset = ref(0)
let manualTimer: ReturnType<typeof setTimeout> | undefined
let raf = 0
let ro: ResizeObserver | undefined

const lines = computed(() => player.lyric.lines)
const showIntro = computed(() => lines.value.length > 0 && lines.value[0].time > 3)

function measure() {
  spanRow = -1
  spans = []
  tops.value = lineEls.value.map(el => el.offsetTop)
  dotsTop.value = dotsEl.value?.offsetTop ?? 0
  height.value = box.value?.clientHeight ?? 600
}
watch(
  () => [lines.value, settings.showTranslation, settings.showRoma, props.compact],
  async () => {
    lineEls.value = []
    idx.value = -1
    await nextTick()
    measure()
  },
  { immediate: true },
)

const anchor = computed(() => height.value * (props.compact ? 0.28 : 0.34))
const baseY = computed(() => {
  const top = idx.value >= 0 ? tops.value[idx.value] ?? 0 : dotsTop.value
  return anchor.value - top
})

/**
 * 位移交给外层 `.inner` 一个人做（rAF 里只改一个 transform），行内只负责
 * 模糊/颜色 —— 原来二十多行各自 translateY + will-change，每行一个合成层，
 * 透明置顶窗口里逐帧重合成就是"一顿一顿"的来源。
 */
const shiftY = computed(() => baseY.value - (manual.value ? manualOffset.value : 0))

function lineStyle(i: number) {
  const d = i - idx.value
  const dist = Math.abs(d)
  // 手动滚动（滚轮）期间抑制远处模糊：滚动中不做 blur，回位后再恢复
  const blur = settings.lyricBlur && !manual.value && dist > 0 ? Math.min(dist, 4) * (props.compact ? 0.5 : 0.85) : 0
  return { filter: blur ? `blur(${blur}px)` : 'none' }
}

function onWheel(e: WheelEvent) {
  manual.value = true
  manualOffset.value += e.deltaY
  const maxTop = tops.value[tops.value.length - 1] ?? 0
  manualOffset.value = Math.max(baseY.value - height.value * 0.8, Math.min(manualOffset.value, baseY.value + maxTop))
  clearTimeout(manualTimer)
  manualTimer = setTimeout(() => {
    manual.value = false
    manualOffset.value = 0
  }, 2600)
}

function click(i: number) {
  const l = lines.value[i]
  if (!l) return
  manual.value = false
  manualOffset.value = 0
  if (props.noSeek) return // 桌面歌词窗没有音频实例，点击不跳转
  seek(l.time)
}

let wordAt = 0
let spanRow = -1
let spans: HTMLElement[] = []

function tick() {
  raf = requestAnimationFrame(tick)
  const ls = lines.value
  if (!ls.length) return
  const t = props.clock ? props.clock() : now()
  const i = activeIndex(ls, t)
  if (i !== idx.value) idx.value = i
  // 词填充降到 ~25fps：再快人眼也看不出来，但每帧改一堆内联样式会一直重绘该行
  if (t - wordAt < 0.04) return
  wordAt = t
  const line = ls[i]
  if (line?.words && i >= 0) {
    // 行内 span 只在切行时查一次，之后一直复用
    if (spanRow !== i) {
      spanRow = i
      spans = Array.from(lineEls.value[i]?.querySelectorAll<HTMLElement>('.w') ?? [])
    }
    line.words.forEach((w, k) => {
      const p = w.end > w.start ? Math.min(1, Math.max(0, (t - w.start) / (w.end - w.start))) : t >= w.start ? 1 : 0
      const el = spans[k]
      if (el && el.dataset.p !== p.toFixed(2)) {
        el.dataset.p = p.toFixed(2)
        el.style.setProperty('--p', String(p))
      }
    })
  }
  // Pause dots fill up across the gap.
  if (dotsEl.value && i < 0 && ls[0]) {
    dotsEl.value.style.setProperty('--p', String(Math.min(1, t / ls[0].time)))
  }
}

onMounted(() => {
  raf = requestAnimationFrame(tick)
  ro = new ResizeObserver(() => measure())
  if (box.value) ro.observe(box.value)
})
onBeforeUnmount(() => {
  cancelAnimationFrame(raf)
  ro?.disconnect()
  clearTimeout(manualTimer)
})

function setRef(el: unknown, i: number) {
  if (el) lineEls.value[i] = el as HTMLElement
}

// 歌词外观：同一组件、两套独立设置——主界面歌词（scope=main，全屏卡拉OK可以调大）
// 与桌面歌词（scope=desktop）各读各的键，互不干扰。
// 必须写在组件根元素上——组件自身声明的 --size/--hl 会遮蔽外层继承来的同名变量。
/** #rrggbb → rgba(r,g,b,a)，桌面歌词要按透明度整体压暗而又不想用 CSS opacity
 * （根元素 opacity < 1 会让整个透明置顶窗被迫离屏合成，滚动就掉帧）。 */
function withAlpha(hex: string, a: number) {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim())
  if (!m) return hex
  const n = parseInt(m[1], 16)
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`
}

const rootStyle = computed(() => {
  const desk = props.scope === 'desktop'
  const colorKey = desk ? settings.dlColor : settings.lyricColor
  const size = desk ? settings.dlFontSize : settings.lyricFontSize
  const gap = desk ? settings.dlLineGap : settings.lyricLineGap
  const align = desk ? settings.dlAlign : settings.lyricAlign
  const s: Record<string, string> = {
    '--size': `${Math.round(size)}px`,
    '--gap': `${Math.round(gap)}px`,
    textAlign: align,
    '--origin': align === 'left' ? 'left' : align === 'right' ? 'right' : 'center',
  }
  if (desk) {
    const op = Math.min(1, Math.max(0.2, settings.dlOpacity))
    s['--hl'] = withAlpha(dlColorOf(colorKey).main, op)
    s['--dim'] = `rgba(255, 255, 255, ${0.42 * op})` // 悬浮窗透明底，用半透明白
  } else if (colorKey !== 'theme') {
    s['--hl'] = dlColorOf(colorKey).main
  }
  return s
})
</script>

<template>
  <div ref="box" class="lyrics" :class="{ light, compact, manual }" :style="rootStyle" @wheel.prevent="onWheel">
    <div v-if="!current" class="state">没有在播放</div>
    <div v-else-if="player.lyric.loading" class="state"><span class="spin" /></div>
    <div v-else-if="!lines.length" class="state">{{ player.lyric.error || '暂无歌词' }}</div>
    <div v-else class="inner" :style="{ transform: `translate3d(0, ${shiftY}px, 0)` }">
      <div
        ref="dotsEl"
        class="line dots-line"
        :class="{ active: idx < 0 && showIntro, hidden: !showIntro }"
        :style="lineStyle(-1)"
      >
        <span class="dots"><i /><i /><i /></span>
      </div>
      <div
        v-for="(l, i) in lines"
        :key="i"
        :ref="el => setRef(el, i)"
        class="line"
        :class="{ active: i === idx, past: i < idx, gap: !l.text }"
        :style="lineStyle(i)"
        @click="click(i)"
      >
        <div v-if="!l.text" class="dots small"><i /><i /><i /></div>
        <div v-else class="main">
          <template v-if="l.words && i === idx">
            <span v-for="(w, k) in l.words" :key="k" class="w">{{ w.text }}</span>
          </template>
          <template v-else>{{ l.text }}</template>
        </div>
        <div v-if="settings.showTranslation && l.trans" class="sub">{{ l.trans }}</div>
        <div v-if="settings.showRoma && l.roma" class="sub roma">{{ l.roma }}</div>
      </div>
      <div v-if="player.lyric.credits.length" class="credits" :style="lineStyle(lines.length)">
        <div v-for="c in player.lyric.credits" :key="c">{{ c }}</div>
      </div>
      <div class="tail" />
    </div>
  </div>
</template>

<style scoped>
.lyrics {
  --hl: var(--text);
  --dim: var(--text-3);
  --size: 22px;
  position: relative;
  height: 100%;
  overflow: hidden;
  mask-image: linear-gradient(to bottom, transparent 0, #000 9%, #000 82%, transparent 100%);
  -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 9%, #000 82%, transparent 100%);
}
.lyrics.light {
  --hl: #fff;
  --dim: rgba(255, 255, 255, 0.34);
  --size: clamp(26px, 2.5vw, 40px);
}
.lyrics.compact {
  --size: 19px;
}
.inner {
  padding: 0 8% 0 4%;
  /* 唯一在动的图层：所有行跟着它整体平移（弹簧曲线一次跑完，不会各行抢帧） */
  transition: transform 0.5s var(--ease-spring);
  will-change: transform;
}
.lyrics.manual .inner {
  /* 滚轮拖动时瞬时跟手，松手后才用弹簧慢慢回位 */
  transition: none;
}
.compact .inner {
  padding: 0 18px;
}
.state {
  height: 100%;
  display: grid;
  place-items: center;
  color: var(--dim);
  font-size: 15px;
  font-weight: 600;
}
.line {
  padding: calc(var(--size) * 0.42 + var(--gap, 0px)) 12px;
  margin: 0 -12px;
  border-radius: 12px;
  font-family: var(--font-display);
  font-size: var(--size);
  font-weight: 700;
  line-height: 1.22;
  letter-spacing: -0.012em;
  color: var(--dim);
  text-align: inherit;
  transform-origin: var(--origin, left) center;
  /* 只过渡颜色与模糊：位移全交给 .inner，行内不再建合成层 */
  transition: filter 0.45s ease, color 0.35s ease, background 0.2s ease;
  cursor: pointer;
}
.line:hover {
  background: rgba(127, 127, 127, 0.1);
}
.light .line:hover {
  background: rgba(255, 255, 255, 0.08);
}
.line.active {
  color: var(--hl);
}
.credits {
  margin-top: 28px;
  font-size: 12px;
  font-weight: 600;
  line-height: 1.7;
  color: var(--dim);
}
.sub {
  margin-top: 4px;
  font-size: 0.62em;
  font-weight: 600;
  line-height: 1.3;
  opacity: 0.85;
}
.roma {
  font-size: 0.5em;
}
.w {
  display: inline-block;
  white-space: pre;
  --p: 0;
  --x: calc(var(--p) * 130% - 15%);
  color: transparent;
  background-image: linear-gradient(90deg, var(--hl) calc(var(--x) - 15%), var(--dim) calc(var(--x) + 15%));
  -webkit-background-clip: text;
  background-clip: text;
  transform: translateY(calc(var(--p) * -0.05em));
  transition: transform 0.4s ease;
}
.line.active .sub {
  color: var(--hl);
  opacity: 0.7;
}
.dots-line.hidden {
  visibility: hidden;
  height: 0;
  padding: 0;
}
.dots {
  display: inline-flex;
  gap: calc(var(--size) * 0.3);
  padding: 8px 0;
  --p: 0;
}
.dots i {
  width: calc(var(--size) * 0.34);
  height: calc(var(--size) * 0.34);
  border-radius: 50%;
  background: var(--dim);
}
.dots-line.active .dots,
.line.gap.active .dots {
  animation: breathe 2.4s ease-in-out infinite;
}
.dots-line.active .dots i:nth-child(1) {
  background: color-mix(in srgb, var(--hl) calc(min(1, var(--p) * 3) * 100%), var(--dim));
}
.dots-line.active .dots i:nth-child(2) {
  background: color-mix(in srgb, var(--hl) calc(clamp(0, var(--p) * 3 - 1, 1) * 100%), var(--dim));
}
.dots-line.active .dots i:nth-child(3) {
  background: color-mix(in srgb, var(--hl) calc(clamp(0, var(--p) * 3 - 2, 1) * 100%), var(--dim));
}
.line.gap.active .dots i {
  background: var(--hl);
}
.dots.small {
  transform: scale(0.8);
  transform-origin: left center;
}
@keyframes breathe {
  0%,
  100% {
    transform: scale(0.94);
  }
  50% {
    transform: scale(1.06);
  }
}
.tail {
  height: 70vh;
}
</style>
