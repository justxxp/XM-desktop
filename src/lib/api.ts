import { invoke } from '@tauri-apps/api/core'
import type {
  BoardItem, BoardListResult, CatalogKind, CatalogResult, DownloadList, DownloadSettings, LyricInfo, MusicInfo,
  Quality, SearchResult, Source, SongListDetail, SongListPage, SongListSort, TagsResult, UserApiInfo, UserApiStatus,
} from './types'

export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
const BRIDGE = (import.meta.env.VITE_BRIDGE as string | undefined) ?? 'http://127.0.0.1:1431'
const ua = typeof navigator !== 'undefined' ? navigator.userAgent : ''
export type Platform = 'mac' | 'windows' | 'linux'
// In a plain browser (dev bridge) `?platform=windows|mac|linux` previews another OS's window chrome.
const forced = !isTauri && typeof location !== 'undefined' ? new URLSearchParams(location.search).get('platform') : null
export const platform: Platform =
  forced === 'mac' || forced === 'windows' || forced === 'linux'
    ? forced
    : /Mac OS X|Macintosh/.test(ua)
      ? 'mac'
      : /Windows/.test(ua)
        ? 'windows'
        : 'linux'
export const isMac = platform === 'mac'
/** macOS draws its own traffic lights (Overlay title bar); we only draw them elsewhere. */
export const nativeLights = isMac && isTauri
const httpSchemes = /Windows|Android/.test(ua)

/** Calls `lx_service::Service::call` through Tauri, or the dev bridge in a plain browser. */
export async function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (isTauri) return invoke<T>('call', { cmd, args })
  const r = await fetch(BRIDGE + '/call', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ cmd, args }),
  })
  const j = await r.json()
  if (!j.ok) throw new Error(j.error)
  return j.data as T
}

/**
 * UI-layer commands registered in `generate_handler` (file dialogs, the lyrics
 * window): they live on the Tauri level, NOT in `Service::call`, so they must
 * be invoked directly. Browser/dev-bridge mode has no window system — reject.
 */
async function uiCall<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!isTauri) throw new Error('该功能仅桌面应用内可用')
  return invoke<T>(cmd, args)
}

/** True for http(s) links; custom source `homepage` fields are often free text. */
export function isWebUrl(s?: string | null): s is string {
  return !!s && /^https?:\/\/\S+$/i.test(s.trim())
}

/** Opens a link in the system browser (Tauri blocks `target="_blank"` windows). */
export async function openExternal(url: string) {
  if (isTauri) await invoke('open_url', { url })
  else window.open(url, '_blank', 'noopener')
}

/**
 * Cover URL routed through the Rust cache (CORS enabled). With `source` and `px`
 * the platform's CDN is asked for that size first.
 */
export function img(url?: string | null, source?: string, px?: number): string {
  if (!url) return ''
  // 本地音乐的内嵌封面是 data: URL（后端 localPic 转的 base64）。
  // 以前一律塞进 lximg://localhost/?u=… 走 Rust 代理，几 MB 的 base64 塞进 query
  // 既超长又不是 http 源，代理直接 502，列表/播放页的本地封面就一直是空的。
  if (url.startsWith('data:')) return url
  let q = '?u=' + encodeURIComponent(url)
  if (source && px) q += `&s=${source}&px=${px}`
  if (!isTauri) return `${BRIDGE}/img${q}`
  return (httpSchemes ? 'http://lximg.localhost/' : 'lximg://localhost/') + q
}

let localAudioBase: string | null | undefined

async function audioHttpBase(): Promise<string | null> {
  if (localAudioBase !== undefined) return localAudioBase
  if (!isTauri) {
    localAudioBase = BRIDGE
    return localAudioBase
  }
  try {
    localAudioBase = (await call<string | null>('audioLocalBase')) || null
  } catch {
    localAudioBase = null
  }
  return localAudioBase
}

