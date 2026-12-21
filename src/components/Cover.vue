<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { img } from '../lib/api'
import { hashGradient } from '../lib/format'
import Icon from './Icon.vue'

const props = withDefaults(
  defineProps<{ src?: string | null; source?: string; px?: number; radius?: number; seed?: string; icon?: string; eager?: boolean }>(),
  { px: 300, radius: 8, seed: '', icon: 'note', eager: false },
)

const loaded = ref(false)
const failed = ref(false)
const el = ref<HTMLImageElement | null>(null)
// 单文件预览里不做懒加载：没有滚动行为，视口外的图会一直不加载
const demoMode = import.meta.env.VITE_DEMO === '1'
const url = computed(() => (props.src ? img(props.src, props.source, props.px) : ''))
watch(url, () => {
  loaded.value = false
  failed.value = false
})
// 图片若在挂载前就已解码完（缓存命中 / data URI），load 事件可能已经过去，
// 这里补一次检查，否则封面会一直停在透明状态。
onMounted(() => {
  if (el.value?.complete) loaded.value = true
})
const bg = computed(() => (props.seed ? hashGradient(props.seed) : 'var(--placeholder)'))
</script>

<template>
  <div class="cover" :style="{ borderRadius: radius + 'px', background: bg }">
    <div v-if="!url || failed" class="ph" :class="{ seeded: !!seed }">
      <Icon :name="icon" :size="Math.max(16, Math.min(56, px / 6))" :stroke="1.5" />
    </div>
    <img
      v-if="url && !failed"
      ref="el"
      :key="url"
      :src="url"
      :loading="eager || demoMode ? 'eager' : 'lazy'"
      decoding="async"
      :class="{ on: loaded }"
      alt=""
      @load="loaded = true"
      @error="failed = true"
    />
    <slot />
  </div>
</template>

<style scoped>
.cover {
  position: relative;
  overflow: hidden;
  aspect-ratio: 1;
  isolation: isolate;
}
.cover::after {
  content: '';
  position: absolute;
  inset: 0;
  border-radius: inherit;
  box-shadow: inset 0 0 0 0.5px rgba(0, 0, 0, 0.1);
  pointer-events: none;
}
img {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: cover;
  opacity: 0;
  transition: opacity 0.35s ease;
}
img.on {
  opacity: 1;
}
.ph {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  color: var(--text-3);
}
.ph.seeded {
  color: rgba(255, 255, 255, 0.85);
}
</style>
