import { computed, reactive, watch } from 'vue'
import { emit, listen } from '@tauri-apps/api/event'
import { api, img, isTauri, localFileUrl, playSrc, setNowPlayingTitle } from '../lib/api'
import { byPlayable, notePlayable, pickAlts, searchAll } from '../lib/aggregate'
import { buildLyric, type LyricLine } from '../lib/lyric'
import { debounce, parseInterval } from '../lib/format'
import { QUALITY_NAMES } from '../lib/types'
import type { MusicInfo, Quality } from '../lib/types'
import { settings } from './settings'
import { addRecent, library } from './library'
import { toast } from './ui'

const audio = new Audio()
audio.preload = 'auto'

export const player = reactive({
  queue: [] as MusicInfo[],
  index: -1,
  playing: false,
  loading: false,
  time: 0,
  duration: 0,
  buffered: 0,
  quality: null as Quality | null,
  /** 正在后台确认真实档位：胶囊上先显示跳动的点，探到了再换成真档位 */
  verifying: false,
  via: '' as string,
  /** 实际在播的来源平台：本地文件放不了换到 QQ 副本时，queue 里仍是 'local'，徽标要认这个 */
  src: '' as string,
  fallback: false,
  cover: '' as string, // raw (unproxied) large cover URL
  lyric: { lines: [] as LyricLine[], hasWords: false, credits: [] as string[], loading: false, error: '' },
  error: '',
})

export const current = computed<MusicInfo | null>(() => player.queue[player.index] ?? null)

/**
 * 后台验真轮询：起播不等探测，声音先出去，这里隔一会儿问一次后端
 * 「这条链接实际是哪一档」。零点几秒内问到就替换，问不到（超时）就保持原样。
 */
async function watchProbe(songId: string, asked: Quality) {
  // 给到 10 秒（25 × 400ms）：探得慢的源也能等到真值，超时就按声明档显示
  for (let i = 0; i < 25; i++) {
    await new Promise(r => setTimeout(r, 400))
    if (current.value?.id !== songId) return
    const real = await api.qualityProbe(songId).catch(() => null)
    if (real) {
      if (current.value?.id === songId) {
        player.quality = real
        player.verifying = false
      }
      return
    }
  }
  if (current.value?.id === songId) {
    player.verifying = false
    player.quality = asked
  }
}

/** Precise playback position for animation frames (timeupdate only fires ~4×/s). */
export function now(): number {
  // Before the stream is loaded (e.g. a restored queue), follow the saved position.
  if (!audio.src || audio.readyState === 0) return player.time
  return audio.currentTime || 0
}

let loadSeq = 0
let fails = 0
/**
 * Where to start a song once its stream loads (restored queue, a seek before the
 * link arrived, refetching an expired link). Tied to one song id: a bare number
 * leaked into whatever song was opened next, which then started mid-way.
 */
let pendingSeek: { id: string; t: number } | null = null
const setPendingSeek = (id: string, t: number) => (pendingSeek = t > 0 ? { id, t } : null)
const pendingSeekFor = (id: string) => (pendingSeek?.id === id ? pendingSeek.t : 0)
let loadedUrlFor = ''
let refetchedFor = ''
let cacheKeyFor = ''
let skipCacheFor = ''
/**
 * Which copy of the current song plays: after a failure, the same song from
 * another platform (`song.alts`). The next one is chosen by what has played
 * here lately, so after a region-blocked platform fails its other copies wait.
 */
let alt = { for: '', pick: null as MusicInfo | null, tried: new Set<string>(), searched: false }
function altOf(song: MusicInfo) {
  if (alt.for !== song.id) alt = { for: song.id, pick: null, tried: new Set([song.id]), searched: false }
  return alt
}
/** Moves to the untried copy most likely to play; false when none is left. */
function nextAlt(song: MusicInfo): boolean {
  const a = altOf(song)
  const next = byPlayable((song.alts ?? []).filter(x => !a.tried.has(x.id)))[0]
  if (!next) return false
  a.tried.add(next.id)
  a.pick = next
  return true
}
/** Like `nextAlt`, searching every platform once when the known copies run out. */
async function switchCopy(song: MusicInfo): Promise<boolean> {
  if (nextAlt(song)) return true
  const a = altOf(song)
  if (a.searched) return false
  a.searched = true
  await ensureAlts(song)
  return alt === a && nextAlt(song)
}
const history: number[] = []

