<script setup lang="ts">
// 播放页左侧的「歌词设置」浮窗。
// 样式照搬播放列表浮窗（QueuePopup）那套玻璃卡，只是贴左边、窄一点，
// 这样右边的歌词区完全不会被挡住。
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { ui } from '../stores/ui'
import Icon from './Icon.vue'
import LyricSettings from './LyricSettings.vue'

const root = ref<HTMLElement>()

function onDocClick(e: MouseEvent) {
  const el = e.target as HTMLElement
  // 点顶栏那颗「歌词设置」按钮不算点外面，否则会开一下又立刻关掉
  if (el.closest?.('[data-panel-toggle]')) return
  if (root.value && !root.value.contains(el)) ui.lyricPanelOpen = false
}
function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') ui.lyricPanelOpen = false
}

onMounted(() => {
  // 延后一轮，避免触发打开的那次点击立刻被这里判成「点外面」
  setTimeout(() => document.addEventListener('click', onDocClick), 0)
  window.addEventListener('keydown', onKey)
})
onBeforeUnmount(() => {
  document.removeEventListener('click', onDocClick)
  window.removeEventListener('keydown', onKey)
})
</script>

<template>
  <Teleport to="body">
    <div ref="root" class="pp" role="dialog" aria-label="歌词设置">
      <header class="hd">
        <div class="ttl">
          <b>歌词设置</b>
          <span>改动即时生效</span>
        </div>
        <button class="b" title="关闭" @click="ui.lyricPanelOpen = false">
          <Icon name="x" :size="11" :stroke="2.4" />
        </button>
      </header>
      <div class="body">
        <LyricSettings />
      </div>
      <footer class="ft">设置 → 歌词外观 已整页搬到这里</footer>
    </div>
  </Teleport>
</template>

<style scoped>
/* 深色玻璃：只出现在播放页上，固定一套深色变量 */
.pp {
  position: fixed;
  top: 66px;
  left: 18px;
  width: 340px;
  /* 高度跟着内容走，不拉满一屏 */
  max-height: calc(100vh - 180px);
  z-index: 120;
  display: flex;
  flex-direction: column;
  border-radius: 16px;
  background: rgba(22, 24, 30, 0.66);
  backdrop-filter: blur(22px) saturate(1.15);
  border: 1px solid rgba(255, 255, 255, 0.12);
  box-shadow: 0 24px 60px rgba(0, 0, 0, 0.42);
  overflow: hidden;
  animation: pp-in 0.18s cubic-bezier(0.22, 1, 0.36, 1);
  /* 浮窗内部的变量表，和 QueuePopup 的 .dark 一致 */
  --fill: rgba(255, 255, 255, 0.09);
  --fill-strong: rgba(255, 255, 255, 0.14);
  --sep: rgba(255, 255, 255, 0.08);
  --bg-elev: rgba(24, 26, 32, 0.72);
  --text: #ffffff;
  --text-2: rgba(255, 255, 255, 0.66);
  --text-3: rgba(255, 255, 255, 0.44);
  --accent: #8bb6ff;
  --accent-soft: rgba(255, 255, 255, 0.16);
  color: #fff;
}
@keyframes pp-in {
  from {
    opacity: 0;
    transform: translateY(8px) scale(0.99);
  }
}
.hd {
  flex: none;
  height: 52px;
  padding: 0 10px 0 16px;
  display: flex;
  align-items: center;
  gap: 8px;
  border-bottom: 1px solid var(--sep);
}
.ttl {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.ttl b {
  font-size: 13.5px;
  font-weight: 700;
}
.ttl span {
  font-size: 11px;
  color: var(--text-3);
}
.b {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 8px;
  color: var(--text-3);
  transition: background 0.12s, color 0.12s;
}
.b:hover {
  background: var(--fill);
  color: var(--text);
}
.body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 4px 6px 8px;
  /* 窄浮窗里把歌词设置那几行的留白/字号收一点，免得 340px 宽被挤成两行 */
  --ls-x: 10px;
  --ls-fs: 13px;
}
.body :deep(.rng) {
  width: 118px;
}
.ft {
  flex: none;
  padding: 9px 16px 12px;
  border-top: 1px solid var(--sep);
  font-size: 11px;
  color: var(--text-3);
}
</style>
