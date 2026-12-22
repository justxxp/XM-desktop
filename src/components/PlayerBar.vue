<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { fmtTime } from '../lib/format'
import { qualityChoices, qualityTiers, tierLabel, tierOf } from '../lib/qualityChoices'
import { QUALITY_NAMES, SOURCE_NAMES } from '../lib/types'
import type { Quality } from '../lib/types'
import { isLiked, toggleLike } from '../stores/library'
import { current, next, player, prev, requalify, seek, toggle } from '../stores/player'
import { settings } from '../stores/settings'
import { songMenu } from '../stores/songMenu'
import { aliasOf } from '../stores/userapi'
import { openMenu, ui } from '../stores/ui'
import Cover from './Cover.vue'
import Icon from './Icon.vue'
import Slider from './Slider.vue'

const scrub = ref<number | null>(null)
const shownTime = computed(() => scrub.value ?? player.time)
const lastVolume = ref(0.8)
const volIcon = computed(() => (settings.volume === 0 ? 'mute' : settings.volume < 0.5 ? 'volumeLow' : 'volume'))
function toggleMute() {
  if (settings.volume > 0) {
    lastVolume.value = settings.volume
    settings.volume = 0
  } else settings.volume = lastVolume.value || 0.6
}

// 播放模式：参考 CyShineMusic 的 PlayerPlaybackMode（player_models.dart:17）
// 三态循环 —— 随机 → 单曲循环 → 列表循环（cyclePlaybackMode 就是单击往下推一格）
type Mode = 'shuffle' | 'repeatOne' | 'repeatAll'
const mode = computed<Mode>(() =>
  settings.shuffle ? 'shuffle' : settings.repeat === 'one' ? 'repeatOne' : 'repeatAll',
)
/** 胶囊最窄多少 px。低于这个数，音质徽标会顶到播放键上 —— 百分比再小也按这个兜底。
 *  按当前控件实测量出来：封面 54 + 歌名（可缩到 0）+ 三键 194 + 音质/平台/音量/时间 234
 *  + 间距 ≈ 590，留出长歌名和悬停余量取 720。 */
const PILL_MIN_PX = 620
/* 间距跟着「胶囊自己的宽度」收，不跟窗口：用户把胶囊拖到最窄时，三块之间要几乎并上。
   620px → 4px，1400px → 14px，中间线性（以前用 vw，窗口 1280 时永远是 14，所以怎么拖都不变）。 */
const pillGap = computed(() => Math.round(Math.min(14, Math.max(4, (box.value.w - 560) / 60))))
const pillStyle = computed(() => {
  if (settings.playerStyle !== 'pill') return null
  return {
    width: `max(${PILL_MIN_PX}px, ${settings.playerWidth}%)`,
    maxWidth: '100%',
    '--pgap': `${pillGap.value}px`,
  }
})
const MODE_ICON: Record<Mode, string> = { shuffle: 'shuffle', repeatOne: 'repeat1', repeatAll: 'repeat' }
const MODE_LABEL: Record<Mode, string> = { shuffle: '随机播放', repeatOne: '单曲循环', repeatAll: '列表循环' }
function cycleMode() {
  if (settings.shuffle) {
    settings.shuffle = false
    settings.repeat = 'one'
  } else if (settings.repeat === 'one') {
    settings.repeat = 'all'
  } else {
    settings.shuffle = true
    settings.repeat = 'off'
  }
}

// 音质/平台：胶囊右区一个两排徽标（上排平台、下排音质），只在鼠标进胶囊时出现
/* 胶囊上的音质短标签：逐条照搬 CyShineMusic 的 desktopQualityBadgeText ——
   Master / Atmos+ / Atmos / Hi-Res / 24-bit / WAV / APE / FLAC / 320K / 192K / 128K。
   一两个词能塞进 46px 宽的小格子，中文「全景声 Plus」那类塞不进去。 */
const QUALITY_SHORT: Record<string, string> = {
  master: 'Master',
  atmos_plus: 'Atmos+',
  atmos: 'Atmos',
  hires: 'Hi-Res',
  flac24bit: '24-bit',
  wav: 'WAV',
  ape: 'APE',
  flac: 'FLAC',
  ogg: 'OGG',
  '320k': '320K',
  '192k': '192K',
  '128k': '128K',
}
const qualityLabel = computed(() => {
  // 实际取链命中的音质优先（PlayerBar 就是唯一权威显示处，别处不许再算一套）
  const actual = player.quality
  const q = actual || settings.quality
  const name = tierLabel(q) || (q ? QUALITY_SHORT[q] || q.toUpperCase() : '')
  if (!name) return ''
  return actual ? name : `${name}*`
})
const platformName = computed(() => {
  // 实际在播的来源优先：本地文件被删后自动换到别的平台副本时，queue 里的 source 还是 'local'
  const src = (player.src || current.value?.source) as string | undefined
  if (!src) return ''
  if (src === 'local') return '本地'
  return (SOURCE_NAMES as Record<string, string>)[src] || src.toUpperCase()
})
const qualityTitle = computed(() => {
  // 本地文件探测出来的是真实码率（可能是 256k/192k，不在 QUALITY_NAMES 里），原样显示
  // 探测出来的档位可能不在命名表里（ogg / 256k），直接大写更整齐
  const actual = player.quality ? QUALITY_NAMES[player.quality] ?? player.quality.toUpperCase() : ''
  const want = QUALITY_NAMES[settings.quality]
  const head = platformName.value ? `${platformName.value}` : ''
  if (actual) return `${head ? head + ' · ' : ''}实际 ${actual}（设定 ${want}）`
  return `${head ? head + ' · ' : ''}设定 ${want}，还没取到实际音质`
})

