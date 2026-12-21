<script setup lang="ts">
import Cover from './Cover.vue'
import Icon from './Icon.vue'

withDefaults(
  defineProps<{
    title: string
    subtitle?: string
    /** 标题行尾的小文字徽标（平台上/来源），排行榜卡片用它代替第二行平台名 */
    tag?: string
    src?: string | null
    source?: string
    badge?: string
    seed?: string
    big?: boolean
    playable?: boolean
  }>(),
  { subtitle: '', tag: '', badge: '', seed: '', big: false, playable: true },
)
const emit = defineEmits<{ (e: 'open'): void; (e: 'play'): void }>()
</script>

<template>
  <div class="tile" @click="emit('open')">
    <div class="art-wrap">
      <Cover :src="src" :source="source" :px="big ? 600 : 400" :seed="seed" class="art">
        <div v-if="seed && !src" class="seed-title">{{ title }}</div>
      </Cover>
      <div class="hover">
        <button v-if="playable" class="play" title="播放" @click.stop="emit('play')">
          <Icon name="play" :size="16" />
        </button>
      </div>
      <span v-if="badge" class="badge"><Icon name="play" :size="9" />{{ badge }}</span>
    </div>
    <div class="t">
      <span class="tt ellipsis" :title="title">{{ title }}</span>
      <span v-if="tag" class="tag">{{ tag }}</span>
    </div>
    <div v-if="subtitle" class="s ellipsis">{{ subtitle }}</div>
  </div>
</template>

<style scoped>
.tile {
  min-width: 0;
}
.art-wrap {
  position: relative;
  border-radius: var(--radius-art);
  box-shadow: var(--shadow-art);
  transition: transform 0.35s var(--ease-spring), box-shadow 0.35s;
}
.tile:hover .art-wrap {
  transform: translateY(-2px);
}
.art {
  width: 100%;
}
.seed-title {
  position: absolute;
  inset: auto 12px 12px 12px;
  color: #fff;
  font-family: var(--font-display);
  font-weight: 800;
  font-size: 20px;
  line-height: 1.1;
  letter-spacing: -0.02em;
  text-shadow: 0 1px 8px rgba(0, 0, 0, 0.2);
}
.hover {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: linear-gradient(to top, rgba(0, 0, 0, 0.38), rgba(0, 0, 0, 0) 55%);
  opacity: 0;
  transition: opacity 0.2s;
}
.tile:hover .hover {
  opacity: 1;
}
.play {
  position: absolute;
  left: 10px;
  bottom: 10px;
  width: 32px;
  height: 32px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  color: #fff;
  background: var(--accent);
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.25);
  transform: scale(0.92);
  transition: transform 0.2s var(--ease-spring), background 0.15s;
}
.play:hover {
  transform: scale(1.06);
}
.badge {
  position: absolute;
  top: 8px;
  right: 8px;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 2px 7px;
  font-size: 11px;
  font-weight: 600;
  color: #fff;
  border-radius: 10px;
  background: rgba(0, 0, 0, 0.35);
  -webkit-backdrop-filter: blur(10px);
  backdrop-filter: blur(10px);
}
.t {
  margin-top: 8px;
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: 13px;
  font-weight: 500;
}
.tt {
  min-width: 0;
}
/* 和搜索结果行尾那个平台徽标同一套（10.5px / 圆角 4 / 前景色 7%） */
.tag {
  flex: none;
  padding: 1px 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--text) 7%, transparent);
  color: var(--text-2);
  font-size: 10.5px;
  font-weight: 500;
  line-height: 1.5;
}
.s {
  font-size: 13px;
  color: var(--text-2);
}
</style>
