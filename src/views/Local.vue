<script setup lang="ts">
// 本地音乐：扫描本机文件夹里的音频，直接进播放器。
// 默认扫两个地方（后端 localDirs 给出）：系统音乐文件夹、以及这个软件的下载目录；
// 用户可以再自己加文件夹，加进来的路径记在 settings.localDirs。
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { api, isTauri, pickFolder, type LocalDirs, type LocalTrack } from '../lib/api'
import { fmtTime } from '../lib/format'
import type { MusicInfo, Source } from '../lib/types'
import { settings } from '../stores/settings'
import { playList } from '../stores/player'
import { toast } from '../stores/ui'
import Icon from '../components/Icon.vue'
import SongTable from '../components/SongTable.vue'

/** 扫描结果的缓存键（存在应用自己的 store 里，重启不丢） */
const CACHE_KEY = 'localIndex'
/** 本地曲库按页翻，不做无限滚动（跟歌单页那套不一样，故意分开） */
const PAGE_SIZE = 100

const dirs = ref<LocalDirs | null>(null)
const tracks = ref<LocalTrack[]>([])
const counts = ref<Record<string, number>>({})
const loading = ref(false)
const scanned = ref(false)
/** 上次扫描时间（读缓存时显示，避免"一进页面就全盘扫一遍"） */
const scannedAt = ref(0)
const error = ref('')
const q = ref('')
const page = ref(1)
const topEl = ref<HTMLElement | null>(null)

/** 去重后的扫描列表：默认两个排在前面，用户加的跟在后面 */
const folders = computed(() => {
  const list: { path: string; tag: string; removable: boolean }[] = []
  if (dirs.value?.musicExists) list.push({ path: dirs.value.music, tag: '音乐文件夹', removable: false })
  if (dirs.value?.downloadExists) list.push({ path: dirs.value.download, tag: '下载目录', removable: false })
  for (const d of settings.localDirs) {
    if (!list.some(x => x.path.toLowerCase() === d.toLowerCase())) list.push({ path: d, tag: '自定义', removable: true })
  }
  return list
})

/** 过滤后的完整列表（分页前） */
const filtered = computed(() => {
  const kw = q.value.trim().toLowerCase()
  if (!kw) return tracks.value
  return tracks.value.filter(
    t =>
      t.name.toLowerCase().includes(kw) ||
      t.singer.toLowerCase().includes(kw) ||
      t.album.toLowerCase().includes(kw),
  )
})
const pages = computed(() => Math.max(1, Math.ceil(filtered.value.length / PAGE_SIZE)))
const songs = computed<MusicInfo[]>(() =>
  filtered.value.slice((page.value - 1) * PAGE_SIZE, page.value * PAGE_SIZE).map(toSong),
)

/**
 * 内嵌封面懒加载：后端列表只给 hasPic 布尔位（避免 5000 行塞几十 MB base64），
 * 这里只给「当前这一页」里有封面的取图，一次 4 个慢慢来，滚走也不抢带宽。
 */
const covers = reactive<Record<string, string>>({})
const coverTried = new Set<string>()
let coverQueue: string[] = []
let coverBusy = false
async function pumpCovers() {
  if (coverBusy) return
  coverBusy = true
  try {
    while (coverQueue.length) {
      const path = coverQueue.shift()!
      try {
        const url = await api.localPic(path)
        if (url) covers[path] = url
      } catch {
        /* 单张失败不影响列表 */
      }
    }
  } finally {
    coverBusy = false
  }
}
watch(songs, list => {
  for (const s of list) {
    const p = s.meta.localPath
    if (!p || covers[p] || coverTried.has(p)) continue
    coverTried.add(p)
    if (songs.value.length && filtered.value.find(t => t.path === p)?.hasPic) coverQueue.push(p)
  }
  void pumpCovers()
}, { immediate: true })
watch([q, tracks], () => {
  page.value = 1
})
function goPage(p: number) {
  page.value = Math.min(pages.value, Math.max(1, p))
  topEl.value?.scrollIntoView({ block: 'start' })
}

function toSong(t: LocalTrack): MusicInfo {
  const id = 'local:' + t.path
  return {
    id,
    name: t.name,
    singer: t.singer || '未知歌手',
    source: 'local' as Source,
    interval: t.duration ? fmtTime(t.duration) : null,
    meta: {
      songId: id,
      albumName: t.album || '',
      picUrl: covers[t.path] ?? null,
      qualitys: [],
      _qualitys: {},
      localPath: t.path,
    },
  }
}

