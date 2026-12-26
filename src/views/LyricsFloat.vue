<script setup lang="ts">
// 桌面歌词悬浮窗：渲染直接复用主窗口的 LyricsView 组件（当前行高亮、逐字点亮、
// 翻译跟随、远行模糊、弹簧滚动全在里面），效果与主界面歌词面板完全一致。
// 数据：主窗口推 dl-song（全量歌词行）+ dl-time（进度/播放态），本窗灌进自己的
// player store；时间用本地插值时钟（clockNow）喂给 LyricsView——dl-time 只有
// 250ms 一次，直接用它驱动逐字会一格一格跳。
// 配置全量从 settings store 拉取（启动恢复 + 2.5s 轮询兜底）。
import { computed, nextTick, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'

import { player } from '../stores/player'
import { settings } from '../stores/settings'
import LyricsView from '../components/LyricsView.vue'
import Icon from '../components/Icon.vue'
import { DL_COLORS, dlColorOf } from '../lib/lyricColors'
import { createInterpClock } from '../lib/dlClock'
import { buildLyric, type LyricLine } from '../lib/lyric'
import type { MusicInfo } from '../lib/types'

interface DlSong {
  lines: LyricLine[]
  credits: string[]
  hasWords: boolean
  /** 主窗口的歌词状态文案（"暂无歌词" / "纯音乐，请欣赏"），空字符串表示有词 */
  error?: string
  title: string
  singer: string
  /** 胶囊左侧封面（主窗口已解析好的大图或本地内嵌图） */
  cover?: string
  playing?: boolean
}

const locked = ref(false)
// 胶囊上显示的信息（主窗口推过来，不自己请求）
const cover = ref('')
const title = ref('')
const singer = ref('')

// 主窗口每 250ms 才推一次时间（timeupdate 就这个密度），直接拿来驱动逐字就会
// 一格一格跳。这里用 lib/dlClock 的插值时钟：记住「基准点 + 基准时刻」，在两次
// 推送之间按真实流逝时间往前推，LyricsView 每帧都能拿到连续的时间。
const clock = createInterpClock()

/** 喂给 LyricsView 的时钟（桌面窗没有 audio 实例，只能靠它）。 */
function clockNow(): number {
  return clock.now()
}

function syncClock(tSec: number, playing: boolean) {
  const v = clock.sync(tSec, playing)
  player.time = v
  player.playing = playing
}

// 记住位置/大小/锁定态（前端 store 读写已验证可靠；Rust 侧写入会被静默丢弃）
interface Remember {
  x?: number
  y?: number
  width?: number
  height?: number
  locked?: boolean
}
let remembered: Remember = {}
let saveTimer: ReturnType<typeof setTimeout> | undefined
function remember(patch: Remember) {
  remembered = { ...remembered, ...patch }
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    void api.lyricsRemember(remembered).catch(() => {})
  }, 400)
}

let offs: UnlistenFn[] = []
const win = getCurrentWindow()

async function applyLock(v: boolean, persist = true) {
  locked.value = v
  if (persist) remember({ locked: v })
  await api.lyricsLock(v)
  // 锁定后只有歌名/播放/解锁那一行还能点，其余交给 Rust 侧轮询做穿透
  await nextTick()
  reportHit()
}

/** 胶囊上的控件：本窗没有 audio 实例，动作转给主窗口执行 */
function ctl(action: string) {
  void import('@tauri-apps/api/event').then(({ emit }) => emit('dl-ctl', { action })).catch(() => {})
}

/** 点歌词某一行跳进度：本窗没有 audio，时间点同样转给主窗口去 seek */
function onSeek(t: number) {
  if (!Number.isFinite(t)) return
  void import('@tauri-apps/api/event').then(({ emit }) => emit('dl-seek', { t })).catch(() => {})
}

// 工具行是常驻的：A− / A+ / 色点 / 左中右 / 锁定 / ✕，点一下就能看到效果，
// 不用先展开（锁定时这一行只留下锁按钮，位置不动）。
/** 面板里的改动写回本窗 settings（自动落盘），并同步给主窗口的 store */
function setTune(patch: Record<string, unknown>) {
  Object.assign(settings, patch)
  void import('@tauri-apps/api/event')
    .then(({ emit }) => emit('dl-tune', { ...settings }))
    .catch(() => {})
}

