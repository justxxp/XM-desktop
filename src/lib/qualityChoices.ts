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