async function scan() {
  const list = folders.value.map(f => f.path)
  if (!isTauri) {
    // 浏览器 / 单文件预览：没有文件系统。有 mock 后端就用它的数据，
    // 连不上（双击打开的单文件）就退回一份示例列表，界面不空。
    try {
      const r = await api.localScan(list.length ? list : ['C:\\Users\\你\\Music'])
      tracks.value = r.tracks
      counts.value = Object.fromEntries(r.dirs.map(d => [d.path, d.count]))
    } catch {
      tracks.value = DEMO_TRACKS
      counts.value = {}
    }
    scanned.value = true
    return
  }
  if (!list.length) {
    toast('还没有可扫描的文件夹', 'info')
    return
  }
  loading.value = true
  error.value = ''
  try {
    const r = await api.localScan(list)
    tracks.value = r.tracks
    counts.value = Object.fromEntries(r.dirs.map(d => [d.path, d.count]))
    scanned.value = true
    scannedAt.value = Date.now()
    // 存起来：下次打开页面直接读，不再全盘扫
    await api.storeSet(CACHE_KEY, { at: scannedAt.value, tracks: r.tracks })
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  } finally {
    loading.value = false
  }
}

/**
 * 进页面只读缓存。只有两种情况会真扫：
 * 1. 第一次用（还没有缓存）；
 * 2. 用户点「重新扫描」/「添加文件夹」。
 */
async function loadCache() {
  if (!isTauri) return false
  try {
    const c = await api.storeGet<{ at: number; tracks: LocalTrack[] } | null>(CACHE_KEY)
    if (!c || !Array.isArray(c.tracks)) return false
    tracks.value = c.tracks
    scannedAt.value = c.at || 0
    scanned.value = true
    // 目录层面的曲目数按缓存重算，不用重新扫盘
    const byDir: Record<string, number> = {}
    for (const t of c.tracks) {
      const d = folders.value.find(f => t.path.toLowerCase().startsWith(f.path.toLowerCase()))
      if (d) byDir[d.path] = (byDir[d.path] || 0) + 1
    }
    counts.value = byDir
    return true
  } catch {
    return false
  }
}

async function addFolder() {
  if (!isTauri) {
    toast('浏览器预览里选不了文件夹，请在桌面应用里用', 'info')
    return
  }
  const p = await pickFolder()
  if (!p) return
  if (folders.value.some(f => f.path.toLowerCase() === p.toLowerCase())) {
    toast('这个文件夹已经在列表里了', 'info')
    return
  }
  settings.localDirs = [...settings.localDirs, p]
  await scan()
}

async function removeFolder(path: string) {
  settings.localDirs = settings.localDirs.filter(d => d !== path)
  await scan()
}

async function refreshDirs() {
  if (!isTauri) {
    dirs.value = { music: 'C:\\Users\\你\\Music', musicExists: true, download: 'C:\\Users\\你\\Music\\XM', downloadExists: true }
    return
  }
  try {
    dirs.value = await api.localDirs()
  } catch {
    dirs.value = null
  }
}

function playAll() {
  if (!songs.value.length) return
  playList(songs.value, 0)
}

onMounted(async () => {
  await refreshDirs()
  // 先读上次的结果，命中就不扫盘；没有缓存才自动扫第一次
  if (await loadCache()) return
  await scan()
})

/** 浏览器预览用的示例：故意混几种扩展名，方便看表格排版 */
const DEMO_TRACKS: LocalTrack[] = [
  ['D:/Music/晚风心里吹.flac', '晚风心里吹', '阿梨粤', '晚风', 'flac', 241],
  ['D:/Music/漠河舞厅.mp3', '漠河舞厅', '柳爽', '漠河舞厅', 'mp3', 258],
  ['D:/Music/起风了.m4a', '起风了', '买辣椒也用券', '起风了', 'm4a', 325],
  ['D:/Music/孤勇者.flac', '孤勇者', '陈奕迅', '孤勇者', 'flac', 262],
  ['D:/Music/夜曲.mp3', '夜曲', '周杰伦', '十一月的萧邦', 'mp3', 227],
  ['D:/Music/晴天.mp3', '晴天', '周杰伦', '叶惠美', 'mp3', 269],
  ['D:/Music/光年之外.flac', '光年之外', '邓紫棋', '光年之外', 'flac', 235],
  ['D:/Music/海底.wav', '海底', '一支榴莲', '海底', 'wav', 208],
].map(([path, name, singer, album, ext, duration]) => ({
  path: path as string,
  name: name as string,
  singer: singer as string,
  album: album as string,
  ext: ext as string,
  size: 30_000_000,
  mtime: Date.now() / 1000,
  duration: duration as number,
}))
</script>