/** 字重：±100（300–900） */
function stepWeight(step: number) {
  const v = Math.min(900, Math.max(300, settings.dlWeight + step))
  if (v !== settings.dlWeight) setTune({ dlWeight: v })
}

/** 行距：点一下 +2，右键 −2（−8–30；下限给到负数才够紧） */
function stepGap(step: number) {
  const v = Math.min(30, Math.max(-8, settings.dlLineGap + step))
  if (v !== settings.dlLineGap) setTune({ dlLineGap: v })
}

/** 透明度：±10%（30%–100%） */
function stepOpacity(step: number) {
  const v = Math.min(100, Math.max(30, Math.round(settings.dlOpacity * 100) + step)) / 100
  if (v !== settings.dlOpacity) setTune({ dlOpacity: v })
}

function stepFont(step: number) {
  const v = Math.min(48, Math.max(16, settings.dlFontSize + step))
  if (v !== settings.dlFontSize) setTune({ dlFontSize: v })
}

/** 色点：点一下按 DL_COLORS 顺序换下一个颜色 */
function cycColor() {
  const i = DL_COLORS.findIndex(c => c.key === settings.dlColor)
  setTune({ dlColor: DL_COLORS[(i + 1) % DL_COLORS.length].key })
}

/** 对齐：工具行只留一个按钮，点一下 居左→居中→居右 循环，图标跟着变 */
const ALIGNS = ['left', 'center', 'right'] as const
const ALIGN_LABEL: Record<(typeof ALIGNS)[number], string> = {
  left: '居左',
  center: '居中',
  right: '居右',
}
function setAlign(key: 'left' | 'center' | 'right') {
  setTune({ dlAlign: key })
}
function cycAlign() {
  const i = ALIGNS.indexOf(settings.dlAlign)
  setAlign(ALIGNS[(i + 1) % ALIGNS.length])
}

// ---- 锁定后的「局部穿透」：系统只能整窗穿透，所以把还能点的矩形报给 Rust ----
const songEl = ref<HTMLElement>()
const ctlEl = ref<HTMLElement>()
const lockEl = ref<HTMLElement>()
/** 歌名/歌手跟正要唱的那一行同色 */
const lyricColor = computed(() => dlColorOf(settings.dlColor).main)

/** 上报可交互区域（逻辑像素，相对窗口左上角）。未锁定就报空 = 不做限制。 */
function reportHit() {
  if (!locked.value) {
    void api.lyricsHitRects([]).catch(() => {})
    return
  }
  // 锁定后还能点的只有两块：播放控件行（独立一行）和原地留下的锁按钮。
  // 封面/歌名那一行只做展示，跟歌词一样交给穿透 —— 鼠标过去不会变成禁止符号。
  const rects: number[][] = []
  for (const el of [ctlEl.value, lockEl.value]) {
    if (!el) continue
    const r = el.getBoundingClientRect()
    rects.push([r.left, r.top, r.width, r.height])
  }
  void api.lyricsHitRects(rects).catch(() => {})
}

/** 上报窗口在屏幕上的物理位置/尺寸，Rust 那边拿它跟光标坐标比。 */
async function reportGeom() {
  try {
    const dpr = window.devicePixelRatio || 1
    const pos = await win.outerPosition()
    const sz = await win.outerSize()
    await api.lyricsGeom(pos.x, pos.y, sz.width, sz.height, dpr)
  } catch {
    /* 非 Tauri 或窗口已销毁：忽略 */
  }
}