/**
 * Loopback URL for a cached song, or null to stream it from the network instead.
 * `<audio>` in WKWebView cannot play custom schemes (`lxaudio://`), but plays
 * http://127.0.0.1 fine; Windows/Linux can use the scheme if the loopback is down.
 */
/** 本地音乐：一个音频文件在列表里的样子（后端 localScan 的返回行） */
export interface LocalTrack {
  path: string
  name: string
  singer: string
  album: string
  ext: string
  size: number
  mtime: number
  duration: number
  /** 文件里有内嵌封面（图不在列表里传，滚到可视区再单独取） */
  hasPic?: boolean
  /** 有内嵌歌词或同目录 .lrc/.txt */
  hasLyric?: boolean
}
export interface LocalScan {
  tracks: LocalTrack[]
  dirs: { path: string; exists: boolean; count: number }[]
}
export interface LocalDirs {
  music: string
  musicExists: boolean
  download: string
  downloadExists: boolean
}

/** 本地文件的播放地址：Windows/Android 的 WebView 只认 http:// 形式的自定义协议 */
export function localFileUrl(path: string): string {
  const q = '?p=' + encodeURIComponent(path)
  return (httpSchemes ? 'http://lxfile.localhost/' : 'lxfile://localhost/') + q
}

/** 弹系统文件夹选择框（只有桌面端有），取消返回 null */
export async function pickFolder(): Promise<string | null> {
  if (!isTauri) return null
  return invoke<string | null>('pick_folder')
}

export async function playSrc(hit: { key: string }): Promise<string | null> {
  const q = '?k=' + encodeURIComponent(hit.key)
  const base = await audioHttpBase()
  if (base) return `${base.replace(/\/$/, '')}/audio${q}`
  if (isTauri && platform !== 'mac') return (httpSchemes ? 'http://lxaudio.localhost/' : 'lxaudio://localhost/') + q
  return null
}

