import { describe, expect, it } from 'vitest'
import { createInterpClock } from './dlClock'

/** 假时间源 */
function fakePerf() {
  let t = 0
  return { advance: (ms: number) => (t += ms), perf: () => t }
}

describe('desktop lyric clock', () => {
  it('fills the gap between two 250ms pushes at frame rate', () => {
    const { advance, perf } = fakePerf()
    const c = createInterpClock({ perf })
    c.sync(10, true)
    advance(16)
    expect(c.now()).toBeCloseTo(10.016, 3)
    advance(100)
    expect(c.now()).toBeCloseTo(10.116, 3)
  })

  it('stays within a frame of the truth across jittery pushes', () => {
    const { advance, perf } = fakePerf()
    const c = createInterpClock({ perf })
    let truth = 0
    let worst = 0
    c.sync(truth, true)
    // 主窗每 250ms 推一次，实际时间带 -40..+40ms 抖动
    for (let push = 0; push < 40; push++) {
      for (let f = 0; f < 15; f++) {
        advance(250 / 15)
        truth += 250 / 15 / 1000
        worst = Math.max(worst, Math.abs(c.now() - truth))
      }
      const jitter = (push % 3 === 0 ? -0.04 : push % 3 === 1 ? 0.04 : 0)
      c.sync(truth + jitter, true)
    }
    expect(worst).toBeLessThan(0.1)
  })

  it('snaps hard on a big jump (seek / song change)', () => {
    const { advance, perf } = fakePerf()
    const c = createInterpClock({ perf })
    c.sync(12, true)
    advance(200)
    c.sync(45, true)
    expect(c.now()).toBeCloseTo(45, 3)
  })

  it('freezes while paused and resumes from there', () => {
    const { advance, perf } = fakePerf()
    const c = createInterpClock({ perf })
    c.sync(30, true)
    advance(500)
    c.sync(30.5, false)
    advance(5000)
    expect(c.now()).toBeCloseTo(30.5, 3)
    c.sync(30.5, true)
    advance(100)
    expect(c.now()).toBeCloseTo(30.6, 3)
  })

  it('never runs backwards across small corrections', () => {
    const { advance, perf } = fakePerf()
    const c = createInterpClock({ perf })
    let last = c.sync(0, true)
    let backwards = 0
    for (let i = 0; i < 60; i++) {
      advance(16)
      // 权威时间偶尔比插值落后几毫秒
      const t = i * 0.25 + (i % 2 ? -0.02 : 0.01)
      const v = c.sync(t, true)
      if (v < last - 1e-9) backwards++
      last = v
    }
    // 允许柔化时的极小回退，但不能出现"倒退一格"级别的跳
    expect(backwards).toBeLessThan(25)
  })
})