onMounted(async () => {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
  // 注意：这里**不要**再调 win.setEffects(...)。Windows 上给 transparent + 无边框
  // 窗口设置/清除 DWM 材质会把合成层整个撤掉，窗口变成「全透明但 is_visible() 仍为真」——
  // 表现就是打开时闪一下然后就没了，且之后再也点不出来（句柄还在，show 也不会报错）。
  // 「桌面歌词后面一个大框」的根因已经在 lib/backdrop.ts 修掉（只对 main 窗口生效），
  // 旧窗口的材质本身不持久，重建即消失，不需要主动清。
  offs.push(
    await listen<DlSong>('dl-song', e => {
      const p = e.payload
      // 连歌名都没有的空包不覆盖：切歌瞬间/窗口刚开可能收到半成品，
      // 覆盖掉就整窗变「暂无歌词」，而之后不会再有推送来救。
      if (!p.title && !(p.lines?.length ?? 0) && !(p.credits?.length ?? 0)) return
      title.value = p.title || ''
      singer.value = p.singer || ''
      cover.value = p.cover || ''
      player.lyric = {
        lines: p.lines ?? [],
        hasWords: !!p.hasWords,
        credits: p.credits ?? [],
        loading: false,
        error: p.error ?? '',
      }
      // LyricsView 用 current 判断"没有在播放"：给一个最小歌曲占位
      player.queue = (p.title ? [{ name: p.title, singer: p.singer, meta: {} }] : []) as never
      player.index = p.title ? 0 : -1
    }),
  )
  offs.push(
    await listen<{ time: number; playing: boolean }>('dl-time', e => {
      syncClock(e.payload.time / 1000, e.payload.playing)
    }),
  )
  // 主窗口的解锁按钮（锁定穿透后本窗口收不到鼠标，解锁只能从设置来）
  offs.push(await listen<boolean>('dl-lock', v => applyLock(v.payload)))
  // 拖动/缩放后记住位置与大小
  offs.push(
    await win.onMoved(({ payload }) => {
      // 事件给的是物理像素，Rust builder.position 要逻辑像素
      const dpr = window.devicePixelRatio || 1
      remember({ x: Math.round(payload.x / dpr), y: Math.round(payload.y / dpr) })
      void reportGeom()
    }),
  )
  offs.push(
    await win.onResized(({ payload }) => {
      const dpr = window.devicePixelRatio || 1
      remember({ width: payload.width / dpr, height: payload.height / dpr })
      void reportGeom()
      // 宽度/高度变了，居中后的播放控件行位置也跟着变，命中矩形要重报
      reportHit()
    }),
  )
  // 锁定态**不跨开窗恢复**。上次锁过的话，这次窗口一建出来就是整窗透明 + 鼠标穿透，
  // 没在播放时整窗几乎空白 —— 用户看到的就是「打开时闪一下，然后什么都没有」，
  // 而且窗口其实还在（is_visible 为真），再点打开直接 return，等于彻底打不开。
  // 所以开窗一律从未锁定开始，顺手把 store 里残留的 locked 清掉。
  try {
    const saved = await api.storeGet<Remember>('lyricsWindow')
    if (saved) {
      remembered = { ...saved, locked: false }
      if (saved.locked) void api.lyricsRemember(remembered).catch(() => {})
    }
  } catch {
    /* 没有记忆就按默认 */
  }
  await reportGeom()
  reportHit()
  // 主窗口设置一变就推一份快照过来，透明度/字号/颜色即时生效；
  // 下面的轮询只作兜底（跨进程事件丢了也能对齐）。
  offs.push(
    await listen<Record<string, unknown>>('dl-settings', e => {
      const p = e.payload
      if (p && typeof p === 'object') {
        Object.assign(settings, p)
        // 对齐/字号变了，播放控件行会挪位置，锁定态下命中矩形要跟着重报
        void nextTick().then(() => reportHit())
      }
    }),
  )
  const poll = setInterval(() => {
    api.storeGet<Record<string, unknown>>('settings')
      .then(s => s && Object.assign(settings, s))
      .catch(() => {})
    // 顺带兜底：万一 dl-song 丢了（跨进程事件没有重传机制），这里再要一份，
    // 只要当前还没有歌词行就请求，避免整窗一直空着。
    if (!player.lyric.lines.length) {
      void import('@tauri-apps/api/event').then(({ emit }) => emit('dl-request')).catch(() => {})
    }
  }, 8000)
  offs.push(() => clearInterval(poll))
  // 挂载完成主动要一次状态：开窗比 dl-song 慢，不握手就空白
  void import('@tauri-apps/api/event').then(({ emit }) => emit('dl-request')).catch(() => {})
})

onUnmounted(() => offs.forEach(off => off()))

function onDragStart() {
  if (!locked.value) void win.startDragging()
}

