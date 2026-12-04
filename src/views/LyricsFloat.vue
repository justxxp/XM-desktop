<script setup lang="ts">
// 桌面歌词悬浮窗（B 架构）：只渲染主窗口推来的行数组，配置全量从 settings store
// 拉取（启动恢复 + 2.5s 轮询兜底），不再逐键收事件。
// 多行显示：行数 = min(设置行数, 窗口高度能容纳的行数)；当前行尽量居中，
// 未唱到的行一开始就全部摆好，行切换用 transform 过渡做出向上滚动动画。
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api } from '../lib/api'
import { dlColorOf } from '../lib/lyricColors'
import { settings } from '../stores/settings'

interface DlLine { t: string; tr: string }

const lines = ref<DlLine[]>([])
const curIndex = ref(0)
const title = ref('')
const singer = ref('')
const locked = ref(false)
const hover = ref(false)
const empty = ref(false)
const winH = ref(150)

let offs: UnlistenFn[] = []
const win = getCurrentWindow()

async function applyLock(v: boolean) {
  locked.value = v
  if (v) hover.value = false // 穿透后 mouseleave 不会再触发，提示必须手动收起
  await api.lyricsLock(v)
}

onMounted(async () => {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
  offs.push(
    await listen<{ lines: DlLine[]; curIndex: number; title: string; singer: string; empty: boolean }>('dl-line', e => {
      lines.value = e.payload.lines
      curIndex.value = e.payload.curIndex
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
const playedColor = 'rgba(255, 255, 255, 0.4)'
const unplayColor = 'rgba(255, 255, 255, 0.55)'

/** 行槽高度：所有行共用一个槽距，当前行字号更大但占同一槽 */
const lineH = computed(() => Math.round(settings.dlFontSize * 1.7 + 8 + (settings.dlLineGap || 0)))

// 窗口高度能容纳几行，再夹到设置的行数上限
const visibleCount = computed(() => {
  const cap = Math.max(1, Math.floor((winH.value - 26) / lineH.value))
  return Math.max(1, Math.min(settings.dlMaxLines, cap))
})

// 当前行的槽位：逐步从顶部滑向中间（前 centerSlot 行唱过后停在正中）
const centerSlot = computed(() => Math.floor((visibleCount.value - 1) / 2))
const curSlot = computed(() => Math.min(centerSlot.value, curIndex.value))

/** 每行相对当前行的偏移（行数），用于定位与透明度 */
function offset(i: number): number {
  return i - curIndex.value
}

function slotStyle(i: number): Record<string, string | number> {
  const off = offset(i)
  const inView = Math.abs(off) <= Math.max(centerSlot.value, visibleCount.value - 1 - centerSlot.value) + 0.5
  return {
    transform: `translateY(${(curSlot.value + off) * lineH.value}px)`,
    opacity: inView ? 1 : 0,
  }
}

function lineStyle(i: number): Record<string, string | number> {
  const size = Math.round(settings.dlFontSize)
  if (i === curIndex.value) {
    return {
      fontSize: settings.dlZoomActive ? `${Math.round(size * 1.3)}px` : `${size}px`,
      fontWeight: settings.dlBold ? 800 : 600,
      color: mainColor.value,
    }
  }
  return {
    fontSize: `${Math.round(size * 0.78)}px`,
    fontWeight: settings.dlBold ? 700 : 400,
    color: settings.dlDualColor ? unplayColor : mainColor.value,
  }
}

function dimStyle(i: number): Record<string, string | number> {
  if (i === curIndex.value) return {}
  // 已播放行比未播放行更暗
  return {
    color: settings.dlDualColor ? (offset(i) < 0 ? playedColor : unplayColor) : mainColor.value,
    opacity: Math.max(0.15, 0.85 - Math.abs(offset(i)) * 0.25),
  }
}

const rootStyle = computed(() => ({
  textAlign: settings.dlAlign,
  opacity: Math.min(1, Math.max(0.2, settings.dlOpacity)),
}))
const stageH = computed(() => visibleCount.value * lineH.value)
</script>

<template>
  <div class="float" :class="{ locked }" :style="rootStyle" @mousedown="onDragStart" @mouseenter="hover = true" @mouseleave="hover = false">
    <div v-if="!empty" class="stage" :style="{ height: `${stageH}px` }">
      <div v-for="(l, i) in lines" :key="i" class="slot" :style="slotStyle(i)">
        <div class="line" :style="lineStyle(i)">
          <div v-if="l.cur && l.tr && settings.dlTransPos === 'above'" class="trans">{{ l.tr }}</div>
          <div class="text" :style="dimStyle(i)">{{ l.t }}</div>
          <div v-if="l.cur && l.tr && settings.dlTransPos === 'below'" class="trans">{{ l.tr }}</div>
        </div>
      </div>
    </div>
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
.stage {
  position: relative;
  width: 100%;
}
.slot {
  position: absolute;
  left: 0;
  right: 0;
  will-change: transform;
  transition: transform 0.45s cubic-bezier(0.22, 0.61, 0.36, 1), opacity 0.3s ease;
}
.line {
  width: 100%;
  min-width: 0;
}
.text,
.trans {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  text-shadow:
    0 0 6px rgba(0, 0, 0, 0.9),
    0 1px 3px rgba(0, 0, 0, 0.9);
}
.trans {
  font-size: 0.55em;
  margin-top: 2px;
  color: rgba(255, 255, 255, 0.75);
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
