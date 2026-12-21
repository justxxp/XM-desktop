<script setup lang="ts">
// One page for charts, online playlists and local lists (liked / recent / user playlists).
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, cached } from '../lib/api'
import type { MusicInfo, Source } from '../lib/types'
import { SOURCE_NAMES } from '../lib/types'
import { createPlaylist, deletePlaylist, findList, library, renamePlaylist } from '../stores/library'
import { playList, shufflePlay, addToQueue } from '../stores/player'
import { confirmDialog, openMenu, toast } from '../stores/ui'
import type { MenuItem } from '../stores/ui'
import { addDownloads } from '../stores/download'
import { exportPlaylist } from '../lib/lxmc'
import { downloadQualityValue, settings } from '../stores/settings'
import Cover from '../components/Cover.vue'
import Icon from '../components/Icon.vue'
import SongTable from '../components/SongTable.vue'

const props = defineProps<{
  kind: 'chart' | 'playlist' | 'liked' | 'recent' | 'list' | 'album' | 'artist'
  source?: Source
  bangid?: string
  id?: string
  /** 搜索页带过来的名字：后端艺人接口不一定回名字（QQ/酷我被限时），用它兜底。 */
  name?: string
}>()
const isCatalogue = computed(() => props.kind === 'album' || props.kind === 'artist')
const route = useRoute()
const router = useRouter()

const online = ref<{ name: string; img: string; author: string; desc: string; meta: string; list: MusicInfo[] }>({
  name: '', img: '', author: '', desc: '', meta: '', list: [],
})
const total = ref(0)
const page = ref(0)
const loading = ref(false)
const error = ref('')
const descOpen = ref(false)
const renaming = ref(false)
const nameInput = ref<HTMLInputElement>()
const newName = ref('')
const sentinel = ref<HTMLElement>()
let seq = 0

const local = computed(() => {
  if (props.kind === 'liked') return library.liked
  if (props.kind === 'list' && props.id) return findList(props.id) ?? null
  if (props.kind === 'recent') return { id: 'recent', name: '最近播放', createdAt: 0, list: library.recent }
  return null
})
const songs = computed(() => (local.value ? local.value.list : online.value.list))
const title = computed(() => (local.value ? local.value.name : online.value.name || props.name || ''))
const art = computed(() => {
  if (!local.value) return online.value.img || songs.value.find(s => s.meta.picUrl)?.meta.picUrl || ''
  // 资料库页（喜欢 / 最近播放 / 自建列表）以前一律返回空，落到那颗大蓝心/大时钟。
  // 现在用第一首有封面的歌的专辑封面，列表变了（加歌/换首曲）computed 自动跟着变；
  // 真的一首都还没封面时才回落到原来的大图标。
  const first = songs.value[0]?.meta.picUrl
  if (first) return first
  return songs.value.find(s => s.meta.picUrl)?.meta.picUrl || ''
})
const mosaic = computed(() => (local.value ? songs.value.filter(s => s.meta.picUrl).slice(0, 4) : []))
const kindLabel = computed(() => ({ chart: '排行榜', playlist: '歌单', liked: '资料库', recent: '资料库', list: '播放列表', album: '专辑', artist: '艺人' })[props.kind])
const subtitle = computed(() => {
  if (props.kind === 'chart') return SOURCE_NAMES[props.source!]
  if (props.kind === 'playlist') return online.value.author
  if (props.kind === 'album') return online.value.author
  if (props.kind === 'artist') return online.value.author || '热门歌曲'
  return '我的资料库'
})
const metaLine = computed(() => {
  const parts = [kindLabel.value]
  if (props.source && !local.value) parts.push(SOURCE_NAMES[props.source])
  if (online.value.meta && !local.value) parts.push(online.value.meta)
  parts.push(`${local.value ? songs.value.length : Math.max(total.value, songs.value.length)} 首歌曲`)
  return parts.join(' · ')
})
const canMore = computed(() => !local.value && songs.value.length < total.value && page.value > 0)

