<script setup lang="ts">
// QueMusic-style top bar: history arrows, a centred pill search, window controls.
// Playback lives entirely in the bottom PlayerBar.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { platform } from '../lib/api'
import { tipSearchAll } from '../lib/aggregate'
import { debounce } from '../lib/format'
import { pushHistory, settings } from '../stores/settings'
import { SOURCES, SOURCE_NAMES } from '../lib/types'
import type { Source } from '../lib/types'
import Icon from './Icon.vue'
import PlatformIcon from './PlatformIcon.vue'
import WindowControls from './WindowControls.vue'

const router = useRouter()
const route = useRoute()
const q = ref('')
const tips = ref<string[]>([])
const focused = ref(false)
const tipIdx = ref(-1)
const input = ref<HTMLInputElement>()

// ---- 顶栏按自身宽度分级收窄 ----
// 窗口拉窄时原来只有中间的 grow 让位，平台条和搜索框都是 flex:none 不肯缩，
// 结果总宽超出、右上角三颗窗口键被推到可视区外（看着像被盖掉）。
// 这里量顶栏自己的宽度，分两级：tight 收掉平台中文名只留 logo，mini 把搜索框
// 缩成一枚放大镜；左右两侧的导航键与窗口键始终 flex:none，永不被挤。
const barEl = ref<HTMLElement>()
const barW = ref(9999)
const tight = computed(() => barW.value < 1040)
const mini = computed(() => barW.value < 720)
/** 窄到只剩放大镜时，点它临时展开搜索（此时平台条让位） */
const compactOpen = ref(false)
let ro: ResizeObserver | undefined

function openCompact() {
  if (!mini.value) return
  compactOpen.value = true
  void nextTick(() => input.value?.focus())
}

// ---- 平台 chips：长按 0.8s 浮起来就能拖动排序（顺序存 settings.platformOrder） ----
// 交互参照设置页的自定义源排序，但那边是纵向列表、这边是横向 chips：
// 拖动中直接改数组顺序，让 TransitionGroup 去做让位动画，被拖的那枚跟手。
const orderedPlats = computed<Source[]>(() => {
  const saved = settings.platformOrder ?? []
  const out = saved.filter((x): x is Source => SOURCES.includes(x))
  for (const x of SOURCES) if (!out.includes(x)) out.push(x)
  return out
})

const LONG_PRESS_MS = 500
const dragId = ref<Source | null>(null)
/** 跟手的幽灵：被拖的 chip 在流里留空位（透明），真正跟鼠标的是这颗 fixed 副本。
    直接给流里的 chip 写 translateX 会被 TransitionGroup 重排时替换 DOM 打断。 */
const ghost = ref<{ left: number; top: number; w: number; h: number } | null>(null)
let lpTimer: number | undefined
let pressX = 0
let pressY = 0
let pressSource: Source | null = null
let dragCx: Array<{ id: Source; cx: number }> = []
/* 拖拽跟手的关键：translateX 必须相对**当前布局位置**算。
   重排后 chip 会被 TransitionGroup 挪到新槽位，如果还按「按下时的位移」写，
   视觉位置 = 新槽位 + 旧位移，就会突然跑到鼠标很远的一侧。 */
let dragGrab = 0 // 指针在幽灵内的横向抓取点
let dragGrabY = 0
let suppressClick = false

function onPlatDown(e: PointerEvent, s: Source) {
  if (e.button !== 0) return
  pressSource = s
  pressX = e.clientX
  pressY = e.clientY
  suppressClick = false
  window.clearTimeout(lpTimer)
  lpTimer = window.setTimeout(beginPlatDrag, LONG_PRESS_MS)
  window.addEventListener('pointermove', onPlatPressMove)
  window.addEventListener('pointerup', onPlatUp, { once: true })
  window.addEventListener('pointercancel', onPlatUp, { once: true })
}

