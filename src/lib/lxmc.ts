/**
 * 洛雪（lx-music）歌单交换格式 `.lxmc` 的读写。
 *
 * 格式来源（照着官方实现抄的，不是猜的）：
 * - lx-music-desktop `src/common/utils/nodejs.ts:148` `saveLxConfigFile()`：
 *   文件内容 = gzip(JSON.stringify(data))，以二进制写入，后缀 `.lxmc`；
 *   读取 `readLxConfigFile()` 反过来 gunzip + JSON.parse，且 `.json` 直接当明文 JSON 读。
 * - `src/renderer/views/List/MyList/useShare.ts:26` 的导出结构：
 *   `{ type: 'playListPart_v2', data: { ...listInfo, list: MusicInfo[] } }`
 *   （v1 老文件是 `type: 'playListPart'`，官方导入两种都认，这里同样两种都接受）
 * - `MusicInfo` 字段与洛雪一致：`{ id, name, singer, source, interval, meta }`，
 *   meta 里 `songId / albumName / picUrl / qualitys / _qualitys ...`；
 *   本地曲目在洛雪是 `meta.filePath + meta.ext`，本项目是 `meta.localPath`，导入导出时互相补。
 *
 * gzip 用浏览器的 CompressionStream（Chromium 80+ 起有，WebView2 也支持）；
 * 万一环境不支持，导出会退化成 `.json`（洛雪同样能导入明文 json）。
 */
import { api, isTauri } from './api'
import type { MusicInfo } from './types'

export interface LxmcPart {
  type: 'playListPart_v2' | 'playListPart'
  data: {
    id?: string
    name: string
    source?: string
    sourceListId?: string
    locationUpdateTime?: number | null
    createdAt?: number
    list: MusicInfo[]
  }
}

const GZIP_SUPPORTED = typeof CompressionStream !== 'undefined'
const GUNZIP_SUPPORTED = typeof DecompressionStream !== 'undefined'

function safeFileName(name: string) {
  return (name || 'playlist').replace(/[\\/:*?"<>|\r\n]/g, '_').trim().slice(0, 80) || 'playlist'
}

async function gzip(text: string): Promise<ArrayBuffer> {
  const stream = new Blob([text]).stream().pipeThrough(new CompressionStream('gzip'))
  return await new Response(stream).arrayBuffer()
}

async function gunzip(buf: ArrayBuffer): Promise<string> {
  const stream = new Blob([buf]).stream().pipeThrough(new DecompressionStream('gzip'))
  return await new Response(stream).text()
}

function isGzip(buf: Uint8Array) {
  return buf.length > 2 && buf[0] === 0x1f && buf[1] === 0x8b
}

/** 导出前把本地曲目补成洛雪认的 filePath/ext，顺便去掉只在运行时才有意义的字段 */
function toPortable(song: MusicInfo): MusicInfo {
  const meta: Record<string, unknown> = { ...song.meta }
  if (String(song.source) === 'local') {
    const path = String(meta.localPath ?? '')
    meta.filePath = path
    const ext = /\.([a-zA-Z0-9]+)$/.exec(path)?.[1]
    if (ext) meta.ext = ext.toLowerCase()
    // localPath 是本项目自己的字段，洛雪不认，留着也不影响它读 filePath
  }
  return {
    id: song.id,
    name: song.name,
    singer: song.singer,
    source: song.source,
    interval: song.interval,
    meta: meta as unknown as MusicInfo['meta'],
  }
}

/**
 * 导出歌单：`{ type: 'playListPart_v2', data: { name, list } }` → gzip → 下载 `.lxmc`
 * 返回实际使用的后缀，方便调用方提示。
 */
export interface ExportResult {
  ext: 'lxmc' | 'json'
  /** 桌面端：用户选定的绝对路径（能直接告诉用户存哪了） */
  path?: string
  /** 用户取消了保存框 */
  canceled?: boolean
}

export async function exportPlaylist(name: string, songs: MusicInfo[], listId?: string): Promise<ExportResult> {
  const payload: LxmcPart = {
    type: 'playListPart_v2',
    data: {
      id: listId,
      name: name || '未命名歌单',
      createdAt: Date.now(),
      list: songs.map(toPortable),
    },
  }
  const text = JSON.stringify(payload)
  const base = `lx_list_part_${safeFileName(name)}`
  let blob: Blob
  let ext: 'lxmc' | 'json' = 'lxmc'
  if (GZIP_SUPPORTED) {
    blob = new Blob([await gzip(text)], { type: 'application/octet-stream' })
  } else {
    blob = new Blob([text], { type: 'application/json' })
    ext = 'json'
  }
  // 桌面端走系统保存框：用户自己选位置，函数拿得到绝对路径，能直接提示「已保存到 …」。
  // 浏览器预览没有这套东西，退回 <a download>（位置由浏览器决定）。
  if (isTauri) {
    const bytes = new Uint8Array(await blob.arrayBuffer())
    const path = await api.saveBytes(`${base}.${ext}`, bytes, ext === 'lxmc' ? '洛雪歌单 (lxmc)' : '歌单 (json)', ext)
    return path ? { ext, path } : { ext, canceled: true }
  }
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = `${base}.${ext}`
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 4000)
  return { ext }
}

export interface ImportedPlaylist {
  name: string
  list: MusicInfo[]
}

/**
 * 导入歌单：支持 `.lxmc`（gzip）与 `.json`（明文）。
 * 只认 `playListPart_v2` / `playListPart` 两种 type，其余（比如整包备份）抛错交给调用方提示。
 */
export async function importPlaylist(file: File): Promise<ImportedPlaylist> {
  const raw = new Uint8Array(await file.arrayBuffer())
  let text: string
  if (isGzip(raw)) {
    if (!GUNZIP_SUPPORTED) throw new Error('当前环境不支持解压 .lxmc，请导入 .json 版本')
    text = await gunzip(raw.buffer as ArrayBuffer)
  } else {
    text = new TextDecoder('utf-8').decode(raw)
  }
  let data: any
  try {
    data = JSON.parse(text)
  } catch {
    throw new Error('文件不是有效的歌单（JSON 解析失败）')
  }
  // 官方曾经出现过「序列化两次」的历史数据，这里跟着兜一下
  if (typeof data === 'string') {
    try {
      data = JSON.parse(data)
    } catch {
      /* ignore */
    }
  }
  if (data?.type !== 'playListPart_v2' && data?.type !== 'playListPart') {
    throw new Error(`不是歌单文件（type = ${String(data?.type ?? '未知')}）`)
  }
  const part = data.data ?? {}
  const list: MusicInfo[] = (Array.isArray(part.list) ? part.list : [])
    .filter((s: any) => s && s.id && s.name)
    .map((s: any) => {
      const meta = { ...(s.meta ?? {}) }
      if (String(s.source) === 'local') {
        if (!meta.localPath && meta.filePath) meta.localPath = meta.filePath
      }
      return {
        id: String(s.id),
        name: String(s.name),
        singer: String(s.singer ?? ''),
        source: s.source,
        interval: s.interval ?? null,
        meta,
      } as MusicInfo
    })
  const seen = new Set<string>()
  const dedup = list.filter(s => (seen.has(s.id) ? false : (seen.add(s.id), true)))
  return { name: String(part.name || file.name.replace(/\.(lxmc|json)$/i, '') || '导入的歌单'), list: dedup }
}