audio.volume = settings.volume
watch(() => settings.volume, v => (audio.volume = Math.min(1, Math.max(0, v))))

audio.addEventListener('timeupdate', () => (player.time = audio.currentTime))
audio.addEventListener('durationchange', () => {
  if (Number.isFinite(audio.duration)) player.duration = audio.duration
})
audio.addEventListener('progress', () => {
  if (audio.buffered.length) player.buffered = audio.buffered.end(audio.buffered.length - 1)
})
audio.addEventListener('playing', () => {
  player.playing = true
  player.loading = false
  fails = 0
  refetchedFor = ''
  skipCacheFor = ''
})
audio.addEventListener('pause', () => (player.playing = false))
audio.addEventListener('waiting', () => (player.loading = true))
audio.addEventListener('canplay', () => (player.loading = false))
audio.addEventListener('ended', () => {
  if (settings.repeat === 'one') {
    audio.currentTime = 0
    void audio.play()
  } else next(true)
})
audio.addEventListener('error', () => {
  if (!audio.src || !current.value) return
  const code = audio.error?.code
  const linux = /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent)
  const why =
    code === 4
      ? linux
        ? '格式不支持或链接已失效（Linux 播放 AAC/M4A 需安装 gstreamer1.0-libav）'
        : '格式不支持或链接已失效'
      : code === 2
        ? '网络错误'
        : '无法播放'
  const song = current.value
  // A cached file that will not play: drop it and stream the song instead.
  if (cacheKeyFor) {
    void api.audioCacheDrop(cacheKeyFor)
    cacheKeyFor = ''
    skipCacheFor = song.id
    loadedUrlFor = ''
    setPendingSeek(song.id, player.time > 1 ? player.time : 0)
    void load(player.index, true)
    return
  }
  // A long pause can outlive a signed URL: refetch once at the same position.
  // `refetchedFor` stops a loop when the fresh link fails as well.
  if (player.time > 1 && loadedUrlFor === song.id && refetchedFor !== song.id) {
    refetchedFor = song.id
    loadedUrlFor = ''
    setPendingSeek(song.id, player.time)
    void load(player.index, true)
    return
  }
  // Then the same song on another platform, if one turns up.
  loadedUrlFor = ''
  const seq = loadSeq
  void switchCopy(song).then(ok => {
    // The user may have moved on while a search ran.
    if (seq !== loadSeq || current.value?.id !== song.id) return
    if (!ok) return fail(`「${song.name}」${why}`)
    setPendingSeek(song.id, player.time > 1 ? player.time : 0)
    void load(player.index, true)
  })
})

async function ensureAlts(song: MusicInfo): Promise<void> {
  try {
    const r = await searchAll(`${song.name} ${song.singer}`.trim(), 1, 20)
    // Search results are merged per song: the other platforms' copies sit in `alts`.
    const known = new Set((song.alts ?? []).map(a => a.id))
    const found = r.list.flatMap(s => [s, ...(s.alts ?? [])]).filter(s => !known.has(s.id))
    song.alts = [...(song.alts ?? []), ...pickAlts(song, found)]
  } catch {
    /* keep playing what we have */
  }
}

function fail(msg: string) {
  // Every copy failed: start from the song itself if it is tried again later.
  alt.for = ''
  player.loading = false
  player.playing = false
  player.error = msg
  toast(msg, 'error', 3600)
  fails++
  if (settings.autoSkip && player.queue.length > 1 && fails < Math.min(player.queue.length, 5)) {
    setTimeout(() => next(true), 1200)
  }
}