/** 音源别名（两字）：点一下列音质，选了就重新取链换着播，失败则保持原样 */
const viaAlias = computed(() => aliasOf(null, player.via))
/** 胶囊上的单个徽标：左边认到哪个源、右边是音质，中间一个间隔点，例如「洛雪·无损」 */
const badgeWho = computed(() => viaAlias.value || platformName.value)
const badgeQ = computed(() => qualityLabel.value.replace(/\*$/, ''))
/** 星号 = 还没拿到实际音质，现在显示的是设定值（压小、变淡，别抢主语） */
const badgeEstimated = computed(() => qualityLabel.value.endsWith('*'))
/* 平台徽标的 tooltip：模板属性里不能嵌套反引号，只能搬到脚本里拼 */
const platformBadgeTitle = computed(() => {
  const via = viaAlias.value ? `（音源：${viaAlias.value}）` : ''
  return `平台：${platformName.value}${via}`
})

const badgeTitle = computed(() => {
  const via = player.via ? `音源 ${player.via}` : ''
  return [via, qualityTitle.value, '点击换音质重取'].filter(Boolean).join(' · ')
})
/* 点音质徽标：照 CY 的 buildDesktopCapsuleQualityMenuItems ——
   只列这首歌**真实带的**档位，每档后面跟音源给的真实大小，当前档打勾且不再触发重取。
   （以前这里写死 flac24bit/flac/320k/128k 四档、也没有大小，和下载菜单对不上。） */
function pickQuality(e: MouseEvent) {
  const one = current.value
  if (!one) return
  // 元数据带的 ∪ 音源声明支持的：元数据缺档（QQ 常缺母带）时菜单里也要能选，size 留空。
  const list = qualityTiers(one)
  const now = tierOf(player.quality)
  openMenu(
    e,
    list.map(({ q, label, size }) => ({
      label: `${now === q ? '✓ ' : ''}${label}${size ? ` · ${size}` : ''}`,
      action: () => {
        if (now === q) return
        void requalify(q)
      },
    })),
  )
}

const volPercent = computed(() => Math.round(settings.volume * 100))

/* 音量浮窗：跟 QUE 的 PlayerControl 一样 —— 悬停按钮一小会儿才弹，
   离开按钮或浮窗后给一小段宽限再收，中间穿过空隙不会闪。 */
const volOpen = ref(false)
let volOpenT: number | null = null
let volCloseT: number | null = null
function volIn() {
  if (volCloseT) {
    clearTimeout(volCloseT)
    volCloseT = null
  }
  if (volOpen.value || volOpenT) return
  volOpenT = window.setTimeout(() => {
    volOpenT = null
    volOpen.value = true
  }, 280)
}
function volOut() {
  if (volOpenT) {
    clearTimeout(volOpenT)
    volOpenT = null
  }
  if (volCloseT) clearTimeout(volCloseT)
  volCloseT = window.setTimeout(() => {
    volCloseT = null
    volOpen.value = false
  }, 220)
}
function volSet(e: Event) {
  const v = Number((e.target as HTMLInputElement).value) / 100
  settings.volume = v
  if (v > 0) lastVolume.value = v
}

// 鼠标在音量按钮上滚轮直接调音量（每次 5%，和播放条其余交互一致）
function volWheel(e: WheelEvent) {
  const step = e.deltaY > 0 ? -0.05 : 0.05
  settings.volume = Math.min(1, Math.max(0, Math.round((settings.volume + step) * 100) / 100))
  if (settings.volume > 0) lastVolume.value = settings.volume
}

const router = useRouter()
function more(e: MouseEvent) {
  if (current.value) songMenu(e, [current.value], { router })
}

/* 封面：左键直接进播放页（不放菜单，避免延迟），右键在鼠标位置出歌单菜单 */
function openPlaying() {
  if (!current.value) return
  ui.nowPlaying = true
}
/* 整个胶囊右键都出菜单（封面只是它的一部分）。
   必须把真事件传下去：songMenu → openMenu 里要调 e.preventDefault()，
   早先拆成 {clientX, clientY} 的假对象，右键就直接抛 TypeError 了。 */
function onArtMenu(e: MouseEvent) {
  more(e)
}


/* 环绕进度：参照 CyShineMusic 的 toolbar_capsule —— 不画一条直线，
   而是把胶囊轮廓本身当路径，按播放比例描出前一段（半围绕）。
   轮廓长度用矩形解析算：两条直边 + 一个整圆（两端半圆合成）。
   它和最右那条数字进度条是同一份播放时间，只是表达方式不同。 */
const pill = ref<HTMLElement>()
const box = ref({ w: 0, h: 0 })
let ro: ResizeObserver | null = null

function measure() {
  const el = pill.value
  if (!el) return
  box.value = { w: el.clientWidth, h: el.clientHeight }
  // 弧、命中区、气泡一律用 border box 坐标。绝对定位子元素的包含块是 padding box，
  // 而 padding box 的左上角就等于 border box 左上角（pill 没有 border），所以不用折 padding。
}

onMounted(async () => {
  await nextTick()
  measure()
  if (typeof ResizeObserver !== 'undefined' && pill.value) {
    ro = new ResizeObserver(measure)
    ro.observe(pill.value)
  }
})
onBeforeUnmount(() => ro?.disconnect())

