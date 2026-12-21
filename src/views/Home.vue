<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { api, cached, img } from '../lib/api'
import type { BoardItem, BoardListResult, SongListItem, Source } from '../lib/types'
import { SOURCES, SOURCE_NAMES } from '../lib/types'
import { settings } from '../stores/settings'
import { library } from '../stores/library'
import { playList, playSong } from '../stores/player'
import { toast } from '../stores/ui'
import Tile from '../components/Tile.vue'
import Icon from '../components/Icon.vue'
import Cover from '../components/Cover.vue'
import Segmented from '../components/Segmented.vue'

const router = useRouter()
// 平台选择：与「分类」页同一套平铺灰胶囊
const sourceOptions = SOURCES.map(s => ({ value: s, label: SOURCE_NAMES[s] }))
const boards = ref<BoardItem[]>([])
const heroes = ref<{ board: BoardItem; data: BoardListResult | null }[]>([])
const lists = ref<SongListItem[]>([])
const loading = ref(true)
const error = ref('')

const greeting = computed(() => {
  const h = new Date().getHours()
  return h < 5 ? '夜深了' : h < 11 ? '早上好' : h < 14 ? '中午好' : h < 18 ? '下午好' : '晚上好'
})

async function load(source: Source) {
  loading.value = true
  error.value = ''
  try {
    const [b, sorts] = await Promise.all([
      cached(`boards:${source}`, () => api.leaderboards(source)),
      cached(`sorts:${source}`, () => api.songlistSorts(source)),
    ])
    boards.value = b
    heroes.value = b.slice(0, 3).map(board => ({ board, data: null }))
    heroes.value.forEach((h, i) => {
      cached(`board:${source}:${h.board.bangid}:1`, () => api.leaderboardList(source, h.board.bangid, 1))
        .then(d => (heroes.value[i] = { board: h.board, data: d }))
        .catch(() => {})
    })
    const page = await cached(`sl:${source}:${sorts[0]?.id ?? ''}::1`, () => api.songlistList(source, sorts[0]?.id ?? '', '', 1))
    lists.value = page.list.slice(0, 12)
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  } finally {
    loading.value = false
  }
}
watch(() => settings.source, load, { immediate: true })

function heroCover(h: { board: BoardItem; data: BoardListResult | null }) {
  return h.data?.list.find(s => s.meta.picUrl)?.meta.picUrl || h.board.pic || ''
}
async function playBoard(b: BoardItem) {
  try {
    const d = await cached(`board:${settings.source}:${b.bangid}:1`, () => api.leaderboardList(settings.source, b.bangid, 1))
    playList(d.list, 0)
  } catch (e) {
    toast(String(e), 'error')
  }
}
async function playSongList(l: SongListItem) {
  try {
    const d = await cached(`sld:${l.source}:${l.id}:1`, () => api.songlistDetail(l.source, l.id, 1))
    playList(d.list, 0)
  } catch (e) {
    toast(String(e), 'error')
  }
}
</script>

<template>
  <div class="page">
    <div class="head-row">
      <h1 class="page-title">{{ greeting }}</h1>
      <Segmented :model-value="settings.source" :options="sourceOptions" @update:model-value="v => (settings.source = v)" />
    </div>

    <div v-if="error" class="empty"><b>暂时连不上{{ SOURCE_NAMES[settings.source] }}</b>{{ error }}</div>

    <section class="heroes">
      <template v-if="heroes.length">
        <div v-for="h in heroes" :key="h.board.id" class="hero" @click="router.push(`/chart/${settings.source}/${h.board.bangid}`)">
          <div class="hero-in">
            <div class="kicker">排行榜 · {{ SOURCE_NAMES[settings.source] }}</div>
            <div class="hero-title">{{ h.board.name }}</div>
            <ol v-if="h.data" class="top3">
              <li v-for="(s, k) in h.data.list.slice(0, 3)" :key="s.id"><b>{{ k + 1 }}</b><span class="ellipsis">{{ s.name }} <i>— {{ s.singer }}</i></span></li>
            </ol>
            <div v-else class="top3 ph"><span class="skeleton" /><span class="skeleton" /><span class="skeleton" /></div>
            <button class="hero-play" title="播放" @click.stop="playBoard(h.board)"><Icon name="play" :size="14" />去听歌</button>
          </div>
          <Cover class="hero-art" :src="heroCover(h)" :source="settings.source" :px="300" :radius="14" />
        </div>
      </template>
      <template v-else-if="loading">
        <div v-for="i in 3" :key="i" class="hero skeleton" />
      </template>
    </section>

    <template v-if="library.recent.length">
      <h2 class="section-title">
        <RouterLink to="/library/recent">最近播放 <span class="more"><Icon name="chevronRight" :size="16" :stroke="2.2" /></span></RouterLink>
      </h2>
      <div class="shelf">
        <Tile
          v-for="s in library.recent.slice(0, 14)"
          :key="s.id"
          :title="s.name"
          :subtitle="s.singer"
          :src="s.meta.picUrl"
          :source="s.source"
          @open="playSong(s)"
          @play="playSong(s)"
        />
      </div>
    </template>

    <h2 class="section-title">
      <RouterLink to="/browse">热门歌单 <span class="more"><Icon name="chevronRight" :size="16" :stroke="2.2" /></span></RouterLink>
    </h2>
    <div class="grid">
      <template v-if="lists.length">
        <Tile
          v-for="l in lists"
          :key="l.id"
          :title="l.name"
          :subtitle="l.author"
          :src="l.img"
          :source="l.source"
          :badge="l.playCount"
          @open="router.push(`/playlist/${l.source}/${encodeURIComponent(l.id)}`)"
          @play="playSongList(l)"
        />
      </template>
      <template v-else-if="loading"><div v-for="i in 12" :key="i" class="skeleton sq" /></template>
    </div>

    <template v-if="boards.length > 3">
      <h2 class="section-title">
        <RouterLink to="/charts">更多榜单 <span class="more"><Icon name="chevronRight" :size="16" :stroke="2.2" /></span></RouterLink>
      </h2>
      <div class="shelf">
        <Tile
          v-for="b in boards.slice(3, 17)"
          :key="b.id"
          :title="b.name"
          :subtitle="SOURCE_NAMES[settings.source]"
          :src="b.pic"
          :source="settings.source"
          :seed="b.pic ? '' : b.name"
          @open="router.push(`/chart/${settings.source}/${b.bangid}`)"
          @play="playBoard(b)"
        />
      </div>
    </template>
  </div>