async function loadCover(song: MusicInfo, seq: number) {
  let url = song.meta.picUrl || ''
  try {
    if (!url) url = (await api.pic(song)) || ''
    if (url) url = await api.resizePic(song.source, url, 800)
  } catch {
    /* keep whatever we have */
  }
  if (seq !== loadSeq) return
  if (url && !song.meta.picUrl) song.meta.picUrl = url
  player.cover = url
  updateMediaSession(song)
}

async function loadLyric(song: MusicInfo, seq: number) {
  player.lyric = { lines: [], hasWords: false, credits: [], loading: true, error: '' }
  try {
    // 本地歌没有在线歌词：读内嵌标签，读不到再找同目录同名 .lrc/.txt
    if ((song.source as string) === 'local' && song.meta.localPath) {
      const text = await api.localLyric(song.meta.localPath)
      if (seq !== loadSeq) return
      if (text) {
        const { lines, hasWords, credits } = buildLyric({ lyric: text })
        player.lyric = { lines, hasWords, credits, loading: false, error: lines.length ? '' : '暂无歌词' }
        return
      }
      player.lyric = { lines: [], hasWords: false, credits: [], loading: false, error: '暂无歌词' }
      return
    }
    const info = await api.lyric(song)
    if (seq !== loadSeq) return
    const { lines, hasWords, credits } = buildLyric(info)
    player.lyric = { lines, hasWords, credits, loading: false, error: lines.length ? '' : credits.length ? '纯音乐，请欣赏' : '暂无歌词' }
  } catch (e) {
    if (seq !== loadSeq) return
    player.lyric = { lines: [], hasWords: false, credits: [], loading: false, error: '暂无歌词' }
  }
}

/** Loads queue[index]; plays unless `autoplay` is false (used on restore). */
async function load(index: number, autoplay = true) {
  const song = player.queue[index]
  if (!song) return
  const seq = ++loadSeq
  const sameSong = player.index === index && loadedUrlFor === song.id
  player.index = index
  player.error = ''
  if (!sameSong) {
    player.time = pendingSeekFor(song.id)
    player.duration = parseInterval(song.interval)
    player.buffered = 0
    player.cover = song.meta.picUrl || ''
    player.via = ''
    player.fallback = false
    void loadCover(song, seq)
    void loadLyric(song, seq)
  }
  updateMediaSession(song)
  if (!autoplay) return
  player.loading = true
  audio.pause()
  try {
    const pick = altOf(song).pick ?? song
    // 本地文件不用问后端要链接，也不参与缓存 / 换源：直接给它一个 lxfile 地址
    if (pick.meta.localPath) {
      cacheKeyFor = ''
      player.src = pick.source as string
      player.quality = settings.quality
      player.via = ''
      player.fallback = false
      loadedUrlFor = song.id
      // 本地文件也一样要显示真实音质：先拿设置值兜底，读到文件头再覆盖
      // （以前直接写 settings.quality，播一首 128k 的 mp3 也挂「Hi-Res」）
      void api
        .localQuality(pick.meta.localPath)
        .then(q => {
          if (q && current.value?.id === song.id) player.quality = q as Quality
        })
        .catch(() => {})
      // 内嵌封面（data URL）异步补上，列表/胶囊/播放页都用同一个 player.cover
      player.cover = song.meta.picUrl || ''
      if (!player.cover) {
        const lp = pick.meta.localPath
        void api
          .localPic(lp)
          .then(u => {
            if (u && current.value?.id === song.id) player.cover = u
          })
          .catch(() => {})
      }
      audio.src = localFileUrl(pick.meta.localPath)
      await audio.play()
      addRecent(song)
      player.loading = false
      return
    }
    const hit = skipCacheFor === song.id ? null : await api.audioCached(pick.id, settings.quality).catch(() => null)
    if (seq !== loadSeq) return
    let src = hit ? await playSrc(hit) : null
    if (hit && src) {
      cacheKeyFor = hit.key
      player.src = pick.source as string
      player.quality = hit.quality
      player.via = hit.via ?? ''
      player.fallback = false
    } else {
      cacheKeyFor = ''
      // Streams straight from the source; the backend caches a copy meanwhile.
      const got = await api.musicUrl(pick, settings.quality).catch(e => {
        notePlayable(pick.source, false)
        throw e
      })
      notePlayable(pick.source, true)
      if (seq !== loadSeq) return
      player.src = pick.source as string
      player.quality = got.quality
      player.via = got.via ?? ''
      player.fallback = Boolean(got.fallback)
      player.verifying = Boolean(got.verifying)
      if (got.verifying) void watchProbe(song.id, got.quality)
      src = got.url
    }
    loadedUrlFor = song.id
    audio.src = src
    const t = pendingSeekFor(song.id)
    pendingSeek = null
    if (t) {
      // Skip it if another song was opened before this one's metadata arrived;
      // otherwise the listener would fire for that song instead.
      audio.addEventListener('loadedmetadata', () => seq === loadSeq && (audio.currentTime = t), { once: true })
    }
    await audio.play()
    addRecent(song)
  } catch (e) {
    if (seq !== loadSeq) return
    const msg = e instanceof Error ? e.message : String(e)
    const name = (e as DOMException)?.name
    if (name === 'NotAllowedError' || name === 'AbortError') {
      player.loading = false
      return
    }
    // An unplayable link also fires the audio 'error' event, which reports it in
    // Chinese and auto-skips; failing here too showed WebKit's English "The
    // operation is not supported." and skipped two songs at once.
    if (name === 'NotSupportedError') return
    const ok = await switchCopy(song)
    if (seq !== loadSeq) return
    if (!ok) return fail(msg)
    setPendingSeek(song.id, player.time > 1 ? player.time : 0)
    void load(player.index, true)
  }
}

