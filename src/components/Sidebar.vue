<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { nativeLights, platform } from '../lib/api'
import { tipSearchAll } from '../lib/aggregate'
import { debounce } from '../lib/format'
import { createPlaylist, library } from '../stores/library'
import { settings, pushHistory } from '../stores/settings'
import { userApiLabel, userApiState } from '../stores/userapi'
import { activeCount, dl, refreshDownloads, startPolling } from '../stores/download'
import Icon from './Icon.vue'
import TrafficLights from './TrafficLights.vue'

const router = useRouter()
const route = useRoute()
const q = ref('')
const tips = ref<string[]>([])
const focused = ref(false)
const tipIdx = ref(-1)
const input = ref<HTMLInputElement>()
// macOS draws native lights here; Windows gets a wordmark and caption buttons on the right.
const showLights = !nativeLights && platform !== 'windows'

const loadTips = debounce(async (text: string) => {
  if (!text.trim()) return (tips.value = [])
  try {
    const list = await tipSearchAll(text)
    if (q.value === text) tips.value = list.slice(0, 8)
  } catch {
    tips.value = []
  }
}, 180)

function onInput() {
  tipIdx.value = -1
  loadTips(q.value)
}
function onBlur() {
  setTimeout(() => (focused.value = false), 120)
}
function go(text = q.value) {
  text = text.trim()
  if (!text) return
  q.value = text
  tips.value = []
  pushHistory(text)
  input.value?.blur()
  router.push({ path: '/search', query: { q: text } })
}
function key(e: KeyboardEvent) {
  if (e.key === 'ArrowDown') {
    tipIdx.value = Math.min(tips.value.length - 1, tipIdx.value + 1)
    e.preventDefault()
  } else if (e.key === 'ArrowUp') {
    tipIdx.value = Math.max(-1, tipIdx.value - 1)
    e.preventDefault()
  } else if (e.key === 'Enter') {
    go(tipIdx.value >= 0 ? tips.value[tipIdx.value] : q.value)
  } else if (e.key === 'Escape') {
    input.value?.blur()
  }
}
function newList() {
  const l = createPlaylist(`新建播放列表 ${library.playlists.length + 1}`)
  router.push(`/library/list/${l.id}?rename=1`)
}
const active = (p: string) => computed(() => route.path === p)
const isHome = active('/')

onMounted(() => {
  // The sidebar is always mounted, so it hosts the download poll.
  void refreshDownloads()
  startPolling()
  window.addEventListener('keydown', e => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault()
      input.value?.focus()
      input.value?.select()
    }
  })
})
defineExpose({ focus: () => input.value?.focus() })
</script>

<template>
  <aside class="sidebar">
    <div class="top" data-tauri-drag-region>
      <TrafficLights v-if="showLights" />
      <div v-else-if="platform === 'windows'" class="brand" data-tauri-drag-region>
        <img src="/app-icon.png" alt="" data-tauri-drag-region />洛雪音乐
      </div>
    </div>

    <div class="search" :class="{ focused }">
      <Icon name="search" :size="14" :stroke="2" />
      <input
        ref="input"
        v-model="q"
        placeholder="搜索"
        spellcheck="false"
        @input="onInput"
        @keydown="key"
        @focus="focused = true"
        @blur="onBlur"
      />
      <button v-if="q" class="clear" @mousedown.prevent="q = ''; tips = []"><Icon name="x" :size="10" :stroke="2.6" /></button>
      <div v-if="focused && (tips.length || (!q && settings.searchHistory.length))" class="tips">
        <template v-if="tips.length">
          <button v-for="(t, i) in tips" :key="t" :class="{ on: i === tipIdx }" @mousedown.prevent="go(t)">
            <Icon name="search" :size="12" /> <span class="ellipsis">{{ t }}</span>
          </button>
        </template>
        <template v-else>
          <div class="tips-head">最近搜索</div>
          <button v-for="t in settings.searchHistory.slice(0, 6)" :key="t" @mousedown.prevent="go(t)">
            <Icon name="clock" :size="12" /> <span class="ellipsis">{{ t }}</span>
          </button>
        </template>
      </div>
    </div>

    <nav class="nav">
      <RouterLink to="/" class="item" :class="{ on: isHome }"><Icon name="home" />主页</RouterLink>
      <RouterLink to="/browse" class="item" active-class="on"><Icon name="grid" />歌单广场</RouterLink>
      <RouterLink to="/charts" class="item" active-class="on"><Icon name="chart" />排行榜</RouterLink>
      <RouterLink to="/downloads" class="item" active-class="on">
        <Icon name="download" />下载
        <span v-if="activeCount()" class="badge">{{ activeCount() }}</span>
      </RouterLink>

      <div class="group">资料库</div>
      <RouterLink to="/library/recent" class="item" active-class="on"><Icon name="clock" />最近播放</RouterLink>
      <RouterLink to="/library/liked" class="item" active-class="on"><Icon name="heart" />我喜欢的音乐</RouterLink>

      <div class="group">
        播放列表
        <button class="add" title="新建播放列表" @click="newList"><Icon name="plus" :size="13" :stroke="2" /></button>
      </div>
      <RouterLink v-for="l in library.playlists" :key="l.id" :to="`/library/list/${l.id}`" class="item" active-class="on">
        <Icon name="playlist" /><span class="ellipsis">{{ l.name }}</span>
      </RouterLink>
      <button v-if="!library.playlists.length" class="item ghost" @click="newList"><Icon name="plus" />新建播放列表</button>
    </nav>

    <div class="bottom">
      <RouterLink to="/settings" class="item" active-class="on">
        <Icon name="gear" />设置
        <span class="dot" :class="userApiState.status.status" :title="userApiLabel" />
      </RouterLink>
    </div>
  </aside>