const stroke = 2.2
const geo = computed(() => {
  const w = box.value.w
  const h = box.value.h
  if (!w || !h) return null
  const w2 = Math.max(w - stroke * 2, stroke)
  const h2 = Math.max(h - stroke * 2, stroke)
  const r = h2 / 2
  return {
    w, h, w2, h2, r,
    len: 2 * (w2 - h2) + Math.PI * h2,
    x: stroke,
    y: stroke,
  }
})
const progress = computed(() => {
  const d = player.duration
  if (!d) return 0
  return Math.min(1, Math.max(0, shownTime.value / d))
})
/* 底轨（track）：**只画顶部那条直线**，和 arcFill 共用 lineMetrics 的几何。
   原来是照 CY 的 desktop_capsule_progress_arc.dart 画上半圈整条轮廓（左中点 9 点 →
   过顶边 → 右中点 3 点）。但真机上左右两段圆角既不参与进度映射、也不响应按下，
   留着就是两条看着像进度、却永远不填的空弧。按用户要求退成直线。 */
const arcTrack = computed(() => {
  const g = geo.value
  if (!g) return { d: '', len: 0 }
  const m = lineMetrics(g.w, g.h)
  return { d: `M ${m.x0} ${m.y} L ${m.x1} ${m.y}`, len: Math.max(1, m.straight) }
})
/* 填色只填顶部直线：和 lineFraction / linePoint 用同一段几何，
   不然会出现「鼠标在直线上，进度环却按弧长比例跑到别处」。 */
const arcFill = computed(() => {
  const g = geo.value
  if (!g) return { d: '', len: 0 }
  const m = lineMetrics(g.w, g.h)
  return { d: `M ${m.x0} ${m.y} L ${m.x1} ${m.y}`, len: Math.max(1, m.straight) }
})
const dash = computed(() => `${arcFill.value.len} ${arcFill.value.len}`)
const offset = computed(() => arcFill.value.len * (1 - progress.value))

/* —— 进度拖拽几何 ——
   曾经逐条移植过 CY 的 DesktopCapsuleArcScrubber（命中带 = 弧带、fraction = 弧长反解、
   气泡画在弧点）。真机上圆角段始终贴不住弧，已按用户要求退化为「只在顶部直线」：
   几何见下面的 lineMetrics / lineFraction / linePoint / onLineBand。 */
const CAP_INSET = stroke // _kArcInset
const CAP_OUTER = 8 // 命中带外扩，CY 取 max(outerHitMargin, 8)
const CAP_TOP_IN = 10 // 直段内侧

type Pt = { x: number; y: number }
const clamp01 = (v: number) => Math.min(1, Math.max(0, v))

/* —— 顶部直线段进度 ——
   原先照 CY 做的是「沿胶囊上半圈按弧长换算」：圆角段用 atan2 反解角度，直段用 x 线性。
   真机上两端一直贴不住：手一偏 dy 就翻号，圆角段和直段的斜率不连续，拖到两头气泡
   会从弧顶飞出去。这里按用户的意思退一步 —— **只在胶囊最上面那条直线上做进度**，
   左右两个圆角既不参与映射、也不响应按下。代价是圆角的底轨不再填色，
   换来的是「鼠标指哪儿，进度就到哪儿」。 */
function lineMetrics(w: number, h: number) {
  const r = h / 2 - CAP_INSET
  const x0 = CAP_INSET + r // 直线左端
  const x1 = Math.max(x0, w - CAP_INSET - r) // 直线右端
  const y = CAP_INSET // 直线所在的 y（= stroke）
  return { r, x0, x1, y, straight: Math.max(0, x1 - x0) }
}
function lineFraction(p: Pt, w: number, h: number) {
  const m = lineMetrics(w, h)
  if (m.straight <= 0) return w > 0 ? clamp01(p.x / w) : 0
  return clamp01((p.x - m.x0) / m.straight)
}
function linePoint(f: number, w: number, h: number): Pt {
  const m = lineMetrics(w, h)
  return { x: m.x0 + clamp01(f) * m.straight, y: m.y }
}
/* 命中带 = 顶部那条线上下各一点（上 8px、下 10px），两端也只到直线端，
   圆角区不再抢鼠标 —— 之前圆角段「按不到」「按了乱跳」都是这块。 */
function onLineBand(p: Pt, w: number, h: number) {
  const m = lineMetrics(w, h)
  if (m.straight <= 0) return false
  return p.x >= m.x0 - CAP_OUTER && p.x <= m.x1 + CAP_OUTER && p.y >= m.y - CAP_OUTER && p.y <= m.y + CAP_TOP_IN
}

