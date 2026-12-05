<script setup lang="ts">
// 顶部栏只保留拖拽区 + 窗口控制三大金刚（固定定位，缩放窗口时不会被挤掉）。
// 播放控件与歌曲信息全部在底部 PlayerBar。
import WindowControls from './WindowControls.vue'
import { platform } from '../lib/api'
</script>

<template>
  <header class="bar" data-tauri-drag-region>
    <WindowControls v-if="platform === 'windows'" class="wc" />
  </header>
</template>

<style scoped>
.bar {
  height: var(--toolbar-h);
  flex: none;
  position: relative;
  z-index: 5;
}
.wc {
  position: absolute;
  top: 0;
  right: 0;
  height: var(--toolbar-h);
}
</style>
