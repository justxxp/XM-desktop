import { reactive, ref, watch } from 'vue'
import { isTauri } from '../lib/api'
import { api } from '../lib/api'
import { tierLabel } from '../lib/qualityChoices'
import { QUALITY_NAMES, SOURCES } from '../lib/types'
import type { Quality, Source } from '../lib/types'
import { debounce } from '../lib/format'
import { installLiquidGlassFilter } from '../lib/liquidGlass'
import { BACK_MODES, buildPalette, COLOR_SCHEMES, DEFAULT_COLORS, hexToHsv, hsva, css } from '../lib/palette'
import type { BackMode, ColorScheme } from '../lib/palette'
import { setWindowBackdrop, toCssUrl } from '../lib/backdrop'

/** 取色器里的临时预览色（null = 用列表里选中的那个）。
 *  只影响配色，绝不写进 settings —— 只有点了「确定」才真正加进主题色列表。 */
export const colorPreview = ref<string | null>(null)

export const SETTINGS_SCHEMA_VERSION = 7

/** CY 的 LiquidGlassMode：none（关闭）/ standard（标准）/ ultra（增强） */
export type LiquidGlass = 'none' | 'standard' | 'ultra'

export interface Settings {
  source: Source
  /** 顶栏平台 chips 的显示顺序（长按 0.8s 拖动排序写的），只影响展示 */
  platformOrder: Source[]
  quality: Quality
  /** 下载默认音质：从这里开始往下逐档试，直到遇到名副其实的那一档 */
  downloadQuality: Quality
  /** 音频缓存上限（MB，500–10240）：超过就按最久没听的自动删 */
  cacheLimitMB: number
  /** 全局主题：light / dark / auto（跟随系统）—— 对齐 QUE 的「全局主题」三项 */
  theme: 'auto' | 'light' | 'dark'
  /** 全局主题色板（hex 列表）与当前选中项 —— 对齐 QUE 的 colorList / color */
  themeColors: string[]
  themeColorIdx: number
  /** 配色方案：默认 / Material / FluentUI / QuietUI / Material You */
  colorScheme: ColorScheme
  /** 应用背景：默认 / 浅主题色 / 云母材质 / 图片 / 模糊窗口 */
  background: BackMode
  /** 背景图片（background === 'image' 时用；本地文件路径） */
  backgroundImage: string
  /** 胶囊液态玻璃强度（只作用于底部胶囊）：照 CY 的 LiquidGlassMode 三档 */
  liquidGlass: LiquidGlass
  /** 播放页流光背景（只作用于沉浸播放页，来自 CY） */
  npFlow: boolean
  autoSkip: boolean
  showTranslation: boolean
  showRoma: boolean
  lyricBlur: boolean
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
  /** 桌面歌词字重（300–900，滑块连续可调；原来那个 dlBold 开关已并入这里） */
  dlWeight: number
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
  /** 桌面歌词自己的一套翻译 / 罗马音开关：和主界面歌词分开，
   * 主界面关了不该连带桌面歌词也关（两边看的是不同场景：一个贴窗口内，一个贴桌面） */
  dlShowTranslation: boolean
  dlShowRoma: boolean
  /** AMLL 参数（对齐 YAQMC 暴露集） */
  dlSpring: boolean
  dlHidePassed: boolean
  dlWordFade: number
  dlAlignPos: number
  /** 设置结构版本：字段改名/结构调整走显式迁移，旧数据永久兼容 */
  schemaVersion: number
  /** 歌词外观（主界面歌词与桌面歌词共用同一套 LyricsView，但配置各自独立） */
  lyricColor: string
  lyricFontSize: number
  /** 主界面歌词字重（300–900） */
  lyricWeight: number
  lyricLineGap: number
  lyricAlign: 'left' | 'center' | 'right'
}

export const settings = reactive<Settings>({
  source: 'tx',
  platformOrder: [...SOURCES],
  quality: '320k',
  downloadQuality: 'master',
  cacheLimitMB: 2048,
  theme: 'auto',
  themeColors: [...DEFAULT_COLORS],
  themeColorIdx: 0,
  colorScheme: 'default',
  background: 'default',
  backgroundImage: '',
  liquidGlass: 'none',
  npFlow: false,
  autoSkip: true,
  showTranslation: true,
  showRoma: false,
  lyricBlur: true,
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
  dlWeight: 700,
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
  dlShowTranslation: true,
  dlShowRoma: false,
  dlSpring: true,
  dlHidePassed: false,
  dlWordFade: 0.5,
  dlAlignPos: 0.5,
  schemaVersion: SETTINGS_SCHEMA_VERSION,
  lyricColor: 'theme',
  lyricFontSize: 22,
  lyricWeight: 700,
  lyricLineGap: 0,
  lyricAlign: 'left',
})