const hoverFrac = ref<number | null>(null)
const dragging = ref(false)
const hoverHint = computed(() => {
  const f = hoverFrac.value
  const g = geo.value
  if (f == null || !g) return null
  const p = linePoint(f, g.w, g.h)
  // 照 CY desktop_capsule_progress_arc：气泡宽 48，只在贴边时被夹住，其余时间跟着弧点走
  const half = 24
  return { x: Math.min(g.w - half, Math.max(half, p.x)), y: p.y, time: player.duration * f }
})
function localPt(e: PointerEvent): Pt | null {
  const el = pill.value
  if (!el) return null
  const r = el.getBoundingClientRect()
  if (r.width <= 0) return null
  return { x: e.clientX - r.left, y: e.clientY - r.top }
}
/* 悬停：只有落在弧带里才出刻度（CY 的 MouseRegion.onHover）；拖拽中不受带宽限制 */
function onPillMove(e: PointerEvent) {
  if (settings.playerStyle === 'bottom') return
  const p = localPt(e)
  const g = geo.value
  if (!p || !g) return
  if (!dragging.value && !onLineBand(p, g.w, g.h)) {
    hoverFrac.value = null
    return
  }
  hoverFrac.value = lineFraction(p, g.w, g.h)
}
/* 点击/拖动：落点和气泡用同一个 fraction（CY 的 GestureDetector.onTapDown / onPanUpdate） */
function onSeekDown(e: PointerEvent) {
  if (settings.playerStyle === 'bottom' || !(player.duration > 0)) return
  // 只有「按钮/输入控件」不吃这次按下；其余位置（含两端圆角、封面左边）都按弧长换算，
  // 所以最左/最右按下去也不会掉进另一套线性坐标里
  if ((e.target as HTMLElement | null)?.closest('button, input, .volcard, .left')) return
  const p = localPt(e)
  const g = geo.value
  if (!p || !g) return
  // 只认顶部那条直线带：圆角、下半圈都还给封面和控件
  if (!onLineBand(p, g.w, g.h)) return
  e.preventDefault()
  e.stopPropagation()
  dragging.value = true
  const f = lineFraction(p, g.w, g.h)
  hoverFrac.value = f
  scrub.value = f * player.duration
  ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
}
function onSeekMove(e: PointerEvent) {
  if (!dragging.value) return
  e.stopPropagation()
  const p = localPt(e)
  const g = geo.value
  if (!p || !g) return
  const f = lineFraction(p, g.w, g.h)
  hoverFrac.value = f
  scrub.value = f * player.duration
}
function onSeekUp(e: PointerEvent) {
  if (!dragging.value) return
  e.stopPropagation()
  dragging.value = false
  if (scrub.value != null) seek(scrub.value)
  scrub.value = null
}
/* 贴底条（flat）没有胶囊顶边那条直线可算，进度直接交给 Slider 自己：
   它按自身宽度线性算，松手（change）才提交，和胶囊松手才 seek 的行为一致。 */
function onFlatSeek(v: number) {
  if (player.duration > 0) seek(v)
}
</script>

<template>
  <div class="dock" :class="{ flat: settings.playerStyle === 'bottom' }">
    <header
      ref="pill"
      class="pill"
      :style="pillStyle"
      @contextmenu.prevent="onArtMenu"
      @pointermove="onPillMove"
      @pointerleave="hoverFrac = null"
      @pointerdown.capture="onSeekDown"
      @pointermove.capture="onSeekMove"
      @pointerup.capture="onSeekUp"
      @pointercancel.capture="onSeekUp"
    >
      <!-- 环绕进度：沿胶囊轮廓描边，进度越长绕得越远（CyShineMusic 的做法） -->
      <svg v-if="geo && settings.playerStyle !== 'bottom'" class="ring" :viewBox="`0 0 ${geo.w} ${geo.h}`" aria-hidden="true">
        <path class="ring-track" :d="arcTrack.d" :stroke-width="stroke" />
        <path
          class="ring-fill"
          :d="arcFill.d"
          :stroke-width="stroke"
          :stroke-dasharray="dash"
          :stroke-dashoffset="offset"
        />
      </svg>
      <!-- 透明拖动层：铺满整个胶囊（含两端圆角），点哪儿都能跳进度，和环共用同一份时间 -->
      <div class="seek-wrap">
        <Slider
          class="seek"
          :value="shownTime"
          :max="player.duration"
          :buffered="player.buffered"
          :thick="2"
          @change="onFlatSeek"
        />
      </div>
      <div v-if="hoverHint" class="seek-hint" :style="{ left: hoverHint.x + 'px', top: hoverHint.y + 'px' }" aria-hidden="true">
        <i class="sd" />
        <span class="st">{{ fmtTime(hoverHint.time) }}</span>
      </div>

    <div class="left">
      <button
        class="art"
        :title="current ? '单击打开播放页' : ''"
        @click="openPlaying"
      >
        <template v-if="current">
          <Cover :src="player.cover || current.meta.picUrl" :source="current.source" :px="120" :radius="10" eager />
          <span class="expand"><Icon name="maximize" :size="15" :stroke="2" /></span>
        </template>
        <span v-else class="art-idle"><Icon name="snow" :size="20" :stroke="1.6" /></span>
      </button>
      <div class="meta">
        <div class="line1">
          <span class="title ellipsis">{{ current?.name ?? '暂无播放' }}</span>
          <span v-if="player.loading" class="spin" />
        </div>
        <div class="line2 ellipsis">
          <template v-if="current">{{ current.singer }}<template v-if="current.meta.albumName"> · {{ current.meta.albumName }}</template></template>
          <template v-else>选一首歌开始</template>
        </div>
      </div>
      <button
        v-if="current"
        class="ic hover-only"
        :class="{ liked: isLiked(current) }"
        title="喜欢"
        @click="toggleLike(current)"
      >
        <Icon :name="isLiked(current) ? 'heartFill' : 'heart'" :size="21" />
      </button>
      <span v-if="player.error" class="err ellipsis" :title="player.error">{{ player.error }}</span>
    </div>

    <div class="center">
      <button class="ctl small hover-only" :class="{ on: mode !== 'repeatAll' }" :title="MODE_LABEL[mode]" @click="cycleMode">
        <Icon :name="MODE_ICON[mode]" :size="21" />
      </button>
      <button class="ctl" title="上一首" @click="prev"><Icon name="prev" :size="22" /></button>
      <button class="ctl play" :title="player.playing ? '暂停' : '播放'" @click="toggle">
        <Icon :name="player.playing ? 'pause' : 'play'" :size="26" />
      </button>
      <button class="ctl" title="下一首" @click="next()"><Icon name="next" :size="22" /></button>
    </div>

    <div class="right">
      <!-- 音质徽标：照 CyShineMusic 的 DesktopCapsuleLabeledButton ——
           图标在上、短标签在下（Master / Atmos+ / Hi-Res / 24-bit / FLAC / 320K…），
           平时无底色，鼠标压上去才有一层极淡的底。点它换音质重取链。
           位置在胶囊里排在平台徽标**左边**（和设置页、其它地方无关，只这里换） -->
      <button
        v-if="current && badgeQ"
        class="qbadge hover-only"
        :title="badgeTitle"
        @click="pickQuality"
      >
        <Icon class="qico" name="chart" :size="17" :stroke="2" />
        <span class="qtext">
          <i v-if="player.verifying" class="qdots" title="正在确认这首歌的真实音质"><b>·</b><b>·</b><b>·</b></i>
          <template v-else>{{ badgeQ }}<i v-if="badgeEstimated" class="est" title="还没取到实际音质，显示的是设定值">*</i></template>
        </span>
      </button>
      <!-- 平台徽标：只认「这首歌是从哪个平台取的」，纯标识，不可点 -->
      <span v-if="current && badgeWho" class="badge src hover-only" :title="platformBadgeTitle">
        {{ platformName }}
      </span>
      <div class="vol" @mouseenter="volIn" @mouseleave="volOut">
        <button class="ic volbtn hover-only" :class="{ on: volOpen }" @click="toggleMute" @wheel.prevent="volWheel">
          <Icon :name="volIcon" :size="19" />
        </button>
        <Transition name="vpop">
          <div v-if="volOpen" class="volcard" @mouseenter="volIn" @mouseleave="volOut">
            <button class="vmute" @click="toggleMute">
            <svg class="vico" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M4 9.4h3.2l4-3.6v12.4l-4-3.6H4z" />
              <path v-if="settings.volume > 0" d="M15.4 9.2a4 4 0 0 1 0 5.6" />
              <path v-if="settings.volume > 0.4" d="M18 6.8a7.6 7.6 0 0 1 0 10.4" />
              <path v-if="settings.volume === 0" d="m15.6 9.4 4.8 4.8m0-4.8-4.8 4.8" />
            </svg>
            </button>
            <input
              class="volr"
              type="range"
              min="0"
              max="100"
              step="1"
              :value="volPercent"
              :style="{ '--v': volPercent + '%' }"
              @input="volSet"
            />
          </div>
        </Transition>
      </div>
      <button
        class="ic tog hover-only"
        :class="{ on: ui.queueOpen }"
        title="播放列表"
        @click.stop="ui.queueOpen = !ui.queueOpen"
      >
        <Icon name="queue" :size="22" />
      </button>
      <!-- 进度时间：胶囊最右，唯一常显的一项（进度本身画在胶囊上半圈的描边上） -->
      <div class="prog" :title="`${fmtTime(shownTime)} / ${fmtTime(player.duration)}`">
        <span class="ptime">{{ fmtTime(shownTime) }}<i>/</i>{{ fmtTime(player.duration) }}</span>
      </div>
    </div>
    </header>
  </div>