/** 长按到位：记下每枚 chip 的中心，之后只比较中心位置来算落点。 */
function beginPlatDrag() {
  if (!pressSource) return
  dragId.value = pressSource
  suppressClick = true
  dragCx = Array.from(document.querySelectorAll<HTMLElement>('.plats .plat')).map(el => {
    const r = el.getBoundingClientRect()
    return { id: el.dataset.source as Source, cx: r.x + r.width / 2 }
  })
  const el = document.querySelector<HTMLElement>(`.plats .plat[data-source="${pressSource}"]`)
  const r0 = el?.getBoundingClientRect()
  if (!r0) return
  dragGrab = pressX - r0.left
  dragGrabY = pressY - r0.top
  ghost.value = { left: r0.left, top: r0.top, w: r0.width, h: r0.height }
  window.addEventListener('pointermove', onPlatDragMove)
}

function onPlatPressMove(e: PointerEvent) {
  if (dragId.value) return
  // 长按还没到就先动了：算点击，取消这轮长按
  if (Math.hypot(e.clientX - pressX, e.clientY - pressY) > 6) {
    window.clearTimeout(lpTimer)
    pressSource = null
    window.removeEventListener('pointermove', onPlatPressMove)
  }
}

function onPlatDragMove(e: PointerEvent) {
  if (!dragId.value || !ghost.value) return
  ghost.value = { ...ghost.value, left: e.clientX - dragGrab, top: e.clientY - dragGrabY }
  // 落点用「幽灵中心」和每枚 chip 的初始中心比 —— 初始中心不随重排变化，比较单调不抖
  const cx = ghost.value.left + ghost.value.w / 2
  const list = orderedPlats.value.slice()
  const from = list.indexOf(dragId.value)
  if (from < 0) return
  let to = 0
  for (const g of dragCx) if (g.id !== dragId.value && g.cx < cx) to++
  if (to !== from) {
    const next = list.slice()
    next.splice(from, 1)
    next.splice(to, 0, dragId.value)
    settings.platformOrder = next
  }
}

function onPlatUp() {
  window.clearTimeout(lpTimer)
  window.removeEventListener('pointermove', onPlatPressMove)
  window.removeEventListener('pointermove', onPlatDragMove)
  if (dragId.value) {
    // 先让流里的 chip 回到可见，再撤幽灵，避免中间空一帧
    dragId.value = null
    ghost.value = null
    dragCx = []
  }
  pressSource = null
}

function pickSource(s: Source) {
  // 拖完松手浏览器还会补一个 click，吃掉它，别顺手把平台切了
  if (suppressClick) {
    suppressClick = false
    return
  }
  settings.source = s
  // 搜索结果页是例外：那里换平台的含义是「同一个词、换家再搜一遍」，
  // 不该把人送回主页（Search.vue 自己 watch 了 platform，会带关键词重搜）。
  const onSearchResults = route.path === '/search' && String(route.query.q ?? '').trim() !== ''
  // 其余页面：点顶栏平台 = 「我要看这个平台的东西」，先回主页再看。
  // 留在原地会变成「换了平台但屏幕上一堆还是旧平台的列表」。
  if (!onSearchResults && route.path !== '/') void router.push('/')
}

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
  setTimeout(() => {
    focused.value = false
    // 窄态下失焦就收回放大镜，别占着平台条的位置
    if (mini.value) compactOpen.value = false
  }, 120)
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
  const el = barEl.value
  if (el) {
    barW.value = el.clientWidth
    ro = new ResizeObserver(() => (barW.value = el.clientWidth))
    ro.observe(el)
  }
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

onBeforeUnmount(() => ro?.disconnect())
</script>