/**
 * 迁移链：每加一段显式迁移，字段改名/删改就不再靠"祈祷旧数据兼容"。
 * v1（无版本号的存量数据）→ v2：清理已下线的桌面歌词字段 + 映射早期别名。
 */
const MIGRATIONS: Record<number, (s: Record<string, unknown>) => void> = {
  // 6：播放首选音质从「细档」收回五档（母带/Hi-Res/无损/高音质/标准）。
  // 老存档里存的 atmos_plus / 24bit 之类在下拉里没有对应项，会显示成空白，这里吸附到档族代表。
  6: s => {
    const q = String(s.quality ?? '')
    if (q === 'atmos_plus' || q === 'atmos' || q === 'flac24bit') s.quality = 'hires'
    else if (q === 'wav' || q === 'ape') s.quality = 'flac'
    else if (q === '256k' || q === '192k' || q === '64k' || q === 'ogg') s.quality = '128k'
  },
  1: s => {
    if (s.fontSize != null && s.dlFontSize == null) s.dlFontSize = s.fontSize
    // AMLL 接管后下线的字段
    for (const k of ['dlDesktopLayer', 'dlMaxLines', 'dlDualColor', 'dlBold', 'dlTransPos', 'dlAlign']) {
      delete s[k]
    }
  },
  // v2 → v3：外貌系统整体换成 QUE 那套（全局主题/主题色/配色方案/应用背景），
  // 旧的 glass / glassStyle / glassTint / animatedBackground / artVariant 全部下线。
  // 老用户开过的效果尽量别丢：磨砂玻璃 → 模糊窗口；液态玻璃 → 胶囊液态玻璃；流光 → 播放页流光。
  2: s => {
    if (s.glass === true) s.background = 'blur'
    if (s.glassStyle === 'liquid') s.pillLiquid = true
    if (s.animatedBackground === true && s.artVariant === 'flow') s.npFlow = true
    if (s.animatedBackground === false) s.npFlow = false
    for (const k of ['glass', 'glassStyle', 'glassTint', 'animatedBackground', 'artVariant']) delete s[k]
  },
  // v4 → v5：桌面歌词的「粗体」开关换成和字号同一排的字重滑块；翻译/罗马音从
  // 主界面那对全局开关拆成桌面歌词自己的两个开关（拆开的默认值沿用原来的全局值，
  // 这样升级前后画面看不出变化）。
  4: s => {
    if (s.dlBold === false && s.dlWeight == null) s.dlWeight = 400
    if (s.dlShowTranslation == null && s.showTranslation != null) s.dlShowTranslation = s.showTranslation
    if (s.dlShowRoma == null && s.showRoma != null) s.dlShowRoma = s.showRoma
    delete s.dlBold
  },
  // v3 → v4：胶囊液态玻璃从开关变成三档强度（CY 的 none / standard / ultra），
  // 老的开着的就当 standard，别让人升级后效果消失。
  3: s => {
    if (s.pillLiquid === true && s.liquidGlass == null) s.liquidGlass = 'standard'
    delete s.pillLiquid
  },
  // v5 → v6：下载默认音质去掉「最高（自动降档）」那一项 —— 「取不到就往下试」
  // 现在是你选任何一档都有的行为，不再单列一档。老存档里的 best 归到母带（最高）。
  5: s => {
    if (s.downloadQuality === 'best' || s.downloadQuality == null) s.downloadQuality = 'master'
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
  // 缓存上限存在前端，后端默认 2 GB：读完设置立刻同步一次，否则会按默认值删
  void syncCacheLimit()
}

const save = debounce(() => {
  if (loaded) api.storeSet('settings', settings).catch(() => {})
}, 400)
watch(settings, save, { deep: true })

/**
 * 缓存上限推给后端。只在「启动」和「滑杆松手」时调，**拖动过程中一次都不发**：
 * 后端 set_limit 会立刻按新上限删文件，拖到 500 MB 时要删几百个文件 + 重写索引，
 * 拖动中每变一格都发一次会把 IPC 和磁盘排队拖慢，滑杆就跟不上鼠标（500/1000 来回闪）。
 */
export async function syncCacheLimit() {
  await api.audioCacheLimit(settings.cacheLimitMB).catch(() => {})
}

// 桌面歌词配置同步走「全量拉取」：悬浮窗每 2.5s storeGet('settings') 整包合并
// （见 LyricsFloat.vue）。不再逐键发事件——v0.2.2/v0.2.3 两次翻车的根源就是
// 主/浮两端逐键对键名，这里从架构上铲掉这个错法。

const media = window.matchMedia('(prefers-color-scheme: dark)')

/** 当前是不是深色角色（深色主题或跟随系统且系统是深色） */
export function isDarkTheme(): boolean {
  return settings.theme === 'dark' || (settings.theme === 'auto' && media.matches)
}

/** 内核能不能吃 url() 形式的 backdrop-filter（Chromium 系可以，别的内核退回普通磨砂） */
const LIQUID_OK =
  typeof CSS === 'undefined' || typeof CSS.supports !== 'function'
    ? false
    : CSS.supports('backdrop-filter', 'url(#xm-liquid)') || CSS.supports('-webkit-backdrop-filter', 'url(#xm-liquid)')

/**
 * 重算整套色板并写进 <html style>。
 * base.css 里的 :root 只是首帧兜底；启动后一切以这里算出来的为准，
 * 这样「换主题色 → 整窗灰阶跟着色相走」才成立（QUE 的核心设计）。
 */
export function applyPalette() {
  const root = document.documentElement
  const dark = isDarkTheme()
  root.dataset.theme = dark ? 'dark' : 'light'
  const seed = colorPreview.value || settings.themeColors[settings.themeColorIdx] || DEFAULT_COLORS[0]
  const translucent = settings.background === 'mica' || settings.background === 'blur' || settings.background === 'image'
  const vars = buildPalette({ dark, seed, scheme: settings.colorScheme, translucent })
  for (const [k, v] of Object.entries(vars)) root.style.setProperty(k, v)

  // 浅主题色（QUE backmode=1）：整窗底换成主题色的极淡版
  if (settings.background === 'tint') {
    const { h, s } = hexToHsv(seed)
    root.style.setProperty('--shell', css(hsva(h, Math.min(s * 0.3, 0.14), dark ? 0.13 : 0.962)))
    const surface = css(hsva(h, Math.min(s * 0.18, 0.08), dark ? 0.2 : 1))
    root.style.setProperty('--panel', surface)
    root.style.setProperty('--card', surface)
    root.style.setProperty('--bg-elev', surface)
  }

  root.dataset.bg = settings.background
  root.style.setProperty('--bg-image', settings.backgroundImage ? `url("${toCssUrl(settings.backgroundImage)}")` : 'none')

  // 云母 / 模糊窗口：真正的材质由 DWM 合成（窗口须 transparent），前端只给半透明底
  void setWindowBackdrop(settings.background, dark)

  // 胶囊液态玻璃的位移图：只在真开到时才生成（一张 256² canvas + toDataURL）
  if (settings.liquidGlass !== 'none' && LIQUID_OK) installLiquidGlassFilter()
}

/** 兼容旧调用点（App.vue / 设置页都在用 applyTheme） */
export function applyTheme() {
  // 单测（node 环境）会 import 这个模块，顶层 watch 的 immediate 会直接调到这里，
  // 没有 document 就会 ReferenceError —— 桌面端之外一律跳过。
  if (typeof document === 'undefined') return
  applyPalette()
}

media.addEventListener('change', applyTheme)
watch(
  () =>
    [
      settings.theme,
      settings.themeColorIdx,
      settings.themeColors.join(','),
      colorPreview.value,
      settings.colorScheme,
      settings.background,
      settings.backgroundImage,
    ] as const,
  applyTheme,
)
/** 胶囊液态玻璃只影响胶囊自己，用 data 属性切，不必整窗重算 */
watch(
  () => settings.liquidGlass,
  v => {
    if (typeof document === 'undefined') return
    const on = v !== 'none' && LIQUID_OK
    document.documentElement.dataset.pillLiquid = on ? v : '0'
    if (on) installLiquidGlassFilter()
  },
  { immediate: true },
)


/** 下载默认音质：后端拿它当起点，逐档往下验，直到名副其实 */
/** 下载起始档：老存档里可能是 'best'（已下线的「最高（自动）」），一律按母带起 */
export function downloadQualityValue(): Quality {
  const q = settings.downloadQuality as string | undefined
  if (!q || q === 'best') return 'master'
  return q as Quality
}

/** 下载音质的中文标签（用在菜单/设置里） */
export function downloadQualityLabel(q: Quality = downloadQualityValue()): string {
  return tierLabel(q) || QUALITY_NAMES[q]
}

export function pushHistory(q: string) {
  q = q.trim()
  if (!q) return
  settings.searchHistory = [q, ...settings.searchHistory.filter(x => x !== q)].slice(0, 12)
}