/**
 * 临时给「当前这首」换一档音质重新取链（点胶囊上的音源徽标、选音质时用）。
 * 成功：换链接继续播，进度保持在原处；失败：什么都不动，原来那条流照常在放。
 * 只影响当前这首，不改 `settings.quality`（切歌就回到设置值）。
 */
export async function requalify(q: Quality): Promise<boolean> {
  const song = current.value
  if (!song) return false
  const pick = altOf(song).pick ?? song
  if (pick.meta.localPath) {
    toast('本地文件无需换音质')
    return false
  }
  if (player.quality === q && loadedUrlFor === song.id) {
    toast(`已经是 ${QUALITY_NAMES[q]}`)
    return true
  }
  const seq = ++loadSeq
  const at = now()
  player.loading = true
  try {
    // exact：手动点了哪一档就只要哪一档的缓存，手头只有相邻档位时要重新取链，
    // 不能拿 Hi-Res 顶上「母带」（缓存默认会挑最近的档位）
    const hit = await api.audioCached(pick.id, q, true).catch(() => null)
    if (seq !== loadSeq) return false
    let src: string | null = hit ? await playSrc(hit) : null
    let via = ''
    let gotQ: Quality = q
    if (hit && src) {
      cacheKeyFor = hit.key
      via = hit.via ?? ''
      gotQ = hit.quality
    } else {
      const got = await api.musicUrl(pick, q)
      if (seq !== loadSeq || current.value?.id !== song.id) return false
      src = got.url
      via = got.via ?? ''
      gotQ = got.quality
      cacheKeyFor = ''
    }
    if (seq !== loadSeq || current.value?.id !== song.id || !src) return false
    audio.src = src
    loadedUrlFor = song.id
    player.quality = gotQ
    player.via = via
    player.fallback = false
    audio.addEventListener(
      'loadedmetadata',
      () => {
        if (seq === loadSeq && at > 0) audio.currentTime = at
      },
      { once: true },
    )
    await audio.play()
    player.loading = false
    toast(`已切到 ${QUALITY_NAMES[gotQ]}`)
    return true
  } catch (e) {
    player.loading = false
    // 取链失败不改动任何状态：原来的 audio.src 还在播
    if (seq === loadSeq) toast(`该音质取链失败，继续按原音质播放`, 'error', 3200)
    return false
  }
}

