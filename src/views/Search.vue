<script setup lang="ts">
// 搜索结果页 —— 布局照 CyShineMusic 的桌面搜索页（desktop_search_header + overview + catalog_grid）：
//   header  = 「搜索」标题 + 搜索框（宽 520）+ 平台胶囊（贴最右）
//   toolbar = 分类胶囊（全部/歌曲/艺人/专辑/歌单）+ 右侧「N 首」
//   「全部」= 左「最佳匹配」卡 + 右「热门歌曲（前 6）」（1 : 2），下面艺人/专辑/歌单横向架
// 艺人/专辑/歌单列是网格（艺人列 ~168px，方图列 ~184px），照 CY 的列宽算法。
//
// 数据来源：后端只有「按关键词搜歌曲」一个接口（api.search），没有艺人/专辑/歌单搜索接口。
// 艺人、专辑从歌曲结果按 singer / albumName 聚合；歌单在当前平台的歌单分类页里按名字本地过滤。
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, cached } from '../lib/api'
import { hotSearchAll, searchAll, songKey } from '../lib/aggregate'
import type { CatalogItem, CatalogKind, MusicInfo, Source } from '../lib/types'
import { SOURCE_NAMES } from '../lib/types'
import { pushHistory, settings } from '../stores/settings'
import { playList } from '../stores/player'
import SongTable from '../components/SongTable.vue'
import Icon from '../components/Icon.vue'
import Segmented from '../components/Segmented.vue'
import Cover from '../components/Cover.vue'

const route = useRoute()
const router = useRouter()
const q = computed(() => String(route.query.q ?? '').trim())
const songs = ref<MusicInfo[]>([])
const page = ref(0)
const allPage = ref(1)
const loading = ref(false)
const error = ref('')
const hot = ref<string[]>([])
const sentinel = ref<HTMLElement>()
let seq = 0

/* ---------------- 平台（选择在 TopBar，这里只读） ---------------- */
// 搜索默认只搜标题栏选中的那个平台；「全平台」是分类行最前面一枚独立徽标，点开才并搜。
const allPlatform = ref(false)
const platform = computed<Source>(() => settings.source)
const onlySource = computed<Source | undefined>(() => (allPlatform.value ? undefined : platform.value))

/* ---------------- 分类 ---------------- */
type Tab = 'all' | 'songs' | 'artists' | 'albums' | 'playlists'
const cat = ref<Tab>('all')
const tabs: { value: Tab; label: string }[] = [
  { value: 'all', label: '全部' },
  { value: 'songs', label: '歌曲' },
  { value: 'artists', label: '艺人' },
  { value: 'albums', label: '专辑' },
  { value: 'playlists', label: '歌单' },
]

/* ---------------- 歌曲 ---------------- */
async function more(reset = false) {
  if (!q.value) return
  if (reset) {
    seq++
    songs.value = []
    page.value = 0
    allPage.value = 1
    error.value = ''
  }
  if (loading.value && !reset) return
  if (page.value >= allPage.value) return
  const my = seq
  loading.value = true
  try {
    const r = await searchAll(q.value, page.value + 1, 30, onlySource.value)
    if (my !== seq) return
    const have = new Set(songs.value.map(songKey))
    const added = r.list.filter(s => !have.has(songKey(s)))
    songs.value.push(...added)
    page.value++
    allPage.value = r.allPage || 1
    if (!added.length) allPage.value = page.value
  } catch (e) {
    if (my === seq) error.value = e instanceof Error ? e.message : String(e)
  } finally {
    if (my === seq) loading.value = false
  }
}

/* ---------------- 目录：艺人 / 专辑 / 歌单（真接口） ---------------- */
// 后端 catalogSearch 一次只回一类，三类并发取、按平台+关键词缓存。
// source='all' 时后端并发合并（咪咕没有目录接口，那一栏就是空的）。
const cArtists = ref<CatalogItem[]>([])
const cAlbums = ref<CatalogItem[]>([])
const cPlaylists = ref<CatalogItem[]>([])
const cLoading = ref(false)
/** 哪些类失败了，用来在对应 tab 里写清楚原因 */
const cFailed = ref<Record<CatalogKind, string>>({ artist: '', album: '', playlist: '' })

