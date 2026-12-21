import { computed, reactive, ref } from 'vue'
import { api } from '../lib/api'
import { QUALITY_RANK } from '../lib/types'
import type { Quality, Source, UserApiInfo, UserApiStatus, ScriptStatus } from '../lib/types'

export const userApiState = reactive({
  list: [] as UserApiInfo[],
  status: { activeId: null, status: 'none', message: null, sources: null, alert: null, logs: [], scripts: [] } as UserApiStatus,
})

/** 设置页里的展示顺序：只决定看起来的先后，不参与取链。 */
export const userApiOrder = ref<string[]>([])
let orderLoaded = false

export const userApiLabel = computed(() => {
  const s = userApiState.status
  const name = userApiState.list.find(a => a.id === s.activeId)?.name
  const standby = (s.scripts ?? []).filter(x => x.id !== s.activeId && x.status === 'ok' && x.enabled !== false).length
  switch (s.status) {
    case 'ok':
      return standby ? `自定义源「${name ?? ''}」可用，${standby} 个备用` : `自定义源「${name ?? ''}」可用`
    case 'loading':
      return '自定义源加载中'
    case 'error':
      return `自定义源出错：${s.message ?? ''}`
    default:
      return userApiState.list.length ? '自定义源都已停用，无法播放' : '未启用自定义源，无法播放'
  }
})

/**
 * 音源别名（两字短名，显示在播放胶囊上）。
 * 纯前端持久化在 store 的 `userApiAlias` 里 —— 不动 Rust 的 list.json，
 * 也不影响取链；via 是后端给的名字，按名字反查 id 即可。
 */
export const userApiAlias = reactive<Record<string, string>>({})
let aliasLoaded = false

async function loadAlias() {
  if (aliasLoaded) return
  aliasLoaded = true
  try {
    const raw = await api.storeGet<Record<string, string>>('userApiAlias')
    if (raw && typeof raw === 'object') {
      for (const [k, v] of Object.entries(raw)) if (typeof v === 'string' && v) userApiAlias[k] = v
    }
  } catch {
    /* 没有这个键就用名字前两字 */
  }
}

export function idOfViaName(name: string | undefined | null): string {
  if (!name) return ''
  return userApiState.list.find(a => a.name === name)?.id ?? ''
}

/** 别名优先，没设就取名字前两个字；名字都没有就空（不显示徽标）。 */
export function aliasOf(id: string | undefined | null, name?: string | null): string {
  const key = id || idOfViaName(name)
  if (key && userApiAlias[key]) return userApiAlias[key]
  const n = name || userApiState.list.find(a => a.id === key)?.name || ''
  return n.slice(0, 2)
}

export function setAlias(id: string, alias: string) {
  const v = alias.trim().slice(0, 4)
  if (v) userApiAlias[id] = v
  else delete userApiAlias[id]
  void api.storeSet('userApiAlias', { ...userApiAlias }).catch(() => {})
}

export function scriptStatusOf(id: string): ScriptStatus | undefined {
  return (userApiState.status.scripts ?? []).find(x => x.id === id)
}

/** 默认启用：老配置里没有这个字段，按以前的行为一律当启用。 */
export function enabledOf(id: string): boolean {
  return scriptStatusOf(id)?.enabled !== false
}

export function enabledCount(): number {
  return userApiState.list.filter(a => enabledOf(a.id)).length
}

export function successText(id: string): string {
  const s = scriptStatusOf(id)
  if (!s || s.ok + s.fail === 0) return ''
  return `${Math.round((100 * s.ok) / (s.ok + s.fail))}%`
}

export function successTitle(id: string): string {
  const s = scriptStatusOf(id)
  if (!s || s.ok + s.fail === 0) return '还没有取链记录'
  return `成功 ${s.ok} 次 / 失败 ${s.fail} 次`
}

/** 按拖出来的顺序排，没排过的接在后面（保持导入先后）。 */
export const orderedSources = computed(() => {
  const byId = new Map(userApiState.list.map(a => [a.id, a]))
  const out: UserApiInfo[] = []
  for (const id of userApiOrder.value) {
    const a = byId.get(id)
    if (a) {
      out.push(a)
      byId.delete(id)
    }
  }
  out.push(...byId.values())
  return out
})

export function saveOrder(ids: string[]) {
  userApiOrder.value = ids.slice()
  void api.storeSet('userApiOrder', userApiOrder.value).catch(() => {})
}

async function loadOrder() {
  if (orderLoaded) return
  orderLoaded = true
  try {
    const raw = await api.storeGet<string[]>('userApiOrder')
    if (Array.isArray(raw)) userApiOrder.value = raw.filter((x): x is string => typeof x === 'string')
  } catch {
    /* 旧版本没有这个键，按导入顺序即可 */
  }
}

/**
 * 某平台在当前启用音源里**声明支持**的档位（从高到低）。
 * 取并集而不是只看首选源：后端取链会按顺序遍历所有启用源，任何一个源声明支持，
 * 这一档就真的可能拿到，菜单里就该列出来。
 */
export function sourceQualityCaps(source: Source): Quality[] {
  const st = userApiState.status
  const map = st.allSources ?? {}
  const ids = (st.scripts ?? []).filter(x => x.status === 'ok' && x.enabled !== false).map(x => x.id)
  const set = new Set<string>()
  if (ids.length) {
    for (const id of ids) for (const q of map[id]?.sources?.[source]?.qualitys ?? []) set.add(q)
  } else {
    // 老状态没有 allSources：只能看首选源那一张表
    for (const q of st.sources?.sources?.[source]?.qualitys ?? []) set.add(q)
  }
  return QUALITY_RANK.filter(q => set.has(q))
}

export async function setEnabled(id: string, enabled: boolean) {
  userApiState.status = await api.userApiSetEnabled(id, enabled)
  await refreshUserApi()
}

let timer: ReturnType<typeof setTimeout> | undefined
export async function refreshUserApi() {
  try {
    const [list, status] = await Promise.all([api.userApiList(), api.userApiStatus()])
    userApiState.list = list
    userApiState.status = status
    void loadOrder()
    void loadAlias()
    clearTimeout(timer)
    if (status.status === 'loading') timer = setTimeout(refreshUserApi, 700)
  } catch (e) {
    console.warn('userapi', e)
  }
}
