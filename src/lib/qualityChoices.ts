import { QUALITY_RANK, trackQualities } from './types'
import type { MusicInfo, Quality } from './types'
import { sourceQualityCaps } from '../stores/userapi'

export interface QualityChoice {
  q: Quality
  size: string | null
}

/** 元数据和音源都没说话时的兜底（和以前写死的四档一致） */
const FALLBACK: Quality[] = ['flac24bit', 'flac', '320k', '128k']

/**
 * 可供选择的音质档位 = 歌曲元数据里真实带的 ∪ 音源脚本声明支持的。
 *
 * 为什么不能只看元数据：搜索/歌单/排行榜带回来的 `qualitys` 经常是残缺的，QQ 尤其
 * 缺 master，于是「母带」在菜单里凭空消失，可后端其实照音源声明就能请求到。
 * 两边必须同一套口径，否则会出现「菜单里选不到、实际能放」。
 *
 * size 只用元数据给的真实值：元数据没这一档就是 null（界面留空），绝不估算。
 */
export function qualityChoices(info: MusicInfo | null | undefined): QualityChoice[] {
  const track = trackQualities(info?.meta)
  const caps = info?.source ? sourceQualityCaps(info.source) : []
  const set = new Set<Quality>(track.map(t => t.q))
  for (const q of caps) set.add(q)
  if (!set.size) for (const q of FALLBACK) set.add(q)
  const sizes = new Map(track.map(t => [t.q, t.size]))
  return QUALITY_RANK.filter(q => set.has(q)).map(q => ({ q, size: sizes.get(q) ?? null }))
}

/* ---------- 对外只显示五档：母带 / Hi-Res / 无损 / 高音质 / 标准 ----------
 * 内部认得的档位比这多（atmos、wav、ape、192k…），但徽标和菜单只给这五档，
 * 其余就近吸附。理由：真实档位太细，用户不需要在胶囊上分辨 hires 和 24bit。 */

export interface QualityTier {
  /** 代表档：请求就发它，后端自己往下退（Hi-Res 会先试 hires 再试 flac24bit） */
  q: Quality
  label: string
  /** 这一档族里元数据给的真实大小（第一个有值的），没有就是 null */
  size: string | null
}

const TIER_MEMBERS: { q: Quality; label: string; members: Quality[] }[] = [
  { q: 'master', label: '母带', members: ['master'] },
  { q: 'hires', label: 'Hi-Res', members: ['hires', 'flac24bit', 'atmos_plus', 'atmos'] },
  { q: 'flac', label: '无损', members: ['flac', 'wav', 'ape'] },
  { q: '320k', label: '高音质', members: ['320k'] },
  { q: '128k', label: '标准', members: ['128k'] },
]

/** 设置页/菜单能选的那五档（高到低） */
export const TIER_OPTIONS = TIER_MEMBERS.map(t => ({ q: t.q, label: t.label }))

/** 任意档位 → 它属于五档里的哪一档（192k/64k/ogg 这些都归「标准」）。 */
export function tierOf(q: string | null | undefined): Quality | null {
  if (!q) return null
  for (const t of TIER_MEMBERS) {
    if ((t.members as string[]).includes(q)) return t.q
  }
  // 320K 以下一律算「标准」（用户口径：之下的全部按 128 处理）
  if (q === '256k' || q === '192k' || q === 'ogg' || q === '64k') return '128k'
  return '128k'
}

/** 五档的显示名（母带 / Hi-Res / 无损 / 高音质 / 标准）。 */
export function tierLabel(q: string | null | undefined): string {
  const t = TIER_MEMBERS.find(x => x.q === tierOf(q))
  return t?.label ?? ''
}

/**
 * 菜单要列的档位：这首歌（或这个音源）真的有的那几档，按高到低排。
 * 成员里只要有任意一个存在，这一档就出现；大小取第一个有值的成员。
 */
export function qualityTiers(info: MusicInfo | null | undefined): QualityTier[] {
  const track = trackQualities(info?.meta)
  const caps = info?.source ? sourceQualityCaps(info.source) : []
  const have = new Set<string>([...track.map(t => t.q as string), ...(caps as string[])])
  const sizeOf = new Map(track.map(t => [t.q as string, t.size]))
  const out: QualityTier[] = []
  for (const t of TIER_MEMBERS) {
    const present = t.members.filter(m => have.has(m as string))
    if (!present.length) continue
    let size: string | null = null
    for (const m of present) {
      const s = sizeOf.get(m as string)
      if (s) {
        size = s
        break
      }
    }
    out.push({ q: t.q, label: t.label, size })
  }
  return out
}
