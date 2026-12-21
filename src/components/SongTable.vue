<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import type { MusicInfo } from '../lib/types'
import { SOURCE_NAMES } from '../lib/types'
import { current, player, playList, toggle } from '../stores/player'
import { isLiked, toggleLike } from '../stores/library'
import { songMenu } from '../stores/songMenu'
import Cover from './Cover.vue'
import Icon from './Icon.vue'

const props = withDefaults(
  defineProps<{
    songs: MusicInfo[]
    covers?: boolean
    numbered?: boolean
    album?: boolean
    listId?: string
    showSource?: boolean
  }>(),
  { covers: true, numbered: false, album: true, showSource: false },
)

const router = useRouter()
const selected = ref<string | null>(null)
const playingId = computed(() => current.value?.id)

function play(i: number) {
  const s = props.songs[i]
  if (s.id === playingId.value) return toggle()
  playList(props.songs, i)
}
/**
 * 行双击 = 播放。但右侧操作列（心形/更多）上的连点也会冒泡成 dblclick，
 * 于是"快速点两下喜欢"会把正在放的歌暂停掉。这一列上的事件一律不当双击处理。
 */
function rowDblclick(e: MouseEvent, i: number) {
  if ((e.target as HTMLElement | null)?.closest('.c-act')) return
  play(i)
}
function menu(e: MouseEvent, s: MusicInfo) {
  selected.value = s.id
  songMenu(e, [s], { router, listId: props.listId })
}
</script>

