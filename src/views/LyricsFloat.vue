<script setup lang="ts">
// 桌面歌词悬浮窗：只渲染主窗口推来的行，自身不解析歌词、不持音频。
// 拖动 = mousedown 上 startDragging（锁定穿透时不响应鼠标）；
// 位置由 Rust 侧 onMoved 落盘，锁定状态记在 store 的 lyricsWindow 键。
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'
import { dlColorOf } from '../lib/lyricColors'
import { settings } from '../stores/settings'

const cur = ref('')
const trans = ref('')
const next = ref('')
const title = ref('')
const singer = ref('')
const locked = ref(false)
const hover = ref(false)
const empty = ref(false)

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
    await listen<{
      cur: string
      trans: string
      next: string
      title: string
      singer: string
      empty: boolean
    }>('dl-line', e => {
      cur.value = e.payload.cur
      trans.value = e.payload.trans
      next.value = e.payload.next
      title.value = e.payload.title
      singer.value = e.payload.singer
      empty.value = e.payload.empty
    }),
  )
  // 主窗口的解锁按钮（锁定穿透后本窗口收不到鼠标，解锁只能从设置来）
  offs.push(await listen<boolean>('dl-lock', v => applyLock(v.payload)))
  // 样式即时生效（字号/粗体/对齐/颜色/透明度；键名与 settings 字段一致）
  offs.push(
    await listen<{ dlFontSize: number; dlBold: boolean; dlAlign: string; dlColor: string; dlOpacity: number }>('dl-style', v => {
      Object.assign(settings, v.payload)
    }),
  )
  // 兜底轮询：事件通道任何一环失灵时，样式也能在 2.5s 内从 store 恢复
  const poll = setInterval(() => {
    api.storeGet<Record<string, unknown>>('settings')
      .then(s => s && Object.assign(settings, s))
      .catch(() => {})
  }, 2500)
  offs.push(() => clearInterval(poll))
  // 拖动结束后让 Rust 记录窗口位置
  offs.push(await win.onMoved(() => api.lyricsSavePos().catch(() => {})))
})

// 样式全部来自共享 settings store（启动时从 store 恢复 + dl-style 事件热更）
const curStyle = computed(() => ({
  fontSize: `${Math.round(settings.dlFontSize)}px`,
  fontWeight: settings.dlBold ? 800 : 600,
  color: dlColorOf(settings.dlColor).main,
}))
const wrapStyle = computed(() => ({
  alignItems: settings.dlAlign === 'left' ? 'flex-start' : settings.dlAlign === 'right' ? 'flex-end' : 'center',
  opacity: Math.min(1, Math.max(0.2, settings.dlOpacity)),
}))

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
</script>

<template>
  <div class="float" :class="{ locked }" :style="wrapStyle" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <template v-if="!empty">
      <div class="cur-row" :style="curStyle">
        <span class="cur">{{ cur }}</span>
        <span v-if="trans" class="trans">{{ trans }}</span>
      </div>
      <div class="next">{{ next }}</div>
    </template>
    <div v-else class="idle" :style="curStyle">
      {{ title || '洛雪音乐 AM' }}<span v-if="singer" class="singer"> — {{ singer }}</span>
    </div>
    <div v-if="hover && !locked" class="tools" @mousedown.stop>
      <button class="tool" :title="locked ? '解锁' : '锁定（鼠标穿透，防误点）'" @click="toggleLock">
        {{ locked ? '🔒' : '🔓' }}
      </button>
      <button class="tool" title="关闭桌面歌词" @click="close">✕</button>
    </div>
    <div v-else-if="locked && hover" class="tools hint">已锁定：在设置里关闭后再编辑</div>
  </div>
</template>

<style scoped>
.float {
  width: 100vw;
  height: 100vh;
  box-sizing: border-box;
  padding: 10px 18px 8px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 2px;
  background: transparent;
  cursor: default;
  user-select: none;
  overflow: hidden;
  position: relative;
}
.float.locked {
  cursor: not-allowed;
}
.cur-row {
  display: flex;
  align-items: baseline;
  gap: 10px;
  white-space: nowrap;
  overflow: hidden;
}
.cur {
  font-size: 24px;
  font-weight: 800;
  color: #ffd54a;
  text-shadow:
    0 0 6px rgba(0, 0, 0, 0.9),
    0 1px 3px rgba(0, 0, 0, 0.9);
}
.trans {
  font-size: 14px;
  color: #ffe9a8;
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.9);
}
.next {
  font-size: 15px;
  color: rgba(255, 255, 255, 0.62);
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.85);
  white-space: nowrap;
  overflow: hidden;
}
.idle {
  font-size: 20px;
  font-weight: 700;
  color: rgba(255, 255, 255, 0.85);
  text-shadow: 0 1px 3px rgba(0, 0, 0, 0.9);
}
.idle .singer {
  font-size: 14px;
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
