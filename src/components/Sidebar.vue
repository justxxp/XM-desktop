<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { nativeLights, platform } from '../lib/api'
import { createPlaylist, deletePlaylist, library } from '../stores/library'
import { exportPlaylist, importPlaylist } from '../lib/lxmc'
import { confirmDialog, openMenu, toast } from '../stores/ui'
import type { MenuItem } from '../stores/ui'
import { settings, downloadQualityValue } from '../stores/settings'
import { activeCount, addDownloads, refreshDownloads, startPolling } from '../stores/download'
import { addToQueue, playList, shufflePlay } from '../stores/player'
import type { UserList } from '../lib/types'
import Icon from './Icon.vue'
import TrafficLights from './TrafficLights.vue'

const router = useRouter()
const route = useRoute()
// macOS draws native lights here; Windows gets a wordmark and caption buttons on the right.
const showLights = !nativeLights && platform !== 'windows'

function newList() {
  const l = createPlaylist(`新建播放列表 ${library.playlists.length + 1}`)
  router.push(`/library/list/${l.id}?rename=1`)
}

// 「+」不再直接建空列表：先给个菜单，可以新建，也可以从洛雪 .lxmc / .json 导入
const fileInput = ref<HTMLInputElement>()
function addMenu(e: MouseEvent) {
  openMenu(e, [
    { label: '新建播放列表', action: newList },
    { label: '导入歌单…', action: () => fileInput.value?.click() },
  ])
}
async function onPickFile(e: Event) {
  const el = e.target as HTMLInputElement
  const f = el.files?.[0]
  if (!f) return
  try {
    const { name, list } = await importPlaylist(f)
    const l = createPlaylist(name, list)
    toast(`已导入「${l.name}」· ${list.length} 首`)
    router.push(`/library/list/${l.id}`)
  } catch (err) {
    toast(err instanceof Error ? err.message : String(err), 'error', 4000)
  } finally {
    el.value = ''
  }
}
/**
 * 播放列表条目右键：把「点开歌单后顶部那一排」全搬过来（播放 / 随机 / 下载全部 /
 * 导出 / 重命名 / 删除），不用先点进去再操作。
 */
function listMenu(e: MouseEvent, l: UserList) {
  const songs = l.list
  const items: MenuItem[] = [
    { label: '打开', action: () => router.push(`/library/list/${l.id}`) },
    { divider: true, label: '' },
    {
      label: `播放（${songs.length} 首）`,
      disabled: !songs.length,
      action: () => playList(songs, 0),
    },
    { label: '随机播放', disabled: !songs.length, action: () => shufflePlay(songs) },
    { label: '全部添加到待播清单', disabled: !songs.length, action: () => (addToQueue(songs), toast(`已加入待播清单 ${songs.length} 首`)) },
    {
      label: '下载全部',
      disabled: !songs.length,
      action: async () => {
        try {
          const n = await addDownloads(songs, downloadQualityValue())
          toast(`已加入下载队列 ${n} 首`)
        } catch (err) {
          toast(err instanceof Error ? err.message : String(err), 'error', 4000)
        }
      },
    },
    {
      label: '导出歌单（.lxmc）',
      disabled: !songs.length,
      action: async () => {
        try {
          const r = await exportPlaylist(l.name, songs, l.id)
          if (r.canceled) return toast('已取消导出')
          toast(r.path ? `已保存到 ${r.path}` : `已导出「${l.name}」· ${songs.length} 首（.${r.ext}）`)
        } catch (err) {
          toast(err instanceof Error ? err.message : String(err), 'error', 4000)
        }
      },
    },
    { divider: true, label: '' },
    { label: '重命名', action: () => router.push(`/library/list/${l.id}?rename=1`) },
    {
      label: '删除播放列表',
      action: async () => {
        if (!(await confirmDialog(`删除「${l.name}」？`, { okLabel: '删除', danger: true }))) return
        deletePlaylist(l.id)
        if (route.path === `/library/list/${l.id}`) router.replace('/')
      },
    },
  ]
  openMenu(e, items)
}

const active = (p: string) => computed(() => route.path === p)
const isHome = active('/')

// 侧栏宽度：拖右侧手柄实时改，窄到阈值以下自动收成只剩图标
// 收起态宽度（只剩图标，比早期 72 再窄一档）
const MIN_W = 56
const EXPANDED_W = 208
const MAX_W = 320
// 展开态允许一路缩到「最近播放」四个字刚好显示出来的宽度（13.5px × 4 字 ≈ 54，
// 加图标 20 + gap 10 + 左右 padding 22 ≈ 106），比这更窄才切成图标态。
const COLLAPSE_AT = 104
const SNAP_OPEN_AT = 132
const width = ref(settings.sidebarWidth || 236)
const dragging = ref(false)
const lastExpanded = ref(width.value >= SNAP_OPEN_AT ? width.value : EXPANDED_W)
const collapsed = computed(() => width.value < COLLAPSE_AT)

