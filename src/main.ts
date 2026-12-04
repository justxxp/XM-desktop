import { createApp } from 'vue'
import '@fontsource-variable/inter'
import './styles/base.css'
import App from './App.vue'
import { router } from './router'
import { nativeLights, platform } from './lib/api'
import { applyTheme, loadSettings } from './stores/settings'
import { loadLibrary } from './stores/library'
import { bindTray, restoreQueue } from './stores/player'
import { refreshUserApi } from './stores/userapi'

applyTheme()
document.documentElement.dataset.platform = platform
// macOS: the window is transparent with a native sidebar material behind the page.
if (nativeLights) document.documentElement.classList.add('vibrancy')
document.addEventListener('contextmenu', e => {
  const t = e.target as HTMLElement
  if (!t.closest('input, textarea, [contenteditable]')) e.preventDefault()
})

// 桌面歌词悬浮窗跑同一份 bundle：只负责渲染，绝不碰播放器/托盘/音源——
// 否则它会 restoreQueue 加载自己的音频实例，出现双进程同时出声
// （真机实录：任务栏 SMTC 控制的是悬浮窗进程，两边一起响）。
const isFloatWin = typeof location !== 'undefined' && location.hash.startsWith('#/lyrics-float')

Promise.allSettled([loadSettings(), loadLibrary()]).then(() => {
  createApp(App).use(router).mount('#app')
  if (isFloatWin) return
  void restoreQueue()
  void refreshUserApi()
  bindTray()
})