</template>

<style scoped>
/* 底部悬浮胶囊（参照 CyShineMusic 的 ToolbarCapsule）：不贴边，浮在内容之上 */
.dock {
  /* 浮在内容上，不再占 layout 高度：内容区能一路铺到窗口底，
     歌曲从胶囊底下的缝里滚出来。贴底条模式（.dock.flat）同理，只是它不透明、
     把内容整条盖住。 */
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  /* 胶囊下面这段空隙是刻意的：内容（歌曲行）能从那道缝里滚过去。
     16px 时太贴底，视觉上像被窗口裁掉一截，加宽到 28。 */
  padding: 0 18px 28px;
  /* 胶囊压过侧栏和它的拖拽手柄（原来 dock=6 < resizer=12，拖宽侧栏时那条线
     会画在胶囊上面）。仍低于右键菜单 300 / 队列 120 / 弹窗 400。 */
  z-index: 20;
  pointer-events: none;
}
/* 只有胶囊/条本身吃鼠标，dock 这一层的空白要让点击透到内容上 */
.dock > * {
  pointer-events: auto;
}
/* 原版贴底条：不浮起、不吃 padding、通栏白底 + 顶部细线 */
.dock.flat {
  padding: 0;
}
.dock.flat .pill {
  height: 76px;
  max-width: none;
  /* 贴底条必须通栏：内容区现在是全高的，条只要缺一角就会有内容从边上漏出来 */
  width: 100%;
  border-radius: 0;
  padding: 0 18px;
  gap: 16px;
  /* 跟胶囊同一个面（--bg-elev）。原来用 --bg 是窗口底色：深色下 #101011 对
     #2d2c31 的胶囊，一条全宽的深带压在最底下，反差太硬。 */
  background: var(--bg-elev);
  box-shadow: none;
  border-top: 1px solid var(--sep);
}
.dock.flat .seek {
  opacity: 1;
  top: -1px;
  height: 6px;
  /* 贴底条没有胶囊的黑科技命中带，进度交回 Slider 自己按 x 线性算 */
  pointer-events: auto;
}
/* 可见的轨道只有 3px，命中区上下各放宽 8px（伪元素属于 .slider 本身，
   事件照样冒泡到它的 pointerdown，不会挡住上面 z-index 2 的左右控件组） */