async function loadCatalog() {
  const kw = q.value
  if (!kw) return
  const src = onlySource.value ?? ('all' as const)
  cLoading.value = true
  const one = (kind: CatalogKind) =>
    cached(`cat:${src}:${kind}:${kw}`, () => api.catalogSearch(src, kind, kw, 1, 30))
  const [a, b, c] = await Promise.allSettled([one('artist'), one('album'), one('playlist')])
  cArtists.value = a.status === 'fulfilled' ? a.value.list : []
  cAlbums.value = b.status === 'fulfilled' ? b.value.list : []
  cPlaylists.value = c.status === 'fulfilled' ? c.value.list : []
  cFailed.value = {
    artist: a.status === 'rejected' ? String(a.reason) : '',
    album: b.status === 'rejected' ? String(b.reason) : '',
    playlist: c.status === 'rejected' ? String(c.reason) : '',
  }
  cLoading.value = false
}

/* ---------------- 最佳匹配 ---------------- */
const topMatch = computed(() => {
  const key = q.value.toLowerCase()
  const artist = cArtists.value.find(a => a.name.toLowerCase().includes(key))
  if (artist) return { kind: 'artist' as const, artist }
  const song = songs.value[0]
  if (song) return { kind: 'song' as const, song }
  return null
})

// 照 CY：搜到的艺人 / 专辑用 source+id 进真详情页，而不是拿名字再搜一遍
// （以前 router.push('/search?q=同名') 在当前 URL 已经是该 q 时路由不变，点了像没反应）。
const openArtist = (a: CatalogItem) =>
  router.push(`/artist/${a.source}/${encodeURIComponent(a.id)}?name=${encodeURIComponent(a.name)}`)
const openAlbum = (a: CatalogItem) =>
  router.push(`/album/${a.source}/${encodeURIComponent(a.id)}?name=${encodeURIComponent(a.name)}`)
const openPlaylist = (l: CatalogItem) =>
  router.push(`/playlist/${l.source}/${encodeURIComponent(l.id)}`)
async function playCatalog(l: CatalogItem) {
  try {
    const d = await cached(`sld:${l.source}:${l.id}:1`, () => api.songlistDetail(l.source, l.id, 1))
    playList(d.list, 0)
  } catch {
    /* 取链失败由播放条提示 */
  }
}

// 点顶栏某个平台徽标 = 「用这一家搜这个词」，所以顺手退出「全平台」。
// 不这么做的话，在全平台模式下点平台只会再全平台搜一遍，看着像没反应。
watch(platform, () => {
  allPlatform.value = false
})

watch(
  () => [q.value, platform.value, allPlatform.value] as const,
  () => {
    if (q.value) pushHistory(q.value)
    void more(true)
    void loadCatalog()
  },
  { immediate: true },
)

/* ---------------- 无限滚动 / 热词 ---------------- */
let io: IntersectionObserver | undefined
function bindSentinel() {
  io?.disconnect()
  if (sentinel.value) io?.observe(sentinel.value)
}
watch(sentinel, () => bindSentinel())
onMounted(() => {
  cached('hot:all', hotSearchAll).then(h => (hot.value = h)).catch(() => {})
  io = new IntersectionObserver(es => es.some(e => e.isIntersecting) && more(), { rootMargin: '600px' })
  bindSentinel()
})
onBeforeUnmount(() => io?.disconnect())
const go = (t: string) => router.push({ path: '/search', query: { q: t } })
</script>

