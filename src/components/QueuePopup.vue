<script setup lang="ts">
// 播放列表浮窗 —— 参照 QueMusic 的 components/PlayList.qml（Popup：宽 360、贴右侧、
// 高度约为窗口高度减去上下留白、模糊卡片背景、行高 56、悬停变色、当前曲用强调底）。
// 原来这里是挤在主页右边的竖条，现在改成这个右下浮窗，点外面 / Esc 关闭。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { clearQueue, current, player, playList, removeFromQueue } from '../stores/player'
import { songMenu } from '../stores/songMenu'
import { ui } from '../stores/ui'
import Icon from './Icon.vue'

const props = defineProps<{ dark?: boolean }>()
const router = useRouter()
const root = ref<HTMLElement>()
const listEl = ref<HTMLElement>()
const rows = computed(() => player.queue.map((s, i) => ({ s, i })))

const totalText = computed(() => {
  const sec = player.queue.reduce((sum, s) => {
    const [m, t] = (s.interval || '0:0').split(':').map(x => Number(x) || 0)
    return sum + m * 60 + t
  }, 0)
  const h = Math.floor(sec / 3600)
  const m = Math.round((sec % 3600) / 60)
  return h > 0 ? `${h} 小时 ${m} 分` : `${m} 分钟`
})

function playAt(i: number) {
  if (i === player.index) return
  playList(player.queue.slice(), i)
}

function onDocClick(e: MouseEvent) {
  if (root.value && !root.value.contains(e.target as Node)) ui.queueOpen = false
}
function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') ui.queueOpen = false
}

async function scrollToCurrent() {
  await nextTick()
  listEl.value?.querySelector<HTMLElement>('.row.on')?.scrollIntoView({ block: 'center' })
}

onMounted(() => {
  document.addEventListener('click', onDocClick)
  window.addEventListener('keydown', onKey)
  void scrollToCurrent()
})
onBeforeUnmount(() => {
  document.removeEventListener('click', onDocClick)
  window.removeEventListener('keydown', onKey)
})
watch(() => player.index, scrollToCurrent)
</script>

<template>
  <Teleport to="body">
    <div ref="root" class="qp" :class="{ dark: props.dark }" role="dialog" aria-label="播放列表">
      <header class="hd">
        <div class="ttl">
          <b>播放列表</b>
          <span>{{ player.queue.length }} 首 · {{ totalText }}</span>
        </div>
        <div class="acts">
          <button class="b" :disabled="player.queue.length <= 1" title="只留当前这首" @click="clearQueue">
            <Icon name="trash" :size="14" />
          </button>
          <button class="b" title="关闭" @click="ui.queueOpen = false"><Icon name="x" :size="11" :stroke="2.4" /></button>
        </div>
      </header>

      <div v-if="!player.queue.length" class="none">
        <Icon name="queue" :size="24" :stroke="1.4" />
        <span>播放列表还是空的</span>
      </div>

      <div v-else ref="listEl" class="list">
        <div
          v-for="r in rows"
          :key="r.s.id + r.i"
          class="row"
          :class="{ on: r.i === player.index }"
          :title="r.s.name"
          @click="playAt(r.i)"
          @contextmenu="songMenu($event, [r.s], { router })"
        >
          <span class="idx">
            <span class="num">{{ r.i + 1 }}</span>
            <span class="pl"><Icon :name="r.i === player.index && player.playing ? 'pause' : 'play'" :size="11" /></span>
          </span>
          <span class="m">
            <span class="n ellipsis">{{ r.s.name }}</span>
            <span class="a ellipsis">{{ r.s.singer }}</span>
          </span>
          <span class="d">{{ r.s.interval }}</span>
          <button
            class="x"
            :disabled="r.i === player.index"
            :title="r.i === player.index ? '当前播放中，无法移除' : '移除'"
            @click.stop="removeFromQueue(r.i)"
          >
            <Icon name="x" :size="10" :stroke="2.4" />
          </button>
        </div>
      </div>

      <footer v-if="current" class="ft ellipsis">正在播放 · {{ current.name }}</footer>
    </div>
  </Teleport>
</template>

