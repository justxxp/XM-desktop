<script setup lang="ts" generic="T extends string | number">
// 分段胶囊。size: sm = 平台切换那排（小），md = 搜索页分类 tab（照 CY 的 SegmentedControl 放大一档）
withDefaults(defineProps<{ options: { value: T; label: string }[]; size?: 'sm' | 'md' }>(), {
  size: 'sm',
})
const model = defineModel<T>({ required: true })
</script>

<template>
  <div class="seg" :class="size" role="tablist">
    <button
      v-for="o in options"
      :key="o.value"
      role="tab"
      :aria-selected="model === o.value"
      :class="{ on: model === o.value }"
      @click="model = o.value"
    >
      {{ o.label }}
    </button>
  </div>
</template>

<style scoped>
.seg {
  display: inline-flex;
  padding: 2px;
  gap: 2px;
  border-radius: 8px;
  background: var(--fill);
  /* 窄窗口里分段控件也要能收缩，别把整行顶出去 */
  max-width: 100%;
  min-width: 0;
}
button {
  height: 24px;
  padding: 0 14px;
  border-radius: 6px;
  font-size: 12.5px;
  font-weight: 500;
  /* 放不下就省略，绝不换行把 24px 的行顶成两行 */
  min-width: 0;
  flex: 0 1 auto;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--text);
  transition: background 0.15s, box-shadow 0.15s;
}
.seg.md {
  padding: 3px;
  gap: 3px;
  border-radius: 10px;
}
.seg.md button {
  height: 30px;
  padding: 0 16px;
  border-radius: 8px;
  font-size: 13px;
}
button:hover:not(.on) {
  background: var(--fill);
}
button.on {
  background: var(--bg-elev);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.14), 0 0 0 0.5px rgba(0, 0, 0, 0.06);
}
:root[data-theme='dark'] button.on {
  background: rgba(255, 255, 255, 0.18);
}
</style>