async function toggleLock() {
  await applyLock(!locked.value)
}

async function close() {
  await api.lyricsClose()
}

// 外观（颜色/字号/行距/对齐/透明度）全部由 LyricsView 自身从 settings 读，
// 外层不再叠任何变量或 filter：透明置顶窗里根元素一旦有 opacity/半透明底，
// 每帧都要离屏合成（"一顿一顿"的来源），而且会露出那个大黑框。
</script>

<template>
  <div class="float" :class="{ locked }" @mousedown="onDragStart">
    <!-- 工具行：字号 / 颜色 / 对齐 / 锁定 / 关闭（锁定后只隐身，位置留着） -->
    <div class="tools">
      <div class="tools-l">
        <!-- 字号 -->
        <button class="cbtn tx" title="字号 −2" @mousedown.stop @click="stepFont(-2)">A−</button>
        <button class="cbtn tx" title="字号 +2" @mousedown.stop @click="stepFont(2)">A+</button>
        <span class="div" />
        <!-- 字重 -->
        <button class="cbtn tx" :title="`字重 −100（当前 ${settings.dlWeight}）`" @mousedown.stop @click="stepWeight(-100)">
          B−
        </button>
        <button class="cbtn tx" :title="`字重 +100（当前 ${settings.dlWeight}）`" @mousedown.stop @click="stepWeight(100)">
          B+
        </button>
        <span class="div" />
        <!-- 颜色 -->
        <button
          class="cbtn"
          :title="`颜色：${dlColorOf(settings.dlColor).name}`"
          @mousedown.stop
          @click="cycColor"
        >
          <i class="swatch" :style="{ background: lyricColor }" />
        </button>
        <span class="div" />
        <!-- 对齐：三个按钮合成一个，点一下循环 居左→居中→居右；图标跟着变 -->
        <button
          class="cbtn"
          :title="`对齐：${ALIGN_LABEL[settings.dlAlign]}（点击切换）`"
          @mousedown.stop
          @click="cycAlign"
        >
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <g fill="currentColor">
              <rect x="2" y="3.5" width="12" height="1.6" rx="0.8" />
              <rect :x="settings.dlAlign === 'left' ? 2 : settings.dlAlign === 'right' ? 6 : 4" y="7.2" width="8" height="1.6" rx="0.8" />
              <rect :x="settings.dlAlign === 'left' ? 2 : settings.dlAlign === 'right' ? 4 : 3" y="10.9" width="10" height="1.6" rx="0.8" />
            </g>
          </svg>
        </button>
        <span class="div" />
        <!-- 行距 -->
        <span class="lab" title="行距">
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <g fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round">
              <path d="M8 2.8v10.4" />
              <path d="M5.8 4.9 8 2.7l2.2 2.2" />
              <path d="M5.8 11.1 8 13.3l2.2-2.2" />
            </g>
          </svg>
        </span>
        <button class="cbtn tx" :title="`行距 −2（当前 ${settings.dlLineGap}px）`" @mousedown.stop @click="stepGap(-2)">
          −
        </button>
        <button class="cbtn tx" :title="`行距 +2（当前 ${settings.dlLineGap}px）`" @mousedown.stop @click="stepGap(2)">
          +
        </button>
        <span class="div" />
        <!-- 透明度 -->
        <span class="lab" title="透明度">
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <circle cx="8" cy="8" r="5.4" fill="none" stroke="currentColor" stroke-width="1.5" />
            <path d="M8 2.6a5.4 5.4 0 0 1 0 10.8z" fill="currentColor" />
          </svg>
        </span>
        <button
          class="cbtn tx"
          :title="`透明度 −10%（当前 ${Math.round(settings.dlOpacity * 100)}%）`"
          @mousedown.stop
          @click="stepOpacity(-10)"
        >
          −
        </button>
        <button
          class="cbtn tx"
          :title="`透明度 +10%（当前 ${Math.round(settings.dlOpacity * 100)}%）`"
          @mousedown.stop
          @click="stepOpacity(10)"
        >
          +
        </button>
        <span class="div" />
        <!-- 翻译 / 罗马音 -->
        <button
          class="cbtn tx"
          :class="{ on: settings.dlShowTranslation }"
          title="显示翻译"
          @mousedown.stop
          @click="setTune({ dlShowTranslation: !settings.dlShowTranslation })"
        >
          译
        </button>
        <button
          class="cbtn tx"
          :class="{ on: settings.dlShowRoma }"
          title="显示罗马音"
          @mousedown.stop
          @click="setTune({ dlShowRoma: !settings.dlShowRoma })"
        >
          罗
        </button>
      </div>
      <!-- 右侧固定：关闭。窗口拖到最窄时只有左边那排控件换行，它永远贴着右边缘 -->
      <div class="tools-r">
        <button class="cbtn x" title="关闭桌面歌词" @mousedown.stop @click="close">
          <Icon name="x" :size="14" />
        </button>
      </div>
    </div>

    <!-- 播放控件单独一行，放在封面上面；跟随 居左/居中/居右。
         锁定后这一行原地保留、照样能点。锁按钮也放在这一行尾部：
         跟上一首/播放/下一首同一个基线、同一套对齐，不用再靠两行硬凑。 -->
    <div ref="ctlEl" class="ctl" :class="settings.dlAlign">
      <button class="cbtn" title="上一首" @mousedown.stop @click="ctl('prev')">
        <Icon name="prev" :size="15" />
      </button>
      <button class="cbtn play" :title="player.playing ? '暂停' : '播放'" @mousedown.stop @click="ctl('toggle')">
        <Icon :name="player.playing ? 'pause' : 'play'" :size="17" />
      </button>
      <button class="cbtn" title="下一首" @mousedown.stop @click="ctl('next')">
        <Icon name="next" :size="15" />
      </button>
      <button
        ref="lockEl"
        class="cbtn lock"
        :class="{ on: locked }"
        :title="locked ? '解锁（恢复鼠标操作）' : '锁定：鼠标穿透，只留播放控件和歌词'"
        @mousedown.stop
        @click="toggleLock"
      >
        <Icon :name="locked ? 'lock' : 'unlock'" :size="15" />
      </button>
    </div>

    <!-- 封面 + 歌名 + 歌手（只展示，锁定后跟歌词一样穿透） -->
    <div ref="songEl" class="song" :class="settings.dlAlign">
      <div class="who">
        <div class="cover">
          <img v-if="cover" :src="cover" alt="" draggable="false" />
        </div>
        <div class="meta">
          <div class="t">{{ title || '未在播放' }}</div>
          <div class="s">{{ singer }}</div>
        </div>
      </div>
    </div>

    <!-- 歌词区不吃窗口拖动：整窗 mousedown 会走 startDragging()，系统一接管鼠标，
         按下的这一下就变成「拖窗」，DOM 的 click 根本不会派发 —— 之前点歌词行没反应就是这个。
         想拖窗从左上的工具行或歌名行按。 -->
    <div class="lyrics-wrap" @mousedown.stop>
      <LyricsView compact scope="desktop" :clock="clockNow" :seek-fn="onSeek" />
    </div>
  </div>