<template>
  <div class="table" :class="{ 'no-album': !album }">
    <div class="row head">
      <div class="c-idx" />
      <div>歌曲</div>
      <div>歌手</div>
      <div v-if="album">专辑</div>
      <div class="c-time">时长</div>
      <div />
    </div>
    <div
      v-for="(s, i) in songs"
      :key="s.id + '_' + i"
      class="row"
      :class="{ sel: selected === s.id, now: s.id === playingId }"
      @click="selected = s.id"
      @dblclick="rowDblclick($event, i)"
      @contextmenu="menu($event, s)"
    >
      <div class="c-idx">
        <div v-if="covers" class="thumb">
          <Cover :src="s.meta.picUrl" :source="s.source" :px="96" :radius="4" />
          <button class="over" @click.stop="play(i)">
            <Icon :name="s.id === playingId && player.playing ? 'pause' : 'play'" :size="14" />
          </button>
          <div v-if="s.id === playingId && player.playing" class="eq on-art"><i /><i /><i /></div>
        </div>
        <template v-else>
          <span class="num">{{ i + 1 }}</span>
          <button class="over plain" @click.stop="play(i)">
            <Icon :name="s.id === playingId && player.playing ? 'pause' : 'play'" :size="13" />
          </button>
          <div v-if="s.id === playingId" class="eq" :class="{ paused: !player.playing }"><i /><i /><i /></div>
        </template>
      </div>
      <div class="c-name">
        <span v-if="numbered && covers" class="rank">{{ i + 1 }}</span>
        <span class="ellipsis name" :title="s.name">{{ s.name }}</span>
        <span v-if="showSource" class="src" :title="SOURCE_NAMES[s.source]">{{ SOURCE_NAMES[s.source] }}</span>
      </div>
      <div class="ellipsis sub" :title="s.singer">{{ s.singer }}</div>
      <div v-if="album" class="ellipsis sub" :title="s.meta.albumName">{{ s.meta.albumName }}</div>
      <div class="c-time sub">{{ s.interval || '' }}</div>
      <div class="c-act">
        <button
          class="like"
          :class="{ on: isLiked(s) }"
          :title="isLiked(s) ? '取消喜欢' : '喜欢'"
          @click.stop="toggleLike(s)"
          @dblclick.stop
        >
          <Icon :name="isLiked(s) ? 'heartFill' : 'heart'" :size="15" />
        </button>
        <button class="more" title="更多" @click.stop="menu($event, s)"><Icon name="ellipsis" :size="16" /></button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.table {
  --cols: 48px minmax(0, 3.2fr) minmax(0, 2fr) minmax(0, 2fr) 56px 64px;
  font-size: 13px;
}
.table.no-album {
  --cols: 48px minmax(0, 3.2fr) minmax(0, 2fr) 56px 64px;
}
.row {
  display: grid;
  grid-template-columns: var(--cols);
  align-items: center;
  column-gap: 14px;
  height: 52px;
  padding: 0 10px;
  border-radius: 10px;
  content-visibility: auto;
  contain-intrinsic-size: auto 50px;
}
/* QueMusic lists are flat white: no zebra, a light hover tint, and a pale blue selection. */
.row:not(.head):hover {
  background: var(--row-hover);
}
.row.sel,
.row.sel:hover {
  background: var(--accent-wash);
}
.row.sel .name,
.row.sel .num,
.row.sel .rank {
  color: var(--accent);
}
.head {
  /* 原来 30px 高、文字居中，底部那道分隔线离字只 5px，看着像压在线上。
     现在 44 + 8 = 52，正好等于歌行高；内容盒再用 padding 往上收 12px，
     文字离下面那条线有 20 多 px，不再像压在线上。 */
  height: 44px;
  padding-bottom: 12px;
  font-size: 11.5px;
  font-weight: 600;
  line-height: 1;
  color: var(--text-3);
  border-bottom: 1px solid var(--sep);
  border-radius: 0;
  margin-bottom: 8px;
}
.c-idx {
  position: relative;
  height: 40px;
  display: grid;
  place-items: center;
}
.thumb {
  position: relative;
  width: 40px;
  height: 40px;
}
.thumb :deep(.cover) {
  width: 40px;
}
.over {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  border-radius: 4px;
  color: #fff;
  background: rgba(0, 0, 0, 0.4);
  opacity: 0;
}
.over.plain {
  background: none;
  color: var(--text);
}
.row.sel .over.plain {
  color: var(--accent);
}
.row:hover .over {
  opacity: 1;
}
.row:hover .num,
.row:hover .eq:not(.on-art) {
  visibility: hidden;
}
.num {
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
}
.row.now .num {
  visibility: hidden;
}
.row.now .name {
  color: var(--accent);
  font-weight: 600;
}
.row.sel.now .name {
  color: var(--accent);
}
.c-name {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.rank {
  width: 20px;
  flex: none;
  text-align: right;
  font-weight: 600;
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
}
.name {
  min-width: 0;
}
.src {
  flex: none;
  font-size: 10.5px;
  padding: 1px 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
}
.sub {
  color: var(--text-2);
}
.c-time {
  text-align: right;
  font-variant-numeric: tabular-nums;
}
.c-act {
  display: flex;
  justify-content: flex-end;
  gap: 4px;
}
.c-act button {
  width: 26px;
  height: 26px;
  display: grid;
  place-items: center;
  border-radius: 6px;
  color: var(--text-2);
  opacity: 0;
}
.row:hover .c-act button,
.c-act .like.on {
  opacity: 1;
}
.c-act .like.on {
  color: var(--accent);
}
.row.sel .c-act button {
  color: #fff;
}
.c-act button:hover {
  background: var(--fill);
}
/* Playing indicator: three bouncing bars. */
.eq {
  position: absolute;
  display: flex;
  gap: 2px;
  align-items: flex-end;
  height: 12px;
}
.eq.on-art {
  inset: 0;
  align-items: center;
  justify-content: center;
  height: auto;
  background: rgba(0, 0, 0, 0.35);
  border-radius: 4px;
}
.eq i {
  width: 3px;
  height: 12px;
  border-radius: 1px;
  background: var(--accent);
  animation: eq 0.9s ease-in-out infinite;
  transform-origin: bottom;
}
.eq.on-art i {
  background: #fff;
  transform-origin: center;
}
.row.sel .eq i {
  background: #fff;
}
.eq i:nth-child(2) {
  animation-delay: -0.3s;
}
.eq i:nth-child(3) {
  animation-delay: -0.6s;
}
.eq.paused i {
  animation-play-state: paused;
}
.row:hover .eq.on-art {
  display: none;
}
@keyframes eq {
  0%,
  100% {
    transform: scaleY(0.3);
  }
  50% {
    transform: scaleY(1);
  }
}
</style>
