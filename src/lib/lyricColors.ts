//! 桌面歌词颜色预设（设置页与悬浮窗共用一套映射）。

export interface DlColor {
  key: string
  name: string
  /** 主行文字颜色 */
  main: string
}

export const DL_COLORS: DlColor[] = [
  { key: 'gold', name: '金黄', main: '#ffd54a' },
  { key: 'mint', name: '薄荷', main: '#7dffb2' },
  { key: 'sky', name: '天蓝', main: '#8ecfff' },
  { key: 'pink', name: '樱粉', main: '#ff9ad5' },
  { key: 'purple', name: '紫霞', main: '#c39cff' },
  { key: 'orange', name: '暖橙', main: '#ffb46b' },
  { key: 'white', name: '纯白', main: '#ffffff' },
]

export function dlColorOf(key: string): DlColor {
  return DL_COLORS.find(c => c.key === key) ?? DL_COLORS[0]
}
