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
    /** 外部跳转：桌面歌词窗没有 audio，点击行交给主窗口 seek */
    seekFn?: (t: number) => void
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
  wordBoxes = []
  lastPhase = []
  tops.value = lineEls.value.map(el => el.offsetTop)
  dotsTop.value = dotsEl.value?.offsetTop ?? 0
  height.value = box.value?.clientHeight ?? 600
}
// 桌面歌词和主界面歌词的翻译/罗马音开关是分开的两对（settings.dlShowTranslation /
// dlShowRoma 与 showTranslation / showRoma），这里按 scope 取，别互相牵连。
const showTrans = computed(() =>
  props.scope === 'desktop' ? settings.dlShowTranslation : settings.showTranslation,
)
const showRomaOn = computed(() => (props.scope === 'desktop' ? settings.dlShowRoma : settings.showRoma))

watch(
  () => [lines.value, showTrans.value, showRomaOn.value, props.compact],
  async () => {
    lineEls.value = []
    idx.value = -1
    await nextTick()
    measure()
  },
  { immediate: true },
)

const anchor = computed(() => {
  // 桌面歌词不锁行数：当前行永远在可视区正中，窗口拉大上下自然多显示，
  // 拉到最小就只剩这一行，超出部分靠容器裁掉。
  if (props.compact) return height.value * 0.5
  return height.value * 0.34
})
const baseY = computed(() => {
  const top = idx.value >= 0 ? tops.value[idx.value] ?? 0 : dotsTop.value
  // 桌面歌词按「行的中心」压在中线上，而不是行顶边——差这半行，看着就是整体偏下
  const half = props.compact && idx.value >= 0 ? (lineEls.value[idx.value]?.offsetHeight ?? 0) / 2 : 0
  return anchor.value - top - half
})

/**
 * 位移交给外层 `.inner` 一个人做（rAF 里弹簧积分后只写一个 transform），行内只
 * 负责模糊 —— 二十多行各自 translateY + will-change 会让每行一个合成层，
 * 透明置顶窗口里逐帧重合成就是"一顿一顿"的来源。
 */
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
  // 桌面歌词窗没有 audio：时间点转给主窗口去 seek（滚轮翻过之后点哪行就从哪行唱）
  if (props.seekFn) {
    props.seekFn(l.time)
    return
  }
  if (props.noSeek) return // 只展示不跳转的场合
  seek(l.time)
}

// ---- 逐字波：照 CyShineMusic 的 KaraokeLineText ----
// CY 的算法：每个字形按它到"扫描前沿"的像素距离决定抬升与亮度
//   lift    = 字号 * 0.10        （未唱的字下沉这么多）
//   range   = 字号 * 3           （前沿两侧的影响范围）
//   phase   = clamp((cx - front + range/2) / range, 0, 1)
//   dy      = lift * phase       （phase=1 未唱→下沉；0 已唱→回位）
//   亮度    = 1 - phase          （前沿附近自然羽化，不需要单独 fade 带）
// front 由当前正在唱的那个字在像素上的推进位置给出，所以波与音频严格同步。
let spanRow = -1
let spans: HTMLElement[] = []
/** row：这个字所属的「视觉行」——一句歌词被窗口宽度折成两行时，两行的字要分开算前沿 */
let wordBoxes: { el: HTMLElement; left: number; right: number; cx: number; row: number }[] = []
let lastPhase: number[] = []
let fontSize = 22

function measureWords() {
  const line = lineEls.value[idx.value]
  if (!line || !spans.length) {
    wordBoxes = []
    lastPhase = []
    return
  }
  const lr = line.getBoundingClientRect()
  fontSize = parseFloat(getComputedStyle(line).fontSize) || 22
  wordBoxes = spans.map(el => {
    const r = el.getBoundingClientRect()
    return {
      el,
      left: r.left - lr.left,
      right: r.right - lr.left,
      cx: (r.left + r.right) / 2 - lr.left,
      // 6px 一格：同一视觉行的字 top 相同，折行后 top 会跳到下一行
      row: Math.round((r.top - lr.top) / 6),
    }
  })
  lastPhase = wordBoxes.map(() => -1)
}

/** 每个字的播放进度（0..1）。 */
function wordProgress(w: { start: number; end: number }, t: number) {
  if (w.end > w.start) return Math.min(1, Math.max(0, (t - w.start) / (w.end - w.start)))
  return t >= w.start ? 1 : 0
}

