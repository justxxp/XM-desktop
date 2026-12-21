import { reactive } from 'vue'
import type { MusicInfo } from '../lib/types'

export interface Toast { id: number; text: string; kind: 'info' | 'error' }
export interface MenuItem { label: string; action?: () => void; danger?: boolean; children?: MenuItem[]; disabled?: boolean; divider?: boolean }

export const ui = reactive({
  nowPlaying: false,
  sidePanel: null as null | 'queue' | 'lyrics',
  queueOpen: false,
  /** 播放页左侧的歌词设置浮窗 */
  lyricPanelOpen: false,
  toasts: [] as Toast[],
  menu: null as null | { x: number; y: number; items: MenuItem[] },
  newPlaylist: null as null | { songs: MusicInfo[] },
  confirm: null as null | ConfirmRequest,
})

export interface ConfirmRequest { message: string; okLabel: string; danger: boolean; resolve: (ok: boolean) => void }

/**
 * In-app replacement for `window.confirm`, which WKWebView (macOS) silently
 * answers with "cancel" because wry does not implement the JS dialog delegate.
 */
export function confirmDialog(message: string, opts: { okLabel?: string; danger?: boolean } = {}): Promise<boolean> {
  ui.confirm?.resolve(false)
  return new Promise(resolve => {
    ui.confirm = {
      message,
      okLabel: opts.okLabel ?? '确定',
      danger: opts.danger ?? false,
      resolve: ok => {
        ui.confirm = null
        resolve(ok)
      },
    }
  })
}

let seq = 0
export function toast(text: string, kind: Toast['kind'] = 'info', ms = 2600) {
  const id = ++seq
  ui.toasts.push({ id, text, kind })
  setTimeout(() => {
    const i = ui.toasts.findIndex(t => t.id === id)
    if (i >= 0) ui.toasts.splice(i, 1)
  }, ms)
}

export function openMenu(e: MouseEvent, items: MenuItem[]) {
  e.preventDefault()
  ui.menu = { x: e.clientX, y: e.clientY, items }
}