export const api = {
  search: (source: Source, keyword: string, page = 1, limit = 30) => call<SearchResult>('search', { source, keyword, page, limit }),
  tipSearch: (source: Source, keyword: string) => call<string[]>('tipSearch', { source, keyword }),
  hotSearch: (source: Source) => call<string[]>('hotSearch', { source }),
  lyric: (info: MusicInfo) => call<LyricInfo>('lyric', { info }),
  pic: (info: MusicInfo) => call<string | null>('pic', { info }),
  resizePic: (source: Source, url: string, px = 600) => call<string>('resizePic', { source, url, px }),
  leaderboards: (source: Source) => call<BoardItem[]>('leaderboards', { source }),
  leaderboardList: (source: Source, bangid: string, page = 1) => call<BoardListResult>('leaderboardList', { source, bangid, page }),
  songlistSorts: (source: Source) => call<SongListSort[]>('songlistSorts', { source }),
  songlistTags: (source: Source) => call<TagsResult>('songlistTags', { source }),
  songlistList: (source: Source, sortId: string, tagId: string, page = 1) => call<SongListPage>('songlistList', { source, sortId, tagId, page }),
  /** 目录搜索（艺人 / 专辑 / 歌单）。source 传 'all' 时后端并发合并各平台。 */
  catalogSearch: (source: Source | 'all', kind: CatalogKind, keyword: string, page = 1, limit = 30) =>
    call<CatalogResult>('catalogSearch', { source, kind, keyword, page, limit }),
  songlistDetail: (source: Source, id: string, page = 1) => call<SongListDetail>('songlistDetail', { source, id, page }),
  /** 艺人 / 专辑详情（真实 id，照 CY 的 source+id 进详情页）。 */
  catalogDetail: (source: Source, kind: 'album' | 'artist', id: string, page = 1) =>
    call<SongListDetail>('catalogDetail', { source, kind, id, page }),
  musicUrl: (info: MusicInfo, quality: Quality) =>
    call<{ url: string; quality: Quality; via?: string; fallback?: boolean; verifying?: boolean }>('musicUrl', {
      info,
      quality,
    }),
  /** exact = 只认这一档自己的缓存（手动选档用；默认 false 会拿最接近的档位兜底） */
  /** 后台验真结果：有值就是这条链接真正的档位（没有就是还没验完 / 本来就不用验） */
  qualityProbe: (songId: string) => call<Quality | null>('qualityProbe', { songId }),
  audioCached: (songId: string, quality: Quality, exact = false) =>
    call<{ key: string; path: string; quality: Quality; mime: string; via?: string | null } | null>('audioCached', {
      songId,
      quality,
      exact,
    }),
  audioCacheSave: (songId: string, quality: Quality, url: string, via?: string) =>
    call<{ key: string; path: string; quality: Quality; mime: string; via?: string | null } | null>('audioCacheSave', { songId, quality, url, via }),
  audioCacheDrop: (key: string) => call<boolean>('audioCacheDrop', { key }),
  audioCacheInfo: () => call<{ bytes: number; count: number; label: string }>('audioCacheInfo'),
  audioCacheClear: () => call<boolean>('audioCacheClear'),
  audioLocalBase: () => call<string | null>('audioLocalBase'),
  localDirs: () => call<LocalDirs>('localDirs'),
  localScan: (dirs: string[]) => call<LocalScan>('localScan', { dirs }),
  /** 本地文件的内嵌封面（data URL）与歌词（内嵌优先，其次同目录 .lrc/.txt） */
  localPic: (path: string) => call<string | null>('localPic', { path }),
  localLyric: (path: string) => call<string | null>('localLyric', { path }),
  /** 本地文件的真实音质（读文件头，不是设置里那个预设值） */
  localQuality: (path: string) => call<string | null>('audioQuality', { path }),
  downloadAdd: (songs: MusicInfo[], quality: Quality | 'best') =>
    call<{ ids: string[]; queued: number }>('downloadAdd', { songs, quality }),
  downloadList: () => call<DownloadList>('downloadList'),
  downloadRetry: (id: string) => call<{ ok: boolean }>('downloadRetry', { id }),
  downloadRemove: (id: string) => call<{ ok: boolean }>('downloadRemove', { id }),
  downloadPause: (paused: boolean) => call<{ paused: boolean }>('downloadPause', { paused }),
  downloadClear: () => call<{ removed: number }>('downloadClear'),
  downloadOpenDir: () => call<boolean>('downloadOpenDir'),
  downloadSettings: (patch: { dir?: string; pace?: string; parallel?: number; fileName?: string; skipExisting?: boolean } = {}) =>
    call<DownloadSettings>('downloadSettings', patch),
  userApiList: () => call<UserApiInfo[]>('userApiList'),
  userApiStatus: () => call<UserApiStatus>('userApiStatus'),
  userApiImport: (script: string) => call<UserApiInfo>('userApiImport', { script }),
  userApiImportUrl: (url: string) => call<UserApiInfo>('userApiImportUrl', { url }),
  userApiRemove: (id: string) => call<UserApiInfo[]>('userApiRemove', { id }),
  userApiActivate: (id: string | null) => call<UserApiStatus>('userApiActivate', { id }),
  userApiSetEnabled: (id: string, enabled: boolean) => call<UserApiStatus>('userApiSetEnabled', { id, enabled }),
  storeGet: <T>(key: string) => call<T | null>('storeGet', { key }),
  storeSet: (key: string, value: unknown) => call<boolean>('storeSet', { key, value }),
  /** 分项导出：keys 为空 = 全量；withSources 控制是否带音源脚本 */
  exportData: (keys?: string[], withSources = true) => uiCall<string>('export_data', { keys, withSources }),
  /** 弹出系统保存框写一段字节，返回真实落盘路径；用户取消返回 null */
  saveBytes: (name: string, bytes: Uint8Array, filterName = '文件', filterExt = 'bin') =>
    uiCall<string | null>('save_bytes', { name, bytes: Array.from(bytes), filterName, filterExt }),
  importData: (keys?: string[], withSources = true) =>
    uiCall<{ storeKeys: number; sources: number }>('import_data', { keys, withSources }),
  lyricsOpen: (geom?: { x?: number; y?: number; width?: number; height?: number }) =>
    uiCall<boolean>('lyrics_window_open', { geom: geom ?? null }),
  lyricsClose: () => uiCall<boolean>('lyrics_window_close'),
  lyricsLock: (lock: boolean) => uiCall<boolean>('lyrics_window_lock', { lock }),
  lyricsSavePos: () => uiCall<boolean>('lyrics_window_save_pos'),
  lyricsResize: (width: number) => uiCall<boolean>('lyrics_window_resize', { width }),
  /** 悬浮窗自己记住几何与锁定态（前端 store 读写已验证可靠） */
  lyricsRemember: (v: { x?: number; y?: number; width?: number; height?: number; locked?: boolean }) =>
    call<boolean>('storeSet', { key: 'lyricsWindow', value: v }),
  lyricsShow: (visible: boolean) => uiCall<boolean>('lyrics_window_show', { visible }),
  /** Windows 任务栏缩略图按钮（上一首/播放暂停/下一首）的状态同步 */
  taskbarSync: (playing: boolean, hasTrack: boolean) =>
    uiCall<boolean>('taskbar_sync', { playing, hasTrack }),
  /**
   * 把歌单清单推给托盘右键菜单。轻量模式下主窗口已经销毁、前端查不到任何东西，
   * 所以每个歌单的歌曲也一起带上，托盘点菜单项可以直接开播。
   */
  trayPlaylists: (items: { id: string; name: string; songs: unknown[] }[], quality: string, volume: number) =>
    uiCall<boolean>('tray_playlists', { items, quality, volume }),

  // ---- 轻量模式的 Rust 播放后端 ----
  litePlay: (items: unknown[], index: number, quality: string, volume: number, paused = false) =>
    uiCall<boolean>('lite_play', { items, index, quality, volume, paused }),
  liteVolume: (volume: number) => uiCall<boolean>('lite_volume', { volume }),
  liteToggle: () => uiCall<boolean>('lite_toggle'),
  liteNext: () => uiCall<boolean>('lite_next'),
  litePrev: () => uiCall<boolean>('lite_prev'),
  liteSeek: (position: number) => uiCall<boolean>('lite_seek', { position }),
  liteStop: () => uiCall<boolean>('lite_stop'),
  liteStatus: () =>
    uiCall<{
      playing: boolean
      loading: boolean
      index: number
      total: number
      name: string
      singer: string
      position: number
      duration: number
      error: string
    }>('lite_status'),
  liteQueue: <T>() => uiCall<T[]>('lite_queue'),
  /** 进入轻量模式：销毁主窗口（webview 进程随之退出） */
  liteEnter: () => uiCall<boolean>('lite_enter'),
  /** 最小化后自动进轻量的分钟数（0 = 关闭）；Rust 侧看门狗按这个走 */
  liteAuto: (minutes: number) => uiCall<boolean>('lite_auto_minutes', { minutes }),
  /** 退出轻量模式：重建主窗口 */
  lyricsOnlyEnter: () => uiCall<boolean>('lyrics_only_enter'),
  liteExit: () => uiCall<boolean>('lite_exit'),
}

/** Tiny in-memory cache for browse pages so going back is instant. */
const memo = new Map<string, { t: number; v: Promise<unknown> }>()
export function cached<T>(key: string, fn: () => Promise<T>, ttlMs = 10 * 60_000): Promise<T> {
  const hit = memo.get(key)
  if (hit && Date.now() - hit.t < ttlMs) return hit.v as Promise<T>
  const v = fn()
  memo.set(key, { t: Date.now(), v })
  v.catch(() => memo.delete(key))
  return v
}
