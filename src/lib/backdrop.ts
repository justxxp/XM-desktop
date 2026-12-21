// 应用背景：把 QUE 的「应用背景」五项落到 Tauri 窗口上。
//
//   默认      → 窗口不透明，底由色板给（和原来一样）
//   浅主题色  → 仍然是前端画的底，只是颜色换成主题色的极淡版（在 settings.ts 里算）
//   云母材质  → Windows 11 的 Mica（DWM 系统材质，窗口必须 transparent）
//   图片      → 前端铺一张图
//   模糊窗口  → Windows 的 Acrylic / Blur（同样走 DWM）
//
// 云母和模糊窗口用 Tauri v2 内置的窗口效果（webview 那条路径只负责给半透明底，
// 真正的材质由系统合成），所以不需要额外引入 crate，也不会因为 Rust 依赖挂了整个构建失败。

import { isTauri } from './api'

type EffectName = 'mica' | 'acrylic' | 'blur'

let lastApplied: string | null = null

/** 本地图片路径 → 能在 WebView 里加载的 URL */
export function toCssUrl(p: string): string {
  if (!p) return ''
  if (/^(https?:|data:|blob:|asset:|lximg:)/i.test(p)) return p
  const norm = p.replace(/\\/g, '/')
  if (!isTauri) return `file://${norm}`
  return norm.startsWith('/') ? `file://${norm}` : `file:///${norm}`
}

/**
 * 切换窗口材质。kind 为 null 表示清掉系统材质、回到不透明窗口。
 * 只在 Windows 上有意义；其它平台静默跳过（Linux/macOS 的等价物先不做）。
 */
export async function setWindowBackdrop(mode: string, dark: boolean) {
  if (!isTauri) return
  const want: EffectName | null = mode === 'mica' ? 'mica' : mode === 'blur' ? 'acrylic' : null
  const key = want ? `${want}:${dark ? 'd' : 'l'}` : 'none'
  if (key === lastApplied) return
  lastApplied = key
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window')
    const win = getCurrentWindow()
    if (!want) {
      // 清效果：传空列表即可（Tauri 会把 DWM 属性还原）
      await win.setEffects({ effects: [] })
      return
    }
    // Effect 枚举是字符串联合，避免依赖类型导出，直接给名字
    const effects = (want === 'acrylic' ? ['acrylic'] : dark ? ['micaDark'] : ['micaLight']) as never
    await win.setEffects({ effects, state: 'active' } as never)
  } catch {
    // 老系统（Win10 build < 22000）没有 Mica：留着半透明底，界面不坏
    lastApplied = null
  }
}