function paintWave(words: { start: number; end: number }[], t: number) {
  if (!wordBoxes.length) return
  const ps = words.map(w => wordProgress(w, t))
  const half = fontSize * 1.5
  const range = fontSize * 3
  const paint = (k: number, phase: number) => {
    if (Math.abs(phase - lastPhase[k]) > 0.008) {
      lastPhase[k] = phase
      wordBoxes[k].el.style.setProperty('--ph', phase.toFixed(3))
    }
  }
  // 一句话被窗口折成两行时，第二行的字 x 坐标又回到左边：如果还按「一维前沿」
  // 跨视觉行算，第一行唱到末尾时第二行整段都会被判成已唱、提前亮起来。
  // 所以按视觉行分组，每组各算各的前沿；行外的组直接按唱没唱过给全亮/全暗。
  const rows = new Map<number, number[]>()
  for (let k = 0; k < wordBoxes.length; k++) {
    const key = wordBoxes[k].row
    const arr = rows.get(key)
    if (arr) arr.push(k)
    else rows.set(key, [k])
  }
  for (const idxs of rows.values()) {
    let allDone = true
    let anyActive = false
    for (const k of idxs) {
      const p = ps[k] ?? 0
      if (p >= 1) continue
      allDone = false
      if (p > 0) anyActive = true
    }
    if (allDone) {
      for (const k of idxs) paint(k, 0)
      continue
    }
    if (!anyActive) {
      // 还没唱到这行：整行暗着等
      for (const k of idxs) paint(k, 1)
      continue
    }
    // 本视觉行内：前沿取已唱完字的最右边界，正在唱的字按进度落位
    let front = -1e9
    for (const k of idxs) {
      const p = ps[k] ?? 0
      const box = wordBoxes[k]
      if (p >= 1) front = Math.max(front, box.right)
      else if (p > 0) front = Math.max(front, box.left + p * (box.right - box.left))
    }
    for (const k of idxs) {
      const box = wordBoxes[k]
      const phase = Math.min(1, Math.max(0, (box.cx - front + half) / range))
      paint(k, phase)
    }
  }
}

// ---- 换行：照 CY 的 karaoke_lyrics_view 那条「精确 stagger」路径 ----
// CY 的换行其实不是整体弹簧：定好目标后列表直接 jumpTo 到位，然后**每一行**
// 从位移量出发、按行序错峰（首行 0ms，往下依次 +50ms、步长 /1.05）用
// stiffness 200 / dampingRatio 1.1 的弹簧回 0（lyric_line.dart:29-31）。
// 所以看到的是「整块瞬移 + 从上往下的一次波浪」，不是一整块滑过去。
const innerEl = ref<HTMLElement>()
let lastFrame = 0
let shownY = NaN

const STAG_K = 200
const STAG_C = 2 * Math.sqrt(200) * 1.1
const STAG_DELAY0 = 50
const STAG_DECAY = 1.05

type Wave = { el: HTMLElement; y: number; v: number; delay: number }
let waves: Wave[] = []

function clearWaves() {
  for (const w of waves) {
    w.el.style.transform = ''
    w.el.style.willChange = ''
  }
  waves = []
}

/**
 * shift = 列表这一步整体上移/下移了多少；每行先反向偏这么多，再弹回去。
 *
 * 覆盖范围与延迟基准都照 CY（karaoke_lyrics_view.dart:585-620 +
 * lyric_line.dart:96-113）：
 *  - 不是「当前行上下各几行」，而是**可视区里的每一行**，否则视口边缘会有一行
 *    不带反向偏移直接跳到新位置 —— 那一下就是肉眼看到的「闪」；
 *  - 延迟基准是 `_firstVisibleLyricIndex()`（首个可见行），不是 activeIndex；
 *  - 位移小于 0.5px 直接归零（CY 的 `start.abs() < 0.5` 分支）。
 */
function startStagger(shift: number) {
  clearWaves()
  const abs = Math.abs(shift)
  if (abs < 0.5 || abs > 400) return
  const els = lineEls.value
  const topsArr = tops.value
  const H = height.value || 600
  const anchorY = shownY // 跳之前的落点
  // 首个可见行：跳之后落在视口里的第一行（含顶部略微露出的一行）
  let visibleStart = -1
  for (let k = 0; k < els.length; k++) {
    const y = (topsArr[k] ?? 0) + baseY.value
    if (y > -H * 0.25 && y < H) {
      visibleStart = k
      break
    }
  }
  if (visibleStart < 0) visibleStart = Math.max(0, idx.value - 2)
  for (let k = 0; k < els.length; k++) {
    const el = els[k]
    if (!el) continue
    // 略超出视口一屏的行也带上：拖动/高亮时边缘不会露馅
    const y = (topsArr[k] ?? 0) + anchorY
    if (y < -H || y > H * 2) continue
    let delay = 0
    let step = STAG_DELAY0
    for (let d = Math.abs(k - visibleStart); d > 0; d--) {
      delay += step
      step /= STAG_DECAY
    }
    el.style.willChange = 'transform'
    el.style.transform = `translate3d(0, ${shift.toFixed(2)}px, 0)`
    waves.push({ el, y: shift, v: 0, delay })
  }
}

