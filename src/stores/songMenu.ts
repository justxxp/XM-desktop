import type { Router } from 'vue-router'
import { QUALITY_NAMES, trackQualities } from '../lib/types'
import type { MusicInfo, Quality } from '../lib/types'
import { addToList, createPlaylist, isLiked, library, removeFromList, toggleLike } from './library'
import { addToQueue, playNext, playSong } from './player'
import { addDownloads } from './download'
import { current, player } from './player'
import { downloadQualityLabel, downloadQualityValue } from './settings'
import { openMenu, toast, type MenuItem } from './ui'

/** Right-click / "…" menu for one or more songs. */
export function songMenu(
  e: MouseEvent,
  songs: MusicInfo[],
  opts: { router?: Router; listId?: string; extra?: MenuItem[] } = {},
) {
  if (!songs.length) return
  const one = songs.length === 1 ? songs[0] : null
  const liked = one ? isLiked(one) : false
  const items: MenuItem[] = []
  const queue = async (q: Quality | 'best') => {
    try {
      const n = await addDownloads(songs, q)
      toast(n > 1 ? `已加入下载队列 ${n} 首` : `已开始下载「${songs[0].name}」`)
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), 'error', 4000)
    }
  }
  if (one) {
    items.push({ label: '播放', action: () => playSong(one) })
    items.push({ label: '下一首播放', action: () => playNext(one) })
  }
  items.push({ label: '添加到待播清单', action: () => addToQueue(songs) })
  items.push({ divider: true, label: '' })
  if (one) items.push({ label: liked ? '取消喜欢' : '喜欢', action: () => toggleLike(one) })
  items.push({
    label: '添加到播放列表',
    children: [
      {
        label: '新建播放列表…',
        action: () => {
          const l = createPlaylist(one ? one.name : `新建播放列表 ${library.playlists.length + 1}`, songs)
          toast(`已创建「${l.name}」`)
        },
      },
      ...(library.playlists.length ? [{ divider: true, label: '' }] : []),
      ...library.playlists.map(l => ({
        label: l.name,
        action: () => {
          const n = addToList(l.id, songs)
          toast(n ? `已添加到「${l.name}」` : '歌曲已在列表中')
        },
      })),
    ],
  })
  // 按这首歌**真实带的档位**列（平台/脚本没声明 master 之类就不会出现），
  // 每档后面直接跟上音源给的真实文件大小，没有就不显示——和 CY 一个逻辑。
  const track = trackQualities(one?.meta)
  const qualities: Quality[] = track.length ? track.map(t => t.q) : ['128k', '320k', 'flac', 'flac24bit']
  const sizeOf = (q: Quality) => track.find(t => t.q === q)?.size ?? null
  // 「当前音质」必须是这首歌真的在放的音质（后端取链命中的那一档），
  // 不是设置里的偏好。菜单对象不是当前播放曲时，回落到「默认下载音质」。
  const liveQ = one && current.value?.id === one.id ? player.quality : null
  const headLabel = liveQ ? `当前音质（${QUALITY_NAMES[liveQ]}）` : `下载音质（${downloadQualityLabel()}）`
  const headQ: Quality | 'best' = liveQ ?? downloadQualityValue()
  items.push({
    label: songs.length > 1 ? `下载 ${songs.length} 首` : '下载',
    children: [
      { label: headLabel, action: () => void queue(headQ) },
      { divider: true, label: '' },
      ...qualities.map(q => {
        const sz = sizeOf(q)
        return { label: sz ? `${QUALITY_NAMES[q]} · ${sz}` : QUALITY_NAMES[q], action: () => void queue(q) }
      }),
    ],
  })
  if (opts.listId) {
    items.push({ label: '从列表中移除', danger: true, action: () => removeFromList(opts.listId!, songs.map(s => s.id)) })
  }
  if (one && opts.router) {
    items.push({ divider: true, label: '' })
    items.push({ label: `搜索歌手「${one.singer.split('、')[0]}」`, action: () => opts.router!.push({ path: '/search', query: { q: one.singer.split('、')[0] } }) })
    items.push({ label: `搜索歌名「${one.name}」`, action: () => opts.router!.push({ path: '/search', query: { q: one.name } }) })
    if (one.meta.albumName) items.push({ label: `搜索专辑「${one.meta.albumName}」`, action: () => opts.router!.push({ path: '/search', query: { q: one.meta.albumName } }) })
  }
  if (one) {
    items.push({
      label: '复制歌名',
      action: () => {
        void navigator.clipboard?.writeText(`${one.name} - ${one.singer}`)
        toast('已复制')
      },
    })
  }
  if (opts.extra?.length) items.push({ divider: true, label: '' }, ...opts.extra)
  openMenu(e, items)
}