watch(width, w => {
  // 只有到了「能正常显示文字」的宽度才记成待展开宽度：
  // 104 那种刚好四字的极限宽度记下来，双击展开会窄得不像话。
  if (w >= SNAP_OPEN_AT) lastExpanded.value = w
  settings.sidebarWidth = w
})
// 外部（比如设置里恢复默认）改了宽度也要跟上
watch(
  () => settings.sidebarWidth,
  w => {
    if (w && w !== width.value) width.value = w
  },
)

function setWidth(w: number) {
  width.value = Math.round(Math.min(MAX_W, Math.max(MIN_W, w)))
}

function startDrag(e: PointerEvent) {
  e.preventDefault()
  const el = e.currentTarget as HTMLElement
  const startX = e.clientX
  const startW = width.value
  dragging.value = true
  el.setPointerCapture(e.pointerId)
  const move = (ev: PointerEvent) => setWidth(startW + ev.clientX - startX)
  const up = () => {
    dragging.value = false
    // 松手吸附只剩一条：比「最近播放」四字还窄就真的收成图标态。
    // 其余一律保持你拖到的宽度——以前 104~132 这一段会被弹回 208，
    // 就是「拖到最小又弹回去」的来源，现在不再回弹。
    if (width.value < COLLAPSE_AT) setWidth(MIN_W)
    el.removeEventListener('pointermove', move)
    el.removeEventListener('pointerup', up)
    el.removeEventListener('pointercancel', up)
  }
  el.addEventListener('pointermove', move)
  el.addEventListener('pointerup', up)
  el.addEventListener('pointercancel', up)
}

/** 双击手柄也走同一条路：改 settings.sidebarWidth，顶栏那颗按钮读的是同一个值 */
function toggleCollapse() {
  setWidth(collapsed.value ? lastExpanded.value : MIN_W)
}

onMounted(() => {
  // The sidebar is always mounted, so it hosts the download poll.
  void refreshDownloads()
  startPolling()
})
</script>

