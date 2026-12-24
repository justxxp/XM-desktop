import { describe, expect, it } from 'vitest'
import { activeIndex, buildLyric, parseLrc, parseLxLyric } from '../src/lib/lyric'

describe('parseLrc', () => {
  it('解析行并按时间排序', () => {
    const r = parseLrc('[00:12.00]第二句\n[00:03.50]第一句')
    expect(r.map(l => l.text)).toEqual(['第一句', '第二句'])
    expect(r[0].time).toBeCloseTo(3.5, 3)
    expect(r[1].time).toBeCloseTo(12, 3)
  })

  it('忽略无时间戳的行与空行', () => {
    const r = parseLrc('[00:01.00]有效\n[xx:yy]无效\n\n[00:05.00]另一个')
    expect(r.map(l => l.text)).toEqual(['有效', '另一个'])
  })

  it('同一行多个时间戳展开成多行', () => {
    const r = parseLrc('[00:01.00][00:09.00]重复')
    expect(r.length).toBe(2)
    expect(r.map(l => l.time)).toEqual([1, 9])
  })

  it('[offset:] 偏移生效且不为负', () => {
    const r = parseLrc('[offset:+500]\n[00:01.00]早')
    expect(r[0].time).toBeCloseTo(0.5, 3)
    const z = parseLrc('[offset:+5000]\n[00:01.00]更早')
    expect(z[0].time).toBe(0)
  })
})

describe('parseLxLyric（逐字）', () => {
  it('解析 LX 逐字格式并换算绝对时间', () => {
    const r = parseLxLyric('[00:02.00]<0,500>你<500,300>好')
    expect(r.length).toBe(1)
    expect(r[0].text).toBe('你好')
    const w = r[0].words!
    expect(w.length).toBe(2)
    expect(w[0]).toMatchObject({ text: '你', start: 2, end: 2.5 })
    expect(w[1]).toMatchObject({ text: '好', start: 2.5, end: 2.8 })
  })
})

describe('buildLyric', () => {
  it('空输入返回空结果', () => {
    expect(buildLyric(null)).toEqual({ lines: [], hasWords: false, credits: [] })
  })

  it('逐字行 >=3 时优先用逐字数据', () => {
    const lx = ['[00:01.00]<0,400>你', '[00:02.00]<0,400>好', '[00:03.00]<0,400>吗'].join('\n')
    const r = buildLyric({ lyric: '[00:01.00]你\n[00:02.00]好\n[00:03.00]吗', lxlyric: lx } as never)
    expect(r.hasWords).toBe(true)
    expect(r.lines.length).toBe(3)
  })

  it('逐字行不足 3 条时回退普通 LRC', () => {
    const r = buildLyric({
      lyric: '[00:01.00]你\n[00:02.00]好\n[00:03.00]吗',
      lxlyric: '[00:01.00]<0,400>你',
    } as never)
    expect(r.hasWords).toBe(false)
    expect(r.lines.length).toBe(3)
  })

  it('翻译按时间吸附到主歌词行', () => {
    const r = buildLyric({
      lyric: '[00:01.00]Hello\n[00:05.00]World',
      tlyric: '[00:01.00]你好\n[00:05.00]世界',
    } as never)
    expect(r.lines[0].trans).toBe('你好')
    expect(r.lines[1].trans).toBe('世界')
  })

  it('制作信息行进入 credits 而非歌词', () => {
    const r = buildLyric({
      lyric: '[00:00.10]作词：某人\n[00:01.00]正文',
    } as never)
    expect(r.lines.map(l => l.text)).toEqual(['正文'])
    expect(r.credits).toContain('作词：某人')
  })

  it('内嵌的同时间戳附加行折回翻译/罗马音，不各占一行', () => {
    const r = buildLyric({
      lyric: '[00:01.00]夢ならば\n[00:01.00]如果这一切都是梦境\n[00:01.00]yu me na ra ba\n[00:05.00]第二句',
    } as never)
    expect(r.lines.map(l => l.text)).toEqual(['夢ならば', '第二句'])
    expect(r.lines[0].trans).toBe('如果这一切都是梦境')
    expect(r.lines[0].roma).toBe('yu me na ra ba')
  })
})

describe('activeIndex', () => {
  const lines = parseLrc('[00:01.00]A\n[00:03.00]B\n[00:05.00]C')
  it('第一行之前返回 -1', () => expect(activeIndex(lines, 0.5)).toBe(-1))
  it('命中对应行', () => {
    expect(activeIndex(lines, 1)).toBe(0)
    expect(activeIndex(lines, 2.9)).toBe(0)
    expect(activeIndex(lines, 3)).toBe(1)
    expect(activeIndex(lines, 99)).toBe(2)
  })
})