<template>
  <div class="page">
    <div class="head">
      <h1 class="page-title">本地</h1>
      <div class="acts">
        <button class="pill-btn small ghost" :disabled="loading" @click="scan">
          <Icon name="refresh" :size="14" />{{ loading ? '扫描中…' : '重新扫描' }}
        </button>
        <button class="pill-btn small" :disabled="loading" @click="addFolder">
          <Icon name="plus" :size="14" :stroke="2.2" />添加文件夹
        </button>
        <button class="pill-btn small ghost" :disabled="!songs.length" @click="playAll">
          <Icon name="play" :size="14" />播放全部
        </button>
      </div>
    </div>

    <div class="folders">
      <span
        v-for="f in folders"
        :key="f.path"
        class="folder"
        :title="f.path"
      >
        <Icon name="folder" :size="13" />
        <span class="path ellipsis">{{ f.path }}</span>
        <span class="tag">{{ f.tag }}</span>
        <span v-if="counts[f.path] != null" class="cnt">{{ counts[f.path] }} 首</span>
        <button v-if="f.removable" class="del" title="移除" @click="removeFolder(f.path)">
          <Icon name="x" :size="11" :stroke="2.4" />
        </button>
      </span>
      <span v-if="!folders.length" class="hint">没有默认目录，点右上角「添加文件夹」选一个</span>
    </div>

    <div ref="topEl" class="toolbar">
      <label class="search">
        <Icon name="search" :size="14" />
        <input v-model="q" placeholder="在本机曲库里搜歌名、歌手、专辑" />
      </label>
      <span class="count">
        {{ loading ? '正在读取…' : `${filtered.length} 首${pages > 1 ? ` · 第 ${page}/${pages} 页` : ''}` }}
      </span>
    </div>

    <div v-if="error" class="empty"><b>扫描失败</b>{{ error }}</div>

    <template v-else-if="songs.length">
      <SongTable :songs="songs" :covers="true" :numbered="false" :album="true" />
      <div v-if="pages > 1" class="pager">
        <button class="pill-btn small ghost" :disabled="page <= 1" @click="goPage(page - 1)">上一页</button>
        <span class="pageno">第 {{ page }} / {{ pages }} 页</span>
        <button class="pill-btn small ghost" :disabled="page >= pages" @click="goPage(page + 1)">下一页</button>
      </div>
    </template>

    <div v-else-if="!loading" class="empty big">
      <Icon name="folder" :size="40" :stroke="1.4" />
      <b>{{ scanned ? '这些文件夹里没找到音频' : '还没有扫描' }}</b>
      <span>支持 mp3 / flac / m4a / aac / wav / ogg / opus / wma / ape / wv</span>
      <button class="pill-btn small" @click="scan">扫描一下</button>
    </div>
  </div>
</template>

<style scoped>
.head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}
.acts {
  display: flex;
  gap: 8px;
  align-items: center;
}
.acts .pill-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.folders {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin: -4px 0 16px;
}
.folder {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 380px;
  height: 28px;
  padding: 0 10px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text-2);
  font-size: 12px;
}
.folder .path {
  min-width: 0;
  max-width: 220px;
  color: var(--text);
}
.folder .tag {
  flex: none;
  font-size: 11px;
  color: var(--text-3);
}
.folder .cnt {
  flex: none;
  font-size: 11px;
  color: var(--accent);
}
.del {
  width: 16px;
  height: 16px;
  display: grid;
  place-items: center;
  border-radius: 999px;
  color: var(--text-3);
}
.del:hover {
  background: var(--fill-strong);
  color: var(--text);
}
.hint {
  font-size: 12.5px;
  color: var(--text-3);
}
.toolbar {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 12px;
}
.search {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  width: 320px;
  height: 32px;
  padding: 0 12px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text-3);
}
.search input {
  flex: 1;
  min-width: 0;
  border: 0;
  background: none;
  outline: none;
  font-size: 12.5px;
  color: var(--text);
}
.count {
  font-size: 12.5px;
  color: var(--text-3);
}
.pager {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 14px;
  padding: 18px 0 6px;
}
.pageno {
  font-size: 12.5px;
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}
.empty.big {
  display: grid;
  justify-items: center;
  gap: 10px;
  padding: 70px 0;
  color: var(--text-2);
}
.empty.big b {
  font-size: 15px;
  color: var(--text);
}
</style>
