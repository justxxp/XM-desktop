import { createApp } from 'vue'
import '@fontsource-variable/inter'
import './styles/base.css'
import App from './App.vue'
import { router } from './router'
import { isTauri, nativeLights, platform } from './lib/api'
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
// 悬浮窗要在第一帧之前就把页面底刷成透明：base.css 里 body 是 var(--bg)，
// 等组件 onMounted 再改，透明窗口会先露出一整块深/浅色底（就是那个"框"闪一下）。
if (isFloatWin) {
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
}

/* 主窗口在 tauri.conf 里是 visible:false。挂载后等两帧，让 palette 把最终配色
   （深色 / 磨砂 / 图片背景）真正画进第一帧，再把窗口露出来 —— 之前是窗口先出、
   设置随后异步到达，肉眼看到「白一下 → 变深色」连闪两下。 */
function showMainWindow() {
  void import('@tauri-apps/api/window').then(({ getCurrentWindow }) => {
    const w = getCurrentWindow()
    void w.show()
    void w.setFocus()
  })
}
function revealWindow() {
  requestAnimationFrame(() => requestAnimationFrame(showMainWindow))
  // 兜底：万一帧回调没来（首帧被打断），1.2s 后也要露脸
  setTimeout(showMainWindow, 1200)
}

/* 冷启动保险：revealWindow 挂在 loadSettings/loadLibrary 之后，那两个 promise 只要
   有一个迟迟不落地，窗口就一直是 hidden —— 冷启动只剩任务栏一个图标，得再点一下才出来。
   这不依赖任何数据，到点就 show（Rust 侧 3s 还有一层同样的兜底）。 */
if (isTauri && !isFloatWin) setTimeout(showMainWindow, 2000)

/* 首屏只等 settings：主题/配色/播放条形态都从它来，第一帧必须是对的。
   资料库（喜欢、歌单、下载记录、播放历史）只有侧栏歌单区用得上，主页是排行榜/歌单广场，
   一个字段都不需要——让它并行，最多等 120ms。再久就先上首屏，宁可侧栏晚一拍填上，
   也不要为了一个侧栏列表把整窗推后。 */
const libraryReady = loadLibrary().catch(() => {})
void loadSettings()
  .catch(() => {})
  .then(async () => {
    await Promise.race([libraryReady, new Promise(r => setTimeout(r, 120))])
    createApp(App).use(router).mount('#app')
    if (isTauri && !isFloatWin) revealWindow()
    if (isFloatWin) return
    void restoreQueue()
    void refreshUserApi()
    bindTray()
  })
