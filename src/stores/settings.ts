import { reactive, watch } from 'vue'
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
