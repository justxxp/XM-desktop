<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { ui, type MenuItem } from '../stores/ui'
import Icon from './Icon.vue'

const el = ref<HTMLElement>()
const pos = ref({ x: 0, y: 0 })
const sub = ref<{ items: MenuItem[]; x: number; y: number } | null>(null)

watch(
  () => ui.menu,
  async m => {
    sub.value = null
    if (!m) return
    pos.value = { x: m.x, y: m.y }
    await nextTick()
    const r = el.value?.getBoundingClientRect()
    if (!r) return
    pos.value = {
      x: Math.min(m.x, window.innerWidth - r.width - 8),
      y: Math.min(m.y, window.innerHeight - r.height - 8),
    }
  },
)

function run(it: MenuItem) {
  if (it.disabled || it.children) return
  ui.menu = null
  it.action?.()
}
function hover(it: MenuItem, e: MouseEvent) {
  if (!it.children) return (sub.value = null)
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const w = 220
  const x = r.right + w > window.innerWidth ? r.left - w + 4 : r.right - 4
  const h = Math.min(it.children.length * 26 + 12, 360)
  sub.value = { items: it.children, x, y: Math.min(r.top - 6, window.innerHeight - h - 8) }
}
const close = () => (ui.menu = null)
const onKey = (e: KeyboardEvent) => e.key === 'Escape' && close()
onMounted(() => {
  window.addEventListener('keydown', onKey)
  window.addEventListener('blur', close)
  window.addEventListener('resize', close)
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey)
  window.removeEventListener('blur', close)
  window.removeEventListener('resize', close)
})
</script>

<template>
  <div v-if="ui.menu" class="veil" @mousedown="close" @contextmenu.prevent="close" @wheel="close">
    <div ref="el" class="menu" :style="{ left: pos.x + 'px', top: pos.y + 'px' }" @mousedown.stop @contextmenu.stop.prevent>
      <template v-for="(it, i) in ui.menu.items" :key="i">
        <div v-if="it.divider" class="div" />
        <button v-else class="it" :class="{ danger: it.danger, dis: it.disabled }" @mouseenter="hover(it, $event)" @click="run(it)">
          <span class="ellipsis">{{ it.label }}</span>
          <Icon v-if="it.children" name="chevronRight" :size="12" :stroke="2" />
        </button>
      </template>
    </div>
    <div v-if="sub" class="menu sub" :style="{ left: sub.x + 'px', top: sub.y + 'px' }" @mousedown.stop>
      <template v-for="(it, i) in sub.items" :key="i">
        <div v-if="it.divider" class="div" />
        <button v-else class="it" @click="run(it)"><span class="ellipsis">{{ it.label }}</span></button>
      </template>
    </div>
  </div>
</template>

<style scoped>
.veil {
  position: fixed;
  inset: 0;
  z-index: 300;
}
.menu {
  position: fixed;
  min-width: 190px;
  max-width: 260px;
  max-height: 360px;
  overflow-y: auto;
  padding: 5px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--bg-elev) 88%, transparent);
  -webkit-backdrop-filter: blur(30px) saturate(1.8);
  backdrop-filter: blur(30px) saturate(1.8);
  box-shadow: var(--shadow-pop);
  animation: pop 0.12s ease-out;
}
.sub {
  width: 220px;
}
@keyframes pop {
  from {
    opacity: 0;
    transform: scale(0.98);
  }
}
.it {
  width: 100%;
  height: 24px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 0 9px;
  border-radius: 5px;
  font-size: 13px;
  text-align: left;
  color: var(--text);
}
.it:hover:not(.dis) {
  background: var(--accent);
  color: #fff;
}
.it.danger {
  color: #e5383b;
}
.it.danger:hover {
  color: #fff;
}
.it.dis {
  color: var(--text-3);
}
.div {
  height: 1px;
  margin: 4px 8px;
  background: var(--sep);
}
</style>
