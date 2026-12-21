/**
 * 桌面歌词窗的本地时钟。
 *
 * 主窗口拥有 <audio>，只能靠事件把时间推过来——timeupdate 约 4Hz，硬追也追不上
 * 逐字时间轴（词的起止精度是几十毫秒），直接拿事件时间驱动就是"一格一格跳、
 * 和播放器歌词不同步"。这里改成：记住最近一次权威时间与它到达的时刻，两次推送
 * 之间用 performance.now() 自己往前推，60fps 都能拿到连续的时间；
 * 新时间到达时按漂移大小决定"硬对齐"还是"柔化拉一点"。
 */
export interface InterpClock {
  /** 插值出的当前播放位置（秒）。暂停时停在基准点。 */
  now(): number
  /** 灌入一次权威时间，返回内部采用的时钟值。 */
  sync(tSec: number, playing: boolean): number
  /** 切歌/停止时清空。 */
  reset(tSec?: number): void
}

export interface InterpClockOptions {
  /** 超过这个漂移（秒）就别磨了，直接对齐，否则会慢慢爬成错位 */
  hardSnap?: number
  /** 小漂移每次拉回的比例，0.25 就是四趟追上，听感上没有跳变 */
  ease?: number
  /** 注入时间源，测试用 */
  perf?: () => number
}

export function createInterpClock(opts: InterpClockOptions = {}): InterpClock {
  const hardSnap = opts.hardSnap ?? 0.09
  const ease = opts.ease ?? 0.25
  const perf = opts.perf ?? (() => performance.now())

  let baseTime = 0
  let baseAt = perf()
  let playing = false

  function now(): number {
    if (!playing) return baseTime
    const dt = (perf() - baseAt) / 1000
    return baseTime + (dt > 0 ? dt : 0)
  }

  return {
    now,
    sync(tSec, nextPlaying) {
      if (!Number.isFinite(tSec) || tSec < 0) return now()
      const cur = now()
      const drift = tSec - cur
      if (!nextPlaying || Math.abs(drift) > hardSnap) {
        baseTime = tSec
      } else {
        baseTime = cur + drift * ease
      }
      baseAt = perf()
      playing = nextPlaying
      return baseTime
    },
    reset(tSec = 0) {
      baseTime = tSec
      baseAt = perf()
    },
  }
}
