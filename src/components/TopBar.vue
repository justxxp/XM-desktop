<script setup lang="ts">
// 顶部栏只保留拖拽区 + 窗口控制三大金刚；播放控件全部在底部播放条。
import WindowControls from './WindowControls.vue'
import { platform } from '../lib/api'
</script>

<template>
  <header class="bar" data-tauri-drag-region>
    <div class="right">
      <WindowControls v-if="platform === 'windows'" class="wc" />
    </div>
  </header>
</template>

<style scoped>
.bar {
  height: var(--toolbar-h);
  flex: none;
  display: flex;
  align-items: flex-start;
  justify-content: flex-end;
  background: var(--toolbar);
  position: relative;
  z-index: 5;
}
.right {
  display: flex;
  align-items: center;
}
.wc {
  height: var(--toolbar-h);
}
</style>