<style scoped>
/* 尺寸与位置照 QueMusic 的 PlayList.qml：宽 360、贴右、上下留白 */
/* 在播放页（深紫背景）上打开时用深色玻璃，避免一张白卡压在深色页面上 */
.qp.dark {
  --fill: rgba(255, 255, 255, 0.09);
  --fill-strong: rgba(255, 255, 255, 0.14);
  --sep: rgba(255, 255, 255, 0.08);
  --bg-elev: rgba(24, 26, 32, 0.72);
  --text: #ffffff;
  --text-2: rgba(255, 255, 255, 0.66);
  --text-3: rgba(255, 255, 255, 0.44);
  --accent-soft: rgba(255, 255, 255, 0.16);
  /* 当前曲标题用的是 --accent，深色底上提亮一档 */
  --accent: #8bb6ff;
  --card-border: rgba(255, 255, 255, 0.12);
  /* 继承来的 color 是解析后的具体值，不会跟着变量走，必须显式给一次 */
  color: #ffffff;
  background: rgba(22, 24, 30, 0.66);
  border-color: rgba(255, 255, 255, 0.12);
  box-shadow: 0 24px 60px rgba(0, 0, 0, 0.42);
}
.qp {
  position: fixed;
  top: 56px;
  right: 18px;
  bottom: 96px;
  width: 360px;
  z-index: 120;
  display: flex;
  flex-direction: column;
  border-radius: 16px;
  background: color-mix(in srgb, var(--bg-elev) 80%, transparent);
  backdrop-filter: blur(22px) saturate(1.15);
  border: 1px solid var(--card-border);
  box-shadow: 0 18px 50px rgba(16, 24, 40, 0.18), 0 2px 8px rgba(16, 24, 40, 0.06);
  overflow: hidden;
  animation: qp-in 0.18s cubic-bezier(0.22, 1, 0.36, 1);
}
@keyframes qp-in {
  from {
    opacity: 0;
    transform: translateY(8px) scale(0.99);
  }
}
.hd {
  flex: none;
  height: 52px;
  padding: 0 10px 0 16px;
  display: flex;
  align-items: center;
  gap: 8px;
  border-bottom: 1px solid var(--sep);
}
.ttl {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.ttl b {
  font-size: 13.5px;
  font-weight: 700;
}
.ttl span {
  font-size: 11px;
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}
.acts {
  display: flex;
  gap: 2px;
  flex: none;
}
.b {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 8px;
  color: var(--text-3);
  transition: background 0.12s, color 0.12s;
}
.b:hover:not(:disabled) {
  background: var(--fill);
  color: var(--text);
}
.b:disabled {
  opacity: 0.4;
  cursor: default;
}
.list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 6px 6px 8px;
}
.row {
  height: 50px;
  padding: 0 6px;
  border-radius: 9px;
  display: grid;
  grid-template-columns: 24px minmax(0, 1fr) 40px 22px;
  align-items: center;
  gap: 6px;
  transition: background 0.1s;
}
.row:hover {
  background: var(--fill);
}
.row.on {
  background: var(--accent-soft);
}
.row.on .n {
  color: var(--accent);
}
.idx {
  position: relative;
  display: grid;
  place-items: center;
  font-size: 11.5px;
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}
.idx .pl {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  opacity: 0;
  color: var(--text);
}
.row:hover .idx .num {
  opacity: 0;
}
.row:hover .idx .pl {
  opacity: 1;
}
.m {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}
.m .n {
  font-size: 12.5px;
  font-weight: 600;
  line-height: 15px;
}
.m .a {
  font-size: 11px;
  line-height: 13px;
  color: var(--text-2);
}
.d {
  font-size: 11px;
  color: var(--text-3);
  text-align: right;
  font-variant-numeric: tabular-nums;
}
.x {
  width: 22px;
  height: 22px;
  display: grid;
  place-items: center;
  border-radius: 7px;
  color: var(--text-3);
  opacity: 0;
  transition: opacity 0.12s, background 0.12s, color 0.12s;
}
.row:hover .x {
  opacity: 1;
}
.x:hover:not(:disabled) {
  background: var(--fill-strong);
  color: var(--text);
}
.x:disabled {
  opacity: 0 !important;
  cursor: default;
}
.none {
  flex: 1;
  display: grid;
  place-items: center;
  align-content: center;
  gap: 8px;
  color: var(--text-3);
  font-size: 12px;
}
.ft {
  flex: none;
  height: 34px;
  padding: 0 16px;
  display: flex;
  align-items: center;
  border-top: 1px solid var(--sep);
  font-size: 11px;
  color: var(--text-3);
}
</style>
