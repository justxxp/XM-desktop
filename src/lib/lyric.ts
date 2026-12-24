import type { LyricInfo } from './types'

export interface Word { text: string; start: number; end: number } // seconds, absolute
export interface LyricLine {
  time: number // seconds
  text: string
  words?: Word[]
  trans?: string
  roma?: string
}

const TIME_RX = /\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]/g
const HEAD_TS_RX = /^\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]/
/** 行首「毫秒对」：QRC / KRC / yrc 都是 `[startMs,durMs]`，这里的 start 是**绝对**时间 */
const HEAD_MS_RX = /^\[(\d+),(\d+)\]/
/** 行内逐字段（公认的 Enhanced LRC / LRC A2）：`<mm:ss.xx>字`，时间是**绝对**的 */
const A2_SEG_RX = /<(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?>/g
/** 行内逐字段：`<a,b[,x]>字` 或 `(a,b[,x])字`（LX / QRC / KRC / yrc 通用） */
const WORD_SEG_RX = /[<(](-?\d+),(\d+)(?:,-?\d+)?[>)]/g
/** 剥掉任何残留的时间标签，保证漏网格式也不会把时间戳当歌词显示 */
const STRIP_MS = /[<(]-?\d+,\d+(?:,-?\d+)?[>)]/g
const STRIP_TS = /\[\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?\]/g
const STRIP_A2 = /<\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?>/g
const OFFSET_RX = /\[offset:\s*([+-]?\d+)\]/i
// "Role: name" lines (作词：…, 录音工程：…, OP: …). Short label, then a colon.
const CREDIT_RX = /^[\p{L}\p{N} .&/·'’()（）_-]{1,16}\s*[：:]\s*\S/u

function toSec(m: string, s: string, f?: string): number {
  const frac = f ? Number(f) / 10 ** f.length : 0
  return Number(m) * 60 + Number(s) + frac
}

/** Plain LRC -> sorted lines. Supports several timestamps per line and [offset:]. */
export function parseLrc(text?: string | null): LyricLine[] {
  if (!text) return []
  const offset = Number(OFFSET_RX.exec(text)?.[1] ?? 0) / 1000
  const out: LyricLine[] = []
  for (const raw of text.split(/\r?\n/)) {
    TIME_RX.lastIndex = 0
    const times: number[] = []
    let m: RegExpExecArray | null
    let last = 0
    while ((m = TIME_RX.exec(raw))) {
      if (m.index !== last) break
      times.push(toSec(m[1], m[2], m[3]) - offset)
      last = TIME_RX.lastIndex
    }
    if (!times.length) continue
    // 逐字歌词漏到这条路径时（本地文件常整段塞进 lyric），至少别把 <1234,5678> 当正文
    const content = raw.slice(last).replace(STRIP_MS, '').replace(STRIP_A2, '').replace(STRIP_TS, '').trim()
    for (const t of times) out.push({ time: Math.max(0, t), text: content })
  }
  out.sort((a, b) => a.time - b.time)
  return out
}

/** 逐字行解析：LX / QRC / KRC / yrc / 增强 LRC 五种写法。

    两种行首时间戳决定了行内时间的语义：
    · `[mm:ss.xxx]`（LX、增强 LRC）——行内的 `<off,dur>` 是**相对行首的毫秒偏移**；
    · `[startMs,durMs]`（QRC/KRC/yrc）——行内 `(t,dur)` 的 t 是**绝对毫秒**，
      而且第一个字没有标签，时间就是行首那个 start。
    之前只实现了一半（当作常数偏移、且丢掉行首那个字），本地逐字歌词才会显示成时间串。 */
function parseWordLine(raw: string): LyricLine | null {
  const ms = HEAD_MS_RX.exec(raw)
  const ts = ms ? null : HEAD_TS_RX.exec(raw)
  let base = 0
  let headDur = 0
  let body = ''
  if (ms) {
    base = Number(ms[1]) / 1000
    headDur = Number(ms[2]) / 1000
    body = raw.slice(ms[0].length)
  } else if (ts) {
    base = toSec(ts[1], ts[2], ts[3])
    body = raw.slice(ts[0].length)
  } else return null
  const absolute = !!ms // QRC 系：行内是绝对毫秒；LX 系：相对行首

  // ---- 1) `<a,b>字` / `(a,b)字` 段 ----
  const marks: { at: number; t: number; dur: number; len: number }[] = []
  WORD_SEG_RX.lastIndex = 0
  let m: RegExpExecArray | null
  while ((m = WORD_SEG_RX.exec(body))) {
    marks.push({ at: m.index, t: Number(m[1]), dur: Number(m[2]) / 1000, len: m[0].length })
  }
  if (marks.length) {
    const words: Word[] = []
    const push = (text: string, start: number, end: number) => {
      if (!text) return
      words.push({ text, start, end: Math.max(end, start + 0.04) })
    }
    const abs = (t: number) => (absolute ? t / 1000 : base + t / 1000)
    // 标签在前（LX `<off,dur>字`、yrc `(t,dur)字`）还是文字在前（QRC/KRC `字(t,dur)`）
    const tagFirst = /^[<(]-?\d+,\d+/.test(body)
    if (tagFirst) {
      for (let i = 0; i < marks.length; i++) {
        const k = marks[i]
        const from = k.at + k.len
        const text = body.slice(from, i + 1 < marks.length ? marks[i + 1].at : body.length)
        const start = abs(k.t)
        push(text, start, start + k.dur)
      }
    } else {
      // QRC / KRC：每个标签属于它**前面**那段文字，行首那段的 start 就是行首标签的 start
      let prev = 0
      for (let i = 0; i < marks.length; i++) {
        const k = marks[i]
        const text = body.slice(prev, k.at)
        const start = i === 0 ? base : abs(k.t)
        push(text, start, start + k.dur)
        prev = k.at + k.len
      }
      const tail = body.slice(prev)
      if (tail) {
        const last = words[words.length - 1]
        push(tail, last ? last.end : base + headDur, (last ? last.end : base + headDur) + 0.3)
      }
    }
    if (words.length) {
      const first = words[0].start
      return { time: first, text: words.map(w => w.text).join('').trim(), words }
    }
  }

  // ---- 1b) Enhanced LRC / LRC A2：`<mm:ss.xx>字`，行内时间**绝对** ----
  if (!marks.length) {
    A2_SEG_RX.lastIndex = 0
    const a2: { at: number; t: number; len: number }[] = []
    let am: RegExpExecArray | null
    while ((am = A2_SEG_RX.exec(body))) a2.push({ at: am.index, t: toSec(am[1], am[2], am[3]), len: am[0].length })
    if (a2.length) {
      const words: Word[] = []
      for (let i = 0; i < a2.length; i++) {
        const cur = a2[i]
        const text = body.slice(cur.at + cur.len, i + 1 < a2.length ? a2[i + 1].at : body.length)
        if (!text.trim()) continue
        const end = i + 1 < a2.length ? a2[i + 1].t : cur.t + 0.4
        words.push({ text, start: cur.t, end: Math.max(end, cur.t + 0.04) })
      }
      if (words.length >= 2) {
        return { time: words[0].start, text: words.map(w => w.text).join('').trim(), words }
      }
    }
  }

  // ---- 2) 增强 LRC：`[mm:ss.xx]字[mm:ss.xx]字`（行内再带时间戳）----
  TIME_RX.lastIndex = 0
  const inline: { at: number; t: number; len: number }[] = []
  let tm: RegExpExecArray | null
  while ((tm = TIME_RX.exec(body))) inline.push({ at: tm.index, t: toSec(tm[1], tm[2], tm[3]), len: tm[0].length })
  // 只有一个行内时间戳且就在开头 = 普通行的第二个时间戳（多时间戳 LRC），不是逐字
  if (inline.length >= 2 || (inline.length === 1 && inline[0].at > 0)) {
    const words: Word[] = []
    const push = (text: string, start: number, end: number) => {
      if (!text) return
      words.push({ text, start, end: Math.max(end, start + 0.04) })
    }
    if (inline[0].at > 0) push(body.slice(0, inline[0].at), base, inline[0].t)
    for (let i = 0; i < inline.length; i++) {
      const cur = inline[i]
      const from = cur.at + cur.len
      const text = body.slice(from, i + 1 < inline.length ? inline[i + 1].at : body.length)
      const next = i + 1 < inline.length ? inline[i + 1].t : cur.t + 0.4
      push(text, cur.t, next)
    }
    if (words.length >= 2) {
      return { time: words[0].start, text: words.map(w => w.text).join('').trim(), words }
    }
  }
  return null
}

/** 逐字解析：逐字行带 words，其余行走普通 LRC 口径（同一份文件里两种行混排也能用）。 */
export function parseLxLyric(text?: string | null): LyricLine[] {
  if (!text) return []
  const out: LyricLine[] = []
  const rest: string[] = []
  for (const raw of text.split(/\r?\n/)) {
    if (!raw.trim()) continue
    const line = parseWordLine(raw)
    if (line) out.push(line)
    else rest.push(raw)
  }
  if (rest.length) out.push(...parseLrc(rest.join('\n')))
  out.sort((a, b) => a.time - b.time)
  return out
}

/** 同一时间戳的多行（下载时内嵌进文件的翻译/罗马音）收成主行的 trans/roma。
    LRC 家族就是靠「同时间戳的附加行」携带翻译，直接当歌词行显示会一句变三行。 */
function foldExtras(lines: LyricLine[]): LyricLine[] {
  const out: LyricLine[] = []
  for (const l of lines) {
    const prev = out[out.length - 1]
    const same =
      prev && Math.abs(prev.time - l.time) <= 0.02 && !!l.text && !!prev.text && l.text !== prev.text
    if (same) {
      if (!prev.trans) prev.trans = l.text
      else if (!prev.roma) prev.roma = l.text
      continue
    }
    out.push(l)
  }
  return out
}

/** Builds display lines: per-word when available, with translation/romaji attached by time. */
export function buildLyric(info: LyricInfo | null | undefined): { lines: LyricLine[]; hasWords: boolean; credits: string[] } {
  if (!info) return { lines: [], hasWords: false, credits: [] }
  // 在线：逐字在 lxlyric；本地歌：整份歌词文件都塞在 lyric 里，也要能认出逐字
  const countWords = (ls: LyricLine[]) => ls.filter(l => (l.words?.length ?? 0) > 0).length
  const fromLx = parseLxLyric(info.lxlyric)
  const fromLyric = countWords(fromLx) >= 2 ? fromLx : parseLxLyric(info.lyric)
  const useWords = countWords(fromLx) >= 2 || countWords(fromLyric) >= 2
  let lines = useWords ? (countWords(fromLx) >= 2 ? fromLx : fromLyric) : parseLrc(info.lyric)
  // 本地文件：翻译/罗马音是嵌在歌词正文里的同时间戳附加行，先折回主行再往下载特效走
  if (!info.tlyric && !info.rlyric) lines = foldExtras(lines)
  const hasWords = useWords
  const attach = (extra: LyricLine[], key: 'trans' | 'roma') => {
    if (!extra.length) return
    let j = 0
    for (const line of lines) {
      while (j < extra.length && extra[j].time < line.time - 0.12) j++
      if (j < extra.length && Math.abs(extra[j].time - line.time) <= 0.12 && extra[j].text && extra[j].text !== '//') {
        line[key] = extra[j].text
        j++
      }
    }
  }
  attach(parseLrc(info.tlyric), 'trans')
  attach(parseLrc(info.rlyric), 'roma')
  // Credits and the "歌名 - 歌手" title line go to a footer, like Apple Music does.
  const isCredit = (l: LyricLine, i: number) =>
    !l.text || (l.text.length <= 60 && CREDIT_RX.test(l.text)) || (i === 0 && / - /.test(l.text))
  let start = 0
  while (start < lines.length && isCredit(lines[start], start)) start++
  let end = lines.length
  while (end > start && isCredit(lines[end - 1], -1)) end--
  const credits = [...lines.slice(0, start), ...lines.slice(end)].map(l => l.text).filter(t => t && !/ - /.test(t))
  lines = lines.slice(start, end)
  lines = lines.filter((l, i) => l.text || (i > 0 && lines[i - 1].text)) // keep one blank as a pause marker
  return { lines, hasWords, credits }
}

/** Index of the line playing at time t (seconds), -1 before the first line. */
export function activeIndex(lines: LyricLine[], t: number): number {
  let lo = 0
  let hi = lines.length - 1
  let ans = -1
  while (lo <= hi) {
    const mid = (lo + hi) >> 1
    if (lines[mid].time <= t + 0.05) {
      ans = mid
      lo = mid + 1
    } else hi = mid - 1
  }
  return ans
}
