<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { fmtTime } from '../lib/format'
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
import PlatformIcon from './PlatformIcon.vue'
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
const QUALITY_SHORT: Record<string, string> = {
  '128k': '标准',
  '320k': 'HQ',
  flac: '无损',
  flac24bit: 'Hi-Res',
}
const qualityLabel = computed(() => {
  // 实际取链命中的音质优先（PlayerBar 就是唯一权威显示处，别处不许再算一套）
  const actual = player.quality
  const q = actual || settings.quality
  const name = q ? QUALITY_SHORT[q] || q.toUpperCase() : ''
  if (!name) return ''
  return actual ? name : `${name}*`
})
const platformName = computed(() => {
  const src = current.value?.source as string | undefined
  if (!src) return ''
  if (src === 'local') return '本地'
  return (SOURCE_NAMES as Record<string, string>)[src] || src.toUpperCase()
})
const qualityTitle = computed(() => {
  const actual = player.quality ? QUALITY_NAMES[player.quality] : ''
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
const badgeText = computed(() => {
  const q = badgeQ.value
  if (!badgeWho.value) return q
  return q ? `${badgeWho.value}·${q}` : badgeWho.value
})
/* 平台徽标的 tooltip：模板属性里不能嵌套反引号，只能搬到脚本里拼 */
const platformBadgeTitle = computed(() => {
  const via = viaAlias.value ? `（音源：${viaAlias.value}）` : ''
  return `平台：${platformName.value}${via} · 点击换音质`
})

const badgeTitle = computed(() => {
  const via = player.via ? `音源 ${player.via}` : ''
  return [via, qualityTitle.value, '点击换音质重取'].filter(Boolean).join(' · ')
})
function pickQuality(e: MouseEvent) {
  if (!current.value) return
  const list: Quality[] = ['flac24bit', 'flac', '320k', '128k']
  openMenu(
    e,
    list.map(q => ({
      label: `${player.quality === q ? '✓ ' : ''}${QUALITY_NAMES[q]}`,
      action: () => void requalify(q),
    })),
  )
}

const volPercent = computed(() => Math.round(settings.volume * 100))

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

/* 封面的三种点击：单击/右键出歌单菜单，双击才打开播放页。
   单击要等 220ms 再决定是不是双击 —— 否则双击会先弹一次菜单。 */
let artTimer: number | null = null
function artMenu(x: number, y: number) {
  if (!current.value) return
  more({ clientX: x, clientY: y } as MouseEvent)
}
function onArtClick(e: MouseEvent) {
  if (!current.value) return
  if (artTimer) return
  const { clientX: x, clientY: y } = e
  artTimer = window.setTimeout(() => {
    artTimer = null
    artMenu(x, y)
  }, 220)
}
function onArtDbl() {
  if (artTimer) {
    clearTimeout(artTimer)
    artTimer = null
  }
  ui.nowPlaying = true
}
function onArtMenu(e: MouseEvent) {
  artMenu(e.clientX, e.clientY)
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
/* 只走胶囊上半圈（照 CyShineMusic 的 desktop_capsule_progress_arc.dart：左右两个圆弧中心之间）：
   起点在左侧中点（9 点方向），沿顶边走到右侧中点（3 点方向）算满进度，不进下半圈。 */
const arc = computed(() => {
  const g = geo.value
  if (!g) return { d: '', len: 0 }
  const r = g.r
  const x = g.x
  const y = g.y
  const right = g.x + g.w2
  return {
    d: `M ${x} ${y + r} A ${r} ${r} 0 0 1 ${x + r} ${y} L ${right - r} ${y} A ${r} ${r} 0 0 1 ${right} ${y + r}`,
    len: Math.PI * r + Math.max(0, g.w2 - 2 * r),
  }
})
const dash = computed(() => `${arc.value.len} ${arc.value.len}`)
const offset = computed(() => arc.value.len * (1 - progress.value))
</script>

<template>
  <div class="dock" :class="{ flat: settings.playerStyle === 'bottom' }">
    <header
      ref="pill"
      class="pill"
      :style="settings.playerStyle === 'pill' ? { width: settings.playerWidth + '%' } : null"
    >
      <!-- 环绕进度：沿胶囊轮廓描边，进度越长绕得越远（CyShineMusic 的做法） -->
      <svg v-if="geo && settings.playerStyle !== 'bottom'" class="ring" :viewBox="`0 0 ${geo.w} ${geo.h}`" aria-hidden="true">
        <path class="ring-track" :d="arc.d" :stroke-width="stroke" />
        <path
          class="ring-fill"
          :d="arc.d"
          :stroke-width="stroke"
          :stroke-dasharray="dash"
          :stroke-dashoffset="offset"
        />
      </svg>
      <!-- 贴着上沿的透明拖动带：点胶囊上沿就能跳进度（和环共用同一份时间） -->
      <Slider
        class="seek"
        :value="shownTime"
        :max="player.duration"
        :buffered="player.buffered"
        :thick="2"
        @input="v => (scrub = v)"
        @change="v => { seek(v); scrub = null }"
      />

    <div class="left">
      <button
        class="art"
        :title="current ? '单击出菜单 · 右键同 · 双击打开播放页' : ''"
        @click="onArtClick"
        @dblclick="onArtDbl"
        @contextmenu.prevent="onArtMenu"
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
        <Icon :name="isLiked(current) ? 'heartFill' : 'heart'" :size="17" />
      </button>
      <span v-if="player.error" class="err ellipsis" :title="player.error">{{ player.error }}</span>
    </div>

    <div class="center">
      <button class="ctl small hover-only" :class="{ on: mode !== 'repeatAll' }" :title="MODE_LABEL[mode]" @click="cycleMode">
        <Icon :name="MODE_ICON[mode]" :size="17" />
      </button>
      <button class="ctl" title="上一首" @click="prev"><Icon name="prev" :size="20" /></button>
      <button class="ctl play" :title="player.playing ? '暂停' : '播放'" @click="toggle">
        <Icon :name="player.playing ? 'pause' : 'play'" :size="22" />
      </button>
      <button class="ctl" title="下一首" @click="next()"><Icon name="next" :size="20" /></button>
    </div>

    <div class="right">
      <!-- 平台徽标：只认「这首歌是从哪个平台取的」，图标单独一个胶囊 -->
      <button
        v-if="current && badgeWho"
        class="badge src hover-only"
        :title="platformBadgeTitle"
        @click="pickQuality"
      >
        <PlatformIcon :source="current.source as string" :size="14" />
      </button>
      <!-- 音源 + 音质徽标：「洛雪·无损」，点它换音质重取链 -->
      <button
        v-if="current && badgeQ"
        class="badge q hover-only"
        :title="badgeTitle"
        @click="pickQuality"
      >
        <span class="btxt">{{ badgeWho !== platformName ? `${badgeWho}·` : '' }}{{ badgeQ }}<i v-if="badgeEstimated" class="est" title="还没取到实际音质，显示的是设定值">*</i></span>
      </button>
      <button
        class="volbtn hover-only"
        :title="`音量 ${volPercent}%（在按钮上滚轮调节）`"
        @click="toggleMute"
        @wheel.prevent="volWheel"
      >
        <Icon :name="volIcon" :size="17" />
        <span class="volnum">{{ volPercent }}</span>
      </button>
      <button
        class="ic tog hover-only"
        :class="{ on: ui.queueOpen }"
        title="播放列表"
        @click.stop="ui.queueOpen = !ui.queueOpen"
      >
        <Icon name="queue" :size="18" />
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
  flex: none;
  padding: 0 18px 16px;
  position: relative;
  z-index: 6;
}
/* 原版贴底条：不浮起、不吃 padding、通栏白底 + 顶部细线 */
.dock.flat {
  padding: 0;
}
.dock.flat .pill {
  height: 76px;
  max-width: none;
  border-radius: 0;
  padding: 0 18px;
  gap: 16px;
  background: var(--bg);
  box-shadow: none;
  border-top: 1px solid var(--sep);
}
.dock.flat .seek {
  opacity: 1;
  top: -1px;
  height: 6px;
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
  width: 48px;
  height: 48px;
  border-radius: 10px;
}
.dock.flat .art :deep(.cover) {
  width: 48px;
  height: 48px;
  border-radius: 10px;
}
.pill {
  position: relative;
  height: 64px;
  max-width: 1400px;
  margin: 0 auto;
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 14px;
  padding: 0 16px 0 8px;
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
/* 命中区：透明的滑杆铺在胶囊上沿，拖动位置和环的起点一致 */
.seek {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  height: 12px;
  padding: 0;
  opacity: 0;
}
.left {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.art {
  position: relative;
  width: 44px;
  height: 44px;
  flex: none;
  border-radius: 50%;
  overflow: hidden;
  overflow: hidden;
  box-shadow: var(--shadow-art);
}
.art :deep(.cover) {
  width: 44px;
  height: 44px;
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
  background: var(--fill);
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
/* 音源 + 音质合成的小胶囊：图标 +「洛雪·无损」 */
.badge.src {
  /* 只有一枚图标，靠底色和内描边撑成一个独立的小胶囊 */
  padding: 0 5px;
  background: var(--fill-strong);
  box-shadow: inset 0 0 0 1px var(--card-border);
}
.badge.q {
  /* 两个徽标各自独立：不再负 margin 贴在一起 */
  margin-left: 0;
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
  background: var(--fill);
  color: var(--text-2);
  font-size: 11px;
  font-weight: 650;
  letter-spacing: 0.01em;
  cursor: pointer;
  white-space: nowrap;
}
.badge:hover {
  background: var(--hover);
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
  background: var(--fill);
  color: var(--text-2);
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.02em;
  cursor: pointer;
  transition: background 0.15s, color 0.15s;
}
.via:hover {
  background: var(--hover);
  color: var(--text);
}
.center {
  display: flex;
  align-items: center;
  gap: 8px;
  justify-self: center;
}
.ctl {
  width: 34px;
  height: 34px;
  display: grid;
  place-items: center;
  border-radius: 12px;
  color: var(--text);
  transition: background 0.15s, color 0.15s, transform 0.15s var(--ease-spring);
}
.ctl:hover {
  background: var(--fill);
}
.ctl:active {
  transform: scale(0.95);
}
.ctl.small {
  width: 32px;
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
  width: 44px;
  height: 44px;
  margin: 0 2px;
  border-radius: 12px;
  background: var(--fill);
  color: var(--text);
}
.ctl.play:hover {
  background: var(--fill-strong);
}
.right {
  display: flex;
  align-items: center;
  gap: 4px;
  justify-self: end;
  min-width: 0;
}
/* 进度时间：胶囊最右，只有数字 */
.prog {
  flex: none;
  padding: 0 2px 0 6px;
  font-variant-numeric: tabular-nums;
}
.ptime {
  font-size: 11px;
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
  width: 32px;
  height: 32px;
  display: grid;
  place-items: center;
  border-radius: 12px;
  color: var(--text-2);
  transition: background 0.15s, color 0.15s;
}
.ic:hover {
  background: var(--fill);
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
  width: 40px;
  height: 42px;
  flex: none;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 1px;
  border-radius: 12px;
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
  transition: background 0.15s, color 0.15s;
}
.volbtn:hover {
  background: var(--fill);
  color: var(--text);
}
.volnum {
  font-size: 9.5px;
  line-height: 10px;
  font-weight: 600;
  color: var(--text-3);
  transition: color 0.15s;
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
</style>
