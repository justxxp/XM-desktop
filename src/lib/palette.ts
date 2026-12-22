// 色板：把 QueMusic 那套「主题色 + 配色方案 → 整窗色阶」原样搬到 Web 这边。
//
// 依据是 QUE 的 components/Options.qml 里 changeTheme() 的 5 个分支（colorStyle 0–4），
// 公式、明度、透明度一律照抄，只把 Qt.hsva(h,s,v,a) 换成等价实现。
// 输出是一组 CSS 变量，直接写到 <html style>：base.css 里的 :root 只是首帧兜底，
// 启动后一律以这里算出来的为准。
//
// 为什么要算而不是写死：QUE 的整套设计是「换一个主题色，所有灰阶都跟着这个色相走」
// （deep：sat 0.04–0.06、明度 0.065/0.115/0.185 三阶），写死的 #1c1c1e 是中性灰，
// 换成绿色主题时整窗不会跟着变，这正是之前"一堆开关互相打架"的根源。

export type ColorScheme = 'default' | 'material' | 'fluent' | 'quiet' | 'materialyou'
/** 应用背景：默认 / 浅主题色 / 云母材质 / 图片 / 模糊窗口 */
export type BackMode = 'default' | 'tint' | 'mica' | 'image' | 'blur'

export const COLOR_SCHEMES: Array<{ value: ColorScheme; label: string }> = [
  { value: 'default', label: '默认' },
  { value: 'material', label: 'Material' },
  { value: 'fluent', label: 'FluentUI' },
  { value: 'quiet', label: 'QuietUI' },
  { value: 'materialyou', label: 'Material You' },
]

export const BACK_MODES: Array<{ value: BackMode; label: string }> = [
  { value: 'default', label: '默认' },
  { value: 'tint', label: '浅主题色' },
  { value: 'mica', label: '云母材质' },
  { value: 'image', label: '图片' },
  { value: 'blur', label: '模糊窗口' },
]

/** QUE 的默认色板（widgets/Style.cpp:43 defaultColorList） */
export const DEFAULT_COLORS = ['#3481fa', '#34fa4a', '#faad34', '#ad34fa']

type RGBA = [number, number, number, number]

const clamp = (v: number, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, v))

/** Qt.hsva 的等价实现：h 是角度，s/v/a 都是 0–1 */
export function hsva(h: number, s: number, v: number, a = 1): RGBA {
  const hh = ((h % 360) + 360) % 360
  const c = v * s
  const x = c * (1 - Math.abs(((hh / 60) % 2) - 1))
  const m = v - c
  const seg = Math.floor(hh / 60) % 6
  const rgb: [number, number, number] =
    seg === 0
      ? [c, x, 0]
      : seg === 1
        ? [x, c, 0]
        : seg === 2
          ? [0, c, x]
          : seg === 3
            ? [0, x, c]
            : seg === 4
              ? [x, 0, c]
              : [c, 0, x]
  return [
    Math.round((rgb[0] + m) * 255),
    Math.round((rgb[1] + m) * 255),
    Math.round((rgb[2] + m) * 255),
    clamp(a),
  ]
}

