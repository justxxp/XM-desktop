<script setup lang="ts">
// QueMusic-style top bar: history arrows, a centred pill search, window controls.
// Playback lives entirely in the bottom PlayerBar.
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { platform } from '../lib/api'
import { tipSearchAll } from '../lib/aggregate'
import { debounce } from '../lib/format'
import { pushHistory, settings } from '../stores/settings'
import Icon from './Icon.vue'
import WindowControls from './WindowControls.vue'

const router = useRouter()
const route = useRoute()
const q = ref('')
const tips = ref<string[]>([])
const focused = ref(false)
const tipIdx = ref(-1)
const input = ref<HTMLInputElement>()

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
  if (route.path === '/search' && String(route.query.q ?? '') === text) return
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

// 折叠侧栏：逻辑和侧栏自己的拖拽吸附共用 settings.sidebarWidth，两边永远一致。
// 阈值对齐 Sidebar.vue（COLLAPSE_AT=104 / MIN_W=56 / EXPANDED_W=208）
const SIDEBAR_MIN = 56
const SIDEBAR_OPEN = 208
const COLLAPSE_AT = 104
let sidebarLast = settings.sidebarWidth >= COLLAPSE_AT ? settings.sidebarWidth : SIDEBAR_OPEN
const sidebarCollapsed = computed(() => (settings.sidebarWidth || SIDEBAR_OPEN) < COLLAPSE_AT)
function toggleSidebar() {
  if (sidebarCollapsed.value) settings.sidebarWidth = sidebarLast || SIDEBAR_OPEN
  else {
    sidebarLast = settings.sidebarWidth
    settings.sidebarWidth = SIDEBAR_MIN
  }
}

// 搜索页的输入框就是这一颗：URL 上的 q 变了（后退/前进/侧栏历史）都要回填
watch(
  () => route.query.q,
  v => {
    if (route.path === '/search') q.value = String(v ?? '')
  },
)

onMounted(() => {
  // Keep whatever is in the URL as the visible query.
  if (route.path === '/search') q.value = String(route.query.q ?? '')
  window.addEventListener('keydown', e => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault()
      input.value?.focus()
      input.value?.select()
    }
  })
})
</script>

<template>
  <header class="bar" data-tauri-drag-region>
    <div class="nav-btns">
      <button class="nav" :title="sidebarCollapsed ? '展开侧栏' : '收起侧栏'" @click="toggleSidebar">
        <Icon name="sidebar" :size="16" :stroke="1.7" />
      </button>
      <span class="vsep" />
      <button class="nav" title="后退" @click="router.back()"><Icon name="chevronLeft" :size="16" :stroke="2.2" /></button>
      <button class="nav" title="前进" @click="router.forward()"><Icon name="chevronRight" :size="16" :stroke="2.2" /></button>
    </div>

    <!-- 全站共用这一颗搜索框：搜索页也用它的，页面里不再放第二颗
         （页内那颗 520 宽加上 7 枚平台胶囊会把标题挤成竖排、把窗口键顶走） -->
    <div class="search-wrap" data-tauri-drag-region>
      <div class="search" :class="{ focused }">
        <Icon name="search" :size="14" :stroke="2" />
        <input
          ref="input"
          v-model="q"
          placeholder="搜索歌曲、歌手、歌单"
          spellcheck="false"
          @input="onInput"
          @keydown="key"
          @focus="focused = true"
          @blur="onBlur"
        />
        <button v-if="q" class="clear" @mousedown.prevent="q = ''; tips = []"><Icon name="x" :size="9" :stroke="2.6" /></button>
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
    </div>

    <!-- 设置入口在侧栏底部；这里只留窗口控件，不再挂音源状态点 -->
    <WindowControls v-if="platform === 'windows'" class="wc" />
    <div v-else class="spacer" />
  </header>
</template>

<style scoped>
.bar {
  height: var(--toolbar-h);
  flex: none;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 0 16px;
  /* 顶栏不再自成一条白带：跟内容同色，只用一根 hairline 分隔（QUE 的做法） */
  background: transparent;
  border-bottom: 1px solid var(--sep);
  position: relative;
  z-index: 5;
}
.nav-btns {
  display: flex;
  gap: 2px;
  flex: none;
}
.nav {
  width: var(--ibtn);
  height: var(--ibtn);
  display: grid;
  place-items: center;
  border-radius: var(--ibtn-r);
  color: var(--text-2);
}
.nav:hover {
  background: var(--ibtn-hover);
  color: var(--text);
}
.vsep {
  width: 1px;
  height: 16px;
  align-self: center;
  margin: 0 4px;
  background: var(--sep);
}
.search-wrap {
  flex: 1;
  min-width: 0;
  display: flex;
  justify-content: center;
}
.search {
  position: relative;
  width: min(420px, 100%);
  height: 34px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 14px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text-3);
  transition: background 0.15s, box-shadow 0.15s;
}
.search.focused {
  background: var(--bg-elev);
  box-shadow: 0 0 0 3px var(--accent-soft), 0 0 0 1px var(--accent);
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
  color: var(--bg-elev);
}
.tips {
  position: absolute;
  top: 40px;
  left: 0;
  right: 0;
  z-index: 50;
  padding: 5px;
  border-radius: 12px;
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
  height: 30px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 9px;
  border-radius: 8px;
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
.wc {
  flex: none;
}
.spacer {
  width: 62px;
  flex: none;
}
</style>