function stepWaves(dt: number) {
  if (!waves.length) return
  let alive = false
  for (const w of waves) {
    if (w.delay > 0) {
      w.delay -= dt * 1000
      alive = true
      continue
    }
    let remaining = dt
    let y = w.y
    while (remaining > 0) {
      const step = Math.min(remaining, 1 / 120)
      const a = -STAG_K * y - STAG_C * w.v
      w.v += a * step
      y += w.v * step
      remaining -= step
    }
    w.y = y
    if (Math.abs(y) < 0.25 && Math.abs(w.v) < 4) {
      w.el.style.transform = ''
      w.el.style.willChange = ''
      continue
    }
    alive = true
    w.el.style.transform = `translate3d(0, ${y.toFixed(2)}px, 0)`
  }
  if (!alive) waves = []
}

function tick() {
  raf = requestAnimationFrame(tick)
  const ls = lines.value
  const stamp = performance.now()
  let dt = lastFrame ? (stamp - lastFrame) / 1000 : 1 / 60
  lastFrame = stamp
  dt = Math.min(dt, 0.05)
  if (!ls.length) return
  const t = props.clock ? props.clock() : now()
  const i = activeIndex(ls, t)
  if (i !== idx.value) idx.value = i
  const line = ls[i]

  if (line?.words && i >= 0) {
    // 行内 span 只在切行时查一次，之后一直复用。
    // 必须等 Vue 把新行的 span 挂上（idx 刚变时这一帧还是旧 DOM），
    // 所以「行号变了 / 数量对不上 / 节点已脱离」都重查一次，下一帧自然收敛。
    const stale = spanRow !== i || spans.length !== line.words.length || !spans[0]?.isConnected
    if (stale) {
      spanRow = i
      spans = Array.from(lineEls.value[i]?.querySelectorAll<HTMLElement>('.w') ?? [])
      measureWords()
    }
    if (wordBoxes.length) paintWave(line.words, t)
  } else if (spanRow !== -1) {
    spanRow = -1
    spans = []
    wordBoxes = []
    lastPhase = []
  }

  // 列表直接落位（CY 的 jumpTo），位移手感全交给每行的 stagger 波浪
  const target = baseY.value - (manual.value ? manualOffset.value : 0)
  if (!Number.isNaN(shownY) && Math.abs(target - shownY) > 0.5 && !manual.value) {
    startStagger(shownY - target)
  }
  shownY = target
  if (innerEl.value) innerEl.value.style.transform = `translate3d(0, ${target.toFixed(2)}px, 0)`
  stepWaves(dt)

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
  clearWaves()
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
  const weight = Math.min(900, Math.max(300, Math.round(desk ? settings.dlWeight : settings.lyricWeight)))
  const s: Record<string, string> = {
    '--size': `${Math.round(size)}px`,
    '--gap': `${Math.round(gap)}px`,
    '--w': String(weight),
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
  <div ref="box" class="lyrics" :class="{ light, compact, manual, desk: scope === 'desktop' }" :style="rootStyle" @wheel.prevent="onWheel">
    <div v-if="!current" class="state">没有在播放</div>
    <div v-else-if="player.lyric.loading" class="state"><span class="spin" /></div>
    <div v-else-if="!lines.length" class="state">{{ player.lyric.error || '暂无歌词' }}</div>
    <div v-else ref="innerEl" class="inner">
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
        <div v-if="showTrans && l.trans" class="sub">{{ l.trans }}</div>
        <div v-if="showRomaOn && l.roma" class="sub roma">{{ l.roma }}</div>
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
  /* 唯一在动的图层：位移由 rAF 里的弹簧积分写入，见 tick() */
  will-change: transform;
}
.compact .inner {
  /* 跟封面/歌名行同一个左右边界（.float 内边距 10 − .song 的 -2 = 8）：
     左对齐时歌词第一个字和封面左缘齐，右对齐时末字和封面右缘齐。
     行内还有 .line 的 12px margin/padding 互相抵消，所以这里写 8 而不是 20。 */
  padding: 0 8px;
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
  /* 字重由 rootStyle 的 --w 给（主界面 / 桌面歌词各自一套） */
  font-weight: var(--w, 700);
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
/* 桌面歌词窗里只有字：那层 hover 灰底（主界面用来提示「点这行可跳到这句」）
   在这里既没用、又会在鼠标扫过时浮出一个整行宽的方块 —— 就是用户说的「框」。 */
.desk .line:hover {
  background: transparent;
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
  /* --ph: 0 = 已唱完（回位、全亮）；1 = 还没唱到（下沉 0.1em、暗）。
     默认必须是 1：新行切进来的第一帧，span 才刚挂进 DOM、paintWave 还没写值，
     如果默认是 0 就会先整行「全亮 + 回位」闪一帧，下一帧才变暗下沉 ——
     真机上换行那一下的「闪」就是它。 */
  --ph: 1;
  color: color-mix(in srgb, var(--hl) calc((1 - var(--ph)) * 100%), var(--dim));
  transform: translateY(calc(var(--ph) * 0.1em));
  will-change: transform;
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
