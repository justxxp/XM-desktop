import { reactive, watch } from 'vue'
import { isTauri } from '../lib/api'
import { api } from '../lib/api'
import { QUALITY_NAMES } from '../lib/types'
import type { Quality, Source } from '../lib/types'
import { debounce } from '../lib/format'
import { installLiquidGlassFilter } from '../lib/liquidGlass'

export const SETTINGS_SCHEMA_VERSION = 2

export interface Settings {
  source: Source
  quality: Quality
  /** 轻量模式：把主窗口（webview）关掉，播放交给 Rust 后端，内存省两三百兆 */
  liteMode: boolean
  /** 下载默认音质：'best' = 取该源能给出的最高，取不到逐档降 */
  downloadQuality: Quality | 'best'
  theme: 'auto' | 'light' | 'dark'
  autoSkip: boolean
  showTranslation: boolean
  showRoma: boolean
  lyricBlur: boolean
  animatedBackground: boolean
  /** 磨砂玻璃背景：半透明面板 + 背景虚化（新增可选项，关闭时保持原来的纯白观感） */
  glass: boolean
  /** 玻璃样式：frost = 原来的高斯磨砂；liquid = 液态玻璃（边缘折射） */
  glassStyle: 'frost' | 'liquid'
  /** 磨砂玻璃底色：fixed = 固定冷灰；cover = 跟着当前封面取色 */
  glassTint: 'fixed' | 'cover'
  /** 播放页动态背景：soft = 原来的柔和色块；flow = 流光（保留更多封面色彩细节） */
  artVariant: 'soft' | 'flow'
  /** 本地音乐扫描目录（默认包含系统音乐文件夹与下载目录） */
  localDirs: string[]
  /** 侧栏宽度（px）：<150 时自动收成只剩图标的窄栏 */
  sidebarWidth: number
  /** 播放条形态：悬浮胶囊 / 原来的贴底全宽条 */
  playerStyle: 'pill' | 'bottom'
  /** 胶囊宽度占窗口的百分比（60–100），默认 4/5 */
  playerWidth: number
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
  /** 桌面歌词行距（px） */
  dlLineGap: number
  /** AMLL 参数（对齐 YAQMC 暴露集） */
  dlSpring: boolean
  dlHidePassed: boolean
  dlWordFade: number
  dlAlignPos: number
  /** 设置结构版本：字段改名/结构调整走显式迁移，旧数据永久兼容 */
  schemaVersion: number
  /** 歌词外观（主界面歌词与桌面歌词共用同一套 LyricsView） */
  lyricColor: string
  lyricFontSize: number
  lyricLineGap: number
  lyricAlign: 'left' | 'center' | 'right'
}

export const settings = reactive<Settings>({
  source: 'tx',
  quality: '320k',
  liteMode: false,
  downloadQuality: 'best',
  theme: 'auto',
  autoSkip: true,
  showTranslation: true,
  showRoma: false,
  lyricBlur: true,
  animatedBackground: true,
  glass: false,
  glassStyle: 'frost',
  glassTint: 'fixed',
  artVariant: 'soft',
  localDirs: [],
  sidebarWidth: 236,
  playerStyle: 'pill',
  playerWidth: 80,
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
  dlLineGap: 4,
  dlSpring: true,
  dlHidePassed: false,
  dlWordFade: 0.5,
  dlAlignPos: 0.5,
  schemaVersion: SETTINGS_SCHEMA_VERSION,
  lyricColor: 'theme',
  lyricFontSize: 22,
  lyricLineGap: 0,
  lyricAlign: 'left',
})

/**
 * 迁移链：每加一段显式迁移，字段改名/删改就不再靠"祈祷旧数据兼容"。
 * v1（无版本号的存量数据）→ v2：清理已下线的桌面歌词字段 + 映射早期别名。
 */
const MIGRATIONS: Record<number, (s: Record<string, unknown>) => void> = {
  1: s => {
    if (s.fontSize != null && s.dlFontSize == null) s.dlFontSize = s.fontSize
    // AMLL 接管后下线的字段
    for (const k of ['dlDesktopLayer', 'dlMaxLines', 'dlDualColor', 'dlBold', 'dlTransPos', 'dlAlign']) {
      delete s[k]
    }
  },
}

/** 已知键 = 默认值的所有键：载入时只接受这些键，杜绝脏键污染 */
const KNOWN_KEYS = Object.keys(settings) as Array<keyof Settings>

/** 纯函数：把任意历史版本的存储数据升级到当前 schema，并只保留已知键 */
export function migrateSettings(raw: Record<string, unknown>): Record<string, unknown> {
  let v = typeof raw.schemaVersion === 'number' ? raw.schemaVersion : 1
  while (v < SETTINGS_SCHEMA_VERSION) {
    MIGRATIONS[v]?.(raw)
    v++
  }
  const out: Record<string, unknown> = {}
  for (const k of KNOWN_KEYS) {
    if (raw[k] !== undefined) out[k] = raw[k]
  }
  out.schemaVersion = SETTINGS_SCHEMA_VERSION
  return out
}

let loaded = false
export async function loadSettings() {
  try {
    const raw = await api.storeGet<Record<string, unknown>>('settings')
    if (raw) Object.assign(settings, migrateSettings(raw))
  } catch (e) {
    console.warn('settings', e)
  }
  loaded = true
  applyTheme()
  applyGlass()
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

/** 磨砂玻璃：只切一个 data 属性，样式全部在 base.css 里，关掉即恢复原样 */
/** 内核能不能吃 url() 形式的 backdrop-filter（Chromium 系可以，别的内核退回磨砂） */
const LIQUID_OK =
  typeof CSS === 'undefined' || typeof CSS.supports !== 'function'
    ? false
    : CSS.supports('backdrop-filter', 'url(#xm-liquid)') || CSS.supports('-webkit-backdrop-filter', 'url(#xm-liquid)')

export function applyGlass() {
  document.documentElement.dataset.glass = settings.glass ? '1' : '0'
  const liquid = settings.glassStyle === 'liquid' && LIQUID_OK
  document.documentElement.dataset.glassStyle = liquid ? 'liquid' : 'frost'
  document.documentElement.dataset.tint = settings.glass && settings.glassTint === 'cover' ? '1' : '0'
  // 位移图只在真的开到液态玻璃时才生成（一张 256² 的 canvas + 一次 toDataURL）
  if (settings.glass && liquid) installLiquidGlassFilter()
}
watch(() => [settings.glass, settings.glassStyle, settings.glassTint], applyGlass)

/** 下载默认音质：'best' 交给后端按该源能力从高到低取 */
export function downloadQualityValue(): Quality | 'best' {
  return settings.downloadQuality || 'best'
}

/** 下载音质的中文标签（用在菜单/设置里） */
export function downloadQualityLabel(q: Quality | 'best' = downloadQualityValue()): string {
  return q === 'best' ? '最高（自动）' : QUALITY_NAMES[q]
}

export function pushHistory(q: string) {
  q = q.trim()
  if (!q) return
  settings.searchHistory = [q, ...settings.searchHistory.filter(x => x !== q)].slice(0, 12)
}