/** Menu-bar / tray actions while the window is hidden. */
export function bindTray() {
  if (!isTauri) return
  void import('@tauri-apps/api/event').then(({ listen }) => {
    void listen<string>('tray', e => {
      if (e.payload === 'play-pause') toggle()
      else if (e.payload === 'next') next()
      else if (e.payload === 'prev') prev()
    })
    // 托盘右键「播放列表」里点中的歌单：直接开播
    void listen<string>('tray-playlist', e => playTrayList(e.payload))
  })
}

/**
 * 托盘菜单点歌单：喜欢 / 最近播放 / 自建歌单。只换队列开播，不碰窗口。
 */
function playTrayList(id: string) {
  if (id === 'liked') return playList(library.liked.list)
  if (id === 'recent') return playList(library.recent)
  const l = library.playlists.find(x => x.id === id)
  if (l) playList(l.list)
}

export function playList(list: MusicInfo[], start = 0) {
  if (!list.length) return
  player.queue = list.slice()
  history.length = 0
  if (settings.shuffle && start < 0) start = Math.floor(Math.random() * list.length)
  void load(Math.max(0, start))
}

export function shufflePlay(list: MusicInfo[]) {
  settings.shuffle = true
  playList(list, Math.floor(Math.random() * list.length))
}

/** Plays a song now: inserted after the current one, or jumped to when already queued. */
export function playSong(song: MusicInfo) {
  const i = player.queue.findIndex(s => s.id === song.id)
  if (i >= 0) return void load(i)
  player.queue.splice(player.index + 1, 0, song)
  void load(player.index + 1)
}

export function playNext(song: MusicInfo) {
  const i = player.queue.findIndex(s => s.id === song.id)
  if (i >= 0 && i !== player.index) {
    player.queue.splice(i, 1)
    if (i < player.index) player.index--
  } else if (i === player.index) return
  player.queue.splice(player.index + 1, 0, song)
  toast(`「${song.name}」将在下一首播放`)
}

export function addToQueue(songs: MusicInfo[]) {
  const have = new Set(player.queue.map(s => s.id))
  const fresh = songs.filter(s => !have.has(s.id))
  player.queue.push(...fresh)
  if (player.index < 0 && fresh.length) player.index = 0
  toast(`已添加 ${fresh.length} 首到待播清单`)
}

export function removeFromQueue(i: number) {
  if (i === player.index) return
  player.queue.splice(i, 1)
  if (i < player.index) player.index--
}

export function clearQueue() {
  const cur = current.value
  player.queue = cur ? [cur] : []
  player.index = cur ? 0 : -1
}

export function toggle() {
  if (!current.value) return
  if (player.playing) return audio.pause()
  if (loadedUrlFor === current.value.id && audio.src) {
    void audio.play().catch(() => load(player.index))
  } else {
    setPendingSeek(current.value.id, player.time > 1 ? player.time : 0)
    void load(player.index)
  }
}

export function next(auto = false) {
  const n = player.queue.length
  if (!n) return
  let i: number
  if (settings.shuffle && n > 1) {
    do i = Math.floor(Math.random() * n)
    while (i === player.index)
  } else {
    i = player.index + 1
    if (i >= n) {
      if (auto && settings.repeat === 'off') {
        player.playing = false
        return
      }
      i = 0
    }
  }
  history.push(player.index)
  void load(i)
}

export function prev() {
  if (audio.currentTime > 3) {
    audio.currentTime = 0
    return
  }
  const n = player.queue.length
  if (!n) return
  const back = settings.shuffle ? history.pop() : undefined
  void load(back ?? (player.index - 1 + n) % n)
}

