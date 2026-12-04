<script setup lang="ts">
import { nextTick, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import Sidebar from './components/Sidebar.vue'
import TopBar from './components/TopBar.vue'
import PlayerBar from './components/PlayerBar.vue'
import NowPlaying from './components/NowPlaying.vue'
import LyricsView from './components/LyricsView.vue'
import QueuePanel from './components/QueuePanel.vue'
import ContextMenu from './components/ContextMenu.vue'
import Toasts from './components/Toasts.vue'
import ConfirmDialog from './components/ConfirmDialog.vue'
import Icon from './components/Icon.vue'
import { next, prev, seek, player, toggle } from './stores/player'
import { settings } from './stores/settings'
import { ui } from './stores/ui'

const route = useRoute()
const content = ref<HTMLElement>()
const scrollMemo = new Map<string, number>()
let lastPath = route.fullPath

watch(
  () => route.fullPath,
  async path => {
    if (content.value) scrollMemo.set(lastPath, content.value.scrollTop)
    lastPath = path
    await nextTick()
    requestAnimationFrame(() => {
      if (content.value) content.value.scrollTop = scrollMemo.get(path) ?? 0
    })
  },
)

function typing(e: KeyboardEvent) {
  const t = e.target as HTMLElement
  return t.closest('input, textarea, select, [contenteditable]')
}
onMounted(() => {
  window.addEventListener('keydown', e => {
    if (typing(e)) return
    const mod = e.ctrlKey || e.metaKey
    if (e.code === 'Space') {
      e.preventDefault()
      toggle()
    } else if (mod && e.key === 'ArrowRight') next()
    else if (mod && e.key === 'ArrowLeft') prev()
    else if (e.key === 'ArrowRight' && ui.nowPlaying) seek(player.time + 5)
    else if (e.key === 'ArrowLeft' && ui.nowPlaying) seek(player.time - 5)
    else if (mod && e.key === 'ArrowUp') settings.volume = Math.min(1, settings.volume + 0.1)
    else if (mod && e.key === 'ArrowDown') settings.volume = Math.max(0, settings.volume - 0.1)
    else if (e.key === 'Escape' && ui.nowPlaying) ui.nowPlaying = false
  })
  window.addEventListener('blur', () => document.documentElement.classList.add('window-blurred'))
  window.addEventListener('focus', () => document.documentElement.classList.remove('window-blurred'))
})
</script>

<template>
  <!-- 桌面歌词悬浮窗：无侧栏无顶栏的裸布局，窗口本身透明 -->
  <RouterView v-if="route.path.startsWith('/lyrics-float')" />
  <div v-else class="app">
    <Sidebar />
    <div class="main">
      <TopBar />
      <div class="main-row">
        <main ref="content" class="content">
          <RouterView v-slot="{ Component, route: r }">
            <KeepAlive :max="10">
              <component :is="Component" :key="r.fullPath" />
            </KeepAlive>
          </RouterView>
        </main>
        <Transition name="side">
          <aside v-if="ui.sidePanel" class="side">
            <div class="side-head">
              <span>{{ ui.sidePanel === 'lyrics' ? '歌词' : '待播清单' }}</span>
              <button v-if="ui.sidePanel === 'lyrics'" class="expand" title="全屏" @click="ui.nowPlaying = true">
                <Icon name="maximize" :size="14" />
              </button>
            </div>
            <LyricsView v-if="ui.sidePanel === 'lyrics'" compact />
            <QueuePanel v-else />
          </aside>
        </Transition>
      </div>
      <PlayerBar />
    </div>
    <NowPlaying />
    <ContextMenu />
    <Toasts />
    <ConfirmDialog />
  </div>
</template>

<style scoped>
.app {
  height: 100%;
  display: flex;
  background: var(--bg);
}
.main {
  flex: 1;
  min-width: 0;
  background: var(--bg);
  display: flex;
  flex-direction: column;
}
.main-row {
  flex: 1;
  min-height: 0;
  display: flex;
}
.content {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
  overflow-x: hidden;
}
.side {
  width: 320px;
  flex: none;
  display: flex;
  flex-direction: column;
  border-left: 1px solid var(--sep);
  background: var(--bg);
}
.side-head {
  height: 44px;
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 16px 0 20px;
  font-weight: 700;
  font-size: 15px;
}
.side > :last-child {
  flex: 1;
  min-height: 0;
}
.expand {
  width: 26px;
  height: 26px;
  border-radius: 6px;
  display: grid;
  place-items: center;
  color: var(--text-2);
}
.expand:hover {
  background: var(--fill);
}
.side-enter-active,
.side-leave-active {
  transition: margin-right 0.35s var(--ease-spring), opacity 0.25s;
}
.side-enter-from,
.side-leave-to {
  margin-right: -320px;
  opacity: 0;
}
</style>