.dock.flat .seek::before {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  top: -8px;
  bottom: -8px;
}
.dock.flat .seek :deep(.track) {
  border-radius: 0;
  background: transparent;
  height: 3px;
}
.dock.flat .seek :deep(.fill) {
  background: var(--accent);
}
.dock.flat .seek :deep(.knob) {
  width: 10px;
  height: 10px;
}
.dock.flat .art {
  width: 54px;
  height: 54px;
  border-radius: 10px;
}
.dock.flat .art :deep(.cover) {
  width: 54px;
  height: 54px;
  border-radius: 10px;
}
.pill {
  position: relative;
  /* CY 的浮动胶囊是 64、封面 48（_kCapsuleHeight / _kCapsuleCoverSize），
     封面占 75%。这边封面 54，高度取 70 正好同一比例（上下各 8），
     用户说的「拉高」其实是底部空隙，见 .dock 的 padding-bottom。 */
  height: 70px;
  max-width: 1400px;
  margin: 0 auto;
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  /* 间距随胶囊自身宽度收紧（14 → 4），按钮/徽标本身尺寸一律不动 */
  gap: var(--pgap, 14px);
  padding: 0 calc(8px + var(--pgap, 14px) * 0.55) 0 calc(var(--pgap, 14px) * 0.55);
  border-radius: 999px;
  background: var(--bg-elev);
  box-shadow: 0 8px 26px rgba(16, 24, 40, 0.1), 0 1px 3px rgba(16, 24, 40, 0.05);
  isolation: isolate;
}
/* 次要控件只在鼠标进胶囊后淡入，宽高与占位始终不变 —— 所以移过去不会看到任何跳动 */
.pill .hover-only {
  opacity: 0;
  pointer-events: none;
  transition: opacity 0.16s ease;
}
.pill:hover .hover-only,
.pill:focus-within .hover-only {
  opacity: 1;
  pointer-events: auto;
}
/* 胶囊轮廓即进度条：轨道用极淡的线，进度用主色描边 */
.ring {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
  overflow: visible;
}
.ring path {
  fill: none;
  stroke-linecap: round;
}
.ring-track {
  stroke: var(--sep);
}
.ring-fill {
  stroke: var(--accent);
  transition: stroke-dashoffset 0.26s var(--ease-spring);
}
/* 命中区：透明的滑杆铺在胶囊上沿，拖动位置和环的起点一致。
   外面再包一层 18px 的捕获带，鼠标进来才够得着（12px 太窄、容易滑过去） */