export function seek(t: number) {
  if (!current.value) return
  t = Math.max(0, Math.min(t, player.duration || t))
  player.time = t
  if (loadedUrlFor === current.value.id && audio.src) audio.currentTime = t
  else setPendingSeek(current.value.id, t)
}

export function toggleShuffle() {
  settings.shuffle = !settings.shuffle
}

export function cycleRepeat() {
  settings.repeat = settings.repeat === 'all' ? 'one' : settings.repeat === 'one' ? 'off' : 'all'
}

function updateMediaSession(song: MusicInfo) {
  // 窗口标题顺带跟上：任务栏悬停/Alt+Tab/读标题的第三方工具都靠它认当前这首。
  setNowPlayingTitle(song.singer ? `${song.name} - ${song.singer}` : song.name)
  if (!('mediaSession' in navigator)) return
  try {
    navigator.mediaSession.metadata = new MediaMetadata({
      title: song.name,
      artist: song.singer,
      album: song.meta.albumName,
      artwork: player.cover ? [{ src: img(player.cover), sizes: '800x800' }] : [],
    })
  } catch {
    /* unsupported */
  }
}

if ('mediaSession' in navigator) {
  const ms = navigator.mediaSession
  const set = (a: MediaSessionAction, h: MediaSessionActionHandler) => {
    try {
      ms.setActionHandler(a, h)
    } catch {
      /* unsupported action */
    }
  }
  set('play', () => toggle())
  set('pause', () => audio.pause())
  set('nexttrack', () => next())
  set('previoustrack', () => prev())
  set('seekto', d => d.seekTime != null && seek(d.seekTime))
}

// ---- persistence -------------------------------------------------------------
let restored = false
export async function restoreQueue() {
  try {
    const q = await api.storeGet<{ queue: MusicInfo[]; index: number; time: number }>('queue')
    if (q?.queue?.length) {
      player.queue = q.queue
      const i = Math.min(Math.max(q.index, 0), q.queue.length - 1)
      setPendingSeek(q.queue[i].id, q.time || 0)
      await load(i, false)
      player.time = q.time || 0
    }
  } catch (e) {
    console.warn('queue', e)
  }
  restored = true
}
const saveQueue = debounce(() => {
  if (!restored) return
  api.storeSet('queue', { queue: player.queue, index: player.index, time: player.time }).catch(() => {})
}, 1500)
// A string key so the watcher only fires when one of these actually changes,
// not on every timeupdate (which would keep resetting the debounce).
watch(() => `${player.queue.length}:${player.index}:${Math.floor(player.time / 5)}`, saveQueue)

// ---- desktop lyrics: feed AMLL renderer in the float window ------------------
// The main window owns the <audio> element, the parsed lines and the clock.
// 推两类数据：dl-song（切歌/歌词加载时全量行+逐字时间轴）、dl-time（timeupdate
// 节流的进度+播放态；悬浮窗用本地时钟插值出 60fps 的 currentTime 喂 AMLL）。

const isFloatWin = typeof location !== 'undefined' && location.hash.startsWith('#/lyrics-float')

function pushDesktopSong() {
  if (isFloatWin || !settings.desktopLyrics) return
  const song = current.value
  // 歌词还在加载就先不推：loadLyric 是「先清空（loading）→ 再填」，若这一刻推过去，
  // 悬浮窗就停在空列表上；而加载完成后没有任何事件再推它（只监听切歌和几个设置键），
  // 于是「切一下翻译/罗马音开关，桌面歌词就变成没歌词」——就是撞上了这个中间态。
  if (song && player.lyric.loading) return
  void emit('dl-song', {
    lines: song ? player.lyric.lines : [],
    credits: song ? player.lyric.credits : [],
    hasWords: song ? player.lyric.hasWords : false,
    error: song ? player.lyric.error : '',
    title: song?.name ?? '',
    singer: song?.singer ?? '',
    // 胶囊左侧那张封面：主窗口已经把 cover 解析好了（含本地内嵌图），直接复用
    cover: player.cover || song?.meta.picUrl || '',
    playing: player.playing,
  }).catch(() => {})
}