<template>
  <header ref="barEl" class="bar" :class="{ tight, mini, searching: compactOpen }" data-tauri-drag-region>
    <div class="nav-btns">
      <button class="nav" :title="sidebarCollapsed ? '展开侧栏' : '收起侧栏'" @click="toggleSidebar">
        <Icon name="sidebar" :size="16" :stroke="1.7" />
      </button>
      <span class="vsep" />
      <button class="nav" title="后退" @click="router.back()"><Icon name="chevronLeft" :size="16" :stroke="2.2" /></button>
      <button class="nav" title="前进" @click="router.forward()"><Icon name="chevronRight" :size="16" :stroke="2.2" /></button>
    </div>

    <!-- 平台选择：照 CY 的样子，每个平台一枚 logo + 中文的 chip。
         和搜索框并排挂在标题栏上，主页/搜索页都用它选中的这个平台。 -->
    <TransitionGroup
      name="plat"
      tag="div"
      class="plats"
      :class="{ dragging: !!dragId }"
      data-tauri-drag-region
    >
      <button
        v-for="s in orderedPlats"
        :key="s"
        class="plat"
        :class="{ on: settings.source === s, lifting: dragId === s, ghosted: dragId === s }"
        :data-source="s"
        :title="SOURCE_NAMES[s]"
        @pointerdown="onPlatDown($event, s)"
        @click="pickSource(s)"
      >
        <PlatformIcon :source="s" :size="14" />
        <span class="pname">{{ SOURCE_NAMES[s] }}</span>
      </button>
    </TransitionGroup>

    <!-- 被拎起来的那一枚的替身：fixed 跟手，不在 TransitionGroup 里，重排碰不到它 -->
    <button
      v-if="ghost && dragId"
      class="plat ghost"
      :class="{ on: settings.source === dragId }"
      :style="{ left: ghost.left + 'px', top: ghost.top + 'px', width: ghost.w + 'px', height: ghost.h + 'px' }"
    >
      <PlatformIcon :source="dragId" :size="14" />
      <span class="pname">{{ SOURCE_NAMES[dragId] }}</span>
    </button>

    <!-- 全站共用这一颗搜索框：搜索页也用它的，页面里不再放第二颗 -->
    <div class="search-wrap" data-tauri-drag-region>
      <div class="search" :class="{ focused }" @click="openCompact">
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

    <span class="grow" />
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
  /* 分隔线用内阴影画，不占 1px 盒高：否则内容区是 47px，34px 的框上下会 6.5/7.5 差半格 */
  box-shadow: inset 0 -1px 0 var(--sep);
  position: relative;
  /* 顶栏浮在正文之上：搜索建议浮层不能被正文盖住 */
  z-index: 30;
  min-width: 0;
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
/* CY 的来源筛选条：整条是一个有底、有 1px 描边、带一点投影的"框"，
   而不是几枚裸字浮在背景上（那样就完全融进去了）。 */