<template>
  <div class="page s-page">
    <template v-if="q">
      <!-- 一行：全平台徽标 | 全部 / 歌曲 / 艺人 / 专辑 / 歌单 -->
      <div class="stoolbar">
        <button class="allplat" :class="{ on: allPlatform }" @click="allPlatform = !allPlatform">
          <Icon name="sparkle" :size="13" :stroke="1.8" />
          <span>全平台</span>
        </button>
        <span class="vline" />
        <Segmented v-model="cat" :options="tabs" size="md" />
      </div>

      <div v-if="error" class="empty"><b>搜索出错了</b>{{ error }}</div>

      <!-- 全部 -->
      <template v-if="cat === 'all'">
        <div v-if="topMatch || loading" class="upper">
          <section v-if="topMatch" class="match">
            <div class="kicker">最佳匹配</div>
            <div class="m-body">
              <div class="m-art" :class="{ round: topMatch.kind === 'artist' }">
                <Cover
                  :src="topMatch.kind === 'artist' ? topMatch.artist.cover : topMatch.song.meta.picUrl"
                  :source="topMatch.kind === 'artist' ? topMatch.artist.source : topMatch.song.source"
                  :px="300"
                  :radius="topMatch.kind === 'artist' ? 999 : 12"
                />
              </div>
              <div class="m-info">
                <div v-if="topMatch.kind === 'artist'" class="m-name ellipsis">{{ topMatch.artist.name }}</div>
                <div v-else class="m-name ellipsis">{{ topMatch.song.name }}</div>
                <div class="m-sub ellipsis">
                  <template v-if="topMatch.kind === 'artist'">艺人 · {{ topMatch.artist.subtitle || '已收录' }}</template>
                  <template v-else>{{ topMatch.song.singer }} · {{ SOURCE_NAMES[topMatch.song.source] }}</template>
                </div>
                <div class="m-act">
                  <button
                    v-if="topMatch.kind === 'artist'"
                    class="pill-btn small"
                    @click="openArtist(topMatch.artist)"
                  >
                    <Icon name="search" :size="13" />查看
                  </button>
                  <button v-else class="pill-btn small" @click="playList([topMatch.song], 0)">
                    <Icon name="play" :size="13" />播放
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section class="hot-songs">
            <div class="sec-head">
              <h2 class="section-title">热门歌曲</h2>
              <button v-if="songs.length" class="more-link" @click="cat = 'songs'">查看全部 <Icon name="chevronRight" :size="14" :stroke="2.2" /></button>
            </div>
            <SongTable v-if="songs.length" :songs="songs.slice(0, 6)" show-source />
            <div v-else-if="loading" class="rows"><div v-for="i in 5" :key="i" class="skeleton row" /></div>
            <div v-else class="empty"><b>没有结果</b>换个关键词或平台试试。</div>
          </section>
        </div>

        <template v-if="cArtists.length > 1">
          <div class="sec-head">
            <h2 class="section-title">艺人</h2>
            <button class="more-link" @click="cat = 'artists'">更多 <Icon name="chevronRight" :size="14" :stroke="2.2" /></button>
          </div>
          <div class="shelf artists">
            <button v-for="a in cArtists.slice(0, 10)" :key="a.source + a.id" class="card artist" @click="openArtist(a)">
              <div class="c-art round"><Cover :src="a.cover" :source="a.source" :px="300" :radius="999" /></div>
              <div class="c-name ellipsis">{{ a.name }}</div>
              <div class="c-sub ellipsis">{{ a.subtitle }}</div>
            </button>
          </div>
        </template>

        <template v-if="cAlbums.length > 1">
          <div class="sec-head">
            <h2 class="section-title">专辑</h2>
            <button class="more-link" @click="cat = 'albums'">更多 <Icon name="chevronRight" :size="14" :stroke="2.2" /></button>
          </div>
          <div class="shelf">
            <button v-for="a in cAlbums.slice(0, 10)" :key="a.source + a.id" class="card" @click="openAlbum(a)">
              <div class="c-art"><Cover :src="a.cover" :source="a.source" :px="300" :radius="10" /></div>
              <div class="c-name ellipsis">{{ a.name }}</div>
              <div class="c-sub ellipsis">{{ a.subtitle }}</div>
            </button>
          </div>
        </template>

        <template v-if="cPlaylists.length > 1">
          <div class="sec-head">
            <h2 class="section-title">歌单</h2>
            <button class="more-link" @click="cat = 'playlists'">更多 <Icon name="chevronRight" :size="14" :stroke="2.2" /></button>
          </div>
          <div class="shelf">
            <div
              v-for="l in cPlaylists.slice(0, 10)"
              :key="l.source + l.id"
              class="card"
              role="button"
              tabindex="0"
              @click="openPlaylist(l)"
            >
              <div class="c-art"><Cover :src="l.cover" :source="l.source" :px="300" :radius="10" /></div>
              <div class="c-name ellipsis">{{ l.name }}</div>
              <div class="c-sub ellipsis">{{ l.subtitle }}</div>
              <button class="play-dot" title="播放" @click.stop="playCatalog(l)"><Icon name="play" :size="12" /></button>
            </div>
          </div>
        </template>
      </template>

      <!-- 歌曲 -->
      <template v-else-if="cat === 'songs'">
        <SongTable v-if="songs.length" :songs="songs" show-source />
        <div v-else-if="loading" class="rows"><div v-for="i in 6" :key="i" class="skeleton row" /></div>
        <div v-else class="empty">
          <b>{{ error ? '搜索出错了' : '没有结果' }}</b>
          {{ error ? `${onlySource ? SOURCE_NAMES[onlySource] + '：' : ''}${error}` : '换个关键词或换个平台试试。' }}
        </div>
      </template>

      <!-- 艺人 -->
      <template v-else-if="cat === 'artists'">
        <div v-if="cArtists.length" class="grid-cards artists">
          <button v-for="a in cArtists" :key="a.source + a.id" class="card artist" @click="openArtist(a)">
            <div class="c-art round"><Cover :src="a.cover" :source="a.source" :px="300" :radius="999" /></div>
            <div class="c-name ellipsis">{{ a.name }}</div>
            <div class="c-sub ellipsis">{{ a.subtitle }}</div>
          </button>
        </div>
        <div v-else-if="cLoading" class="grid-cards artists">
          <div v-for="i in 6" :key="i" class="skeleton card" style="height: 210px" />
        </div>
        <div v-else class="empty">
          <b>没有搜到艺人</b>
          {{ cFailed.artist
            ? `这个平台返回了错误：${cFailed.artist}`
            : onlySource === 'mg'
              ? '咪咕没有艺人搜索接口，换别的平台或「全平台」再试。'
              : '换个关键词或换个平台试试。' }}
        </div>
      </template>

      <!-- 专辑 -->
      <template v-else-if="cat === 'albums'">
        <div v-if="cAlbums.length" class="grid-cards">
          <button v-for="a in cAlbums" :key="a.source + a.id" class="card" @click="openAlbum(a)">
            <div class="c-art"><Cover :src="a.cover" :source="a.source" :px="300" :radius="10" /></div>
            <div class="c-name ellipsis">{{ a.name }}</div>
            <div class="c-sub ellipsis">{{ a.subtitle }}</div>
          </button>
        </div>
        <div v-else-if="cLoading" class="grid-cards">
          <div v-for="i in 8" :key="i" class="skeleton card" style="height: 234px" />
        </div>
        <div v-else class="empty">
          <b>没有搜到专辑</b>
          {{ cFailed.album
            ? `这个平台返回了错误：${cFailed.album}`
            : onlySource === 'mg'
              ? '咪咕没有专辑搜索接口，换别的平台或「全平台」再试。'
              : '换个关键词或换个平台试试。' }}
        </div>
      </template>

      <!-- 歌单 -->
      <template v-else>
        <div v-if="cLoading && !cPlaylists.length" class="grid-cards">
          <div v-for="i in 8" :key="i" class="skeleton card" style="height: 234px" />
        </div>
        <div v-else-if="cPlaylists.length" class="grid-cards">
          <div
            v-for="l in cPlaylists"
            :key="l.source + l.id"
            class="card"
            role="button"
            tabindex="0"
            @click="openPlaylist(l)"
          >
            <div class="c-art"><Cover :src="l.cover" :source="l.source" :px="300" :radius="10" /></div>
            <div class="c-name ellipsis">{{ l.name }}</div>
            <div class="c-sub ellipsis">{{ l.subtitle }}</div>
            <button class="play-dot" title="播放" @click.stop="playCatalog(l)"><Icon name="play" :size="12" /></button>
          </div>
        </div>
        <div v-else class="empty">
          <b>没有搜到歌单</b>
          <template v-if="cFailed.playlist">
            这个平台返回了错误：{{ cFailed.playlist }}<br />
            网易云的歌单搜索经常被风控（返回 -462），等一会儿再试或换个平台。
          </template>
          <template v-else-if="onlySource === 'mg'">
            咪咕没有歌单搜索接口，换别的平台或「全平台」再试。
          </template>
          <template v-else>换个关键词或换个平台试试。</template>
        </div>
      </template>

      <div ref="sentinel" class="foot">
        <span v-if="loading && songs.length" class="spin" />
        <span v-else-if="(cat === 'all' || cat === 'songs') && songs.length && page >= allPage" class="end">没有更多了</span>
      </div>
    </template>

    <!-- 空关键词：历史 + 热搜 -->
    <template v-else>
      <div v-if="settings.searchHistory.length">
        <h2 class="section-title">最近搜索</h2>
        <div class="chips">
          <button v-for="t in settings.searchHistory" :key="t" class="chip" @click="go(t)">{{ t }}</button>
          <button class="chip ghost" @click="settings.searchHistory = []">清除</button>
        </div>
      </div>
      <!-- 没有任何平台返回热搜时整块不出现（别留一个空标题） -->
      <template v-if="hot.length">
      <h2 class="section-title">热门搜索</h2>
      <div class="hot">
        <button v-for="(t, i) in hot.slice(0, 30)" :key="t" class="hot-item" @click="go(t)">
          <span class="rank" :class="{ top: i < 3 }">{{ i + 1 }}</span><span class="ellipsis">{{ t }}</span>
        </button>
      </div>
      </template>
      <div ref="sentinel" />
    </template>
  </div>