let lastDlTime = -1
let lastDlPlaying = false
function pushDesktopTime() {
  if (isFloatWin || !settings.desktopLyrics) return
  const t = Math.round(player.time * 1000)
  const playing = player.playing
  // 播放态也算一次变化：暂停时 time 不动，只按时间去重会把 playing=false 一起挡住，
  // 悬浮窗的插值时钟就永远停在「在播」，歌词会继续往下滚两三行。
  if (t === lastDlTime && playing === lastDlPlaying) return
  lastDlTime = t
  lastDlPlaying = playing
  void emit('dl-time', { time: t, playing }).catch(() => {})
}

// 悬浮窗挂载完成会发 dl-request 拉一次当前状态（修：开歌词窗错过 dl-song 导致整窗空白）
if (!isFloatWin) {
  // Rust 侧开/关桌面歌词时广播（托盘那条路也走它），把本地这道开关对齐：
  // 开关为 false 时 pushDesktopSong/pushDesktopTime 一律不推，浮窗就成了空壳。
  void listen<boolean>('dl-open', v => {
    settings.desktopLyrics = !!v
    if (v) {
      pushDesktopSong()
      pushDesktopTime()
    }
  }).catch(() => {})
  void listen('dl-request', () => {
    // 有人来要状态就说明浮窗确实开着：顺手把开关置上，免得后面 dl-time 还被挡
    settings.desktopLyrics = true
    pushDesktopSong()
    pushDesktopTime()
  }).catch(() => {})
  // 桌面歌词胶囊上的控件：悬浮窗没有 audio 实例，只能把动作转给主窗口执行
  void listen<{ action: string }>('dl-ctl', e => {
    switch (e.payload?.action) {
      case 'prev': prev(); break
      case 'next': next(); break
      case 'toggle': toggle(); break
      case 'fontUp': settings.dlFontSize = Math.min(48, settings.dlFontSize + 2); break
      case 'fontDown': settings.dlFontSize = Math.max(14, settings.dlFontSize - 2); break
      default: break
    }
    pushDesktopSong()
  }).catch(() => {})
  // 桌面歌词点某一行跳进度：浮窗没有 audio，时间点转回来由主窗口 seek
  void listen<{ t: number }>('dl-seek', e => {
    const t = e.payload?.t
    if (typeof t === 'number' && Number.isFinite(t)) {
      seek(t)
      // 立刻回推一次时间：暂停状态下 seek 不一定会触发 timeupdate，
      // 浮窗的插值时钟就停在老位置——看起来就是「进度变了、歌词不动」。
      lastDlTime = -1
      pushDesktopTime()
    }
  }).catch(() => {})
}

audio.addEventListener('timeupdate', pushDesktopTime)
// timeupdate 只有 ~4Hz：两次之间桌面歌词只能干等，逐字就成一格一格。
// 这里补一条 100ms 的细推送，悬浮窗再用本地时钟插值到 60fps。
setInterval(() => {
  if (isFloatWin || !settings.desktopLyrics || !player.playing) return
  pushDesktopTime()
}, 100)
watch(
  // 桌面歌词的翻译/罗马音已经是它自己的一套（dlShowTranslation / dlShowRoma），
  // 主界面那对开关不再影响浮窗，重推跟着 dl* 走。
  () => [player.playing, settings.desktopLyrics, settings.dlShowTranslation, settings.dlShowRoma] as const,
  () => {
    if (isFloatWin) return
    pushDesktopSong()
    pushDesktopTime()
  },
)
// 歌词本身一变（加载完成 / 重解析 / 换到「暂无歌词」）立刻补推一份：
// 只看 current 会漏掉「切歌时推在 loading 中、加载完却不再推」的那一半。
watch(() => player.lyric, pushDesktopSong)
watch(current, () => {
  lastDlTime = -1
  lastDlPlaying = false
  pushDesktopSong()
  pushDesktopTime()
})