.plats {
  display: flex;
  align-items: center;
  gap: 2px;
  /* 可以缩：窄窗下先丢中文名、再逐步让位，绝不把右上的窗口键挤出去 */
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  padding: 3px;
  border-radius: 999px;
  /* 和侧栏同一档色（palette.ts 的 sidebar），让顶栏这两个控件从顶栏底色上浮出来 */
  background: var(--sidebar);
  box-shadow: inset 0 0 0 1px var(--fill-strong), 0 1px 2px rgba(0, 0, 0, 0.05);
}
.plat {
  flex: none;
  height: 28px;
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 0 10px;
  border-radius: 999px;
  color: var(--text-2);
  font-size: 12.5px;
  font-weight: 500;
  /* 不写 transform 过渡：让位动画走 TransitionGroup 的 -move，自己过渡会和它抢 */
  transition: background 0.14s, color 0.14s, box-shadow 0.14s;
  touch-action: none;
}
.plats .plat :deep(img),
.plats .plat img {
  -webkit-user-drag: none;
}
/* 让位：其余 chip 平滑滑到新槽位 */
.plat-move {
  transition: transform 0.18s cubic-bezier(0.2, 0.9, 0.3, 1.05);
}
/* 被拖起的那一枚必须零延迟跟手，不能吃让位过渡 */
.plat.lifting {
  transition: none !important;
}
/* 流里那一枚被拎起来时只留位置，不再显示（视觉交给下面的幽灵） */
.plat.ghosted {
  opacity: 0;
  transition: none !important;
  pointer-events: none;
}
/* 幽灵：fixed 跟手 + 一点抬升感，不加任何手柄/角标 */
.plat.ghost {
  position: fixed;
  z-index: 60;
  margin: 0;
  /* width 取的是原 chip 的外框宽度，必须是 border-box，否则 padding 会再撑出去/挤爆文字 */
  box-sizing: border-box;
  white-space: nowrap;
  flex: none;
  pointer-events: none;
  cursor: grabbing;
  transform: scale(1.06);
  box-shadow: 0 10px 24px rgba(16, 24, 40, 0.18),
    0 0 0 1px color-mix(in srgb, var(--accent) 34%, transparent);
}
.plats.dragging {
  cursor: grabbing;
}
.plats.dragging .plat:not(.lifting) {
  pointer-events: none;
}
/* hover 照 CY 的 chip：叠一层主色 8%，不是加深灰——灰在灰框里看不出强调 */
.plat:hover {
  background: color-mix(in srgb, var(--accent) 11%, transparent);
  color: var(--text);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 30%, transparent);
}
.plat:active {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  transform: scale(0.96);
}
:root[data-theme='dark'] .plat:hover {
  background: rgba(255, 255, 255, 0.08);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 26%, transparent);
}
/* 选中：白面上浮 + 主题色描边和一点主色光，跟 Segmented 的选中态一个语言 */
.plat.on {
  background: var(--bg-elev);
  color: var(--text);
  box-shadow: 0 0 0 1px color-mix(in srgb, var(--accent) 26%, transparent),
    0 2px 8px color-mix(in srgb, var(--accent) 12%, transparent);
}
:root[data-theme='dark'] .plat.on {
  background: rgba(255, 255, 255, 0.22);
  box-shadow: 0 0 0 1px color-mix(in srgb, var(--accent) 46%, transparent),
    0 2px 8px rgba(0, 0, 0, 0.28);
}
.search-wrap {
  /* 搜索框缩得比平台条更快（300 → 34），最小只剩一个放大镜 */
  flex: 0 3 300px;
  min-width: 34px;
  display: flex;
  justify-content: flex-start;
}
.grow {
  flex: 1;
  min-width: 0;
}
/* 搜索框跟平台条同一套语言：静置是一道淡框，hover 加深，聚焦才亮主题色双环 */
.search {
  position: relative;
  width: 100%;
  height: 34px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 14px;
  border-radius: 999px;
  background: var(--sidebar);
  box-shadow: inset 0 0 0 1px var(--fill-strong);
  color: var(--text-3);
  transition: background 0.15s, box-shadow 0.15s;
}
.search:hover {
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 32%, transparent);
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
  /* 搜索框被缩窄时浮层不能跟着缩成一条：给个下限，右侧不越出窗口 */
  min-width: min(264px, calc(100vw - 40px));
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
/* 一级窄化：平台只留 logo */
.bar.tight .plat .pname {
  display: none;
}
.bar.tight .plat {
  padding: 0 8px;
}
/* 二级窄化：搜索框缩成一枚放大镜 */
.bar.mini .search-wrap {
  flex: none;
  width: 34px;
}
.bar.mini .search {
  justify-content: center;
  gap: 0;
  padding: 0;
  cursor: text;
}
.bar.mini .search input,
.bar.mini .search .clear {
  display: none;
}
/* 点开放大镜时临时展开搜索，平台条让位，输完失焦自动收回 */
.bar.mini.searching .plats {
  display: none;
}
.bar.mini.searching .search-wrap {
  flex: 0 1 300px;
  width: min(300px, 100%);
}
.bar.mini.searching .search {
  justify-content: flex-start;
  gap: 8px;
  padding: 0 14px;
}
.bar.mini.searching .search input {
  display: block;
}
.wc {
  flex: none;
  /* 三颗键再往窗口右边缘贴一点（顶栏本身还有 16px 右内边距） */
  margin-right: -8px;
}
.spacer {
  width: 62px;
  flex: none;
}
</style>