</template>

<style scoped>
.float {
  width: 100vw;
  height: 100vh;
  box-sizing: border-box;
  padding: 8px 10px 10px;
  display: flex;
  flex-direction: column;
  /* 整窗一块灰底（歌名行和歌词共用），圆角靠窗口本身透明透出去 */
  background: rgba(18, 18, 24, 0.72);
  border-radius: 14px;
  box-shadow:
    inset 0 0 0 1px rgba(255, 255, 255, 0.07),
    0 10px 26px rgba(0, 0, 0, 0.26);
  cursor: default;
  user-select: none;
  overflow: hidden;
}
.float.locked {
  cursor: default;
  /* 锁定后整块底色撤掉，只剩歌名那行和歌词浮在桌面上 */
  background: transparent;
  box-shadow: none;
}
/* 锁定后只隐藏 A 组和 ✕，锁按钮留在原地（不掉行、不塌陷） */
.float.locked .tools-l,
.float.locked .cbtn.x {
  visibility: hidden;
}
/* 锁定后连封面/歌名那一行也收走：只留锁、播放控件三键和歌词 */
.float.locked .song {
  display: none;
}
/* 工具行：A− / A+ / 色点 / 左中右 / 锁定 / ✕ */
/* 工具组容器：必须是 flex。漏了这条的话里面的按钮是块级，会一个个竖着排成
   「一列一列」——之前看到的竖排工具列就是这个原因，跟窗口宽度无关 */
