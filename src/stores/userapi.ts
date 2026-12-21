import { computed, reactive, ref } from 'vue'
import { api } from '../lib/api'
import type { UserApiInfo, UserApiStatus, ScriptStatus } from '../lib/types'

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
    clearTimeout(timer)
    if (status.status === 'loading') timer = setTimeout(refreshUserApi, 700)
  } catch (e) {
    console.warn('userapi', e)
  }
}
