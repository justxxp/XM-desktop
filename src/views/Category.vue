<script setup lang="ts">
// 主页（原「分类」）：歌单广场 + 排行榜并成一页，参照 QueMusic 的分类页
// （pages/PlaylistPage.qml：顶部 + 平台下拉 + 一排 tab，歌单/排行榜各占一个 tab）。
// 现在它就是侧栏「主页」落地的页面：/ = 歌单 tab，/charts = 排行榜 tab，
// 旧链接 /browse 在路由表里直接重定向到 /。
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, cached } from '../lib/api'
import type { BoardItem, SongListItem, SongListSort, Source, TagsResult } from '../lib/types'
import { SOURCES, SOURCE_NAMES } from '../lib/types'
import { settings } from '../stores/settings'
import { playList } from '../stores/player'
import { toast } from '../stores/ui'
import Segmented from '../components/Segmented.vue'
import Tile from '../components/Tile.vue'
import Icon from '../components/Icon.vue'

const route = useRoute()
const router = useRouter()

const source = ref<Source>(settings.source)
const options = SOURCES.map(s => ({ value: s, label: SOURCE_NAMES[s] }))

type Tab = 'playlist' | 'charts'
// tab 用组件内状态而不是路由：两个入口都指到这一页，切换时不重挂载、不重拉数据
const tab = ref<Tab>(route.path === '/charts' ? 'charts' : 'playlist')
function setTab(t: Tab) {
  if (tab.value === t) return
  tab.value = t
  // tab 同步进地址栏（replace，不堆历史），刷新/后退都能回到原来那一栏
  router.replace(t === 'charts' ? '/charts' : '/')
}
// 外部跳转（比如 /charts 直接打开、后退）也切 tab
watch(
  () => route.path,
  p => {
    const t: Tab = p === '/charts' ? 'charts' : 'playlist'
    if (t !== tab.value) tab.value = t
  },
)

/* ---------------- 歌单 ---------------- */
const sorts = ref<SongListSort[]>([])
const tags = ref<TagsResult | null>(null)
const sort = ref('')
const tag = ref('')
const tagName = ref('')
const showTags = ref(false)
const items = ref<SongListItem[]>([])
const page = ref(0)
const done = ref(false)
const loading = ref(false)
const error = ref('')
const sentinel = ref<HTMLElement>()
let seq = 0

async function initSorts() {
  const s = source.value
  sort.value = ''
  tag.value = ''
  tagName.value = ''
  tags.value = null
  try {
    sorts.value = await cached(`sorts:${s}`, () => api.songlistSorts(s))
    sort.value = sorts.value[0]?.id ?? ''
  } catch {
    sorts.value = []
  }
  cached(`tags:${s}`, () => api.songlistTags(s))
    .then(t => s === source.value && (tags.value = t))
    .catch(() => {})
}

async function more(reset = false) {
  if (reset) {
    seq++
    items.value = []
    page.value = 0
    done.value = false
    error.value = ''
  }
  if ((loading.value && !reset) || done.value) return
  const my = seq
  const s = source.value
  loading.value = true
  try {
    const p = page.value + 1
    const r = await cached(`sl:${s}:${sort.value}:${tag.value}:${p}`, () =>
      api.songlistList(s, sort.value, tag.value, p),
    )
    if (my !== seq) return
    const have = new Set(items.value.map(i => i.id))
    const fresh = r.list.filter(i => !have.has(i.id))
    items.value.push(...fresh)
    page.value = p
    if (!fresh.length || items.value.length >= r.total || r.list.length < 1) done.value = true
  } catch (e) {
    if (my === seq) {
      error.value = e instanceof Error ? e.message : String(e)
      done.value = true
    }
  } finally {
    if (my === seq) loading.value = false
  }
}

function pickSort(id: string) {
  sort.value = id
  void more(true)
}
function pickTag(id: string, name: string) {
  tag.value = id
  tagName.value = name
  showTags.value = false
  void more(true)
}
async function playPlaylist(l: SongListItem) {
  try {
    const d = await cached(`sld:${l.source}:${l.id}:1`, () => api.songlistDetail(l.source, l.id, 1))
    playList(d.list, 0)
  } catch (e) {
    toast(String(e), 'error')
  }
}

/* ---------------- 排行榜 ---------------- */
const boards = ref<BoardItem[]>([])
const boardLoading = ref(false)
const boardError = ref('')

async function loadBoards() {
  const s = source.value
  boardLoading.value = true
  boardError.value = ''
  boards.value = []
  try {
    const b = await cached(`boards:${s}`, () => api.leaderboards(s))
    if (s === source.value) boards.value = b
  } catch (e) {
    boardError.value = e instanceof Error ? e.message : String(e)
  } finally {
    boardLoading.value = false
  }
}
async function playBoard(b: BoardItem) {
  try {
    const d = await cached(`board:${source.value}:${b.bangid}:1`, () =>
      api.leaderboardList(source.value, b.bangid, 1),
    )
    playList(d.list, 0)
  } catch (e) {
    toast(String(e), 'error')
  }
}

/* ---------------- 联动 ---------------- */
async function loadCurrentTab() {
  if (tab.value === 'charts') {
    if (boards.value.length) return
    await loadBoards()
    return
  }
  if (!sorts.value.length) await initSorts()
  if (!items.value.length) await more(true)
}

watch(source, async () => {
  boards.value = []
  items.value = []
  sorts.value = []
  tags.value = null
  await loadCurrentTab()
})

watch(tab, async () => {
  await loadCurrentTab()
  await nextTick()
  observeSentinel()
})

