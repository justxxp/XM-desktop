<script setup lang="ts">
// 桌面歌词悬浮窗：渲染直接复用主窗口的 LyricsView 组件（当前行高亮、逐字点亮、
// 翻译跟随、远行模糊、弹簧滚动全在里面），效果与主界面歌词面板完全一致。
// 数据：主窗口推 dl-song（全量歌词行）+ dl-time（进度/播放态），本窗灌进自己的
// player store；时间用本地插值时钟（clockNow）喂给 LyricsView——dl-time 只有
// 250ms 一次，直接用它驱动逐字会一格一格跳。
// 配置全量从 settings store 拉取（启动恢复 + 2.5s 轮询兜底）。
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'

import { player } from '../stores/player'
import { settings } from '../stores/settings'
import LyricsView from '../components/LyricsView.vue'
import { createInterpClock } from '../lib/dlClock'
import type { LyricLine } from '../lib/lyric'

interface DlSong {
  lines: LyricLine[]
  credits: string[]
  hasWords: boolean
  title: string
  singer: string
}

const locked = ref(false)
const hover = ref(false)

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
  if (v) hover.value = false // 穿透后 mouseleave 不会再触发，提示必须手动收起
  if (persist) remember({ locked: v })
  await api.lyricsLock(v)
}

onMounted(async () => {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
  offs.push(
    await listen<DlSong>('dl-song', e => {
      const p = e.payload
      player.lyric = {
        lines: p.lines ?? [],
        hasWords: !!p.hasWords,
        credits: p.credits ?? [],
        loading: false,
        error: '',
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
    }),
  )
  offs.push(
    await win.onResized(({ payload }) => {
      const dpr = window.devicePixelRatio || 1
      remember({ width: payload.width / dpr, height: payload.height / dpr })
    }),
  )
  // 恢复上次的锁定态
  try {
    const saved = await api.storeGet<Remember>('lyricsWindow')
    if (saved) {
      remembered = saved
      if (saved.locked) await applyLock(true, false)
    }
  } catch {
    /* 没有记忆就按默认 */
  }
  // 主窗口设置一变就推一份快照过来，透明度/字号/颜色即时生效；
  // 下面的轮询只作兜底（跨进程事件丢了也能对齐）。
  offs.push(
    await listen<Record<string, unknown>>('dl-settings', e => {
      const p = e.payload
      if (p && typeof p === 'object') Object.assign(settings, p)
    }),
  )
  const poll = setInterval(() => {
    api.storeGet<Record<string, unknown>>('settings')
      .then(s => s && Object.assign(settings, s))
      .catch(() => {})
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

// 外观（颜色/字号/行距/对齐）由 LyricsView 自身从 settings 读取——主界面歌词与
// 桌面歌词共用同一套设置，这里不再叠外层变量（组件自身声明会遮蔽外层）。
// 透明度改成 CSS 变量：文字/底色各自按 alpha 压暗，整窗不设 opacity——
// 透明置顶窗一旦根元素 opacity<1，每帧都要离屏合成，就是"一顿一顿"的主因。
const rootStyle = computed(() => ({
  '--dl-op': String(Math.min(1, Math.max(0.2, settings.dlOpacity))),
}))
</script>

<template>
  <div class="float" :class="{ locked }" :style="rootStyle" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <div class="lyrics-wrap">
      <LyricsView compact no-seek scope="desktop" :clock="clockNow" />
    </div>
    <div v-if="hover && !locked" class="tools" @mousedown.stop>
      <button class="tool" :title="locked ? '解锁' : '锁定（鼠标穿透，防误点）'" @click="toggleLock">
        {{ locked ? '🔒' : '🔓' }}
      </button>
      <button class="tool" title="关闭桌面歌词" @click="close">✕</button>
    </div>
    <div v-else-if="locked && hover" class="tools hint">已锁定：在设置里点击「解锁悬浮窗」</div>
  </div>
</template>

<style scoped>
.float {
  width: 100vw;
  height: 100vh;
  box-sizing: border-box;
  padding: 10px 14px;
  display: flex;
  flex-direction: column;
  background: transparent;
  cursor: default;
  user-select: none;
  overflow: hidden;
  position: relative;
  border-radius: 12px;
  /* 平时完全透明，只有字（用户要的是「歌词贴在桌面上」而不是一个卡片框）。
     鼠标进来才给一层极淡底，方便拖位置时看清边界；移开就消失。
     不用外阴影：外阴影会外扩重绘区，在逐帧变化的透明窗口里很贵。 */
  background: transparent;
  box-shadow: none;
  transition: background 0.16s ease;
}
.float:hover {
  background: rgba(0, 0, 0, calc(0.26 * var(--dl-op, 1)));
}
.float.locked {
  cursor: not-allowed;
  background: transparent !important;
  box-shadow: none;
}
.lyrics-wrap {
  flex: 1;
  min-height: 0;
  width: 100%;
}
.tools {
  position: absolute;
  right: 6px;
  top: 2px;
  display: flex;
  gap: 4px;
  background: rgba(0, 0, 0, 0.55);
  border-radius: 8px;
  padding: 2px 6px;
  z-index: 3;
}
.tool {
  border: 0;
  background: transparent;
  color: #fff;
  font-size: 13px;
  cursor: pointer;
  padding: 2px 4px;
}
.tools.hint {
  color: rgba(255, 255, 255, 0.7);
  font-size: 12px;
}
</style>
