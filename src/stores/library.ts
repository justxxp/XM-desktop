import { reactive, ref, watch } from 'vue'
import { api } from '../lib/api'
import type { MusicInfo, UserList } from '../lib/types'
import { debounce, uid } from '../lib/format'
import { settings } from './settings'

export interface Library {
  liked: UserList
  playlists: UserList[]
  recent: MusicInfo[]
}

export const library = reactive<Library>({
  liked: { id: 'love', name: '喜欢', createdAt: Date.now(), list: [] },
  playlists: [],
  recent: [],
})

let loaded = false

/**
 * 托盘右键的「播放列表」子菜单读的是 Rust 侧那份清单，所以歌单增删改都要同步
 * 过去。用 debounce 是因为拖拽排序时会连着变几十次。
 */
const pushTray = debounce(() => {
  if (!loaded) return
  // 歌曲内容一起推：轻量模式下主窗口已经销毁，Rust 侧要能自己开播
  const items: { id: string; name: string; songs: MusicInfo[] }[] = [
    { id: 'liked', name: library.liked.name || '喜欢', songs: library.liked.list },
  ]
  if (library.recent.length) items.push({ id: 'recent', name: '最近播放', songs: library.recent })
  for (const l of library.playlists) {
    items.push({ id: l.id, name: l.name || '未命名歌单', songs: l.list })
  }
  api.trayPlaylists(items, settings.quality, settings.volume).catch(() => {})
}, 1200)
watch(library, pushTray, { deep: true })

export async function loadLibrary() {
  try {
    const saved = await api.storeGet<Library>('library')
    if (saved) Object.assign(library, saved)
  } catch (e) {
    console.warn('library', e)
  }
  // 老存档里这一项还叫「我喜欢的音乐」，统一成短名，避免界面上两种叫法
  library.liked.name = '喜欢'
  loaded = true
  pushTray()
}
const save = debounce(() => {
  if (loaded) api.storeSet('library', library).catch(() => {})
}, 600)
watch(library, save, { deep: true })


const likedIds = () => new Set(library.liked.list.map(s => s.id))
let likedCache: Set<string> | null = null
/**
 * 响应式版本号：`isLiked` 命中缓存时不会去读 `library.liked.list`，
 * 渲染函数因此建立不了对喜欢列表的依赖（点了心形不变实心，要等别的
 * 响应式变化顺带重画才更新）。这里显式读一次版本号，保证每次点赞
 * 都能触发重渲染，同时保留 Set 缓存，不损性能。
 */
const likedVersion = ref(0)
watch(() => library.liked.list.length, () => (likedCache = null))

export function isLiked(song: MusicInfo | null | undefined): boolean {
  if (!song) return false
  void likedVersion.value
  likedCache ??= likedIds()
  return likedCache.has(song.id)
}

export function toggleLike(song: MusicInfo) {
  const i = library.liked.list.findIndex(s => s.id === song.id)
  if (i >= 0) library.liked.list.splice(i, 1)
  else library.liked.list.unshift(song)
  likedCache = null
  likedVersion.value++
}

export function addRecent(song: MusicInfo) {
  library.recent = [song, ...library.recent.filter(s => s.id !== song.id)].slice(0, 200)
}

export function createPlaylist(name: string, songs: MusicInfo[] = []): UserList {
  const l: UserList = { id: 'ul_' + uid(), name: name.trim() || '新建播放列表', createdAt: Date.now(), list: [] }
  library.playlists.push(l)
  addToList(l.id, songs)
  return library.playlists[library.playlists.length - 1]
}

export function findList(id: string): UserList | undefined {
  if (id === 'love') return library.liked
  return library.playlists.find(l => l.id === id)
}

export function addToList(id: string, songs: MusicInfo[]): number {
  const l = findList(id)
  if (!l) return 0
  const have = new Set(l.list.map(s => s.id))
  const fresh = songs.filter(s => !have.has(s.id))
  l.list.push(...fresh)
  return fresh.length
}

export function removeFromList(id: string, songIds: string[]) {
  const l = findList(id)
  if (!l) return
  const drop = new Set(songIds)
  l.list = l.list.filter(s => !drop.has(s.id))
}

export function deletePlaylist(id: string) {
  library.playlists = library.playlists.filter(l => l.id !== id)
}

export function renamePlaylist(id: string, name: string) {
  const l = findList(id)
  if (l && name.trim()) l.name = name.trim()
}
