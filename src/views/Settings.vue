<script setup lang="ts">
import { computed, nextTick, onActivated, onDeactivated, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { emit } from '@tauri-apps/api/event'
import { api, isWebUrl, openExternal, pickFolder } from '../lib/api'
import { DL_COLORS } from '../lib/lyricColors'
import type { Quality, Source } from '../lib/types'
import { SOURCES, SOURCE_NAMES } from '../lib/types'
import { colorPreview, downloadQualityLabel, downloadQualityValue, settings } from '../stores/settings'
import { TIER_OPTIONS } from '../lib/qualityChoices'
import { weightName } from '../lib/format'
import {
  enabledOf,
  orderedSources,
  saveOrder,
  setAlias,
  successText,
  successTitle,
  refreshUserApi,
  userApiAlias,
  userApiLabel,
  userApiState,
  userApiOrder,
} from '../stores/userapi'
import { confirmDialog, openMenu, toast } from '../stores/ui'
import Icon from '../components/Icon.vue'
import LyricSettings from '../components/LyricSettings.vue'
import { getVersion } from '@tauri-apps/api/app'

// 装在机器上的到底是哪一版：直接问 Tauri 要（预览网页里拿不到，显示「预览」）
const appVer = ref('预览')
onMounted(async () => {
  try {
    const v = await getVersion()
    if (v) appVer.value = v
  } catch {
    /* 非 Tauri 环境（单文件预览） */
  }
})
import Segmented from '../components/Segmented.vue'
import { BACK_MODES, COLOR_SCHEMES } from '../lib/palette'
import { invoke } from '@tauri-apps/api/core'

// 分节页签：只渲染当前分节（左侧导航，参照 QueMusic 设置页）
// ?tab=look 之类的查询参数可以直接定位到某一节（方便分享/回看）
// 播放器歌词 / 桌面歌词各一节；播放页左侧浮窗只是同一组设置的另一个入口
const TABS = ['source', 'play', 'lyric', 'download', 'dlyric', 'data', 'look'] as const
type Tab = (typeof TABS)[number]
const qTab = String(useRoute().query.tab ?? '')
const tab = ref<Tab>((TABS as readonly string[]).includes(qTab) ? (qTab as Tab) : 'source')
// 切 tab 也收掉取色预览：预览色只属于「外观」这一屏的操作过程
watch(tab, () => (colorPreview.value = null))
const schemeLabel = computed(() => COLOR_SCHEMES.find(x => x.value === settings.colorScheme)?.label ?? '默认')
const backLabel = computed(() => BACK_MODES.find(x => x.value === settings.background)?.label ?? '默认')
function pickScheme(e: MouseEvent) {
  openMenu(
    e,
    COLOR_SCHEMES.map(x => ({
      label: `${settings.colorScheme === x.value ? '✓ ' : ''}${x.label}`,
      action: () => (settings.colorScheme = x.value),
    })),
  )
}
function pickBack(e: MouseEvent) {
  openMenu(
    e,
    BACK_MODES.map(x => ({
      label: `${settings.background === x.value ? '✓ ' : ''}${x.label}`,
      action: () => (settings.background = x.value),
    })),
  )
}
/** 主题色：用系统取色器选色（QUE 最多 8 个，这里同口径） */
const colorInput = ref<HTMLInputElement>()

function addColor() {
  if (settings.themeColors.length >= 8) {
    toast('最多 8 个主题色')
    return
  }
  colorInput.value?.click()
}

/**
 * 取色器里选到的颜色只做**预览**，不落库：
 * 拖色盘时整窗配色实时跟着变，满意了点「确定」才写进那一排色块，
 * 点「取消」就把预览清掉、回到原来选中的那一个。
 * （以前是防抖 220ms 后直接提交，「点到什么就是什么」，没有反悔余地。）
 */
let previewRaf = 0
let pendingColor = ''

function previewColor(e: Event) {
  const v = (e.target as HTMLInputElement).value
  if (!v) return
  pendingColor = v
  if (previewRaf) return
  // rAF 节流：色盘拖动是逐格发事件，每格都重算整套色板会卡
  previewRaf = requestAnimationFrame(() => {
    previewRaf = 0
    colorPreview.value = pendingColor
  })
}

function confirmColor() {
  const c = colorPreview.value
  if (!c) return
  const at = settings.themeColors.indexOf(c)
  if (at >= 0) {
    settings.themeColorIdx = at
    colorPreview.value = null
    toast('这个颜色已经在列表里了')
    return
  }
  if (settings.themeColors.length >= 8) {
    colorPreview.value = null
    toast('最多 8 个主题色')
    return
  }
  settings.themeColors = [...settings.themeColors, c]
  settings.themeColorIdx = settings.themeColors.length - 1
  colorPreview.value = null
}

function cancelColor() {
  colorPreview.value = null
}

/** 点色块 / 删色块前先收掉预览，否则预览色会盖住这次选择 */
function pickSwatch(i: number) {
  colorPreview.value = null
  settings.themeColorIdx = i
}
function removeColor(i: number) {
  if (settings.themeColors.length <= 1) return
  const next = settings.themeColors.filter((_, k) => k !== i)
  settings.themeColors = next
  if (settings.themeColorIdx >= next.length) settings.themeColorIdx = next.length - 1
  else if (i < settings.themeColorIdx) settings.themeColorIdx -= 1
}
async function pickBgImage() {
  try {
    const p = await invoke<string | null>('pick_image')
    if (p) settings.backgroundImage = p
  } catch (err) {
    toast(String(err))
  }
}
const liquidOpts = [
  { value: 'none' as const, label: '关闭' },
  { value: 'standard' as const, label: '标准' },
  { value: 'ultra' as const, label: '增强' },
]
const dockOpts = [
  { value: 'pill' as const, label: '悬浮胶囊' },
  { value: 'bottom' as const, label: '贴底条' },
]
const url = ref('')
const dlDir = ref('')
const dlParallel = ref(3)
const dlFileName = ref<'title-artist' | 'artist-title' | 'title'>('title-artist')

/* 原生 <select> 的展开列表是系统画的：Windows 上是一块经典灰白方块，跟这套深色玻璃
   UI 完全不是一个路数（用户反复说「很老的经典 Windows 风格」）。全部改成项目自己的
   浮层菜单 —— 和胶囊右键菜单、播放页歌词设置同一套（stores/ui 的 openMenu）。 */
type Opt<T> = { value: T; label: string }
const TIER_SEL: Opt<Quality>[] = TIER_OPTIONS.map(t => ({ value: t.q, label: t.label }))
const SRC_SEL: Opt<Source>[] = SOURCES.map(s => ({ value: s as Source, label: SOURCE_NAMES[s] }))
const PARALLEL_SEL: Opt<number>[] = [1, 2, 3, 4, 5, 6].map(n => ({
  value: n,
  label: `${n}${n === 1 ? '（最稳）' : n === 3 ? '（官方默认）' : n === 6 ? '（最快）' : ''}`,
}))
const FNAME_SEL: Opt<'title-artist' | 'artist-title' | 'title'>[] = [
  { value: 'title-artist', label: '歌名 - 歌手' },
  { value: 'artist-title', label: '歌手 - 歌名' },
  { value: 'title', label: '歌名' },
]
const ALIGN_SEL: Opt<'left' | 'center' | 'right'>[] = [
  { value: 'left', label: '靠左' },
  { value: 'center', label: '居中' },
  { value: 'right', label: '靠右' },
]
const DLCOLOR_SEL = computed<Opt<string>[]>(() => DL_COLORS.map(c => ({ value: c.key, label: c.name })))

function pickMenu<T extends string | number>(e: MouseEvent, cur: T, opts: Opt<T>[], set: (v: T) => void) {
  openMenu(
    e,
    opts.map(o => ({ label: `${o.value === cur ? '✓ ' : ''}${o.label}`, action: () => set(o.value) })),
  )
}
const tierName = (q: Quality) => TIER_OPTIONS.find(t => t.q === q)?.label ?? ''
const fnameName = computed(() => FNAME_SEL.find(o => o.value === dlFileName.value)?.label ?? '')
const alignName = computed(() => ALIGN_SEL.find(o => o.value === settings.dlAlign)?.label ?? '居中')
const dlColorName = computed(() => DL_COLORS.find(c => c.key === settings.dlColor)?.name ?? '')
const dlSkipExisting = ref(true)

async function loadDownload() {
  try {
    const s = await api.downloadSettings()
    dlDir.value = s.dir
    // 下载不再提供限速选项：老配置里存过 gentle/real 的，进页面就归位成不限速
    if (s.pace && s.pace !== 'fast') void api.downloadSettings({ pace: 'fast' })
    dlParallel.value = s.parallel ?? 3
    dlFileName.value = s.fileName ?? 'title-artist'
    dlSkipExisting.value = s.skipExisting ?? true
  } catch {
    /* the bridge may not be up yet */
  }
}

/** 选目录（系统文件夹对话框），选完立即保存 */
async function pickDir() {
  try {
    const p = await pickFolder()
    if (!p) return
    dlDir.value = p
    await saveDownload()
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

async function saveDownload() {
  try {
    const s = await api.downloadSettings({
      dir: dlDir.value,
      pace: 'fast',
      parallel: dlParallel.value,
      fileName: dlFileName.value,
      skipExisting: dlSkipExisting.value,
    })
    dlDir.value = s.dir
    dlParallel.value = s.parallel ?? 3
    dlFileName.value = s.fileName ?? 'title-artist'
    dlSkipExisting.value = s.skipExisting ?? true
    toast('下载设置已保存')
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}
const busy = ref(false)
const busyData = ref(false)
const busyLyrics = ref(false)

// 桌面歌词开关：开=建悬浮窗，关=销毁窗口归还内存
async function toggleDesktopLyrics() {
  busyLyrics.value = true
  try {
    if (settings.desktopLyrics) {
      // 把上次记住的位置/大小传给悬浮窗（否则每次都从中间开始）
      const g = await api.storeGet<{ x?: number; y?: number; width?: number; height?: number }>('lyricsWindow')
      await api.lyricsOpen(g ?? undefined)
    } else await api.lyricsClose()
  } catch (e) {
    settings.desktopLyrics = false
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  } finally {
    busyLyrics.value = false
  }
}

// 锁定穿透后悬浮窗收不到鼠标，解锁只能从主窗口来
async function unlockLyrics() {
  try {
    await api.lyricsLock(false)
    await emit('dl-lock', false)
    toast('已解锁，可以拖动了')
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

// 字号/宽度变化同步窗口宽度（高度由用户拖拽决定，行数随高度自适应）
async function applyLyricsSize() {
  try {
    await api.lyricsResize(settings.dlWidth)
  } catch {
    /* 窗口未开时静默 */
  }
}


/** 导出/导入的可勾选分项（用户定稿只有三项：设置 / 歌单 / 自定义音源） */
const DATA_ITEMS: { id: string; label: string; keys: string[] }[] = [
  // 设置里包含下载设置与桌面歌词窗口记忆（下载目录、并行数、窗口位置都跟设置走）
  { id: 'settings', label: '设置', keys: ['settings', 'download', 'lyricsWindow', 'userApiOrder', 'userApiAlias', 'userApiPrimary'] },
  // 歌单里包含「喜欢」与播放历史（播放历史就是一个歌单）
  { id: 'library', label: '歌单（含喜欢、播放历史）', keys: ['library', 'recent'] },
  { id: 'sources', label: '自定义音源', keys: [] },
]
const dataSel = ref<Record<string, boolean>>({ settings: true, library: true, sources: true })

function pickedExport() {
  const keys: string[] = []
  let withSources = false
  for (const it of DATA_ITEMS) {
    if (!dataSel.value[it.id]) continue
    keys.push(...it.keys)
    if (it.id === 'sources') withSources = true
  }
  return { keys, withSources }
}

async function doExport() {
  const { keys, withSources } = pickedExport()
  if (!keys.length && !withSources) {
    toast('至少勾选一项再导出', 'error', 3000)
    return
  }
  busyData.value = true
  try {
    const all = DATA_ITEMS.every(i => dataSel.value[i.id])
    const path = await api.exportData(all ? undefined : keys, withSources)
    toast(`已保存到 ${path}`)
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (msg !== '已取消') toast(msg, 'error', 4000)
  } finally {
    busyData.value = false
  }
}

async function doImport() {
  const { keys, withSources } = pickedExport()
  if (!keys.length && !withSources) {
    toast('至少勾选一项再导入', 'error', 3000)
    return
  }
  const names = DATA_ITEMS.filter(i => dataSel.value[i.id]).map(i => i.label).join('、')
  const ok = await confirmDialog(`只导入勾选的项：${names}。没勾的保持现状，继续？`, { okLabel: '导入' })
  if (!ok) return
  busyData.value = true
  try {
    const all = DATA_ITEMS.every(i => dataSel.value[i.id])
    const r = await api.importData(all ? undefined : keys, withSources)
    toast(`已导入 ${r.storeKeys} 项数据${withSources ? ` 与 ${r.sources} 个音源` : ''}；部分设置重启应用后完全生效`)
    await loadDownload()
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (msg !== '已取消') toast(msg, 'error', 4000)
  } finally {
    busyData.value = false
  }
}
const cacheInfo = ref({ bytes: 0, count: 0, label: '0B', limitBytes: 0, limitLabel: '' })
const fileInput = ref<HTMLInputElement>()
const showLogs = ref(false)
const st = computed(() => userApiState.status)
/** 某个源的能力表：优先用它自己加载出来的 init，退回首选源那份 */
function capsOf(id: string) {
  return st.value.allSources?.[id]?.sources ?? (st.value.activeId === id ? (st.value.sources?.sources ?? {}) : null)
}
/** 能力徽标默认全收，点行展开 */
const capsOpen = ref<Record<string, boolean>>({})
function toggleCaps(id: string) {
  capsOpen.value = { ...capsOpen.value, [id]: !capsOpen.value[id] }
}
const scriptById = computed(() => Object.fromEntries((st.value.scripts ?? []).map(s => [s.id, s])))
const enabledSources = computed(() => orderedSources.value.filter(a => enabledOf(a.id)))
const disabledSources = computed(() => orderedSources.value.filter(a => !enabledOf(a.id)))

/**
 * 主力 / 备用（#1）：主力段只放 1 个源（等价于原来的「首选」），
 * 其余启用的源全在备用段、照样全部并发参与取链；未启用的不参与。
 * 归属只存在前端（store 的 `userApiPrimary`），Rust 侧仍然只认 enabled/disabled。
 */
const userApiPrimary = ref('')
let primaryLoaded = false
async function loadPrimary() {
  if (primaryLoaded) return
  primaryLoaded = true
  try {
    const raw = await api.storeGet<string>('userApiPrimary')
    if (typeof raw === 'string') userApiPrimary.value = raw
  } catch {
    /* 老配置没有这个键 */
  }
}
function savePrimary() {
  void api.storeSet('userApiPrimary', userApiPrimary.value).catch(() => {})
}
function normalizePrimary() {
  const en = orderedSources.value.filter(a => enabledOf(a.id))
  if (!en.length) {
    if (userApiPrimary.value) {
      userApiPrimary.value = ''
      savePrimary()
    }
    return
  }
  if (!en.some(a => a.id === userApiPrimary.value)) {
    userApiPrimary.value = en[0].id
    savePrimary()
  }
}
const primarySource = computed(() => {
  const en = orderedSources.value.filter(a => enabledOf(a.id))
  if (!en.length) return null
  return en.find(a => a.id === userApiPrimary.value) ?? en[0]
})
const primarySources = computed(() => (primarySource.value ? [primarySource.value] : []))
const standbySources = computed(() => enabledSources.value.filter(a => a.id !== primarySource.value?.id))

/** 音源别名（两字）：右键行 → 设置别名，播放条上就显示这两个字 */
const aliasEditing = ref('')
const aliasDraft = ref('')
function startAlias(id: string) {
  aliasEditing.value = id
  aliasDraft.value = userApiAlias[id] ?? ''
}
function commitAlias() {
  const id = aliasEditing.value
  if (!id) return
  setAlias(id, aliasDraft.value)
  aliasEditing.value = ''
  toast('别名已保存')
}
function sourceMenu(e: MouseEvent, id: string) {
  openMenu(e, [
    { label: '设置别名…', action: () => startAlias(id) },
    { label: '设为主力（打头阵）', action: () => setPrimary(id) },
  ])
}
async function setPrimary(id: string) {
  if (!enabledOf(id)) await api.userApiSetEnabled(id, true)
  userApiPrimary.value = id
  savePrimary()
  await refreshUserApi()
  toast('已设为主力源')
}

// 拖动排序：只调设置页里的显示先后，完全不参与取链（取链仍是「首选 + 其余按成功率并发」）
const listEl = ref<HTMLElement>()
const dragId = ref('')
/** 被抓起那一行跟着指针走的位移（px） */
const dragShift = ref(0)
/** 松开后它会落在哪个槽位（剔除自己之后的索引） */
const dragSlot = ref(0)
/**
 * 拖动开始时的几何快照。用 offsetTop / offsetHeight 而不是 getBoundingClientRect：
 * 前者是布局值，不受正在进行的 transform 影响，重排/让位过程中不会自激抖动。
 */
let dragGeos: { id: string; top: number; h: number; seg: number }[] = []
let dragFrom = 0
/** 按下时的指针 Y（视口坐标）；位移 = 当前 Y − 它，与布局坐标系无关 */
let dragStartY = 0

/**
 * 其它行为了让位要平移多少。按"新顺序下的前缀高度"算，
 * 行高不一样（带平台标签那行更高）也能贴准，不会出现 1px 累积错位。
 */
const rowShifts = computed<Record<string, number>>(() => {
  const out: Record<string, number> = {}
  if (!dragId.value || !dragGeos.length) return out
  const order = dragGeos.map((_, i) => i)
  const [moved] = order.splice(dragFrom, 1)
  order.splice(Math.max(0, Math.min(dragSlot.value, order.length)), 0, moved)
  let y = dragGeos[order[0]].top
  const tops: number[] = []
  let prev = -1
  for (const i of order) {
    // 跨段要额外让出 12px 的框间距，不然越拖到下面越对不齐
    if (prev >= 0 && dragGeos[i].seg !== dragGeos[prev].seg) y += 12
    tops[i] = y
    y += dragGeos[i].h
    prev = i
  }
  for (let i = 0; i < dragGeos.length; i++) {
    if (i === dragFrom) continue
    const d = Math.round((tops[i] - dragGeos[i].top) * 100) / 100
    if (d) out[dragGeos[i].id] = d
  }
  return out
})

function startDrag(e: PointerEvent, id: string) {
  if (busy.value || !listEl.value) return
  e.preventDefault()
  const rows = Array.from(listEl.value.querySelectorAll<HTMLElement>('.api[data-id]'))
  if (rows.length < 2) return
  // 三段拆成独立卡片后 offsetTop 不再共用一个坐标系，统一换算成「相对三段容器的顶部」
  const base = listEl.value.getBoundingClientRect().top
  dragGeos = rows.map(r => {
    const b = r.getBoundingClientRect()
    const card = r.closest('.card') as HTMLElement | null
    return { id: r.dataset.id ?? '', top: b.top - base, h: b.height, seg: Number(card?.dataset.seg ?? 0) }
  })
  dragFrom = dragGeos.findIndex(g => g.id === id)
  if (dragFrom < 0) return
  dragStartY = e.clientY
  dragSlot.value = dragFrom
  dragShift.value = 0
  dragId.value = id
  ;(e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId)
  window.addEventListener('pointermove', onDragMove)
  window.addEventListener('pointerup', endDrag, { once: true })
}

function onDragMove(e: PointerEvent) {
  if (!dragId.value || !dragGeos.length) return
  const g = dragGeos[dragFrom]
  // 拖动期间 DOM 顺序一动不动，位移只跟指针走 —— 这是不闪的关键
  const dy = e.clientY - dragStartY
  dragShift.value = dy
  // 被拖行的视觉中心越过谁的中线，就该落到哪个槽位
  const center = g.top + dy + g.h / 2
  let to = 0
  for (let i = 0; i < dragGeos.length; i++) {
    if (i === dragFrom) continue
    if (center > dragGeos[i].top + dragGeos[i].h / 2) to++
  }
  dragSlot.value = to
}

function endDrag() {
  window.removeEventListener('pointermove', onDragMove)
  const list = listEl.value
  const moved = dragId.value
  if (moved && list && dragGeos.length) {
    // 松手这一帧要「无动画 + 无位移」地换成新顺序，否则能看到一次回弹
    list.classList.add('no-anim')
    const ids = dragGeos.map(g => g.id)
    const wasEnabled = enabledOf(moved)
    const enabledCount = enabledSources.value.length
    ids.splice(dragFrom, 1)
    const slot = Math.max(0, Math.min(dragSlot.value, ids.length))
    ids.splice(slot, 0, moved)
    userApiOrder.value = [...ids, ...userApiOrder.value.filter(x => !ids.includes(x))]
    saveOrder(userApiOrder.value)
    // 落点决定归属：第 0 位 = 主力；启用区其它位置 = 备用；更下面 = 未启用
    const wantEnabled = slot < enabledCount
    if (wantEnabled !== wasEnabled) {
      void api
        .userApiSetEnabled(moved, wantEnabled)
        .then(() => refreshUserApi())
        .catch(() => refreshUserApi())
    }
    if (slot === 0 && enabledCount > 0) {
      userApiPrimary.value = moved
      savePrimary()
    } else if (userApiPrimary.value === moved && (!wantEnabled || slot > 0)) {
      // 主力被挪走（或被关掉）：主力帽子交给启用段第一个
      userApiPrimary.value = ''
      savePrimary()
    }
    nextTick(() => {
      list.classList.remove('no-anim')
      normalizePrimary()
    })
  }
  dragId.value = ''
  dragShift.value = 0
  dragSlot.value = 0
  dragGeos = []
}
async function toggle(id: string, on: boolean) {
  busy.value = true
  try {
    userApiState.status = await api.userApiSetEnabled(id, on)
    await refreshUserApi()
    toast(on ? '已启用，立即参与播放' : '已停用，运行内存已释放')
  } catch (err) {
    toast(err instanceof Error ? err.message : String(err), 'error', 4000)
    await refreshUserApi()
  } finally {
    busy.value = false
  }
}

function rowStatus(id: string) {
  return scriptById.value[id]?.status ?? 'none'
}
function rowMessage(id: string) {
  return scriptById.value[id]?.message ?? ''
}

const themeOpts = [
  { value: 'light' as const, label: '浅色主题' },
  { value: 'dark' as const, label: '深色主题' },
  { value: 'auto' as const, label: '跟随系统' },
]
// 全档位（和胶囊上的音质菜单同一张表，从高到低）。原来只给 4 档，
// 母带/全景声/Hi-Res 这些平台真有的档位在设置里根本选不到。

async function afterImport(_id: string, name: string) {
  toast(`已导入并启用「${name}」`)
  await refreshUserApi()
}
async function importFile(e: Event) {
  const f = (e.target as HTMLInputElement).files?.[0]
  if (!f) return
  busy.value = true
  try {
    const info = await api.userApiImport(await f.text())
    await afterImport(info.id, info.name)
  } catch (err) {
    toast(err instanceof Error ? err.message : String(err), 'error', 4000)
  } finally {
    busy.value = false
    if (fileInput.value) fileInput.value.value = ''
  }
}
async function importUrl() {
  if (!url.value.trim()) return
  busy.value = true
  try {
    const info = await api.userApiImportUrl(url.value.trim())
    url.value = ''
    await afterImport(info.id, info.name)
  } catch (err) {
    toast(err instanceof Error ? err.message : String(err), 'error', 4000)
  } finally {
    busy.value = false
  }
}
async function activate(id: string | null) {
  busy.value = true
  userApiState.status = { ...userApiState.status, activeId: id, status: id ? 'loading' : 'none', message: null }
  try {
    userApiState.status = await api.userApiActivate(id)
    await refreshUserApi()
    if (userApiState.status.status === 'error') toast(userApiLabel.value, 'error', 4500)
  } finally {
    busy.value = false
  }
}
async function remove(id: string, name: string) {
  if (!(await confirmDialog(`移除自定义源「${name}」？`, { okLabel: '移除', danger: true }))) return
  await api.userApiRemove(id)
  await refreshUserApi()
}
async function openLink(link: string) {
  try {
    await openExternal(link)
  } catch (err) {
    toast(err instanceof Error ? err.message : String(err), 'error', 4000)
  }
}
/** 500 MB – 10 GB，拖动即生效（后端超了当场删） */
const cacheLimitText = computed(() =>
  settings.cacheLimitMB >= 1024 ? `${(settings.cacheLimitMB / 1024).toFixed(1)} GB` : `${settings.cacheLimitMB} MB`,
)
/** 松手才把上限推给后端（拖动中发 IPC 会触发大规模删文件，滑杆会跟不上鼠标） */
async function commitCacheLimit() {
  await api.audioCacheLimit(settings.cacheLimitMB).catch(() => {})
  await refreshCache()
}

async function refreshCache() {
  try {
    cacheInfo.value = await api.audioCacheInfo()
  } catch {
    /* ignore */
  }
}
async function clearCache() {
  if (!(await confirmDialog('清除已缓存的音频？下次播放会重新下载。', { okLabel: '清除' }))) return
  await api.audioCacheClear()
  await refreshCache()
  toast('已清除音频缓存')
}
// 设置页被 <KeepAlive> 缓存，切回来不会重新 mount：不刷新就永远停在启动那一刻，
// 成功率胶囊看不见、缓存数也不动。切回即拉一次。
let beat: ReturnType<typeof setInterval> | undefined
function stopBeat() {
  if (beat) clearInterval(beat)
  beat = undefined
}
// 停在「自定义源」这一节不动时也要能看到刚播完那几首的变化；8s 一次，只读内存，代价可忽略。
function startBeat() {
  stopBeat()
  if (tab.value === 'source') {
    // 取链统计：播完一首 Rust 那边就累加了，这里只是把界面补上
    void refreshUserApi()
    beat = setInterval(() => void refreshUserApi(), 8000)
  } else if (tab.value === 'play') {
    // 音频缓存：后端是「先放 8 秒，再后台整首下载」，所以数字会晚一拍出现
    void refreshCache()
    beat = setInterval(() => void refreshCache(), 8000)
  }
}
onActivated(() => {
  void refreshUserApi()
  void refreshCache()
  startBeat()
})
onDeactivated(() => {
  stopBeat()
  // 离开设置页就收掉取色预览，否则临时色会一直挂在整窗上（settings 里没这个值）
  colorPreview.value = null
})
onUnmounted(stopBeat)
watch(tab, startBeat)

onMounted(() => {
  void refreshUserApi()
  void refreshCache()
  void loadPrimary()
  void loadDownload()
})
</script>

<template>
  <div class="page settings">
    <h1 class="page-title">设置</h1>
    <div class="settings-body">
      <!-- 左侧分节导航（参照 QueMusic 设置页），右侧只渲染当前分节 -->
      <nav class="set-nav">
        <button class="set-tab" :class="{ on: tab === 'source' }" @click="tab = 'source'">
          <Icon name="radio" :size="16" /><span class="t">自定义源</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'play' }" @click="tab = 'play'">
          <Icon name="play" :size="16" /><span class="t">播放</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'lyric' }" @click="tab = 'lyric'">
          <Icon name="lyrics" :size="16" /><span class="t">播放器歌词</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'dlyric' }" @click="tab = 'dlyric'">
          <Icon name="display" :size="16" /><span class="t">桌面歌词</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'download' }" @click="tab = 'download'">
          <Icon name="download" :size="16" /><span class="t">下载</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'data' }" @click="tab = 'data'">
          <Icon name="folder" :size="16" /><span class="t">数据</span>
        </button>
        <button class="set-tab" :class="{ on: tab === 'look' }" @click="tab = 'look'">
          <Icon name="sparkle" :size="16" /><span class="t">外观</span>
        </button>
        <div class="set-ver">XM v{{ appVer }}</div>
      </nav>

      <div class="set-panes">
        <section v-show="tab === 'source'" class="pane">
      <h2 class="group-title">自定义源</h2>
      <div class="card">
        <div class="row import">
          <button class="pill-btn small" :disabled="busy" @click="fileInput?.click()"><Icon name="file" :size="14" />从文件导入</button>
          <input ref="fileInput" type="file" accept=".js,text/javascript" hidden @change="importFile" />
          <input v-model="url" class="text-input" placeholder="或粘贴脚本链接 https://…" @keydown.enter="importUrl" />
          <button class="pill-btn small ghost" :disabled="busy || !url" @click="importUrl">导入</button>
        </div>
      </div>

      <div v-if="!orderedSources.length" class="card">
        <div class="row muted">还没有导入自定义源 —— 先在上面导入一个脚本</div>
      </div>
      <!-- 三段各一个独立的框，框之间留白：拖动时抬起来的那张卡只会在自己这段里溢出，
           不会糊到「备用」「未启用」的分隔行上面 -->
      <div v-else ref="listEl" class="src-list">
        <div class="seg-head">
          <b>主力</b>
          <span class="muted">{{ primarySources.length }}</span>
          
        </div>
        <div class="card" data-seg="0">
        <div v-if="!primarySources.length" class="row muted">还没有启用的源 —— 把下面的源拖到这里（或打开它的开关）</div>
        <div
          v-for="a in primarySources"
          :key="a.id"
          class="row api"
          :class="{ active: st.activeId === a.id, dragging: dragId === a.id }"
          :style="
            dragId === a.id
              ? { transform: `translateY(${dragShift}px) scale(1.008)` }
              : rowShifts[a.id]
                ? { transform: `translateY(${rowShifts[a.id]}px)` }
                : undefined
          "
          :data-id="a.id"
          @contextmenu.prevent="sourceMenu($event, a.id)"
        >
          <button class="grip" aria-label="拖动排序" @pointerdown="startDrag($event, a.id)">
            <svg viewBox="0 0 10 16" width="10" height="16" aria-hidden="true" fill="currentColor">
              <circle cx="3" cy="3" r="1.3" /><circle cx="7" cy="3" r="1.3" />
              <circle cx="3" cy="8" r="1.3" /><circle cx="7" cy="8" r="1.3" />
              <circle cx="3" cy="13" r="1.3" /><circle cx="7" cy="13" r="1.3" />
            </svg>
          </button>
          <input class="switch" type="checkbox" checked :disabled="busy" :title="'停用'" @change="toggle(a.id, false)" />
          <div class="api-info" :class="{ clickable: true }" @click="toggleCaps(a.id)">
            <div class="api-name">
              <!-- 别名排最前面：它是播放条上露脸的那两个字的「正名」，比成功率和脚本长名都好认 -->
              <span v-if="userApiAlias[a.id]" class="alias" :title="`播放条上显示「${userApiAlias[a.id]}」`">{{ userApiAlias[a.id] }}</span>
              <span v-if="st.activeId === a.id && st.status === 'loading'" class="status">加载中</span>
              <span v-else-if="st.activeId === a.id && st.status === 'error'" class="status error">出错</span>
              <span v-else-if="rowStatus(a.id) === 'error'" class="status error">出错</span>
              <span v-if="successText(a.id)" class="rate" :title="successTitle(a.id)">{{ successText(a.id) }}</span>
              <span class="sname">{{ a.name }}</span>
              <span v-if="a.version" class="ver">v{{ a.version }}</span>
              <Icon name="chevronDown" :size="13" class="caret" :class="{ on: capsOpen[a.id] }" />
              <input
                v-if="aliasEditing === a.id"
                v-model="aliasDraft"
                class="text-input alias-input"
                placeholder="两字别名，如 洛雪"
                maxlength="4"
                @click.stop
                @keydown.enter="commitAlias"
                @blur="commitAlias"
              />
            </div>
            <div class="api-desc">
              {{ a.description || '—' }}<template v-if="a.author"> · {{ a.author }}</template>
            </div>
            <div v-if="st.activeId === a.id && st.status === 'error'" class="api-err">{{ st.message }}</div>
            <div v-else-if="st.activeId !== a.id && rowStatus(a.id) === 'error'" class="api-err">{{ rowMessage(a.id) }}</div>
            <div v-if="capsOpen[a.id]" class="caps">
              <template v-if="capsOf(a.id)">
                <span v-for="sc in SOURCES" :key="sc" class="cap" :class="{ off: !capsOf(a.id)![sc] }">
                  {{ SOURCE_NAMES[sc] }}<template v-if="capsOf(a.id)![sc]"> · {{ capsOf(a.id)![sc]!.qualitys.join('/') }}</template>
                </span>
              </template>
              <span v-else class="cap off">未加载，启用后才有能力表</span>
            </div>
          </div>
          <a v-if="isWebUrl(a.homepage)" class="link" :href="a.homepage" :title="a.homepage" @click.prevent="openLink(a.homepage)"><Icon name="link" :size="15" /></a>
          <button class="del" title="移除" @click="remove(a.id, a.name)"><Icon name="trash" :size="15" /></button>
        </div>

        </div>

        <div class="seg-head">
          <b>备用</b>
          <span class="muted">{{ standbySources.length }}</span>
          
        </div>
        <div class="card" data-seg="1">
        <div v-if="!standbySources.length" class="row muted">没有备用源</div>
        <div
          v-for="a in standbySources"
          :key="a.id"
          class="row api"
          :class="{ active: st.activeId === a.id, dragging: dragId === a.id }"
          :style="
            dragId === a.id
              ? { transform: `translateY(${dragShift}px) scale(1.008)` }
              : rowShifts[a.id]
                ? { transform: `translateY(${rowShifts[a.id]}px)` }
                : undefined
          "
          :data-id="a.id"
          @contextmenu.prevent="sourceMenu($event, a.id)"
        >
          <button class="grip" aria-label="拖动排序" @pointerdown="startDrag($event, a.id)">
            <svg viewBox="0 0 10 16" width="10" height="16" aria-hidden="true" fill="currentColor">
              <circle cx="3" cy="3" r="1.3" /><circle cx="7" cy="3" r="1.3" />
              <circle cx="3" cy="8" r="1.3" /><circle cx="7" cy="8" r="1.3" />
              <circle cx="3" cy="13" r="1.3" /><circle cx="7" cy="13" r="1.3" />
            </svg>
          </button>
          <input class="switch" type="checkbox" checked :disabled="busy" :title="'停用'" @change="toggle(a.id, false)" />
          <div class="api-info" :class="{ clickable: true }" @click="toggleCaps(a.id)">
            <div class="api-name">
              <span v-if="userApiAlias[a.id]" class="alias" :title="`播放条上显示「${userApiAlias[a.id]}」`">{{ userApiAlias[a.id] }}</span>
              <span v-if="st.activeId === a.id && st.status === 'loading'" class="status">加载中</span>
              <span v-else-if="st.activeId === a.id && st.status === 'error'" class="status error">出错</span>
              <span v-else-if="rowStatus(a.id) === 'error'" class="status error">出错</span>
              <span v-if="successText(a.id)" class="rate" :title="successTitle(a.id)">{{ successText(a.id) }}</span>
              <span class="sname">{{ a.name }}</span>
              <span v-if="a.version" class="ver">v{{ a.version }}</span>
              <Icon name="chevronDown" :size="13" class="caret" :class="{ on: capsOpen[a.id] }" />
              <input
                v-if="aliasEditing === a.id"
                v-model="aliasDraft"
                class="text-input alias-input"
                placeholder="两字别名，如 洛雪"
                maxlength="4"
                @click.stop
                @keydown.enter="commitAlias"
                @blur="commitAlias"
              />
            </div>
            <div class="api-desc">
              {{ a.description || '—' }}<template v-if="a.author"> · {{ a.author }}</template>
            </div>
            <div v-if="st.activeId === a.id && st.status === 'error'" class="api-err">{{ st.message }}</div>
            <div v-else-if="st.activeId !== a.id && rowStatus(a.id) === 'error'" class="api-err">{{ rowMessage(a.id) }}</div>
            <div v-if="capsOpen[a.id]" class="caps">
              <template v-if="capsOf(a.id)">
                <span v-for="sc in SOURCES" :key="sc" class="cap" :class="{ off: !capsOf(a.id)![sc] }">
                  {{ SOURCE_NAMES[sc] }}<template v-if="capsOf(a.id)![sc]"> · {{ capsOf(a.id)![sc]!.qualitys.join('/') }}</template>
                </span>
              </template>
              <span v-else class="cap off">未加载，启用后才有能力表</span>
            </div>
          </div>
          <a v-if="isWebUrl(a.homepage)" class="link" :href="a.homepage" :title="a.homepage" @click.prevent="openLink(a.homepage)"><Icon name="link" :size="15" /></a>
          <button class="del" title="移除" @click="remove(a.id, a.name)"><Icon name="trash" :size="15" /></button>
        </div>

        </div>

        <div class="seg-head">
          <b>未启用</b>
          <span class="muted">{{ disabledSources.length }}</span>
          
        </div>
        <div class="card" data-seg="2">
        <div v-if="!disabledSources.length" class="row muted">所有源都已启用</div>
        <div
          v-for="a in disabledSources"
          :key="a.id"
          class="row api off"
          :class="{ active: st.activeId === a.id, dragging: dragId === a.id }"
          :style="
            dragId === a.id
              ? { transform: `translateY(${dragShift}px) scale(1.008)` }
              : rowShifts[a.id]
                ? { transform: `translateY(${rowShifts[a.id]}px)` }
                : undefined
          "
          :data-id="a.id"
          @contextmenu.prevent="sourceMenu($event, a.id)"
        >
          <button class="grip" aria-label="拖动排序" @pointerdown="startDrag($event, a.id)">
            <svg viewBox="0 0 10 16" width="10" height="16" aria-hidden="true" fill="currentColor">
              <circle cx="3" cy="3" r="1.3" /><circle cx="7" cy="3" r="1.3" />
              <circle cx="3" cy="8" r="1.3" /><circle cx="7" cy="8" r="1.3" />
              <circle cx="3" cy="13" r="1.3" /><circle cx="7" cy="13" r="1.3" />
            </svg>
          </button>
          <input class="switch" type="checkbox"  :disabled="busy" :title="'启用'" @change="toggle(a.id, true)" />
          <div class="api-info" :class="{ clickable: true }" @click="toggleCaps(a.id)">
            <div class="api-name">
              <span v-if="userApiAlias[a.id]" class="alias" :title="`播放条上显示「${userApiAlias[a.id]}」`">{{ userApiAlias[a.id] }}</span>
              <span v-if="st.activeId === a.id && st.status === 'loading'" class="status">加载中</span>
              <span v-else-if="st.activeId === a.id && st.status === 'error'" class="status error">出错</span>
              <span v-else-if="rowStatus(a.id) === 'error'" class="status error">出错</span>
              <span v-if="successText(a.id)" class="rate" :title="successTitle(a.id)">{{ successText(a.id) }}</span>
              <span class="sname">{{ a.name }}</span>
              <span v-if="a.version" class="ver">v{{ a.version }}</span>
              <Icon name="chevronDown" :size="13" class="caret" :class="{ on: capsOpen[a.id] }" />
              <input
                v-if="aliasEditing === a.id"
                v-model="aliasDraft"
                class="text-input alias-input"
                placeholder="两字别名，如 洛雪"
                maxlength="4"
                @click.stop
                @keydown.enter="commitAlias"
                @blur="commitAlias"
              />
            </div>
            <div class="api-desc">
              {{ a.description || '—' }}<template v-if="a.author"> · {{ a.author }}</template>
            </div>
            <div v-if="st.activeId === a.id && st.status === 'error'" class="api-err">{{ st.message }}</div>
            <div v-else-if="st.activeId !== a.id && rowStatus(a.id) === 'error'" class="api-err">{{ rowMessage(a.id) }}</div>
            <div v-if="capsOpen[a.id]" class="caps">
              <template v-if="capsOf(a.id)">
                <span v-for="sc in SOURCES" :key="sc" class="cap" :class="{ off: !capsOf(a.id)![sc] }">
                  {{ SOURCE_NAMES[sc] }}<template v-if="capsOf(a.id)![sc]"> · {{ capsOf(a.id)![sc]!.qualitys.join('/') }}</template>
                </span>
              </template>
              <span v-else class="cap off">未加载，启用后才有能力表</span>
            </div>
          </div>
          <a v-if="isWebUrl(a.homepage)" class="link" :href="a.homepage" :title="a.homepage" @click.prevent="openLink(a.homepage)"><Icon name="link" :size="15" /></a>
          <button class="del" title="移除" @click="remove(a.id, a.name)"><Icon name="trash" :size="15" /></button>
        </div>
        </div>
      </div>

      <div v-if="st.alert" class="card alert">
        <div class="row"><b>自定义源更新提示</b></div>
        <div class="row pre">{{ st.alert.log }}</div>
        <div v-if="isWebUrl(st.alert.updateUrl)" class="row">
          <a :href="st.alert.updateUrl" class="pill-btn small" @click.prevent="openLink(st.alert.updateUrl)">前往更新</a>
        </div>
      </div>
      <button v-if="st.logs.length" class="logs-toggle" @click="showLogs = !showLogs">{{ showLogs ? '隐藏' : '查看' }}脚本日志（{{ st.logs.length }}）</button>
      <div v-if="showLogs" class="card logs">
        <div v-for="(l, i) in st.logs" :key="i" class="log" :class="l.level">{{ l.message }}</div>
      </div>

        </section>
        <section v-show="tab === 'play'" class="pane">
      <h2 class="group-title">播放</h2>
      <div class="card">
        <div class="row">
          <span class="label">首选音质</span>
          <button class="select" @click="pickMenu($event, settings.quality, TIER_SEL, v => (settings.quality = v))">
            <span class="cur">{{ tierName(settings.quality) }}</span>
          </button>
        </div>
        <div class="row">
          <span class="label">播放出错时自动播放下一首</span>
          <input v-model="settings.autoSkip" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="label">默认平台</span>
          <button class="select" @click="pickMenu($event, settings.source, SRC_SEL, v => (settings.source = v))">
            <span class="cur">{{ SOURCE_NAMES[settings.source] }}</span>
          </button>
        </div>
        <div class="row">
          <span class="label">音频缓存</span>
          <span class="muted">{{ cacheInfo.count ? `${cacheInfo.label} · ${cacheInfo.count} 首` : '空' }}</span>
          <button class="pill-btn small ghost" :disabled="!cacheInfo.count" @click="clearCache">清除</button>
        </div>
        <div class="row">
          <span class="label">缓存上限</span>
          <input
            v-model.number="settings.cacheLimitMB"
            type="range"
            min="500"
            max="10240"
            step="500"
            class="slider"
            @change="void commitCacheLimit()"
          />
          <span class="val">{{ cacheLimitText }}</span>
        </div>
      </div>

        </section>
        <section v-show="tab === 'download'" class="pane">
      <h2 class="group-title">下载</h2>
      <div class="card">
        <div class="row">
          <span class="label">下载目录</span>
          <input v-model="dlDir" class="text-input" placeholder="默认为系统「音乐」文件夹下的 XM" @keydown.enter="saveDownload" />
          <button class="pill-btn small ghost" @click="pickDir">选择…</button>
          <button class="pill-btn small ghost" @click="saveDownload">保存</button>
        </div>
        <div class="row">
          <span class="label">默认下载音质</span>
          <button
            class="select"
            @click="pickMenu($event, settings.downloadQuality, TIER_SEL, v => (settings.downloadQuality = v))"
          >
            <span class="cur">{{ tierName(settings.downloadQuality) }}</span>
          </button>
        </div>
        <div class="row">
          <span class="label">并行数</span>
          <button
            class="select"
            @click="pickMenu($event, dlParallel, PARALLEL_SEL, v => { dlParallel = v; saveDownload() })"
          >
            <span class="cur">{{ PARALLEL_SEL.find(o => o.value === dlParallel)?.label ?? dlParallel }}</span>
          </button>
        </div>
        <div class="row">
          <span class="label">文件命名</span>
          <button
            class="select"
            @click="pickMenu($event, dlFileName, FNAME_SEL, v => { dlFileName = v; saveDownload() })"
          >
            <span class="cur">{{ fnameName }}</span>
          </button>
        </div>
        <div class="row">
          <span class="label">跳过已存在</span>
          <input v-model="dlSkipExisting" type="checkbox" class="switch" @change="saveDownload" />
        </div>
      </div>

        </section>
        <section v-show="tab === 'lyric'" class="pane">
      <h2 class="group-title">播放器歌词</h2>
      <div class="card">
        <LyricSettings />
      </div>
        </section>

                <section v-show="tab === 'dlyric'" class="pane">
      <h2 class="group-title">桌面歌词</h2>
      <div class="card">
        <div class="row">
          <span class="label">桌面歌词</span>
          <input
            v-model="settings.desktopLyrics"
            type="checkbox"
            class="switch"
            :disabled="busyLyrics"
            @change="toggleDesktopLyrics"
          />
        </div>
        <template v-if="settings.desktopLyrics">
          <div class="row">
            <span class="label">解锁悬浮窗</span>
            <button class="pill-btn small ghost" @click="unlockLyrics">解锁</button>
          </div>
          <div class="row">
            <span class="label">行距</span>
            <input v-model.number="settings.dlLineGap" type="range" min="0" max="30" step="2" class="slider" />
            <span class="val">{{ settings.dlLineGap }}px</span>
          </div>
          <div class="row">
            <span class="label">字号</span>
            <input
              v-model.number="settings.dlFontSize"
              type="range"
              min="16"
              max="48"
              step="2"
              class="slider"
              @change="applyLyricsSize"
            />
            <span class="val">{{ settings.dlFontSize }}px</span>
          </div>
          <div class="row">
            <span class="label">字重</span>
            <input v-model.number="settings.dlWeight" type="range" min="300" max="900" step="100" class="slider" />
            <span class="val">{{ settings.dlWeight }}</span>
          </div>
          <div class="row">
            <span class="label">显示翻译</span>
            <input v-model="settings.dlShowTranslation" type="checkbox" class="switch" />
          </div>
          <div class="row">
            <span class="label">显示罗马音</span>
            <input v-model="settings.dlShowRoma" type="checkbox" class="switch" />
          </div>
          <div class="row">
            <span class="label">宽度</span>
            <input
              v-model.number="settings.dlWidth"
              type="range"
              min="400"
              max="1100"
              step="20"
              class="slider"
              @change="applyLyricsSize"
            />
            <span class="val">{{ settings.dlWidth }}px</span>
          </div>
          <div class="row">
            <span class="label">颜色</span>
            <button class="select" @click="pickMenu($event, settings.dlColor, DLCOLOR_SEL, v => (settings.dlColor = v))">
              <span class="cur">{{ dlColorName }}</span>
            </button>
          </div>
          <div class="row">
            <span class="label">透明度</span>
            <input
              v-model.number="settings.dlOpacity"
              type="range"
              min="0.3"
              max="1"
              step="0.05"
              class="slider"
            />
            <span class="val">{{ Math.round(settings.dlOpacity * 100) }}%</span>
          </div>
          <div class="row">
            <span class="label">暂停时隐藏</span>
            <input v-model="settings.dlPauseHide" type="checkbox" class="switch" />
          </div>
          <div class="row">
            <span class="label">对齐</span>
            <button
              class="select"
              @click="pickMenu($event, settings.dlAlign, ALIGN_SEL, v => (settings.dlAlign = v))"
            >
              <span class="cur">{{ alignName }}</span>
            </button>
          </div>
        </template>
      </div>

        </section>
        <section v-show="tab === 'data'" class="pane">
      <h2 class="group-title">数据</h2>
      <div class="card">
        <div v-for="it in DATA_ITEMS" :key="it.id" class="row">
          <span class="label">{{ it.label }}</span>
          <input v-model="dataSel[it.id]" type="checkbox" class="switch" />
        </div>
      </div>
      <div class="card">
        <div class="row">
          <span class="label">导出用户数据</span>
          <button class="pill-btn small ghost" :disabled="busyData" @click="doExport">{{ busyData ? '导出中…' : '导出到文件…' }}</button>
        </div>
        <div class="row">
          <span class="label">导入用户数据</span>
          <button class="pill-btn small ghost" :disabled="busyData" @click="doImport">{{ busyData ? '导入中…' : '从文件导入…' }}</button>
        </div>
      </div>

        </section>
        <section v-show="tab === 'look'" class="pane">
      <h2 class="group-title">外观</h2>
      <div class="card">
        <div class="row">
          <span class="label">全局主题</span>
          <Segmented v-model="settings.theme" :options="themeOpts" />
        </div>
        <div class="row">
          <span class="label">全局主题色</span>
          <div class="sw-wrap">
            <div class="swatches">
              <button
                v-for="(c, i) in settings.themeColors"
                :key="c + '-' + i"
                class="sw"
                :class="{ on: i === settings.themeColorIdx && !colorPreview }"
                :style="{ background: c }"
                :title="c"
                @click="pickSwatch(i)"
                @contextmenu.prevent="removeColor(i)"
              ></button>
              <button
                v-if="!colorPreview"
                class="sw add"
                title="添加主题色"
                @click="addColor"
              >
                <Icon name="plus" :size="13" />
              </button>
              <input
                ref="colorInput"
                type="color"
                class="color-input"
                @input="previewColor"
                @change="previewColor"
              />
            </div>
            <!-- 选色先预览，满意了再确定：确定才加进上面那一排，取消回到原来的色 -->
            <div v-if="colorPreview" class="sw-confirm">
              <span class="sw-preview" :style="{ background: colorPreview }"></span>
              <span class="sw-hex">{{ colorPreview }}</span>
              <button class="pill-btn small" @click="confirmColor">确定</button>
              <button class="pill-btn small ghost" @click="cancelColor">取消</button>
            </div>
          </div>
        </div>
        <div class="row">
          <span class="label">配色方案</span>
          <button class="pick" @click="pickScheme">
            <span class="ellipsis">{{ schemeLabel }}</span>
            <Icon name="chevronDown" :size="11" :stroke="2" />
          </button>
        </div>
        <div class="row">
          <span class="label">应用背景</span>
          <button class="pick" @click="pickBack">
            <span class="ellipsis">{{ backLabel }}</span>
            <Icon name="chevronDown" :size="11" :stroke="2" />
          </button>
        </div>
        <div v-if="settings.background === 'image'" class="row">
          <span class="label">背景图片</span>
          <button class="pill-btn small ghost" @click="pickBgImage">
            {{ settings.backgroundImage ? '更换图片…' : '选择图片…' }}
          </button>
          <button v-if="settings.backgroundImage" class="pill-btn small ghost" @click="settings.backgroundImage = ''">清除</button>
        </div>
        <div class="row">
          <span class="label">胶囊液态玻璃</span>
          <Segmented v-model="settings.liquidGlass" :options="liquidOpts" />
        </div>
        <div class="row">
          <span class="label">播放页流光</span>
          <input v-model="settings.npFlow" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="label">播放条</span>
          <Segmented v-model="settings.playerStyle" :options="dockOpts" />
        </div>
        <div class="row">
          <span class="label">播放条宽度</span>
          <input v-model.number="settings.playerWidth" type="range" min="60" max="100" step="1" class="slider" />
          <span class="val">{{ settings.playerWidth }}%</span>
        </div>
      </div>
        </section>
      </div>
    </div>
  </div>
</template>

<style scoped>
.settings {
  max-width: 1060px;
}
/* 左导航 + 右内容（QueMusic 设置页的分节结构：左边一列图标文字，右边只放当前分节） */
.settings-body {
  display: flex;
  align-items: flex-start;
  gap: clamp(12px, 2.2vw, 36px);
}
.set-ver {
  margin-top: auto;
  padding: 10px 10px 2px;
  font-size: 11px;
  letter-spacing: 0.3px;
  color: var(--t3);
  opacity: 0.75;
}

.set-nav {
  position: sticky;
  top: 0;
  /* 二级导航也跟着窗口按比例收（176 → 118），别一直占死 176 */
  width: clamp(118px, 14vw, 176px);
  min-width: 0;
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding-top: 2px;
}
.set-tab {
  display: flex;
  align-items: center;
  gap: 10px;
  height: 36px;
  padding: 0 12px;
  border-radius: 10px;
  /* 窄时四个字的「播放器歌词」放不下就省略，绝不换行把行高顶开 */
  white-space: nowrap;
  overflow: hidden;
  font-size: 13.5px;
  color: var(--text-2);
  text-align: left;
  transition: background 0.14s, color 0.14s;
}
.set-tab .t {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.set-tab :deep(.icon) {
  color: var(--text-3);
  flex: none;
  transition: color 0.14s;
}
.set-tab:hover {
  background: var(--fill);
  color: var(--text);
}
.set-tab:hover :deep(.icon) {
  color: var(--text-2);
}
.set-tab.on {
  background: var(--accent);
  color: #fff;
  font-weight: 600;
}
.set-tab.on :deep(.icon) {
  color: #fff;
}
.set-panes {
  flex: 1;
  min-width: 0;
  padding-bottom: 40px;
}
.pane {
  animation: pane-in 0.24s var(--ease-spring);
}
.pane > .group-title:first-child {
  margin-top: 4px;
}
@keyframes pane-in {
  from {
    opacity: 0;
    transform: translateY(6px) scale(0.995);
  }
  to {
    opacity: 1;
    transform: none;
  }
}
/* Same section marker as the rest of the app: short blue bar + bold title. */
.group-title {
  display: flex;
  align-items: center;
  gap: 9px;
  margin: 30px 0 10px 2px;
  font-size: 14.5px;
  font-weight: 700;
  color: var(--text);
  letter-spacing: -0.01em;
}
.group-title::before {
  content: '';
  width: 3px;
  height: 14px;
  border-radius: 2px;
  background: var(--accent);
}
.hint {
  margin: 0 4px 10px;
  color: var(--text-2);
  font-size: 12px;
  line-height: 1.55;
}
.card {
  border-radius: var(--radius-card);
  background: var(--card);
  box-shadow: var(--shadow-card);
  border: 1px solid var(--card-border);
  overflow: hidden;
}
.row {
  display: flex;
  align-items: center;
  gap: clamp(8px, 1vw, 12px);
  min-height: 50px;
  padding: 9px clamp(10px, 1.2vw, 16px);
}
/* 行里的控件（下拉/滑杆/按钮/开关）宽度一律不动，让位给文字那一列 */
.row > *:not(.label) {
  flex: none;
}
.row .select,
.row .seg {
  max-width: 46%;
  min-width: 0;
}
.row + .row {
  border-top: 1px solid var(--sep);
}
.label {
  flex: 1;
  /* 一行放不下的说明文字走省略号，不换行、不顶开行高 */
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.muted {
  color: var(--text-2);
}
.api {
  align-items: flex-start;
  transition: background 0.14s ease, box-shadow 0.18s ease, transform 0.18s var(--ease-spring);
  padding-top: 12px;
  padding-bottom: 12px;
}
.radio {
  margin-top: 2px;
  width: 18px;
  height: 18px;
  flex: none;
  border-radius: 50%;
  box-shadow: inset 0 0 0 1.5px var(--text-3);
  display: grid;
  place-items: center;
}
.radio.on {
  background: var(--accent);
  box-shadow: none;
}
.radio.on span {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #fff;
}
.seg-sep {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px 6px;
  font-size: 12px;
  color: var(--text-2);
  border-top: 1px solid var(--sep);
}
.seg-sep:first-child {
  border-top: 0;
}
.api .alias {
  padding: 0 7px;
  height: 18px;
  line-height: 18px;
  border-radius: 5px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 11.5px;
  font-weight: 700;
}
.alias-input {
  width: 110px;
  height: 24px;
  margin-left: 6px;
}
.src-head {
  display: flex;
  align-items: baseline;
  gap: 8px;
  margin: 18px 0 8px;
  font-size: 13px;
}
.src-head b {
  font-weight: 650;
}
.src-head .small {
  font-size: 11.5px;
}
.grip {
  margin-top: 3px;
  flex: none;
  width: 14px;
  height: 22px;
  display: grid;
  place-items: center;
  color: var(--text-3);
  cursor: grab;
  touch-action: none;
}
.grip:hover {
  color: var(--text-2);
}
.grip-ph {
  width: 14px;
  flex: none;
}
.grip:active {
  cursor: grabbing;
}
.api > .switch {
  margin-top: 1px;
  flex: none;
}
/* 拖动中：照 CyShineMusic 的 proxyDecorator —— 不是描边，而是"卡片抬起来"
   （同色底 + elevation 6 的阴影 + 圆角 + 轻微放大），松手落回原样 */
.api.dragging {
  background: var(--bg-elev);
  border-radius: 10px;
  border-color: transparent;
  box-shadow: 0 10px 26px rgba(16, 24, 40, 0.2), 0 3px 8px rgba(16, 24, 40, 0.1);
  position: relative;
  z-index: 3;
  user-select: none;
  /* 跟手的东西不能有过渡，否则会"追不上"指针 */
  transition: background 0.14s ease, box-shadow 0.18s ease;
}
/* 三段框：主力 / 备用 / 未启用 各自一块，中间留白，拖动时不会互相盖住 */
.src-list {
  display: flex;
  flex-direction: column;
  gap: 0;
}
/* 段标题（主力 / 备用 / 未启用）：放在框外面、卡片上方的留白处，三段一致 */
.seg-head {
  display: flex;
  align-items: baseline;
  gap: 8px;
  margin: 18px 0 7px;
  padding: 0 2px;
  font-size: 12.5px;
  color: var(--text-2);
}
.seg-head:first-child {
  margin-top: 4px;
}
.seg-head b {
  font-weight: 650;
  color: var(--text);
}
.seg-head .small {
  font-size: 11.5px;
}
/* 拖动时只有被抓起那一段保持清晰，另外两段淡下去 ——
   抬起来的卡片就不会显得是「糊」在备用/未启用的标题上面 */
.src-list:has(.api.dragging) .card:not(:has(.api.dragging)) {
  opacity: 0.45;
  transition: opacity 0.16s ease;
}
/* 拖动时标题也淡下去，别比抬起来的卡片还抢眼 */
.src-list:has(.api.dragging) .seg-head {
  opacity: 0.5;
  transition: opacity 0.16s ease;
}
/* 卡片默认裁圆角，抬起时的阴影需要溢出一点点 */
.card:has(.api.dragging),
.src-list:has(.api.dragging) .card {
  overflow: visible;
}
.card:has(.api.dragging) .api {
  will-change: transform;
}
/* 松手提交顺序的那一帧：位置必须瞬间落定，不能补间 */
.card.no-anim .api,
.src-list.no-anim .api {
  transition: none !important;
}
.api.off .api-name {
  color: var(--text-2);
}
.rate {
  font-size: 10.5px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--accent-soft);
  color: var(--accent);
  font-variant-numeric: tabular-nums;
}
.api-info {
  flex: 1;
  min-width: 0;
}
.api-name {
  font-weight: 600;
  display: flex;
  align-items: center;
  gap: 6px;
  /* 别名 + 成功率 + 脚本长名 + 版本号：窄窗口里允许折行，但不许顶出卡片 */
  flex-wrap: wrap;
  min-width: 0;
}
.api-name .sname {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.api-name .sname {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ver {
  font-weight: 500;
  font-size: 11px;
  color: var(--text-2);
}
.status {
  font-size: 10.5px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--fill);
}
.status.ok {
  color: #1f9d48;
  background: rgba(48, 209, 88, 0.15);
}
.status.error {
  color: #e5383b;
  background: rgba(255, 69, 58, 0.14);
}
.api-desc {
  margin-top: 2px;
  font-size: 12px;
  color: var(--text-2);
  /* 描述压成一行省略：窄的时候不要变成三四行把小卡片撑高 */
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.api-err {
  margin-top: 6px;
  font-size: 12px;
  color: #e5383b;
  user-select: text;
}
.api-info.clickable {
  cursor: pointer;
}
/* 展开指示：极淡的小三角，展开时转半圈 */
.caret {
  flex: none;
  margin-left: 1px;
  color: var(--text-3);
  opacity: 0.65;
  transition: transform 0.16s ease, opacity 0.16s ease;
}
.api-info:hover .caret {
  opacity: 1;
}
.caret.on {
  transform: rotate(180deg);
}
.caps {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
  cursor: default;
}
.cap {
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 5px;
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}
.cap.off {
  background: var(--fill);
  color: var(--text-3);
  text-decoration: line-through;
}
.link,
.del {
  width: 28px;
  height: 28px;
  border-radius: 6px;
  display: grid;
  place-items: center;
  color: var(--text-2);
}
.link:hover,
.del:hover {
  background: var(--fill);
}
.import {
  flex-wrap: wrap;
}
.import .text-input {
  flex: 1;
  min-width: 120px;
}
.alert .pre {
  white-space: pre-wrap;
  font-size: 12px;
  user-select: text;
}
.logs-toggle {
  margin: 8px 4px;
  font-size: 12px;
  color: var(--accent);
}
.logs {
  max-height: 220px;
  overflow: auto;
  padding: 8px 12px;
  font-family: ui-monospace, 'JetBrains Mono', monospace;
  font-size: 11px;
  user-select: text;
}
.log.error {
  color: #e5383b;
}
.log.warn {
  color: #c98a00;
}
/* 主题色色块 + 自绘下拉：跟播放页歌词设置同一套（原生 select 的展开列表是系统画的，跟这套 UI 不搭） */
.swatches {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.sw {
  width: 26px;
  height: 26px;
  flex: none;
  border-radius: 8px;
  border: 2px solid transparent;
  box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.08);
  transition: transform 0.16s var(--ease-spring), border-color 0.16s;
}
.sw:hover {
  transform: scale(1.08);
}
.sw.on {
  border-color: var(--text);
  box-shadow: inset 0 0 0 2px var(--panel);
}
.sw.add {
  display: grid;
  place-items: center;
  background: var(--fill);
  color: var(--text-2);
  box-shadow: none;
}
.color-input {
  position: absolute;
  width: 0;
  height: 0;
  opacity: 0;
  pointer-events: none;
}
/* 色块那一排 + 下面的「预览色 · 确定 / 取消」 */
.sw-wrap {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 8px;
  /* 色块 + 预览确认在窄窗口里不许顶出卡片 */
  max-width: 100%;
  min-width: 0;
}
.sw-confirm {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 28px;
  flex-wrap: wrap;
  max-width: 100%;
}
.sw-preview {
  width: 22px;
  height: 22px;
  flex: none;
  border-radius: 6px;
  box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.12);
}
.sw-hex {
  font-size: 12px;
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
  letter-spacing: 0.02em;
}
.pick {
  height: 30px;
  min-width: 118px;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 0 10px 0 13px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text);
  font-size: 12.5px;
}
.pick:hover {
  background: var(--fill-strong);
}
.pick .ellipsis {
  flex: 1;
  min-width: 0;
  text-align: left;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 现在是个按钮（点开项目自己的浮层菜单，不再用系统画的原生下拉） */
.select {
  appearance: none;
  -webkit-appearance: none;
  display: inline-flex;
  align-items: center;
  justify-content: flex-start;
  text-align: left;
  cursor: pointer;
  height: 30px;
  text-overflow: ellipsis;
  border-radius: 999px;
  border: 0;
  outline: none;
  padding: 0 26px 0 13px;
  background-color: var(--fill);
  background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='10' viewBox='0 0 24 24' fill='none' stroke='%236e6e73' stroke-width='2.4' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E");
  background-repeat: no-repeat;
  background-position: right 11px center;
  color: var(--text);
  font-size: 12.5px;
  font-weight: 500;
  transition: box-shadow 0.15s, background-color 0.15s;
}
.select:hover {
  background-color: var(--fill-strong);
}
/* 数值徽标：和开关一样高（19），挂在滑杆右边，替代原来跟在标题后面的「· 22px」 */
.val {
  flex: none;
  min-width: 38px;
  height: 19px;
  padding: 0 7px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text-2);
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  display: grid;
  place-items: center;
  white-space: nowrap;
}
/* 滑杆往左收一点，给右边的徽标让位 */
.row .slider {
  width: clamp(110px, 34%, 168px);
}
/* 数值文案长短不一（500 MB / 10.0 GB），宽度固定住，拖到最左时滑杆不会左右抖 */
.row .val {
  width: 48px;
  padding: 0;
}
.select .cur {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.select:focus-visible {
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.switch {
  appearance: none;
  width: 38px;
  height: 22px;
  border-radius: 11px;
  background: var(--fill-strong);
  position: relative;
  transition: background 0.2s;
  margin: 0;
}
.switch::after {
  content: '';
  position: absolute;
  left: 2px;
  top: 2px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  transition: transform 0.25s var(--ease-spring);
}
.switch:checked {
  background: var(--accent);
}
.switch:checked::after {
  transform: translateX(16px);
}
.about {
  line-height: 1.6;
}
</style>
