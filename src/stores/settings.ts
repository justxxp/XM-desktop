import { reactive, watch } from 'vue'
import { isTauri } from '../lib/api'
import { api } from '../lib/api'
import type { Quality, Source } from '../lib/types'
import { debounce } from '../lib/format'

export interface Settings {
  source: Source
  quality: Quality
  theme: 'auto' | 'light' | 'dark'
  autoSkip: boolean
  showTranslation: boolean
  showRoma: boolean
  lyricBlur: boolean
  animatedBackground: boolean
  volume: number
  shuffle: boolean
  repeat: 'off' | 'all' | 'one'
  searchHistory: string[]
  /** 桌面歌词悬浮窗（第二个 webview，开启才有内存开销） */
  desktopLyrics: boolean
  /** 桌面歌词样式：字号 / 粗体 / 对齐 / 颜色预设（key 见 lib/lyricColors）/ 窗口宽度 / 透明度 / 暂停隐藏 */
  dlFontSize: number
  dlBold: boolean
  dlAlign: 'left' | 'center' | 'right'
  dlColor: string
  dlWidth: number
  dlOpacity: number
  /** 暂停时自动隐藏歌词窗（官方 pauseHide） */
  dlPauseHide: boolean
}

export const settings = reactive<Settings>({
  source: 'tx',
  quality: '320k',
  theme: 'auto',
  autoSkip: true,
  showTranslation: true,
  showRoma: false,
  lyricBlur: true,
  animatedBackground: true,
  volume: 0.8,
  shuffle: false,
  repeat: 'all',
  searchHistory: [],
  desktopLyrics: false,
  dlFontSize: 24,
  dlBold: true,
  dlAlign: 'center',
  dlColor: 'gold',
  dlWidth: 720,
  dlOpacity: 1,
  dlPauseHide: false,
})

let loaded = false
export async function loadSettings() {
  try {
    const saved = await api.storeGet<Partial<Settings>>('settings')
    if (saved) Object.assign(settings, saved)
  } catch (e) {
    console.warn('settings', e)
  }
  loaded = true
  applyTheme()
}

const save = debounce(() => {
  if (loaded) api.storeSet('settings', settings).catch(() => {})
}, 400)
watch(settings, save, { deep: true })

// 桌面歌词样式变更实时推给悬浮窗（悬浮窗自身的 settings 在启动时从 store 恢复，
// 这里负责「正在运行时的即时生效」）。悬浮窗同样会触发本 watch，但事件载荷一致，无副作用。
watch(
  () => [settings.dlFontSize, settings.dlBold, settings.dlAlign, settings.dlColor, settings.dlOpacity],
  () => {
    if (!isTauri) return
    import('@tauri-apps/api/event')
      .then(({ emit }) =>
        emit('dl-style', {
          // 键名必须与 settings 字段一致：悬浮窗直接 Object.assign(settings, payload)
          dlFontSize: settings.dlFontSize,
          dlBold: settings.dlBold,
          dlAlign: settings.dlAlign,
          dlColor: settings.dlColor,
          dlOpacity: settings.dlOpacity,
        }),
      )
      .catch(() => {})
  },
)

const media = window.matchMedia('(prefers-color-scheme: dark)')
export function applyTheme() {
  const dark = settings.theme === 'dark' || (settings.theme === 'auto' && media.matches)
  document.documentElement.dataset.theme = dark ? 'dark' : 'light'
}
media.addEventListener('change', applyTheme)
watch(() => settings.theme, applyTheme)

export function pushHistory(q: string) {
  q = q.trim()
  if (!q) return
  settings.searchHistory = [q, ...settings.searchHistory.filter(x => x !== q)].slice(0, 12)
}
