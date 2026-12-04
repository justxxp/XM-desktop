<script setup lang="ts">
// 桌面歌词悬浮窗（B 架构）：只渲染主窗口推来的行数组，配置全量从 settings store
// 拉取（启动恢复 + 2.5s 轮询兜底），不再逐键收事件——键名错位类问题从根上铲掉。
// 多行显示：行数 = min(设置行数, 窗口高度能容纳的行数)，拖窗口高度实时增减。
// 拖动 = mousedown 上 startDragging；位置由 Rust 侧 onMoved 落盘。
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'
import { dlColorOf } from '../lib/lyricColors'
import { settings } from '../stores/settings'

interface DlLine { t: string; tr: string }

const lines = ref<DlLine[]>([])
const title = ref('')
const singer = ref('')
const locked = ref(false)
const hover = ref(false)
const empty = ref(false)
const winH = ref(130)

let offs: UnlistenFn[] = []
const win = getCurrentWindow()

async function applyLock(v: boolean) {
  locked.value = v
  await api.lyricsLock(v)
}

onMounted(async () => {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
  offs.push(
    await listen<{ lines: DlLine[]; title: string; singer: string; empty: boolean }>('dl-line', e => {
      lines.value = e.payload.lines
      title.value = e.payload.title
      singer.value = e.payload.singer
      empty.value = e.payload.empty
    }),
  )
  // 主窗口的解锁按钮（锁定穿透后本窗口收不到鼠标，解锁只能从设置来）
  offs.push(await listen<boolean>('dl-lock', v => applyLock(v.payload)))
  // 拖动结束后让 Rust 记录窗口位置
  offs.push(await win.onMoved(() => api.lyricsSavePos().catch(() => {})))
  // 窗口大小实时感知（多行数随高度自适应）
  offs.push(
    await win.onResized(({ payload }) => {
      winH.value = payload.height / (window.devicePixelRatio || 1)
    }),
  )
  // 配置全量拉取（唯一配置通道）
  const poll = setInterval(() => {
    api.storeGet<Record<string, unknown>>('settings')
      .then(s => s && Object.assign(settings, s))
      .catch(() => {})
  }, 2500)
  offs.push(() => clearInterval(poll))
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

const mainColor = computed(() => dlColorOf(settings.dlColor).main)
const unplayColor = 'rgba(255, 255, 255, 0.55)'

// 窗口高度能容纳几行（含行距），再夹到设置的行数上限
const visibleCount = computed(() => {
  const lineH = settings.dlFontSize * 1.5 + 8
  const cap = Math.max(1, Math.floor((winH.value - 26) / lineH))
  return Math.max(1, Math.min(settings.dlMaxLines, cap))
})
const shown = computed(() => lines.value.slice(0, visibleCount.value))

function lineStyle(i: number): Record<string, string | number> {
  const size = Math.round(settings.dlFontSize)
  if (i === 0) {
    return {
      fontSize: settings.dlZoomActive ? `${Math.round(size * 1.15)}px` : `${size}px`,
      fontWeight: settings.dlBold ? 800 : 600,
      color: mainColor.value,
      opacity: Math.min(1, Math.max(0.2, settings.dlOpacity)),
    }
  }
  return {
    fontSize: `${Math.round(size * 0.78)}px`,
    fontWeight: settings.dlBold ? 700 : 400,
    color: settings.dlDualColor ? unplayColor : mainColor.value,
    opacity: Math.max(0.25, Math.min(1, Math.max(0.2, settings.dlOpacity)) - i * 0.12),
  }
}

const wrapStyle = computed(() => ({
  alignItems: settings.dlAlign === 'left' ? 'flex-start' : settings.dlAlign === 'right' ? 'flex-end' : 'center',
}))
</script>

<template>
  <div class="float" :class="{ locked }" :style="wrapStyle" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <template v-if="!empty">
      <div v-for="(l, i) in shown" :key="i" class="line" :style="lineStyle(i)">
        <div class="text">{{ l.t }}</div>
        <div v-if="i === 0 && l.tr" class="trans">{{ l.tr }}</div>
      </div>
    </template>
    <div v-else class="idle" :style="lineStyle(0)">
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
  gap: 4px;
  background: transparent;
  cursor: default;
  user-select: none;
  overflow: hidden;
  position: relative;
}
.float.locked {
  cursor: not-allowed;
}
.line {
  min-width: 0;
  max-width: 100%;
}
.text {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  text-shadow:
    0 0 6px rgba(0, 0, 0, 0.9),
    0 1px 3px rgba(0, 0, 0, 0.9);
}
.trans {
  font-size: 0.62em;
  margin-top: 2px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  color: rgba(255, 255, 255, 0.75);
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.9);
}
.idle {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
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
