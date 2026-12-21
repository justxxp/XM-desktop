import { api } from './api'
import type { MusicInfo, SearchResult, Source } from './types'
import { SOURCES } from './types'
import { parseInterval } from './format'
import { userApiState } from '../stores/userapi'

// Which platforms actually yield a link here. Region blocks differ per user (from
// one network every Kuwo link was refused while QQ worked), so a fixed order
// cannot be right for everyone; search and fallback follow what has worked.
const HEALTH_KEY = 'lx.platformHealth'
const health: Partial<Record<Source, { ok: number; fail: number }>> = (() => {
  try {
    return JSON.parse(localStorage.getItem(HEALTH_KEY) || '{}')
  } catch {
    return {}
  }
})()

/** Records whether a playable link could be had for a song on `source`. */
export function notePlayable(source: Source, ok: boolean) {
  const h = (health[source] ??= { ok: 0, fail: 0 })
  // Halve old counts as they grow, so a platform that recovers moves back up.
  if (h.ok + h.fail >= 20) {
    h.ok /= 2
    h.fail /= 2
  }
  if (ok) h.ok++
  else h.fail++
  try {
    localStorage.setItem(HEALTH_KEY, JSON.stringify(health))
  } catch {
    /* only an ordering hint */
  }
}

function healthScore(s: Source): number {
  const h = health[s]
  return h ? (h.ok + 1) / (h.ok + h.fail + 2) : 0.5
}

/** Platforms the active custom source can resolve, most likely to play first. */
export function playableSources(): Source[] {
  const caps = userApiState.status.sources?.sources
  const supported = caps ? SOURCES.filter(s => caps[s]?.actions.includes('musicUrl')) : []
  const have = supported.length ? supported : [...SOURCES]
  const prefer: Source[] = ['kw', 'wy', 'kg', 'mg', 'tx']
  const base = [...prefer.filter(s => have.includes(s)), ...have.filter(s => !prefer.includes(s))]
  // Stable sort: with no history yet the default order stands.
  return base.sort((a, b) => healthScore(b) - healthScore(a))
}

/** `list` with the platforms most likely to play first. */
export function byPlayable(list: MusicInfo[], prefer = playableSources()): MusicInfo[] {
  return list.slice().sort((a, b) => sourceRank(a.source, prefer) - sourceRank(b.source, prefer))
}

// Bracketed parts stay in the key: "富士山下 (DJ 阿树版)" is a different recording,
// and playing it in place of the original is worse than not playing.
function norm(s: string): string {
  return s
    .toLowerCase()
    .replace(/[\s·・\-_/.,，。!！?？'"()（）[\]【】]+/g, '')
}

/** Same song by name and singer, and (when both are known) within 5 s in length. */
export function sameRecording(a: MusicInfo, b: MusicInfo): boolean {
  if (songKey(a) !== songKey(b)) return false
  const da = parseInterval(a.interval)
  const db = parseInterval(b.interval)
  return !da || !db || Math.abs(da - db) <= 5
}

/** Backups for `song` from `candidates`: other copies of the same recording,
 *  at most one per platform, the platforms most likely to play first. */
export function pickAlts(song: MusicInfo, candidates: MusicInfo[], prefer = playableSources()): MusicInfo[] {
  const seen = new Set<string>([song.id])
  const platforms = new Set<Source>()
  const out: MusicInfo[] = []
  for (const c of byPlayable(candidates, prefer)) {
    if (seen.has(c.id) || platforms.has(c.source) || !sameRecording(song, c)) continue
    seen.add(c.id)
    platforms.add(c.source)
    out.push({ ...c, alts: undefined })
  }
  return out.slice(0, 4)
}

export function songKey(s: MusicInfo): string {
  return `${norm(s.name)}\t${norm(s.singer)}`
}

function sourceRank(s: Source, prefer: Source[]): number {
  const i = prefer.indexOf(s)
  return i < 0 ? 100 + SOURCES.indexOf(s) : i
}

function better(a: MusicInfo, b: MusicInfo, prefer: Source[]): boolean {
  const ra = sourceRank(a.source, prefer)
  const rb = sourceRank(b.source, prefer)
  if (ra !== rb) return ra < rb
  return (a.meta.qualitys?.length ?? 0) > (b.meta.qualitys?.length ?? 0)
}

function interleave<T>(lists: T[][]): T[] {
  const out: T[] = []
  const max = Math.max(0, ...lists.map(l => l.length))
  for (let i = 0; i < max; i++) {
    for (const list of lists) {
      const item = list[i]
      if (item !== undefined) out.push(item)
    }
  }
  return out
}

function withAlts(keep: MusicInfo, drop: MusicInfo, prefer: Source[]): MusicInfo {
  const extra = pickAlts(keep, [drop, ...(drop.alts ?? []), ...(keep.alts ?? [])], prefer)
  return { ...keep, alts: extra.length ? extra : undefined }
}

/** One copy per recording; keep the platform most likely to play, plus backups. */
export function mergeSongs(lists: MusicInfo[][], prefer = playableSources()): MusicInfo[] {
  const merged: MusicInfo[] = []
  for (const s of interleave(lists)) {
    const i = merged.findIndex(m => sameRecording(m, s))
    if (i < 0) merged.push(s)
    else merged[i] = better(s, merged[i], prefer) ? withAlts(s, merged[i], prefer) : withAlts(merged[i], s, prefer)
  }
  return merged
}

export function uniqueStrings(lists: string[][]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const s of interleave(lists)) {
    const k = s.trim()
    if (!k || seen.has(k)) continue
    seen.add(k)
    out.push(k)
  }
  return out
}

export async function searchAll(
  keyword: string,
  page = 1,
  limit = 30,
  /** 只在指定平台搜（搜索页的平台按钮）；不传 = 全平台并发 */
  only?: Source,
): Promise<{ list: MusicInfo[]; allPage: number; total: number }> {
  const srcs: Source[] = only ? [only] : SOURCES
  const settled = await Promise.allSettled(srcs.map(s => api.search(s, keyword, page, limit)))
  const ok: SearchResult[] = []
  for (const r of settled) {
    if (r.status === 'fulfilled') ok.push(r.value)
  }
  if (!ok.length) {
    const err = settled.find(r => r.status === 'rejected') as PromiseRejectedResult | undefined
    throw err?.reason instanceof Error ? err.reason : new Error('搜索失败')
  }
  return {
    list: mergeSongs(ok.map(r => r.list)),
    allPage: Math.max(1, ...ok.map(r => r.allPage || 1)),
    total: Math.max(0, ...ok.map(r => r.total || 0)),
  }
}

export async function tipSearchAll(keyword: string): Promise<string[]> {
  const settled = await Promise.allSettled(SOURCES.map(s => api.tipSearch(s, keyword)))
  const lists = settled.filter((r): r is PromiseFulfilledResult<string[]> => r.status === 'fulfilled').map(r => r.value)
  return uniqueStrings(lists).slice(0, 8)
}

export async function hotSearchAll(): Promise<string[]> {
  const settled = await Promise.allSettled(SOURCES.map(s => api.hotSearch(s)))
  const lists = settled.filter((r): r is PromiseFulfilledResult<string[]> => r.status === 'fulfilled').map(r => r.value)
  return uniqueStrings(lists).slice(0, 30)
}