<template>
  <aside class="sidebar" :class="{ collapsed, dragging }" :style="{ width: width + 'px' }">
    <div class="top" data-tauri-drag-region>
      <TrafficLights v-if="showLights && !collapsed" />
      <div class="brand" data-tauri-drag-region>
        <img src="/app-icon.png" alt="" data-tauri-drag-region />
        <span class="brand-name" data-tauri-drag-region>XM</span>
      </div>
    </div>

    <nav class="nav">
      <!-- 主页与分类已合并成一页：主页入口就是原来的分类内容（歌单 / 排行榜 tab） -->
      <RouterLink
        to="/"
        class="item"
        :class="{ on: route.path === '/' || route.path === '/browse' || route.path === '/charts' }"
      >
        <Icon name="home" /><span class="txt">主页</span>
      </RouterLink>
      <RouterLink to="/settings" class="item" :class="{ on: route.path === '/settings' }" title="设置">
        <Icon name="gear" /><span class="txt">设置</span>
      </RouterLink>
      <div class="group"><span>资料库</span></div>
      <RouterLink to="/library/liked" class="item" active-class="on"><Icon name="heart" /><span class="txt">喜欢</span></RouterLink>
      <RouterLink to="/library/local" class="item" active-class="on"><Icon name="folder" /><span class="txt">本地</span></RouterLink>
      <RouterLink to="/downloads" class="item" active-class="on">
        <Icon name="download" /><span class="txt">下载</span>
        <span v-if="activeCount()" class="badge">{{ activeCount() }}</span>
      </RouterLink>

      <div class="group">
        <span>播放列表</span>
        <button class="add" title="新建或导入歌单" @click="addMenu"><Icon name="plus" :size="13" :stroke="2" /></button>
      </div>
      <RouterLink to="/library/recent" class="item" active-class="on"><Icon name="clock" /><span class="txt">最近播放</span></RouterLink>
      <RouterLink
        v-for="l in library.playlists"
        :key="l.id"
        :to="`/library/list/${l.id}`"
        class="item"
        active-class="on"
        :title="`${l.name}（右键更多操作）`"
        @contextmenu.prevent="listMenu($event, l)"
      >
        <Icon name="playlist" /><span class="txt ellipsis">{{ l.name }}</span>
      </RouterLink>
      <button v-if="!library.playlists.length" class="item ghost" title="新建播放列表" @click="newList">
        <Icon name="plus" /><span class="txt">新建播放列表</span>
      </button>
    </nav>
    <input ref="fileInput" class="pick" type="file" accept=".lxmc,.json,application/gzip,application/json" @change="onPickFile" />
    <!-- 右侧拖拽手柄：左右拖改宽度，双击展开/收起 -->
    <div class="resizer" title="拖动调整宽度，双击收起" @pointerdown="startDrag" @dblclick="toggleCollapse" />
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
.item.on .badge {
  background: rgba(255, 255, 255, 0.24);
  color: #fff;
}
.sidebar {
  position: relative;
  flex: none;
  /* 手指拖出来的是「上限」：窗口再宽也不超过它，窗口变窄时按比例让位（22vw），
     但不低于 96 —— 低于这个宽度本来就会切成图标态，不会挤坏文字 */
  max-width: max(96px, 22vw);
  display: flex;
  flex-direction: column;
  /* QUE 的 LeftSideBar 只有一句 color: Theme.secondaryColor —— 侧栏和内容区之间
     没有分隔线。之前留的 border-right 在通体一色之后就是那道「两块」的分界，
     观感上等于把窗口切成了左右两块。 */
  background: var(--sidebar);
  transition: width 0.18s var(--ease-spring);
}
.sidebar.dragging {
  transition: none;
}
/* 右边缘的拖拽手柄：平时只有一条分隔线，悬停时亮成主色 */
.resizer {
  position: absolute;
  top: 0;
  right: -3px;
  width: 7px;
  height: 100%;
  z-index: 4;
  cursor: col-resize;
  touch-action: none;
}
.resizer::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 3px;
  width: 1px;
  background: transparent;
  transition: background 0.15s, width 0.15s;
}
.sidebar:hover .resizer::after {
  background: var(--fill-strong);
}
.resizer:hover::after,
.sidebar.dragging .resizer::after {
  background: var(--accent);
  width: 2px;
}
/* 收窄态：只剩图标，文字与分组标题让位给一条细分隔线 */
.sidebar.collapsed .top {
  padding: 0;
  justify-content: center;
}
.sidebar.collapsed .brand {
  justify-content: center;
}
.sidebar.collapsed .brand-name {
  display: none;
}
.sidebar.collapsed .nav {
  padding: 2px 9px 12px;
}
.sidebar.collapsed .item {
  justify-content: center;
  padding: 0;
  gap: 0;
  position: relative;
}
.sidebar.collapsed .item .txt {
  display: none;
}
/* 收起后图标单独占位；栏更窄了，图标相应收一点，避免贴着选中色块边缘 */
.sidebar.collapsed .item :deep(.icon) {
  width: 22px;
  height: 22px;
  stroke-width: 2;
}
.sidebar.collapsed .item.ghost span {
  display: none;
}
.sidebar.collapsed .group {
  justify-content: center;
  padding: 0;
  margin: 14px 0 8px;
}
.sidebar.collapsed .group span,
.sidebar.collapsed .group .add {
  display: none;
}
.sidebar.collapsed .group::before {
  content: '';
  width: 18px;
  height: 1px;
  border-radius: 1px;
  background: var(--sep);
}
.sidebar.collapsed .badge {
  position: absolute;
  top: 1px;
  right: 5px;
  min-width: 14px;
  height: 14px;
  padding: 0 3px;
  border-radius: 7px;
  font-size: 9px;
  box-shadow: 0 0 0 1.5px var(--sidebar);
}
.top {
  /* 跟顶栏同高（顶栏 48），两边的品牌区和平台条才对得上一条水平线 */
  height: 48px;
  flex: none;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 16px;
}
.brand {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: 14px;
  font-weight: 700;
  color: var(--text);
  letter-spacing: -0.01em;
}
.brand img {
  width: 22px;
  height: 22px;
  border-radius: 6px;
}
.brand-name {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
/* 设置和「主页」「分类」同级，排在它们下面 */

.nav {
  flex: 1;
  overflow-y: auto;
  padding: 2px 12px 12px;
}
.item {
  height: 34px;
  width: 100%;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 11px;
  border-radius: 10px;
  font-size: 13.5px;
  color: var(--text);
  text-align: left;
  margin-bottom: 1px;
  transition: background 0.14s, color 0.14s;
}
.item :deep(.icon) {
  color: var(--text-2);
  flex: none;
  transition: color 0.14s;
}
.item:hover {
  background: var(--fill);
}
/* Selected = solid accent pill, white label (QueMusic's nav signature). */
.item.on {
  background: var(--accent);
  color: #fff;
  font-weight: 600;
}
.item.on :deep(.icon) {
  color: #fff;
}
.item.on:hover {
  background: var(--accent-hover);
}
.item.ghost {
  color: var(--text-2);
}
.group {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 18px 0 6px;
  padding: 0 11px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-3);
  letter-spacing: 0.01em;
}
.add {
  width: 20px;
  height: 20px;
  border-radius: 6px;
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
.pick {
  display: none;
}
</style>