/** #rgb / #rrggbb / #aarrggbb → [r,g,b,a]（0–255 / 0–1）。取色器给的颜色要原样用，不能再经 HSV 往返。 */
export function hexToRgba(hex: string): RGBA {
  let m = hex.trim().replace(/^#/, '')
  let a = 1
  if (m.length === 8) {
    // Qt 的 HexArgb：#aarrggbb，前两位是 alpha
    a = (parseInt(m.slice(0, 2), 16) || 0) / 255
    m = m.slice(2)
  }
  if (m.length === 3) m = m.split('').map(c => c + c).join('')
  return [parseInt(m.slice(0, 2), 16) || 0, parseInt(m.slice(2, 4), 16) || 0, parseInt(m.slice(4, 6), 16) || 0, clamp(a)]
}

/** #rgb / #rrggbb / #aarrggbb → HSV（与 Qt 的 hsvHue / hsvSaturation 对齐） */
export function hexToHsv(hex: string): { h: number; s: number; v: number } {
  let m = hex.trim().replace(/^#/, '')
  if (m.length === 8) m = m.slice(2) // Qt 的 HexArgb：前两位是 alpha
  if (m.length === 3) m = m.split('').map(c => c + c).join('')
  const r = parseInt(m.slice(0, 2), 16) / 255 || 0
  const g = parseInt(m.slice(2, 4), 16) / 255 || 0
  const b = parseInt(m.slice(4, 6), 16) / 255 || 0
  const max = Math.max(r, g, b)
  const min = Math.min(r, g, b)
  const d = max - min
  let h = 0
  if (d !== 0) {
    if (max === r) h = ((g - b) / d + (g < b ? 6 : 0)) * 60
    else if (max === g) h = ((b - r) / d + 2) * 60
    else h = ((r - g) / d + 4) * 60
  }
  return { h, s: max === 0 ? 0 : d / max, v: max }
}

export const css = (c: RGBA) =>
  c[3] >= 1 ? `rgb(${c[0]}, ${c[1]}, ${c[2]})` : `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${+c[3].toFixed(3)})`

/** 与另一个颜色按比例混合（t=0 取 a，t=1 取 b），alpha 一起混 */
export function mix(a: RGBA, b: RGBA, t: number): RGBA {
  return [
    Math.round(a[0] + (b[0] - a[0]) * t),
    Math.round(a[1] + (b[1] - a[1]) * t),
    Math.round(a[2] + (b[2] - a[2]) * t),
    +(a[3] + (b[3] - a[3]) * t).toFixed(3),
  ]
}

export const withAlpha = (c: RGBA, a: number): RGBA => [c[0], c[1], c[2], a]

/** 沿明度方向提亮/压暗（保持色相），d>0 提亮、d<0 压暗 */
export function shade(c: RGBA, d: number): RGBA {
  const t = d >= 0 ? 255 : 0
  return mix(c, [t, t, t, c[3]], Math.abs(d))
}

/** QUE Theme.qml 的字段，全部先算成 RGBA，最后一起翻成 CSS 变量 */
interface QueTheme {
  themeColor: RGBA
  fontColor: RGBA
  textColor: RGBA
  fullColor: RGBA
  primaryColor: RGBA
  primaryBlurColor: RGBA
  secondaryColor: RGBA
  secondaryBlurColor: RGBA
  sideColor: RGBA
  hoverColor: RGBA
  borderColor: RGBA
  containColor: RGBA
  blurOverlayColor: RGBA
  blurSecondaryColor: RGBA
  shadowColor: RGBA
}

const blurOf = (c: RGBA, a: number): RGBA => [c[0], c[1], c[2], a]

/**
 * 照 Options.qml changeTheme() 的 5 个分支算出一整套色。
 * dark: 深色角色；hue/seedSat: 当前主题色的 HSV。
 */
function queTheme(dark: boolean, hue: number, seedSat: number, scheme: ColorScheme): QueTheme {
  if (scheme === 'material') {
    // case 1: Material 3
    const primaryLight = hsva(hue, seedSat * 0.9, 0.4)
    const primaryDark = hsva(hue, seedSat * 0.35, 0.96)
    const containerDark = hsva(hue, seedSat * 0.5, 0.3)
    const neutralLight = hsva(hue, 0.04, 0.97)
    const neutralVariantLight = hsva(hue, 0.08, 0.9)
    const surfaceDark = hsva(hue, 0.03, 0.075)
    const surfaceContainerDark = hsva(hue, 0.04, 0.14)
    const surfaceLowestDark = hsva(hue, 0.03, 0.05)
    const outlineVariantDark = hsva(hue, 0.06, 0.27)

    if (dark) {
      return {
        themeColor: primaryDark,
        fullColor: surfaceLowestDark,
        primaryColor: surfaceContainerDark,
        primaryBlurColor: blurOf(surfaceContainerDark, 0.82),
        secondaryColor: surfaceDark,
        secondaryBlurColor: blurOf(surfaceDark, 0.82),
        sideColor: outlineVariantDark,
        hoverColor: [255, 255, 255, 0.08],
        fontColor: hsva(hue, 0.03, 0.91),
        textColor: hsva(hue, 0.06, 0.78),
        borderColor: hsva(hue, 0.06, 0.36),
        containColor: containerDark,
        blurOverlayColor: blurOf(surfaceDark, 0.62),
        blurSecondaryColor: blurOf(surfaceContainerDark, 0.62),
        shadowColor: [0, 0, 0, 0.36],
      }
    }
    return {
      themeColor: primaryLight,
      fullColor: neutralLight,
      primaryColor: neutralLight,
      primaryBlurColor: blurOf(neutralLight, 0.72),
      secondaryColor: hsva(hue, 0.04, 0.94),
      secondaryBlurColor: hsva(hue, 0.04, 0.94, 0.72),
      sideColor: neutralVariantLight,
      hoverColor: [0, 0, 0, 0.06],
      fontColor: hsva(hue, 0.04, 0.12),
      textColor: hsva(hue, 0.08, 0.3),
      borderColor: hsva(hue, 0.08, 0.72),
      containColor: hsva(hue, 0.2, 0.88),
      blurOverlayColor: blurOf(neutralLight, 0.55),
      blurSecondaryColor: blurOf(neutralVariantLight, 0.55),
      shadowColor: [0, 0, 0, 0.08],
    }
  }

  if (scheme === 'fluent') {
    // case 2: Fluent WinUI 3
    if (dark) {
      const accent = hsva(hue, 0.52, 0.96)
      return {
        themeColor: accent,
        fontColor: [255, 255, 255, 0.94],
        textColor: [255, 255, 255, 0.74],
        fullColor: [0x18, 0x18, 0x18, 1],
        primaryColor: [0x2c, 0x2c, 0x2c, 1],
        primaryBlurColor: [0.173 * 255, 0.173 * 255, 0.173 * 255, 0.82],
        secondaryColor: [0x20, 0x20, 0x20, 1],
        secondaryBlurColor: [0.125 * 255, 0.125 * 255, 0.125 * 255, 0.82],
        sideColor: [0x2a, 0x2a, 0x2a, 1],
        hoverColor: [255, 255, 255, 0.06],
        borderColor: [255, 255, 255, 0.08],
        containColor: hsva(hue, 0.38, 0.28),
        blurOverlayColor: [0.125 * 255, 0.125 * 255, 0.125 * 255, 0.62],
        blurSecondaryColor: [0.173 * 255, 0.173 * 255, 0.173 * 255, 0.62],
        shadowColor: [0, 0, 0, 0.32],
      }
    }
    return {
      themeColor: hsva(hue, 1, 0.72),
      fontColor: [0, 0, 0, 0.9],
      textColor: [0, 0, 0, 0.6],
      fullColor: [255, 255, 255, 1],
      primaryColor: [0xf3, 0xf3, 0xf3, 1],
      primaryBlurColor: [0.95 * 255, 0.95 * 255, 0.95 * 255, 0.72],
      secondaryColor: [0xf9, 0xf9, 0xf9, 1],
      secondaryBlurColor: [0.98 * 255, 0.98 * 255, 0.98 * 255, 0.72],
      sideColor: [0xea, 0xea, 0xea, 1],
      hoverColor: [0, 0, 0, 0.04],
      borderColor: [0, 0, 0, 0.06],
      containColor: hsva(hue, 0.62, 1),
      blurOverlayColor: [0.95 * 255, 0.95 * 255, 0.95 * 255, 0.55],
      blurSecondaryColor: [0.98 * 255, 0.98 * 255, 0.98 * 255, 0.55],
      shadowColor: [0, 0, 0, 0.07],
    }
  }

  if (scheme === 'quiet') {
    // case 3: Quiet UI —— 低饱和、低对比
    if (dark) {
      return {
        themeColor: hsva(hue, 0.2, 0.78),
        fontColor: hsva(hue, 0.04, 0.9),
        textColor: hsva(hue, 0.06, 0.7),
        fullColor: hsva(hue, 0.04, 0.075),
        primaryColor: hsva(hue, 0.06, 0.16),
        primaryBlurColor: hsva(hue, 0.06, 0.16, 0.82),
        secondaryColor: hsva(hue, 0.05, 0.105),
        secondaryBlurColor: hsva(hue, 0.05, 0.105, 0.82),
        sideColor: hsva(hue, 0.06, 0.21),
        hoverColor: [255, 255, 255, 0.05],
        borderColor: [255, 255, 255, 0.08],
        containColor: hsva(hue, 0.2, 0.25),
        blurOverlayColor: hsva(hue, 0.05, 0.105, 0.62),
        blurSecondaryColor: hsva(hue, 0.06, 0.16, 0.62),
        shadowColor: [0, 0, 0, 0.32],
      }
    }
    return {
      themeColor: hsva(hue, 0.22, 0.52),
      fontColor: hsva(hue, 0.06, 0.16),
      textColor: hsva(hue, 0.08, 0.42),
      fullColor: hsva(hue, 0.02, 1),
      primaryColor: hsva(hue, 0.03, 0.97),
      primaryBlurColor: hsva(hue, 0.03, 0.97, 0.72),
      secondaryColor: hsva(hue, 0.04, 0.94),
      secondaryBlurColor: hsva(hue, 0.04, 0.94, 0.72),
      sideColor: hsva(hue, 0.06, 0.9),
      hoverColor: [0, 0, 0, 0.04],
      borderColor: [0, 0, 0, 0.06],
      containColor: hsva(hue, 0.16, 0.88),
      blurOverlayColor: hsva(hue, 0.03, 0.97, 0.55),
      blurSecondaryColor: hsva(hue, 0.04, 0.94, 0.55),
      shadowColor: [0, 0, 0, 0.06],
    }
  }

  if (scheme === 'materialyou') {
    // case 4: Material You —— 表面保留更多 seed 色相
    const myPrimary = dark ? hsva(hue, seedSat * 0.42, 0.96) : hsva(hue, seedSat * 0.95, 0.44)
    const neutralLight = hsva(hue, 0.06, 0.98)
    const neutralVariantLight = hsva(hue, 0.09, 0.88)
    const surfaceContainerL = hsva(hue, 0.05, 0.95)
    const surfaceContainerHL = hsva(hue, 0.06, 0.92)
    const neutralDark = hsva(hue, 0.06, 0.085)
    const surfaceContainerD = hsva(hue, 0.07, 0.155)
    const surfaceLowestD = hsva(hue, 0.05, 0.06)
    const neutralVariantDark = hsva(hue, 0.09, 0.29)

    if (dark) {
      return {
        themeColor: myPrimary,
        fullColor: surfaceLowestD,
        primaryColor: surfaceContainerD,
        primaryBlurColor: blurOf(surfaceContainerD, 0.82),
        secondaryColor: neutralDark,
        secondaryBlurColor: blurOf(neutralDark, 0.82),
        sideColor: neutralVariantDark,
        hoverColor: [255, 255, 255, 0.08],
        fontColor: hsva(hue, 0.04, 0.92),
        textColor: hsva(hue, 0.07, 0.8),
        borderColor: hsva(hue, 0.08, 0.39),
        containColor: hsva(hue, seedSat * 0.52, 0.31),
        blurOverlayColor: blurOf(neutralDark, 0.62),
        blurSecondaryColor: blurOf(surfaceContainerD, 0.62),
        shadowColor: [0, 0, 0, 0.36],
      }
    }
    return {
      themeColor: myPrimary,
      fullColor: hsva(hue, 0.02, 0.995),
      primaryColor: neutralLight,
      primaryBlurColor: blurOf(neutralLight, 0.72),
      secondaryColor: surfaceContainerL,
      secondaryBlurColor: blurOf(surfaceContainerL, 0.72),
      sideColor: neutralVariantLight,
      hoverColor: [0, 0, 0, 0.06],
      fontColor: hsva(hue, 0.06, 0.12),
      textColor: hsva(hue, 0.08, 0.34),
      borderColor: hsva(hue, 0.08, 0.68),
      containColor: hsva(hue, 0.24, 0.9),
      blurOverlayColor: blurOf(neutralLight, 0.55),
      blurSecondaryColor: blurOf(surfaceContainerHL, 0.55),
      shadowColor: [0, 0, 0, 0.08],
    }
  }

  // case 0: 默认（QUE 原始色阶）
  const minSat = Math.min(seedSat * 0.63, 0.55)
  if (dark) {
    return {
      fontColor: [0xe9, 0xea, 0xee, 1],
      textColor: [0xa6, 0xab, 0xb6, 1],
      fullColor: hsva(hue, 0.04, 0.065),
      hoverColor: [255, 255, 255, 0.0706],
      sideColor: hsva(hue, 0.05, 0.26),
      containColor: hsva(hue, seedSat * 0.46, 0.29),
      themeColor: hsva(hue, minSat, 0.96),
      primaryColor: hsva(hue, 0.06, 0.185),
      primaryBlurColor: hsva(hue, 0.06, 0.185, 0.82),
      secondaryColor: hsva(hue, 0.05, 0.115),
      secondaryBlurColor: hsva(hue, 0.05, 0.115, 0.82),
      borderColor: [255, 255, 255, 0.094],
      blurOverlayColor: hsva(hue, 0.05, 0.115, 0.65),
      blurSecondaryColor: hsva(hue, 0.06, 0.185, 0.62),
      shadowColor: [0, 0, 0, 0.36],
    }
  }
  return {
    fontColor: [0x1d, 0x1d, 0x1f, 1],
    textColor: [0x5e, 0x5e, 0x61, 1],
    fullColor: [255, 255, 255, 1],
    hoverColor: [0, 0, 0, 0.039],
    sideColor: [0xe9, 0xe9, 0xee, 1],
    containColor: hsva(hue, 0.14, 1),
    themeColor: hsva(hue, seedSat, 1), // = 用户选的主题色本身
    primaryColor: hsva(hue, 0.01, 1),
    primaryBlurColor: hsva(hue, 0.01, 1, 0.72),
    secondaryColor: hsva(hue, 0.015, 0.973),
    secondaryBlurColor: hsva(hue, 0.015, 0.973, 0.72),
    borderColor: hsva(hue, 0.02, 0.97),
    blurOverlayColor: hsva(hue, 0.01, 1, 0.55),
    blurSecondaryColor: hsva(hue, 0.02, 0.97, 0.55),
    shadowColor: hsva(hue, 0.9, 0.2, 0.08),
  }
}

export interface PaletteOptions {
  dark: boolean
  /** 主题色（hex 或 #aarrggbb） */
  seed: string
  scheme: ColorScheme
  /** 窗口底要走半透明（云母 / 模糊窗口），面板给 0.72~0.82 档 alpha */
  translucent: boolean
}

/**
 * 算出一整套 CSS 变量。变量名沿用 base.css 原有的那套，
 * 这样组件里的 var(--shell) / var(--fill) 一行都不用改。
 */
export function buildPalette({ dark, seed, scheme, translucent }: PaletteOptions): Record<string, string> {
  const { h, s } = hexToHsv(seed)
  const q = queTheme(dark, h, s, scheme)
  // 用户选了什么颜色，强调色就必须是什么颜色。
  // 各方案原本会按自己的规则重算 themeColor：默认浅色把明度固定成 1（选深红显示成亮红）、
  // 默认深色把饱和度压到 0.63 倍且明度拉到 0.96、Fluent 干脆丢掉饱和度只用色相
  // —— 结果就是「色块是这个色，点上去整窗是另一个色」。这里把强调色钉回 seed 本身，
  // 其余色阶（背景/面板/边框/悬停）仍按方案走，色相一致所以不会割裂。
  q.themeColor = hexToRgba(seed)
  const shell = translucent ? q.secondaryBlurColor : q.secondaryColor
  const panel = translucent ? q.primaryBlurColor : q.primaryColor
  const opaquePanel = q.primaryColor
  // 页面与卡片之间那两档填充：按面板往页面方向兑，暗色反向（往亮里推）
  const t = (v: number) => (dark ? 1 - v : v)
  const fill = mix(opaquePanel, shell, t(0.12))
  const fillStrong = mix(opaquePanel, shell, t(0.3))
  const lcd = mix(opaquePanel, q.fullColor, 0.35)
  const textDim = mix(q.textColor, shell, 0.45)
  // 侧栏单独一档：CY 在 Windows 浅色里页面 #F8F8F8、侧栏 #F3F3F3（只差 5 个色阶），
  // 就是为了不切成两块又别完全糊在一起。往 textColor 方向兑 3%：浅色变暗、
  // 深色变亮，两边都自动是对的，半透明背景（云母/模糊）下 alpha 也会跟着走。
  const sidebar = mix(shell, q.textColor, 0.03)
  const pop = q.shadowColor

  return {
    '--accent': css(q.themeColor),
    '--accent-hover': css(shade(q.themeColor, dark ? 0.16 : -0.12)),
    '--accent-soft': css(withAlpha(q.containColor, 0.16)),
    '--accent-wash': css(withAlpha(q.containColor, 0.1)),

    '--bg': css(q.fullColor),
    '--bg-elev': css(opaquePanel),
    '--shell': css(shell),
    '--panel': css(panel),
    '--card': css(panel),
    '--card-border': css(q.borderColor),
    '--sep': css(q.borderColor),
    '--sidebar': css(sidebar),
    '--toolbar': 'transparent',

    '--lcd': css(lcd),
    '--lcd-border': css(q.borderColor),
    '--fill': css(fill),
    '--fill-strong': css(fillStrong),
    '--row-alt': css(mix(opaquePanel, shell, t(0.06))),
    '--row-hover': css(q.hoverColor[3] > 0 ? q.hoverColor : fill),
    /* 控件悬停底色：CY 的 InkWell hoverColor 就是「前景色 4%~7%」这一档
       （app_theme.dart:169 onSurface 0.04；胶囊里 desktop_capsule_controls.dart:268 是 0.07）。
       之前组件里写的 var(--hover) 根本没定义，一悬停背景直接变透明 —— 那个「灰框」就是这么丢的。 */
    '--hover': css(q.hoverColor[3] > 0 ? q.hoverColor : fill),

    '--text': css(q.fontColor),
    '--text-2': css(q.textColor),
    '--text-3': css(textDim),

    '--shadow-art': dark
      ? '0 6px 20px rgba(0, 0, 0, 0.45), 0 1px 3px rgba(0, 0, 0, 0.3)'
      : '0 6px 18px rgba(16, 24, 40, 0.1), 0 1px 3px rgba(16, 24, 40, 0.06)',
    '--shadow-pop': dark
      ? '0 14px 44px rgba(0, 0, 0, 0.55), 0 0 0 0.5px rgba(255, 255, 255, 0.12)'
      : `0 12px 40px ${css(withAlpha(pop, 0.16))}, 0 0 0 0.5px ${css(withAlpha(pop, 0.08))}`,
    '--placeholder': `linear-gradient(135deg, ${css(fill)}, ${css(fillStrong)})`,
    'color-scheme': dark ? 'dark' : 'light',
  }
}