</template>

<style scoped>
.badge {
  margin-left: auto;
  min-width: 18px;
  height: 18px;
  padding: 0 5px;
  border-radius: 9px;
  background: var(--accent);
  color: #fff;
  font-size: 11px;
  font-weight: 700;
  display: grid;
  place-items: center;
}
.sidebar {
  width: var(--sidebar-w);
  flex: none;
  display: flex;
  flex-direction: column;
  background: var(--sidebar);
  border-right: 1px solid var(--sep);
  backdrop-filter: saturate(1.6) blur(30px);
  -webkit-backdrop-filter: saturate(1.6) blur(30px);
}
.top {
  height: 52px;
  flex: none;
  display: flex;
  align-items: center;
  padding: 0 18px;
}
.brand {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 700;
  color: var(--text-2);
}
.brand img {
  width: 20px;
  height: 20px;
}
.search {
  position: relative;
  margin: 0 12px 10px;
  height: 30px;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px;
  border-radius: 8px;
  background: var(--fill);
  color: var(--text-2);
  transition: box-shadow 0.15s;
}
.search.focused {
  box-shadow: 0 0 0 3.5px var(--accent-soft), 0 0 0 1px var(--accent);
  background: var(--bg-elev);
}
.search input {
  flex: 1;
  min-width: 0;
  border: 0;
  outline: 0;
  background: none;
  font-size: 13px;
  color: var(--text);
  user-select: text;
}
.search input::placeholder {
  color: var(--text-3);
}
.clear {
  width: 15px;
  height: 15px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: var(--text-3);
  color: var(--bg);
}
.tips {
  position: absolute;
  top: 36px;
  left: 0;
  right: 0;
  z-index: 50;
  padding: 5px;
  border-radius: 10px;
  background: var(--bg-elev);
  box-shadow: var(--shadow-pop);
}
.tips-head {
  padding: 4px 8px 2px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-3);
}
.tips button {
  width: 100%;
  height: 28px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 8px;
  border-radius: 6px;
  color: var(--text);
  text-align: left;
}
.tips button :deep(.icon) {
  color: var(--text-3);
}
.tips button:hover,
.tips button.on {
  background: var(--accent);
  color: #fff;
}
.tips button:hover :deep(.icon),
.tips button.on :deep(.icon) {
  color: #fff;
}
.nav {
  flex: 1;
  overflow-y: auto;
  padding: 0 10px 12px;
}
.item {
  height: 30px;
  width: 100%;
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 0 9px;
  border-radius: 7px;
  font-size: 13px;
  color: var(--text);
  text-align: left;
}
.item :deep(.icon) {
  color: var(--accent);
}
.item:hover {
  background: var(--fill);
}
.item.on {
  background: var(--fill-strong);
}
.item.ghost {
  color: var(--text-2);
}
.group {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 18px 0 4px;
  padding: 0 9px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-3);
}
.add {
  width: 20px;
  height: 20px;
  border-radius: 5px;
  display: grid;
  place-items: center;
  color: var(--text-2);
  opacity: 0;
}
.group:hover .add {
  opacity: 1;
}
.add:hover {
  background: var(--fill);
}
.bottom {
  padding: 8px 10px 12px;
  border-top: 1px solid var(--sep);
}
.dot {
  margin-left: auto;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--text-3);
}
.dot.ok {
  background: #30d158;
}
.dot.loading {
  background: #ffd60a;
}
.dot.error {
  background: #ff453a;
}
</style>
