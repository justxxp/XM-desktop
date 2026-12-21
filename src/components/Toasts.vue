<script setup lang="ts">
import { ui } from '../stores/ui'
</script>

<template>
  <div class="toasts">
    <TransitionGroup name="t">
      <div v-for="t in ui.toasts" :key="t.id" class="toast" :class="t.kind">{{ t.text }}</div>
    </TransitionGroup>
  </div>
</template>

<style scoped>
.toasts {
  position: fixed;
  left: 50%;
  bottom: 28px;
  transform: translateX(-50%);
  z-index: 400;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  pointer-events: none;
}
.toast {
  max-width: 520px;
  padding: 9px 16px;
  border-radius: 12px;
  font-size: 13px;
  font-weight: 500;
  color: var(--text);
  background: color-mix(in srgb, var(--bg-elev) 86%, transparent);
  -webkit-backdrop-filter: blur(24px) saturate(1.8);
  backdrop-filter: blur(24px) saturate(1.8);
  box-shadow: var(--shadow-pop);
}
.toast.error {
  color: #fff;
  background: rgba(214, 40, 60, 0.92);
}
.t-enter-active,
.t-leave-active {
  transition: all 0.35s var(--ease-spring);
}
.t-enter-from,
.t-leave-to {
  opacity: 0;
  transform: translateY(12px) scale(0.96);
}
</style>
