<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { ui } from '../stores/ui'

const okBtn = ref<HTMLButtonElement>()

function answer(ok: boolean) {
  ui.confirm?.resolve(ok)
}

// Capture phase: while open, keys must not reach the app's global shortcuts
// (Space = play/pause, Esc = close player). Enter/Space still press the focused button.
function onKey(e: KeyboardEvent) {
  if (!ui.confirm) return
  e.stopPropagation()
  if (e.key === 'Escape') {
    e.preventDefault()
    answer(false)
  }
}

watch(
  () => ui.confirm,
  async c => {
    if (!c) return
    await nextTick()
    okBtn.value?.focus()
  },
)
onMounted(() => window.addEventListener('keydown', onKey, true))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey, true))
</script>

<template>
  <Transition name="dlg">
    <div v-if="ui.confirm" class="overlay" @mousedown.self="answer(false)">
      <div class="dialog" role="alertdialog" aria-modal="true" :aria-label="ui.confirm.message">
        <div class="msg">{{ ui.confirm.message }}</div>
        <div class="actions">
          <button class="btn" @click="answer(false)">取消</button>
          <button ref="okBtn" class="btn ok" :class="{ danger: ui.confirm.danger }" @click="answer(true)">
            {{ ui.confirm.okLabel }}
          </button>
        </div>
      </div>
    </div>
  </Transition>
</template>

<style scoped>
.overlay {
  position: fixed;
  inset: 0;
  z-index: 500;
  display: grid;
  place-items: center;
  background: rgba(0, 0, 0, 0.18);
}
.dialog {
  width: min(320px, calc(100vw - 32px));
  padding: 20px 20px 16px;
  border-radius: 14px;
  background: color-mix(in srgb, var(--bg-elev) 92%, transparent);
  -webkit-backdrop-filter: blur(30px) saturate(1.8);
  backdrop-filter: blur(30px) saturate(1.8);
  box-shadow: var(--shadow-pop);
  text-align: center;
}
.msg {
  font-size: 14px;
  font-weight: 600;
  line-height: 1.45;
  color: var(--text);
  word-break: break-word;
}
.actions {
  margin-top: 18px;
  display: flex;
  gap: 8px;
}
.btn {
  flex: 1;
  height: 30px;
  border-radius: var(--radius-ctl);
  background: var(--fill);
  color: var(--text);
  font-size: 13px;
  font-weight: 500;
}
.btn:hover {
  background: var(--fill-strong);
}
.btn.ok {
  background: var(--accent);
  color: #fff;
  font-weight: 600;
}
.btn.ok:hover {
  background: var(--accent-hover);
}
.btn.ok.danger {
  background: #e5383b;
}
.btn:focus-visible {
  outline: 2px solid var(--accent-soft);
  outline-offset: 2px;
}
.dlg-enter-active,
.dlg-leave-active {
  transition: opacity 0.18s;
}
.dlg-enter-active .dialog,
.dlg-leave-active .dialog {
  transition: transform 0.25s var(--ease-spring);
}
.dlg-enter-from,
.dlg-leave-to {
  opacity: 0;
}
.dlg-enter-from .dialog,
.dlg-leave-to .dialog {
  transform: scale(0.94);
}
</style>
