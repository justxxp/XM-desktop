<script setup lang="ts">
// 桌面歌词悬浮窗：只渲染主窗口推来的行，自身不解析歌词、不持音频。
// 拖动 = mousedown 上 startDragging（锁定穿透时不响应鼠标）；
// 位置由 Rust 侧 onMoved 落盘，锁定状态记在 store 的 lyricsWindow 键。
import { onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'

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
  // 拖动结束后让 Rust 记录窗口位置
  offs.push(await win.onMoved(() => api.lyricsSavePos().catch(() => {})))
  try {
    const saved = await api.storeGet<{ locked?: boolean }>('lyricsWindow')
    if (saved?.locked) await applyLock(true)
  } catch {
    /* 主窗口未就绪也无妨 */
  }
})

onUnmounted(() => offs.forEach(off => off()))

function onDragStart() {
  if (!locked.value) void win.startDragging()
}

async function toggleLock() {
  await applyLock(!locked.value)
  try {
    const saved = (await api.storeGet<Record<string, unknown>>('lyricsWindow')) ?? {}
    await api.storeSet('lyricsWindow', { ...saved, locked: locked.value })
  } catch {}
}

async function close() {
  await api.lyricsClose()
}
</script>

<template>
  <div class="float" :class="{ locked }" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <template v-if="!empty">
      <div class="cur-row">
        <span class="cur">{{ cur }}</span>
        <span v-if="trans" class="trans">{{ trans }}</span>
      </div>
      <div class="next">{{ next }}</div>
    </template>
    <div v-else class="idle">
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