let io: IntersectionObserver | undefined
function observeSentinel() {
  io?.disconnect()
  if (sentinel.value) io?.observe(sentinel.value)
}

watch(sentinel, () => observeSentinel())

onMounted(async () => {
  io = new IntersectionObserver(
    es => es.some(e => e.isIntersecting) && items.value.length && tab.value === 'playlist' && more(),
    { rootMargin: '800px' },
  )
  await loadCurrentTab()
  await nextTick()
  observeSentinel()
})
onBeforeUnmount(() => io?.disconnect())
</script>

<template>
  <div class="page">
    <!-- 不再要「分类」大标题：tab 胶囊直接顶到左上，平台选择贴右上 -->
    <div class="head">
      <div class="tabs">
        <button :class="{ on: tab === 'playlist' }" @click="setTab('playlist')">歌单</button>
        <button :class="{ on: tab === 'charts' }" @click="setTab('charts')">排行榜</button>
      </div>
      <Segmented v-model="source" :options="options" />
    </div>

    <template v-if="tab === 'playlist'">
      <div class="filters">
        <button
          v-for="s in sorts"
          :key="s.id"
          class="chip"
          :class="{ on: sort === s.id && !tag }"
          @click="tag = ''; pickSort(s.id)"
        >
          {{ s.name }}
        </button>
        <span v-if="tags?.hotTag.length" class="sep" />
        <button
          v-for="t in tags?.hotTag.slice(0, 10) ?? []"
          :key="t.id"
          class="chip"
          :class="{ on: tag === t.id }"
          @click="pickTag(t.id, t.name)"
        >
          {{ t.name }}
        </button>
        <button v-if="tagName && !tags?.hotTag.some(t => t.id === tag)" class="chip on">{{ tagName }}</button>
        <button v-if="tags?.tags.length" class="chip more" :class="{ open: showTags }" @click="showTags = !showTags">
          全部分类 <Icon name="chevronDown" :size="12" :stroke="2.2" />
        </button>
      </div>

      <Transition name="drop">
        <div v-if="showTags && tags" class="tag-groups">
          <div v-for="g in tags.tags" :key="g.name" class="tg">
            <div class="tg-name">{{ g.name }}</div>
            <div class="tg-list">
              <button
                v-for="t in g.list"
                :key="t.id"
                class="chip"
                :class="{ on: tag === t.id }"
                @click="pickTag(t.id, t.name)"
              >
                {{ t.name }}
              </button>
            </div>
          </div>
        </div>
      </Transition>

      <div class="grid">
        <Tile
          v-for="l in items"
          :key="l.id"
          :title="l.name"
          :subtitle="l.author"
          :src="l.img"
          :source="l.source"
          :badge="l.playCount"
          @open="router.push(`/playlist/${l.source}/${encodeURIComponent(l.id)}`)"
          @play="playPlaylist(l)"
        />
        <template v-if="loading && !items.length"><div v-for="i in 18" :key="i" class="skeleton sq" /></template>
      </div>
      <div v-if="error" class="empty"><b>加载失败</b>{{ error }}</div>
      <div ref="sentinel" class="foot"><span v-if="loading && items.length" class="spin" /></div>
    </template>

    <template v-else>
      <div class="grid">
        <Tile
          v-for="b in boards"
          :key="b.id"
          :title="b.name"
          :subtitle="SOURCE_NAMES[source]"
          :src="b.pic"
          :source="source"
          :seed="b.pic ? '' : b.name + source"
          @open="router.push(`/chart/${source}/${b.bangid}`)"
          @play="playBoard(b)"
        />
        <template v-if="boardLoading"><div v-for="i in 18" :key="i" class="skeleton sq" /></template>
      </div>
      <div v-if="boardError" class="empty"><b>加载失败</b>{{ boardError }}</div>
    </template>
  </div>
</template>

<style scoped>
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin: 0 0 22px;
}
.tabs {
  display: inline-flex;
  gap: 2px;
  padding: 3px;
  border-radius: 999px;
  background: var(--fill);
}
.tabs button {
  height: 30px;
  padding: 0 18px;
  border-radius: 999px;
  font-size: 13px;
  color: var(--text-2);
  transition: background 0.16s, color 0.16s, box-shadow 0.16s;
}
.tabs button:hover:not(.on) {
  color: var(--text);
}
.tabs button.on {
  background: var(--bg-elev);
  color: var(--text);
  font-weight: 600;
  box-shadow: 0 1px 4px rgba(16, 24, 40, 0.1);
}
.filters {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
  margin-bottom: 22px;
}
.sep {
  width: 1px;
  height: 16px;
  background: var(--sep);
  margin: 0 4px;
}
.chip.more {
  gap: 4px;
}
.chip.more.open :deep(.icon) {
  transform: rotate(180deg);
}
.tag-groups {
  margin: -8px 0 22px;
  padding: 14px 16px;
  border-radius: 12px;
  background: var(--row-alt);
  box-shadow: inset 0 0 0 1px var(--sep);
}
.tg {
  display: flex;
  gap: 14px;
  padding: 6px 0;
}
.tg-name {
  width: 56px;
  flex: none;
  padding-top: 4px;
  font-weight: 700;
  color: var(--text-2);
}
.tg-list {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.skeleton.sq {
  aspect-ratio: 1;
}
.foot {
  height: 80px;
  display: grid;
  place-items: center;
}
.drop-enter-active,
.drop-leave-active {
  transition: opacity 0.2s, transform 0.25s var(--ease-spring);
}
.drop-enter-from,
.drop-leave-to {
  opacity: 0;
  transform: translateY(-6px);
}
</style>