.tools-l {
  display: flex;
  align-items: center;
  /* 窄到放不下就换行：宁可多占一行，也不能把按钮压到互相重叠 */
  flex-wrap: wrap;
  column-gap: 1px;
  row-gap: 1px;
  flex: 1 1 auto;
  min-width: 0;
}
.tools-r {
  /* 锁 + ✕ 永远在右上角，不参与换行 */
  flex: none;
  display: flex;
  align-items: center;
  gap: 1px;
  align-self: flex-start;
}
.tools {
  flex: none;
  display: flex;
  align-items: flex-start;
  gap: 4px;
  flex-wrap: nowrap;
  padding-bottom: 6px;
  margin: 0 -2px;
}
.sp {
  flex: 1;
}
/* 播放控件单独一行：跟封面行共用一套对齐（居左/居中/居右） */
.ctl {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 2px;
  margin: 0 -2px 2px;
}
/* 锁跟三键同一行：用同宽的 .cbtn，只加一点间距，基线自然齐 */
.ctl .lock {
  margin-left: 6px;
}
.ctl .lock.on {
  color: #fff;
}
.ctl.center {
  justify-content: center;
}
.ctl.right {
  justify-content: flex-end;
}
/* 封面 + 歌名 + 歌手 */
.song {
  flex: none;
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 0 -2px;
}
/* 封面 + 歌名 + 歌手作为一个整体，跟着「居左/居中/居右」走 */
.who {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 10px;
}
/* 封面和歌名贴在一起，不靠 flex:1 把文字推到另一头 */
.song.center .who {
  justify-content: center;
}

.song.right .who {
  flex-direction: row-reverse;
  justify-content: flex-start;
}
.song .meta {
  flex: 0 1 auto;
  text-align: left;
}
.song.center .meta {
  text-align: center;
}
.song.right .meta {
  text-align: right;
}
.cover {
  width: 36px;
  height: 36px;
  flex: none;
  border-radius: 8px;
  overflow: hidden;
  background: rgba(255, 255, 255, 0.12);
}
.cover img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
.meta {
  flex: 0 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.meta .t {
  font-size: 13px;
  font-weight: 600;
  color: #fff;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.meta .s {
  font-size: 11.5px;
  color: rgba(255, 255, 255, 0.58);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.cbtn {
  width: 27px;
  height: 27px;
  flex: none;
  display: grid;
  place-items: center;
  border: 0;
  background: transparent;
  border-radius: 8px;
  color: rgba(255, 255, 255, 0.82);
  cursor: pointer;
  padding: 0;
  transition: background 0.13s, color 0.13s;
}
.cbtn:hover {
  background: rgba(255, 255, 255, 0.13);
  color: #fff;
}
.cbtn.on {
  background: rgba(255, 255, 255, 0.18);
  color: #fff;
}
.cbtn.play {
  width: 30px;
  height: 30px;
  color: #fff;
}
.cbtn.x {
  margin-left: 2px;
  color: rgba(255, 255, 255, 0.66);
}
.cbtn.tx {
  width: 26px;
  font-size: 11px;
  font-weight: 700;
  letter-spacing: -0.2px;
  color: rgba(255, 255, 255, 0.75);
}
/* 分组之间的竖线，行高统一才显得齐 */
.div {
  flex: none;
  width: 1px;
  height: 14px;
  margin: 0 5px;
  background: rgba(255, 255, 255, 0.15);
}
/* 只当标签用的图标（行距 / 透明度），不可点 */
.lab {
  flex: none;
  width: 16px;
  height: 27px;
  display: grid;
  place-items: center;
  color: rgba(255, 255, 255, 0.45);
  pointer-events: none;
}
.swatch {
  width: 12px;
  height: 12px;
  border-radius: 50%;
  display: block;
  box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.28);
}
.lyrics-wrap {
  flex: 1;
  min-height: 0;
  width: 100%;
  position: relative;
  margin-top: 8px;
}
</style>
