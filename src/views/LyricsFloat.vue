<script setup lang="ts">
// 桌面歌词悬浮窗：渲染交给 AMLL（@applemusic-like-lyrics/vue，2231★ 成熟轮子），
// 弹簧滚动/当前行居中放大/逐字发光/模糊都是库内置能力，不再手搓。
// 配置全量从 settings store 拉取（启动恢复 + 2.5s 轮询兜底）。
// 进度流：主窗口 timeupdate 推 dl-time（4Hz），本地时钟插值出 60fps currentTime。
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { LyricPlayer } from '@applemusic-like-lyrics/vue'
// AMLL 的行定位/字号/颜色全在这份样式里——不导入就是裸 DOM（v0.2.9 空白真凶）
import '@applemusic-like-lyrics/core/style.css'
import { api } from '../lib/api'
import { dlColorOf } from '../lib/lyricColors'
import { settings } from '../stores/settings'

interface DlLine { words: { word: string; startTime: number; endTime: number }[]; translatedLyric: string; romanLyric: string; startTime: number; endTime: number; isBG: boolean; isDuet: boolean; needTime: number }

const amllLines = ref<unknown[]>([])
const title = ref('')
const singer = ref('')
const locked = ref(false)
const hover = ref(false)
const empty = ref(false)
const time = ref(0)
const playing = ref(false)

let offs: UnlistenFn[] = []
const win = getCurrentWindow()

// 本地插值时钟：dl-time 4Hz 校准；rAF 只在播放时跑，暂停即停帧（YAQMC 同款，省 CPU）
let baseWall = 0
let baseTime = 0
let playingFlag = false
let raf = 0
function tick() {
  raf = 0
  if (!playingFlag) return
  time.value = baseTime + (performance.now() - baseWall)
  raf = requestAnimationFrame(tick)
}
function syncClock() {
  if (playingFlag && !raf) raf = requestAnimationFrame(tick)
  if (!playingFlag) {
    cancelAnimationFrame(raf)
    raf = 0
  }
}

async function applyLock(v: boolean) {
  locked.value = v
  if (v) hover.value = false // 穿透后 mouseleave 不会再触发，提示必须手动收起
  await api.lyricsLock(v)
}

onMounted(async () => {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
  offs.push(
    await listen<{ lines: unknown[]; title: string; singer: string }>('dl-song', e => {
      amllLines.value = e.payload.lines
      title.value = e.payload.title
      singer.value = e.payload.singer
      empty.value = !e.payload.lines.length
    }),
  )
  offs.push(
    await listen<{ time: number; playing: boolean }>('dl-time', e => {
      baseTime = e.payload.time
      baseWall = performance.now()
      playingFlag = e.payload.playing
      playing.value = playingFlag
      if (!playingFlag) time.value = baseTime
      syncClock()
    }),
  )
  // 主窗口的解锁按钮（锁定穿透后本窗口收不到鼠标，解锁只能从设置来）
  offs.push(await listen<boolean>('dl-lock', v => applyLock(v.payload)))
  // 挂载完成后主动要一次当前状态：开窗比 dl-song 慢，不握手就永远空白
  void import('@tauri-apps/api/event').then(({ emit }) => emit('dl-request')).catch(() => {})
  // 拖动结束后让 Rust 记录窗口位置
  offs.push(await win.onMoved(() => api.lyricsSavePos().catch(() => {})))
  // 配置全量拉取（唯一配置通道）
  const poll = setInterval(() => {
    api.storeGet<Record<string, unknown>>('settings')
      .then(s => s && Object.assign(settings, s))
      .catch(() => {})
  }, 2500)
  offs.push(() => clearInterval(poll))
  syncClock()
})

onUnmounted(() => {
  cancelAnimationFrame(raf)
  offs.forEach(off => off())
})

function onDragStart() {
  if (!locked.value) void win.startDragging()
}

async function toggleLock() {
  await applyLock(!locked.value)
}

async function close() {
  await api.lyricsClose()
}

const mainColor = computed(() => dlColorOf(settings.dlColor).main)

const amllStyle = computed(() => ({
  fontSize: `${Math.round(settings.dlFontSize)}px`,
  '--amll-lp-color': mainColor.value,
  '--amll-lp-hover-bg-color': 'transparent',
  textAlign: settings.dlAlign,
  pointerEvents: locked.value ? 'none' : 'auto',
}))
const rootStyle = computed(() => ({
  opacity: Math.min(1, Math.max(0.2, settings.dlOpacity)),
}))
</script>

<template>
  <div class="float" :class="{ locked }" :style="rootStyle" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <div v-if="!empty" class="amll-wrap">
      <LyricPlayer
        class="amll"
        :lyric-lines="amllLines as never"
        :current-time="Math.round(time)"
        :playing="playing"
        :disabled="locked"
        align-anchor="center"
        :align-position="settings.dlAlignPos"
        :enable-spring="settings.dlSpring"
        :enable-scale="settings.dlZoomActive"
        :enable-blur="settings.lyricBlur"
        :hide-passed-lines="settings.dlHidePassed"
        :word-fade-width="settings.dlWordFade"
        :style="amllStyle as never"
      />
    </div>
    <div v-else class="idle">
      {{ title || '洛雪音乐 AM' }}<span v-if="singer" class="singer"> — {{ singer }}</span>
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
  padding: 8px 18px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  background: transparent;
  cursor: default;
  user-select: none;
  overflow: hidden;
  position: relative;
  border-radius: 12px;
  /* 未锁定时给一层淡背景+阴影，能看清窗口边界；锁定/穿透后完全隐形 */
  box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.12), 0 4px 18px rgba(0, 0, 0, 0.45);
  background: rgba(0, 0, 0, 0.28);
}
.float.locked {
  cursor: not-allowed;
  background: transparent;
  box-shadow: none;
}
.amll-wrap {
  flex: 1;
  min-height: 0;
  display: flex;
}
.amll {
  flex: 1;
  width: 100%;
}
.idle {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-size: 20px;
  font-weight: 700;
  color: rgba(255, 255, 255, 0.85);
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.9);
}
.idle .singer {
  font-size: 0.6em;
  font-weight: 400;
  opacity: 0.7;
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
