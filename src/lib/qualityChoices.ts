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

/* ---------- 不合并：界面按真实档位列 ----------
 * 曾经把内部档位吸附成「母带 / Hi-Res / 无损 / 高音质 / 标准」五档，但合并之后
 * 下载起点会被顶到族里最高那档（要 Hi-Res 实际先试全景声 Plus），最后落盘的不一定是
 * 用户点的那一档。现在一律按真实档位：母带 / 全景声 Plus / 全景声 / Hi-Res / 24bit /
 * WAV / APE / 无损 / 320K / 192K / 128K，徽标也只显示探测到的真实档位。 */

/** 真实档位的短名（胶囊徽标、菜单、设置页共用一套，避免三处各写一份） */
export const QUALITY_LABEL: Record<string, string> = {
  master: '母带',
  atmos_plus: '全景声+',
  atmos: '全景声',
  hires: 'Hi-Res',
  flac24bit: '24bit',
  wav: 'WAV',
  ape: 'APE',
  flac: '无损',
  '320k': '320K',
  '192k': '192K',
  '128k': '128K',
}

export interface QualityTier {
  /** 就是这一档本身：请求什么就发什么，不再上探到族内最高档 */
  q: Quality
  label: string
  /** 元数据/音源给的真实大小，没有就是 null */
  size: string | null
}

/** 任意档位 → 它自己的显示名（不再吸附到五档）。 */
export function tierLabel(q: string | null | undefined): string {
  if (!q) return ''
  return QUALITY_LABEL[q] ?? q.toUpperCase()
}

/** 兼容旧调用点：现在就是「原样返回真实档位」，不再归到某一档族。 */
export function tierOf(q: string | null | undefined): Quality | null {
  return q ? (q as Quality) : null
}

/** 菜单要列的档位：这首歌（或这个音源）真有的那些，按高到低，每档带真实大小。 */
export function qualityTiers(info: MusicInfo | null | undefined): QualityTier[] {
  return qualityChoices(info).map(({ q, size }) => ({ q, label: tierLabel(q), size }))
}

/** 设置页「下载默认音质」能选的就是全部真实档位（高到低）。 */
export const TIER_OPTIONS = QUALITY_RANK.map(q => ({ q, label: tierLabel(q) }))