</template>

<style scoped>
.s-page {
  /* 标题行撤掉后，平台条直接顶在最上面，给它一点呼吸 */
  padding-top: 14px;
}
/* 第一行：平台 */
/* ------- 一行：全平台徽标 | 分类胶囊 ------- */
.stoolbar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding-bottom: 10px;
  border-bottom: 1px solid var(--sep);
  margin-bottom: 18px;
}
/* 全平台是一枚独立徽标，跟右边那排分类用一根竖线隔开 —— 它管的是「搜哪些平台」，
   右边管的是「看哪一类结果」，两件事不混在一个胶囊里 */
.allplat {
  height: 30px;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 12px;
  border-radius: 8px;
  font-size: 12.5px;
  font-weight: 500;
  color: var(--text-2);
  background: var(--fill);
  transition: background 0.14s, color 0.14s, box-shadow 0.14s;
}
.allplat:hover {
  color: var(--text);
}
.allplat.on {
  background: var(--accent);
  color: #fff;
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.18);
}
.vline {
  width: 1px;
  height: 18px;
  background: var(--sep);
  flex: none;
}
/* ------- 全部：最佳匹配在上、热门歌曲在下（各占一整行，不再随宽度并排） ------- */
.upper {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 18px;
  align-items: start;
  margin-bottom: 26px;
}
.match {
  /* 内容就一块封面 + 名字 + 按钮，撑满整行的话右半截全是空的 */
  max-width: 560px;
  padding: 14px;
  border-radius: 14px;
  background: var(--card);
  border: 1px solid var(--card-border);
  box-shadow: var(--shadow-card);
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}
.kicker {
  font-size: 11.5px;
  font-weight: 700;
  letter-spacing: 0.02em;
  color: var(--accent);
}
.m-body {
  display: flex;
  align-items: center;
  gap: 14px;
  min-width: 0;
}
.m-art {
  flex: none;
  width: 88px;
  aspect-ratio: 1;
  overflow: hidden;
  border-radius: 12px;
}
.m-art.round {
  border-radius: 999px;
}
.m-art :deep(.cover) {
  width: 100%;
  height: 100%;
}
.m-info {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.m-name {
  font-size: 17px;
  font-weight: 700;
  letter-spacing: -0.01em;
}
.m-sub {
  font-size: 12px;
  color: var(--text-3);
}
.m-act {
  margin-top: 2px;
}
.hot-songs {
  min-width: 0;
}
.sec-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
}
.sec-head .section-title {
  margin: 18px 0 10px;
}
.more-link {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 12.5px;
  color: var(--text-2);
}
.more-link:hover {
  color: var(--accent);
}
/* ------- 卡片（CY：卡面 + 内 12px + 图 + 名字 13.5/700 + 副标题） ------- */
.shelf {
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: 184px;
  gap: 14px;
  overflow-x: auto;
  padding: 2px 2px 14px;
  margin: 0 -2px;
}
.shelf.artists {
  grid-auto-columns: 168px;
}
.grid-cards {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(184px, 1fr));
  gap: 14px;
}
.grid-cards.artists {
  grid-template-columns: repeat(auto-fill, minmax(168px, 1fr));
}
.card {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 10px;
  border-radius: 14px;
  background: var(--card);
  border: 1px solid var(--card-border);
  text-align: left;
  min-width: 0;
  cursor: pointer;
  transition: transform 0.2s var(--ease-spring), box-shadow 0.2s, border-color 0.2s;
}
.card:hover {
  transform: translateY(-2px);
  box-shadow: var(--shadow-card);
  border-color: var(--card-border-hover, var(--card-border));
}
.card.artist {
  align-items: center;
  text-align: center;
}
.c-art {
  width: 100%;
  aspect-ratio: 1;
  overflow: hidden;
  border-radius: 10px;
  margin-bottom: 4px;
}
.c-art.round {
  border-radius: 999px;
  width: 86%;
  margin: 6% auto 10%;
}
.c-art :deep(.cover) {
  width: 100%;
  height: 100%;
  transition: transform 0.35s var(--ease-spring);
}
.card:hover .c-art :deep(.cover) {
  transform: scale(1.035);
}
.card.artist .c-art :deep(.cover) {
  transform: none;
}
.c-name {
  font-size: 13.5px;
  font-weight: 700;
  max-width: 100%;
}
.c-sub {
  font-size: 12px;
  color: var(--text-3);
  max-width: 100%;
}
.play-dot {
  position: absolute;
  right: 16px;
  top: 16px;
  width: 28px;
  height: 28px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: rgba(0, 0, 0, 0.52);
  color: #fff;
  opacity: 0;
  transition: opacity 0.2s;
}
.card:hover .play-dot {
  opacity: 1;
}
.empty b {
  display: block;
  margin-bottom: 6px;
}
.rows {
  display: grid;
  gap: 6px;
}
.foot {
  height: 70px;
  display: grid;
  place-items: center;
}
.end {
  color: var(--text-3);
  font-size: 12px;
}
.chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.chip.ghost {
  background: none;
  color: var(--accent);
}
.hot {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 2px 24px;
}
.hot-item {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 40px;
  padding: 0 10px;
  border-radius: 8px;
  text-align: left;
  font-size: 14px;
  border-bottom: 1px solid var(--sep);
}
.hot-item:hover {
  background: var(--fill);
}
.rank {
  width: 20px;
  font-weight: 700;
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}
.rank.top {
  color: var(--accent);
}
/* 窄屏：平台不下沉、也不换行，只把搜索框收窄（宽度够时保持 520px） */
/* 窄屏：平台胶囊自己横向滚动，标题和它都不换行 */
@media (max-width: 1180px) {
  .plats {
    max-width: 62%;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .plats::-webkit-scrollbar {
    display: none;
  }
}
</style>
