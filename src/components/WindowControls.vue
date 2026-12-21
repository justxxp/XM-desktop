<script setup lang="ts">
// Windows-style caption buttons (minimise / maximise / close) for the frameless window.
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { isTauri } from '../lib/api'

withDefaults(defineProps<{ light?: boolean }>(), { light: false })
const maximized = ref(false)
let unlisten: (() => void) | undefined

async function win() {
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  return getCurrentWindow()
}
async function refresh() {
  if (isTauri) maximized.value = await (await win()).isMaximized()
}
const minimize = async () => isTauri && (await win()).minimize()
const toggle = async () => {
  if (!isTauri) return
  await (await win()).toggleMaximize()
  void refresh()
}
const close = async () => isTauri && (await win()).close()

onMounted(async () => {
  if (!isTauri) return
  void refresh()
  unlisten = await (await win()).onResized(() => void refresh())
})
onBeforeUnmount(() => unlisten?.())
</script>

<template>
  <div class="wc" :class="{ light }">
    <button title="最小化" @click="minimize">
      <svg viewBox="0 0 24 24"><path d="M5.5 12h13" /></svg>
    </button>
    <button :title="maximized ? '向下还原' : '最大化'" @click="toggle">
      <svg v-if="!maximized" viewBox="0 0 24 24"><rect x="5.5" y="5.5" width="13" height="13" rx="2.2" /></svg>
      <svg v-else viewBox="0 0 24 24">
        <path d="M8.2 3.4h9.4a2.6 2.6 0 0 1 2.6 2.6v9.4" />
        <rect x="3.4" y="8.2" width="12.4" height="12.4" rx="2.4" />
      </svg>
    </button>
    <button class="close" title="关闭到托盘，后台继续播放" @click="close">
      <svg viewBox="0 0 24 24"><path d="m5.8 5.8 12.4 12.4M18.2 5.8 5.8 18.2" /></svg>
    </button>
  </div>
</template>

<style scoped>
.wc {
  display: flex;
  align-items: center;
  gap: 2px;
  height: 100%;
  /* 原来三颗各占 46px 满高、方角，和左边 30px 的圆形导航键完全是两套语言 */
  padding-right: 4px;
}
button {
  width: var(--ibtn);
  height: var(--ibtn);
  display: grid;
  place-items: center;
  border-radius: var(--ibtn-r);
  color: var(--text);
  transition: background 0.12s, color 0.12s;
}
button:hover {
  background: var(--ibtn-hover);
}
/* 关闭键仍保留系统的红底，只是跟着统一成同样的圆角框 */
button.close:hover {
  background: #c42b1c;
  color: #fff;
}
.light button {
  color: #fff;
}
.light button:hover {
  background: rgba(255, 255, 255, 0.14);
}
/* 跟 Icon.vue 一套笔画语言：24 网格、圆端点、圆角接头。
   原来 10 网格 + stroke 1 + crispEdges —— 关掉了抗锯齿，斜线和矩形角全是硬台阶，
   跟界面里其余图标的圆润线条放一起就显得突兀。 */
svg {
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2.2;
  stroke-linecap: round;
  stroke-linejoin: round;
}
</style>
