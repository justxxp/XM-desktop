// Mirrors crates/lx-core/src/models.rs (LX Music v2 shapes).
export type Source = 'kw' | 'kg' | 'tx' | 'wy' | 'mg'
// 前四个是洛雪脚本的约定档位；后面几个是扩展档位（CyShineMusic 那套），
// 只有当音源脚本 `init` 里真的声明了它们时才会出现。
export type Quality =
  | 'master'
  | 'atmos_plus'
  | 'atmos'
  | 'hires'
  | 'flac24bit'
  | 'flac'
  | 'wav'
  | 'ape'
  | '320k'
  | '192k'
  | '128k'

/** 音质从高到低（和 CY 的 kQualityRank 一致）。 */
export const QUALITY_RANK: Quality[] = [
  'master', 'atmos_plus', 'atmos', 'hires', 'flac24bit', 'wav', 'ape', 'flac', '320k', '192k', '128k',
]

export interface QualityInfo { type: Quality; size: string | null; hash?: string }

export interface MusicMeta {
  songId: string
  albumName: string
  picUrl?: string | null
  qualitys: QualityInfo[]
  _qualitys: Partial<Record<Quality, { size: string | null; hash?: string }>>
  albumId?: string
  hash?: string
  albumAudioId?: string
  strMediaMid?: string
  id?: number
  albumMid?: string
  copyrightId?: string
  lrcUrl?: string
  mrcUrl?: string
  trcUrl?: string
  /** 本地文件：绝对路径（仅 source === 'local' 的曲目会有） */
  localPath?: string
}

export interface MusicInfo {
  id: string
  name: string
  singer: string
  source: Source
  interval: string | null
  meta: MusicMeta
  /** Other platforms' copies of the same song, used if this one will not play. */
  alts?: MusicInfo[]
}

export interface SearchResult { list: MusicInfo[]; allPage: number; total: number; limit: number; source: Source }
export interface LyricInfo { lyric: string; tlyric?: string | null; rlyric?: string | null; lxlyric?: string | null }
export interface BoardItem { id: string; name: string; bangid: string; pic?: string | null }
export interface BoardListResult { list: MusicInfo[]; total: number; limit: number; page: number; source: Source }
export interface SongListSort { id: string; name: string }
export interface Tag { id: string; name: string }
export interface TagsResult { hotTag: Tag[]; tags: { name: string; list: Tag[] }[]; source: Source }
export interface SongListItem {
  id: string; name: string; img: string; author: string; playCount: string
  desc?: string | null; total?: number | null; time?: string | null; source: Source
}
export interface SongListPage { list: SongListItem[]; total: number; page: number; limit: number; source: Source }
export interface SongListDetail {
  list: MusicInfo[]; page: number; limit: number; total: number; source: Source
  info: { name: string; img: string; desc?: string | null; author: string; playCount: string }
}

/** 目录搜索结果：艺人 / 专辑 / 歌单（后端 catalogSearch） */
export type CatalogKind = 'artist' | 'album' | 'playlist'
export interface CatalogItem {
  id: string
  name: string
  kind: CatalogKind
  source: Source
  cover?: string | null
  creator?: string | null
  count?: number | null
  subtitle: string
}
export interface CatalogResult { list: CatalogItem[]; total: number; allPage: number }

export interface UserApiInfo { id: string; name: string; description: string; version: string; author: string; homepage: string }
export interface ScriptStatus {
  id: string
  status: 'none' | 'ok' | 'error' | string
  /** 开关状态：关掉的源不加载 runtime，也不参与取链 */
  enabled?: boolean
  message: string | null
  ok: number
  fail: number
}
export interface InitSources {
  sources: Partial<Record<Source | 'local', { type: string; actions: string[]; qualitys: Quality[] }>>
}

export interface UserApiStatus {
  activeId: string | null
  status: 'none' | 'loading' | 'ok' | 'error'
  message: string | null
  sources: InitSources | null
  /** 已加载脚本各自的能力表（id → init），供设置页逐行展开 */
  allSources?: Record<string, InitSources>
  alert: { log: string; updateUrl?: string | null } | null
  logs: { level: string; message: string }[]
  scripts: ScriptStatus[]
}

export interface UserList { id: string; name: string; createdAt: number; list: MusicInfo[] }

export const SOURCE_NAMES: Record<Source, string> = {
  kw: '酷我', kg: '酷狗', tx: 'QQ音乐', wy: '网易云', mg: '咪咕',
}
export const SOURCES: Source[] = ['kw', 'kg', 'tx', 'wy', 'mg']
export const QUALITY_NAMES: Record<Quality, string> = {
  master: '母带', atmos_plus: '全景声 Plus', atmos: '全景声', hires: 'Hi-Res',
  flac24bit: 'Hi-Res 24bit', flac: '无损 FLAC', wav: 'WAV', ape: 'APE',
  '320k': '高品质 320k', '192k': '192k', '128k': '标准 128k',
}

/** 一首歌真实带了哪些档位、各自多大（平台给的，没有就不显示）。 */
export function trackQualities(meta: MusicMeta | null | undefined): { q: Quality; size: string | null }[] {
  if (!meta) return []
  const seen = new Set<string>()
  const out: { q: Quality; size: string | null }[] = []
  for (const it of meta.qualitys ?? []) {
    const q = it.type as Quality
    if (seen.has(q) || !QUALITY_RANK.includes(q)) continue
    seen.add(q)
    out.push({ q, size: (it.size ?? meta._qualitys?.[q]?.size ?? null) || null })
  }
  return out.sort((a, b) => QUALITY_RANK.indexOf(a.q) - QUALITY_RANK.indexOf(b.q))
}

export type DownloadState = 'pending' | 'running' | 'done' | 'failed'

/** One row in the downloads page; mirrors crates/lx-service/src/download.rs. */
export interface DownloadJob {
  id: string
  songId: string
  name: string
  singer: string
  album: string
  source: Source
  quality: Quality
  /** 实际下到的音质（源返回的），有就优先显示它，而不是当初选的 */
  actualQuality?: string
  state: DownloadState
  total: number
  done: number
  path?: string
  error?: string
  created: number
  ext: string
  pic?: string | null
  song?: MusicInfo
}

export interface DownloadList {
  jobs: DownloadJob[]
  dir: string
  bytes: number
  done: number
  active: number
  pace?: DownloadPace
  paused?: boolean
}

/** How hard the queue leans on the source. `real` mimics playback speed. */
export type DownloadPace = 'fast' | 'gentle' | 'real'

/** 文件命名模板，对齐官方桌面版的三种格式 */
export type DownloadFileName = 'title-artist' | 'artist-title' | 'title'

export interface DownloadSettings {
  dir: string
  pace: DownloadPace
  concurrency?: number
  /** 并行下载数（1..=6），对齐官方「并行数」设置 */
  parallel?: number
  fileName?: DownloadFileName
  /** 下载目录已有同名同格式文件时跳过下载（官方默认开启） */
  skipExisting?: boolean
}