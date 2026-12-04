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
  /** 桌面歌词样式：字号 / 粗体 / 对齐 / 颜色预设 / 透明度 / 行数 / 当前行放大 / 双色 / 桌图层 */
  dlFontSize: number
  dlBold: boolean
  dlAlign: 'left' | 'center' | 'right'
  dlColor: string
  dlWidth: number
  dlOpacity: number
  /** 暂停时自动隐藏歌词窗（官方 pauseHide） */
  dlPauseHide: boolean
  /** 最多显示行数（1–6），实际行数随窗口高度自适应 */
  dlMaxLines: number
  /** 当前行放大（官方 isZoomActiveLrc） */
  dlZoomActive: boolean
  /** 双色：当前行用主题色，未播放行用暗色（官方 lyricPlayed/UnplayColor 的行级版） */
  dlDualColor: boolean
  /** 钉在桌面层（Windows WorkerW，鼠标不可交互；关闭恢复普通窗口） */
  dlDesktopLayer: boolean
  /** 翻译相对当前行的位置 */
  dlTransPos: 'below' | 'above'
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
  dlMaxLines: 2,
  dlZoomActive: true,
  dlDualColor: true,
  dlDesktopLayer: false,
  dlTransPos: 'below',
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

// 桌面歌词配置同步走「全量拉取」：悬浮窗每 2.5s storeGet('settings') 整包合并
// （见 LyricsFloat.vue）。不再逐键发事件——v0.2.2/v0.2.3 两次翻车的根源就是
// 主/浮两端逐键对键名，这里从架构上铲掉这个错法。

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