async function load(reset: boolean) {
  if (local.value || props.kind === 'liked' || props.kind === 'recent' || props.kind === 'list') return
  if (reset) {
    seq++
    online.value = { name: '', img: '', author: '', desc: '', meta: '', list: [] }
    page.value = 0
    total.value = 0
    error.value = ''
  }
  if (loading.value && !reset) return
  const my = seq
  const s = props.source!
  const p = page.value + 1
  loading.value = true
  try {
    if (props.kind === 'chart') {
      const [boards, r] = await Promise.all([
        cached(`boards:${s}`, () => api.leaderboards(s)).catch(() => []),
        cached(`board:${s}:${props.bangid}:${p}`, () => api.leaderboardList(s, props.bangid!, p)),
      ])
      if (my !== seq) return
      const b = boards.find(x => x.bangid === props.bangid)
      online.value.name ||= b?.name ?? '排行榜'
      online.value.img ||= b?.pic ?? ''
      online.value.list = [...online.value.list, ...r.list]
      total.value = r.total
    } else if (props.kind === 'album' || props.kind === 'artist') {
      const id = decodeURIComponent(props.id!)
      const k = props.kind
      const r = await cached(`cd:${s}:${k}:${id}:${p}`, () => api.catalogDetail(s, k, id, p))
      if (my !== seq) return
      if (p === 1) {
        online.value.name = r.info.name
        online.value.img = r.info.img
        online.value.author = r.info.author
        online.value.desc = r.info.desc ?? ''
        online.value.meta = ''
      }
      online.value.list = [...online.value.list, ...r.list]
      total.value = r.total
    } else {
      const id = decodeURIComponent(props.id!)
      const r = await cached(`sld:${s}:${id}:${p}`, () => api.songlistDetail(s, id, p))
      if (my !== seq) return
      if (p === 1) {
        online.value.name = r.info.name
        online.value.img = r.info.img
        online.value.author = r.info.author
        online.value.desc = r.info.desc ?? ''
        online.value.meta = r.info.playCount ? `${r.info.playCount} 次播放` : ''
      }
      online.value.list = [...online.value.list, ...r.list]
      total.value = r.total
    }
    page.value = p
    // 后端 total 偏大、或分页到底时返回空页 —— 直接收口，避免"加载更多"死循环
    if (!online.value.list.length) total.value = 0
  } catch (e) {
    if (my === seq) error.value = e instanceof Error ? e.message : String(e)
  } finally {
    if (my === seq) loading.value = false
  }
}
watch(() => [props.kind, props.source, props.bangid, props.id, props.name], () => load(true), { immediate: true })

