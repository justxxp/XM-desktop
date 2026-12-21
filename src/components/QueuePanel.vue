<script setup lang="ts">
import { computed } from 'vue'
import { useRouter } from 'vue-router'
import { clearQueue, current, player, playSong, removeFromQueue } from '../stores/player'
import { songMenu } from '../stores/songMenu'
import { library } from '../stores/library'
import Cover from './Cover.vue'
import Icon from './Icon.vue'

withDefaults(defineProps<{ light?: boolean }>(), { light: false })
const router = useRouter()
const upcoming = computed(() =>
  player.queue.map((s, i) => ({ s, i })).filter(x => x.i > player.index),
)
const history = computed(() => library.recent.filter(s => s.id !== current.value?.id).slice(0, 20))
</script>

<template>
  <div class="queue" :class="{ light }">
    <template v-if="current">
      <div class="head">正在播放</div>
      <div class="item now">
        <Cover :src="player.cover || current.meta.picUrl" :source="current.source" :px="96" :radius="5" class="c" />
        <div class="txt">
          <div class="n ellipsis">{{ current.name }}</div>
          <div class="a ellipsis">{{ current.singer }}</div>
        </div>
      </div>
    </template>
    <div class="head row">
      <span>接下来播放</span>
      <button v-if="upcoming.length" class="clear" @click="clearQueue">清除</button>
    </div>
    <div v-if="!upcoming.length" class="none">待播清单是空的</div>
    <div
      v-for="{ s, i } in upcoming"
      :key="s.id + i"
      class="item"
      title="点击播放"
      @click="playSong(s)"
      @contextmenu="songMenu($event, [s], { router })"
    >
      <Cover :src="s.meta.picUrl" :source="s.source" :px="96" :radius="5" class="c" />
      <div class="txt">
        <div class="n ellipsis">{{ s.name }}</div>
        <div class="a ellipsis">{{ s.singer }}</div>
      </div>
      <button class="rm" title="移除" @click.stop="removeFromQueue(i)"><Icon name="x" :size="12" :stroke="2.2" /></button>
    </div>
    <template v-if="history.length">
      <div class="head">最近播放</div>
      <div
        v-for="s in history"
        :key="'h' + s.id"
        class="item past"
        title="点击播放"
        @click="playSong(s)"
        @contextmenu="songMenu($event, [s], { router })"
      >
        <Cover :src="s.meta.picUrl" :source="s.source" :px="96" :radius="5" class="c" />
        <div class="txt">
          <div class="n ellipsis">{{ s.name }}</div>
          <div class="a ellipsis">{{ s.singer }}</div>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.queue {
  --t: var(--text);
  --t2: var(--text-2);
  --hov: var(--fill);
  height: 100%;
  overflow-y: auto;
  padding: 6px 14px 40px;
}
.queue.light {
  --t: #fff;
  --t2: rgba(255, 255, 255, 0.6);
  --hov: rgba(255, 255, 255, 0.1);
}
.head {
  margin: 16px 6px 6px;
  font-size: 13px;
  font-weight: 700;
  color: var(--t);
}
.head.row {
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.clear {
  font-size: 12px;
  font-weight: 500;
  color: var(--accent);
}
.light .clear {
  color: #fff;
  opacity: 0.8;
}
.none {
  padding: 8px 6px;
  color: var(--t2);
}
.item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px;
  border-radius: 8px;
}
.item:hover {
  background: var(--hov);
}
.item.past {
  opacity: 0.7;
}
.c {
  width: 40px;
  flex: none;
}
.txt {
  flex: 1;
  min-width: 0;
}
.n {
  font-size: 13px;
  font-weight: 500;
  color: var(--t);
}
.a {
  font-size: 12px;
  color: var(--t2);
}
.now .n {
  font-weight: 700;
}
.rm {
  width: 22px;
  height: 22px;
  border-radius: 7px;
  display: grid;
  place-items: center;
  color: var(--t2);
  opacity: 0;
}
.item:hover .rm {
  opacity: 1;
}
.rm:hover {
  background: var(--hov);
}
</style>