</template>

<style scoped>
.head-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 6px;
}
.head-row .page-title {
  margin: 0;
}
.heroes {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 18px;
  margin-top: 18px;
}
/* QueMusic's "每日推荐" card: pale blue gradient, dark type, floating artwork. */
.hero {
  position: relative;
  aspect-ratio: 16 / 10;
  border-radius: 18px;
  overflow: hidden;
  color: var(--text);
  background: linear-gradient(118deg, var(--accent-wash) 0%, var(--bg) 62%, var(--accent-wash) 100%);
  border: 1px solid var(--card-border);
  box-shadow: var(--shadow-card);
  isolation: isolate;
  transition: transform 0.4s var(--ease-spring), box-shadow 0.3s;
}
.hero:hover {
  transform: translateY(-3px);
  box-shadow: 0 12px 30px rgba(16, 24, 40, 0.1);
}
.hero-in {
  position: absolute;
  inset: 18px;
  right: 40%;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
}
.kicker {
  font-size: 11.5px;
  font-weight: 700;
  letter-spacing: 0.02em;
  color: var(--accent);
}
.hero-title {
  font-family: var(--font-display);
  font-size: clamp(17px, 1.7vw, 24px);
  font-weight: 800;
  letter-spacing: -0.02em;
  line-height: 1.15;
  margin: 4px 0 auto;
}
.top3 {
  margin: 0;
  padding: 0;
  list-style: none;
  font-size: 12px;
  line-height: 1.7;
  color: var(--text-2);
}
.top3 li {
  display: flex;
  gap: 8px;
  min-width: 0;
}
.top3 b {
  width: 10px;
  flex: none;
  font-weight: 800;
  color: var(--accent);
}
.top3 i {
  font-style: normal;
  color: var(--text-3);
}
.top3.ph {
  display: grid;
  gap: 6px;
  padding: 0;
}
.top3.ph .skeleton {
  height: 10px;
  border-radius: 4px;
  opacity: 0.6;
}
.hero-art {
  position: absolute;
  right: 16px;
  top: 50%;
  width: 33%;
  aspect-ratio: 1;
  transform: translateY(-50%) rotate(2deg);
  border: 4px solid var(--bg-elev);
  border-radius: 16px;
  box-shadow: 0 12px 26px rgba(16, 24, 40, 0.18);
}
.hero-play {
  position: relative;
  margin-top: 10px;
  height: 31px;
  padding: 0 15px 0 12px;
  border-radius: 999px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  background: var(--accent);
  color: #fff;
  font-size: 12.5px;
  font-weight: 600;
  transition: background 0.15s, transform 0.2s var(--ease-spring);
}
.hero-play:hover {
  background: var(--accent-hover);
}
.hero-play:active {
  transform: scale(0.96);
}
.shelf {
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: 168px;
  gap: 20px;
  overflow-x: auto;
  padding: 4px 2px 14px;
  margin: 0 -2px;
}
.skeleton.sq {
  aspect-ratio: 1;
}
@media (max-width: 1100px) {
  .heroes {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .heroes > :nth-child(3) {
    display: none;
  }
}
</style>