async function downloadAll() {
  if (!songs.value.length) return
  try {
    const n = await addDownloads(songs.value, downloadQualityValue())
    toast(`已加入下载队列 ${n} 首，可在侧栏「下载」查看进度`)
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

function saveToLibrary() {
  const l = createPlaylist(online.value.name || '收藏的歌单', online.value.list)
  toast(`已收藏为播放列表「${l.name}」`)
}
async function startRename() {
  if (props.kind !== 'list') return
  newName.value = title.value
  renaming.value = true
  await nextTick()
  nameInput.value?.focus()
  nameInput.value?.select()
}
function finishRename() {
  if (props.id) renamePlaylist(props.id, newName.value)
  renaming.value = false
}
async function doExport() {
  if (!songs.value.length) return
  try {
    const r = await exportPlaylist(title.value, songs.value, local.value?.id)
    if (r.canceled) {
      toast('已取消导出')
      return
    }
    toast(
      r.path
        ? `已保存到 ${r.path}`
        : `已导出「${title.value}」· ${songs.value.length} 首（.${r.ext}），位置由浏览器决定`,
    )
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

function more(e: MouseEvent) {
  const items: MenuItem[] = [{ label: '全部添加到待播清单', action: () => addToQueue(songs.value) }]
  if (!local.value) items.push({ label: '收藏为我的播放列表', action: saveToLibrary })
  if (props.kind === 'list') {
    items.push({ label: '重命名', action: () => void startRename() })
    items.push({
      label: '删除播放列表',
      action: async () => {
        if (!props.id || !(await confirmDialog(`删除「${title.value}」？`, { okLabel: '删除', danger: true }))) return
        deletePlaylist(props.id)
        router.replace('/')
      },
    })
  }
  if (props.kind === 'recent') items.push({ label: '清空最近播放', action: () => (library.recent = []) })
  items.push({ divider: true, label: '' })
  items.push({ label: '导出歌单（.lxmc）', action: () => void doExport(), disabled: !songs.value.length })
  openMenu(e, items)
}

let io: IntersectionObserver | undefined
onMounted(() => {
  if (route.query.rename) void startRename()
  io = new IntersectionObserver(es => es.some(x => x.isIntersecting) && canMore.value && load(false), { rootMargin: '600px' })
  if (sentinel.value) io.observe(sentinel.value)
})
onBeforeUnmount(() => io?.disconnect())
</script>

<template>
  <div class="page">
    <header class="hdr">
      <div class="art">
        <Cover v-if="art" :src="art" :source="source" :px="600" :radius="10" eager />
        <div v-else-if="kind === 'liked'" class="special liked"><Icon name="heartFill" :size="96" /></div>
        <div v-else-if="kind === 'recent'" class="special recent"><Icon name="clock" :size="96" :stroke="1.4" /></div>
        <div v-else-if="mosaic.length >= 4" class="mosaic">
          <Cover v-for="s in mosaic" :key="s.id" :src="s.meta.picUrl" :source="s.source" :px="300" :radius="0" />
        </div>
        <Cover v-else-if="mosaic.length" :src="mosaic[0].meta.picUrl" :source="mosaic[0].source" :px="600" :radius="10" />
        <div v-else-if="local" class="special list"><Icon name="playlist" :size="96" :stroke="1.4" /></div>
        <div v-else class="skeleton fill" />
      </div>
      <div class="info">
        <input v-if="renaming" ref="nameInput" v-model="newName" class="title-input" @keydown.enter="finishRename" @blur="finishRename" />
        <h1 v-else class="title" :class="{ editable: kind === 'list' }" @dblclick="startRename">{{ title || '　' }}</h1>
        <div class="sub">{{ subtitle }}</div>
        <div class="meta">{{ metaLine }}</div>
        <p v-if="online.desc && !local" class="desc" :class="{ open: descOpen }" @click="descOpen = !descOpen">{{ online.desc }}</p>
        <div class="btns">
          <button class="pill-btn" :disabled="!songs.length" @click="playList(songs, 0)"><Icon name="play" :size="14" />播放</button>
          <button class="pill-btn" :disabled="!songs.length" @click="shufflePlay(songs)"><Icon name="shuffle" :size="15" />随机播放</button>
          <button v-if="!local" class="pill-btn ghost" :disabled="!songs.length" @click="saveToLibrary"><Icon name="plus" :size="14" :stroke="2.2" />收藏</button>
          <button class="pill-btn ghost" :disabled="!songs.length" @click="downloadAll"><Icon name="download" :size="14" />下载全部</button>
          <button class="round" title="更多" @click="more"><Icon name="ellipsis" :size="18" /></button>
        </div>
      </div>
    </header>

    <SongTable v-if="songs.length" :songs="songs" :list-id="kind === 'liked' ? 'love' : kind === 'list' ? id : undefined" :numbered="kind === 'chart'" :show-source="!!local" />
    <div v-else-if="loading" class="rows"><div v-for="i in 10" :key="i" class="skeleton row" /></div>
    <div v-else-if="error" class="empty"><b>加载失败</b>{{ error }}</div>
    <div v-else-if="local" class="empty">
      <b>{{ kind === 'liked' ? '还没有喜欢的歌' : kind === 'recent' ? '还没有播放记录' : '这个列表还是空的' }}</b>
      在歌曲上点 ♡，或右键「添加到播放列表」。
    </div>
    <div ref="sentinel" class="foot"><span v-if="loading && songs.length" class="spin" /></div>
  </div>
</template>

<style scoped>
.hdr {
  display: flex;
  gap: 28px;
  align-items: flex-end;
  margin: 10px 0 28px;
}
.art {
  width: 230px;
  flex: none;
  aspect-ratio: 1;
  border-radius: 10px;
  overflow: hidden;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.18), 0 2px 6px rgba(0, 0, 0, 0.1);
}
.art :deep(.cover) {
  width: 100%;
}
.special {
  width: 100%;
  height: 100%;
  display: grid;
  place-items: center;
  color: #fff;
}
.special.liked {
  background: linear-gradient(140deg, #6ba4ff, var(--accent) 55%, #1b4bb8);
}
.special.recent {
  background: linear-gradient(140deg, #8ec5ff, #3f7bea 60%, #21458f);
}
.special.list {
  background: linear-gradient(140deg, #cfd6e2, #8b93a5);
}
.mosaic {
  display: grid;
  grid-template-columns: 1fr 1fr;
  width: 100%;
  height: 100%;
}
.skeleton.fill {
  width: 100%;
  height: 100%;
}
.info {
  flex: 1;
  min-width: 0;
  padding-bottom: 4px;
}
.title,
.title-input {
  font-family: var(--font-display);
  font-size: 30px;
  font-weight: 700;
  letter-spacing: -0.02em;
  line-height: 1.15;
  margin: 0;
}
.title.editable:hover {
  background: var(--fill);
  border-radius: 6px;
}
.title-input {
  width: 100%;
  border: 0;
  outline: 0;
  padding: 0 4px;
  margin-left: -4px;
  border-radius: 6px;
  background: var(--fill);
  user-select: text;
}
.sub {
  margin-top: 4px;
  font-size: 22px;
  font-weight: 500;
  color: var(--accent);
}
.meta {
  margin-top: 6px;
  font-size: 11.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--text-2);
  text-transform: uppercase;
}
.desc {
  margin: 10px 0 0;
  max-width: 720px;
  color: var(--text-2);
  font-size: 12.5px;
  line-height: 1.5;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  white-space: pre-line;
}
.desc.open {
  -webkit-line-clamp: unset;
}
.btns {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 18px;
}
.pill-btn {
  min-width: 96px;
}
.pill-btn:disabled {
  opacity: 0.5;
}
.round {
  width: 30px;
  height: 30px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  color: var(--accent);
  background: var(--fill);
}
.round:hover {
  background: var(--fill-strong);
}
.rows {
  display: grid;
  gap: 8px;
}
.skeleton.row {
  height: 42px;
}
.foot {
  height: 60px;
  display: grid;
  place-items: center;
}
</style>