.seek-wrap {
  /* 铺满整个胶囊（inset:0 相对 padding box，pill 无 border 所以正好等于胶囊），
     但「算不算命中」由 JS 里的弧带判断决定（照 CY 的 _CapsuleArcHitRegion），
     CSS 这一层只负责接指针。 */
  position: absolute;
  inset: 0;
  z-index: 1;
  cursor: pointer;
  touch-action: none;
}
/* Slider 只留在那儿显示，指针全部交给父层按弧长算，避免它自己按 x 线性算一遍 */
.seek-wrap,
.seek-wrap > .seek {
  /* 只做视觉（Slider 不可见也没关系），指针事件由 pill 在捕获阶段按弧带判断，
     判定在带内才吃掉 —— 否则会挡住播放键、封面 */
  pointer-events: none;
}
.seek-wrap > .seek {
  position: absolute;
  inset: 0;
  height: 100%;
  padding: 0;
  opacity: 0;
}
.seek-hint {
  position: absolute;
  z-index: 6;
  pointer-events: none;
  transform: translate(-50%, -50%);
}
.seek-hint .sd {
  display: block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 22%, transparent), 0 0 8px color-mix(in srgb, var(--accent) 60%, transparent);
}
.seek-hint .st {
  position: absolute;
  left: 50%;
  bottom: 13px;
  transform: translateX(-50%);
  padding: 2px 8px;
  border-radius: 7px;
  background: rgba(0, 0, 0, 0.72);
  border: 1px solid rgba(255, 255, 255, 0.12);
  color: #fff;
  font-size: 11px;
  line-height: 1.15;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
/* 有刻度的瞬间进度填充提亮（CY：0.65 → 0.92） */
.pill:hover .ring-fill {
  stroke: color-mix(in srgb, var(--accent) 92%, #000);
}
.left {
  display: flex;
  align-items: center;
  gap: calc(var(--pgap, 14px) * 0.85);
  min-width: 0;
  /* 浮在 seek-wrap（z 1）之上，但容器本身透明不挡：空白处仍然能拖进度，
     只有真正的控件接指针（照 CyShineMusic，整条胶囊都可 scrub） */
  position: relative;
  z-index: 2;
  pointer-events: none;
}
.left > * {
  pointer-events: auto;
}
/* 歌名那块是纯文字，别挡住拖动层 */
.left > .meta {
  pointer-events: none;
}
.art {
  position: relative;
  width: 54px;
  height: 54px;
  flex: none;
  border-radius: 50%;
  overflow: hidden;
  overflow: hidden;
  box-shadow: var(--shadow-art);
}
.art :deep(.cover) {
  width: 54px;
  height: 54px;
  border-radius: 50%;
}
.art-idle {
  display: grid;
  place-items: center;
  width: 100%;
  height: 100%;
  background: var(--fill);
  color: var(--text-3);
}
.expand {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  color: #fff;
  background: rgba(0, 0, 0, 0.42);
  opacity: 0;
  transition: opacity 0.15s;
}
.art:hover .expand {
  opacity: 1;
}
.meta {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.line1 {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  font-size: 13.5px;
  font-weight: 600;
  line-height: 16px;
}
.line1 .title {
  min-width: 0;
}
.line1 .spin {
  width: 11px;
  height: 11px;
  border-width: 1.5px;
  flex: none;
}
.line2 {
  font-size: 12px;
  line-height: 15px;
  color: var(--text-2);
  min-width: 0;
}
/* 音源徽标：上排平台、下排音质（CY 的 LabeledGlyph 式上下堆叠） */
.q {
  flex: none;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 1px;
  width: 46px;
  height: 36px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
  line-height: 1;
  font-variant-numeric: tabular-nums;
}
.q .qp {
  font-size: 8.5px;
  font-weight: 600;
  letter-spacing: 0.01em;
  color: var(--text-3);
}
.q .qq {
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.02em;
  color: var(--text-2);
}
/* 平台名徽标（胶囊里排在音质徽标右边；第一行注释见模板） */
.badge.src {
  /* 平台名文字徽标（和搜索结果行尾那个 .src 一个路数，只是这里稍大一档）。
     它只是标识，不参与点击 —— 所以没有 pointer，也不做悬停变色 */
  padding: 2px 6px;
  font-size: 11px;
  font-weight: 600;
  cursor: default;
  background: color-mix(in srgb, var(--text) 7%, transparent);
  box-shadow: none;
}
/* 音质徽标：宽 46 高 44（CY _kLabeledButtonWidth/Height），图标在上、标签在下，
   默认完全透明，hover 才浮一层 8% 的前景色 */
.qbadge {
  flex: none;
  width: 46px;
  height: 44px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 1px;
  padding: 0;
  border: 0;
  border-radius: 11px;
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  transition: background 0.16s ease, color 0.16s ease;
}
.qbadge:hover {
  background: color-mix(in srgb, var(--text) 8%, transparent);
  color: var(--text);
}
.qbadge .qico {
  display: block;
}
/* 校验中的三个点：一个一个慢慢亮，亮度循环（用户要的「1 点 2 点 3 点」小灰标） */
.qbadge .qdots {
  display: inline-flex;
  align-items: center;
  gap: 1.5px;
  height: 9px;
}
.qbadge .qdots b {
  font-style: normal;
  font-size: 11px;
  line-height: 1;
  opacity: 0.25;
  animation: qdot 1.15s ease-in-out infinite;
}
.qbadge .qdots b:nth-child(2) {
  animation-delay: 0.19s;
}
.qbadge .qdots b:nth-child(3) {
  animation-delay: 0.38s;
}
@keyframes qdot {
  0%,
  70%,
  100% {
    opacity: 0.22;
  }
  25% {
    opacity: 0.85;
  }
}
.qbadge .qtext {
  font-size: 9.5px;
  font-weight: 700;
  letter-spacing: 0.02em;
  line-height: 1;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.qbadge .est {
  font-style: normal;
  margin-left: 1px;
  opacity: 0.55;
}
/* 平台徽标只是标识：鼠标压上去不变色（.badge:hover 的通用规则在这要压回去），
   但 title 还在，悬停仍然看得到这歌是从哪个平台取出来的 */
.badge.src:hover {
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
}
.badge {
  flex: none;
  display: flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 8px 0 6px;
  border: 0;
  border-radius: 8px;
  /* 徽标底一律「前景色 7%」，不掺主题色 —— CY 的胶囊里根本没有带色底的标签，
     深色下 --fill-strong + 白描边会亮成一块白，看着像强调了某个平台 */
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
  font-size: 11px;
  font-weight: 650;
  letter-spacing: 0.01em;
  cursor: pointer;
  white-space: nowrap;
}
.badge:hover {
  background: color-mix(in srgb, var(--text) 13%, transparent);
  color: var(--text);
}
.badge .btxt {
  font-variant-numeric: tabular-nums;
}
.badge .est {
  font-style: normal;
  font-size: 9px;
  margin-left: 1px;
  opacity: 0.5;
}
/* 音源别名：和音质徽标同高的小胶囊，点开选音质 */
.via {
  flex: none;
  height: 22px;
  min-width: 26px;
  padding: 0 7px;
  border: 0;
  border-radius: 7px;
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.02em;
  cursor: pointer;
  transition: background 0.15s, color 0.15s;
}
.via:hover {
  background: color-mix(in srgb, var(--text) 13%, transparent);
  color: var(--text);
}
.center {
  display: flex;
  align-items: center;
  gap: calc(var(--pgap, 14px) * 0.55);
  justify-self: center;
  /* 浮在 seek-wrap（z 1）之上，但容器本身透明不挡：空白处仍然能拖进度，
     只有真正的控件接指针（照 CyShineMusic，整条胶囊都可 scrub） */
  position: relative;
  z-index: 2;
  pointer-events: none;
}
.center > * {
  pointer-events: auto;
}
.ctl {
  /* CY 的胶囊按钮是 40×40 / 圆角 12（desktop_capsule_controls.dart:8-10），
     原来 34 的框配 20 的图标在 70 高的胶囊里显得抠抠缩缩 */
  width: 44px;
  height: 44px;
  display: grid;
  place-items: center;
  border-radius: 13px;
  color: var(--text);
  transition: background 0.15s, color 0.15s, transform 0.15s var(--ease-spring);
}
.ctl:hover {
  background: var(--hover);
}
.ctl:active {
  transform: scale(0.95);
}
.ctl.small {
  width: 38px;
  color: var(--text-2);
}
.ctl.small.on {
  color: var(--accent);
}
.ctl.small:hover {
  color: var(--text);
}
/* 播放键：CY 的 44 方形圆角按钮（kDesktopCapsulePlayButtonExtent/Radius） */
.ctl.play {
  width: 48px;
  height: 48px;
  margin: 0 2px;
  border-radius: 12px;
  /* 用户不要那个灰底：播放键和别的控件一样是「无底色 + 悬停才亮」 */
  background: transparent;
  color: var(--text);
}
.ctl.play:hover {
  /* 和其它圆角按钮一致：悬停浮一层 --hover */
  background: var(--hover);
}
.right {
  display: flex;
  align-items: center;
  gap: 4px;
  justify-self: end;
  min-width: 0;
  /* 浮在 seek-wrap（z 1）之上，但容器本身透明不挡：空白处仍然能拖进度，
     只有真正的控件接指针（照 CyShineMusic，整条胶囊都可 scrub） */
  position: relative;
  z-index: 2;
  pointer-events: none;
}
.right > * {
  pointer-events: auto;
}
/* 右下角那串时间也是纯显示，让位给拖动层 */
.right > .prog {
  pointer-events: none;
}
/* 进度时间：胶囊最右，只有数字 */
.prog {
  flex: none;
  padding: 0 2px 0 6px;
  font-variant-numeric: tabular-nums;
}
.ptime {
  font-size: 13px;
  line-height: 1;
  color: var(--text-2);
  white-space: nowrap;
}
.ptime i {
  font-style: normal;
  color: var(--text-3);
  margin: 0 2px;
}

.ic {
  width: var(--ibtn);
  height: var(--ibtn);
  display: grid;
  place-items: center;
  border-radius: var(--ibtn-r);
  color: var(--text-2);
  transition: background 0.15s, color 0.15s;
}
.ic:hover {
  background: var(--ibtn-hover);
  color: var(--text);
}
.ic.liked {
  color: var(--accent);
}
.ic.tog.on {
  color: var(--accent);
  background: var(--accent-soft);
}
/* 音量：图标 + 下面一行数字，常显（不再用细滑条，也就不会因为展开而挤动邻居） */
.volbtn {
  /* 数字删掉之后这里还是 40×42 的两行尺寸，hover 块比谁都大 */
  width: var(--ibtn);
  height: var(--ibtn);
  flex: none;
  display: grid;
  place-items: center;
  border-radius: var(--ibtn-r);
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
  transition: background 0.15s, color 0.15s;
}
.volbtn:hover {
  background: var(--ibtn-hover);
  color: var(--text);
}
.vol {
  position: relative;
  display: flex;
}
/* 浮窗跳开胶囊上沿悬在外面，不然会压住胶囊自己的上边框 */
.volcard {
  position: absolute;
  left: 50%;
  bottom: calc(100% + 26px);
  transform: translateX(-50%);
  z-index: 30;
  width: 138px;
  height: 32px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 11px;
  border-radius: 999px;
  color: var(--text-2);
  background: color-mix(in srgb, var(--bg-elev) 88%, transparent);
  -webkit-backdrop-filter: blur(30px) saturate(1.8);
  backdrop-filter: blur(30px) saturate(1.8);
  box-shadow: var(--shadow-pop);
}
.vmute {
  flex: none;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: 50%;
  color: var(--text-2);
  transition: background 0.12s;
}
.vmute:hover {
  background: var(--fill-strong);
  color: var(--text);
}
/* 正在调音量时按钮保持按下底，鼠标移到浮窗上也不会忽然空掉 */
.volbtn.on {
  color: var(--text);
  background: var(--fill);
}
.vico {
  flex: none;
  width: 15px;
  height: 15px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
}
/* 轨道：已播的部分用主色，跟设置页滑条同一套观感（--v 由内联样式给） */
.volr {
  flex: 1;
  min-width: 0;
  height: 14px;
  appearance: none;
  -webkit-appearance: none;
  background: none;
  cursor: pointer;
}
.volr::-webkit-slider-runnable-track {
  height: 4px;
  border-radius: 999px;
  background: linear-gradient(to right, var(--accent) var(--v), var(--fill-strong) var(--v));
}
.volr::-webkit-slider-thumb {
  appearance: none;
  -webkit-appearance: none;
  width: 12px;
  height: 12px;
  margin-top: -4px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 4px rgba(16, 24, 40, 0.35), 0 0 0 1px rgba(16, 24, 40, 0.07);
}
.volr::-moz-range-track {
  height: 4px;
  border-radius: 999px;
  background: var(--fill-strong);
}
.volr::-moz-range-progress {
  height: 4px;
  border-radius: 999px;
  background: var(--accent);
}
.volr::-moz-range-thumb {
  width: 12px;
  height: 12px;
  border: 0;
  border-radius: 50%;
  background: #fff;
}
/* 弹出：从下往上 8px + 淡入，收回更快（跟 QUE 的 OutExpo / InCubic 一个意思） */
.vpop-enter-active {
  transition:
    opacity 0.18s ease,
    transform 0.24s cubic-bezier(0.16, 1, 0.3, 1);
}
.vpop-leave-active {
  transition:
    opacity 0.14s ease,
    transform 0.14s cubic-bezier(0.5, 0, 1, 1);
}
.vpop-enter-from,
.vpop-leave-to {
  opacity: 0;
  transform: translate(-50%, 8px);
}
.volbtn:hover .volnum {
  color: var(--text-2);
}
.err {
  max-width: 30vw;
  font-size: 11px;
  color: #d6382e;
}
@media (max-width: 1020px) {
  .ctl.small {
    display: none;
  }
}
/* 再窄一档：时间数字先退场（纯显示，最不重要），音质/平台徽标和三个播放键一律保住 */
@media (max-width: 900px) {
  .right > .prog {
    display: none;
  }
}
</style>
