<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted } from 'vue'
import {
  clearFinished, dl, openDownloadDir, progressOf, refreshDownloads, removeDownload,
  retryDownload, setPaused, startPolling, stopPolling,
} from '../stores/download'
import { QUALITY_NAMES } from '../lib/types'
/** 任务里可能存着 'best'（默认下载音质=最高），要有可读文案而不是空白 */
const qualText = (q: string) => (q === 'best' ? '最高（自动）' : (QUALITY_NAMES as Record<string, string>)[q] ?? q)
/** 下完的显示真实音质；还没拿到（进行中/失败）才回落到任务里那个预设值 */
const jobQual = (j: { quality: string; actualQuality?: string }) => qualText(j.actualQuality || j.quality)
import type { DownloadJob } from '../lib/types'
import { confirmDialog, toast } from '../stores/ui'
import Cover from '../components/Cover.vue'
import Icon from '../components/Icon.vue'

const active = computed(() => dl.jobs.filter(j => j.state === 'running' || j.state === 'pending'))
const finished = computed(() => dl.jobs.filter(j => j.state === 'done' || j.state === 'failed'))

function sizeText(bytes: number): string {
  if (!bytes) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB']
  let n = bytes
  let i = 0
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${n < 10 && i > 0 ? n.toFixed(1) : Math.round(n)} ${units[i]}`
}

function pct(j: DownloadJob): string {
  const p = progressOf(j)
  return p === null ? '0%' : `${Math.round(p * 100)}%`
}

function progressWidth(j: DownloadJob): string {
  const p = progressOf(j)
  if (j.state === 'pending' || p === null) return '0%'
  return `${Math.max(2, Math.round(p * 100))}%`
}

function progressText(j: DownloadJob): string {
  if (j.state === 'pending') return '排队中'
  if (!j.total) return j.done ? sizeText(j.done) : '连接中…'
  return `${sizeText(j.done)} / ${sizeText(j.total)}`
}

async function open() {
  try {
    await openDownloadDir()
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error')
  }
}

async function retry(j: DownloadJob) {
  try {
    await retryDownload(j.id)
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

async function drop(j: DownloadJob) {
  const running = j.state === 'running' || j.state === 'pending'
  if (running && !(await confirmDialog(`取消下载「${j.name}」？`, { okLabel: '取消下载', danger: true }))) return
  await removeDownload(j.id)
}

async function togglePause() {
  try {
    // 暂停只挡还没开工的：正在传的那几首会照常下完，提示里说清楚，别让人以为没生效
    const running = dl.jobs.filter(j => j.state === 'running').length
    await setPaused(!dl.paused)
    toast(
      dl.paused
        ? running
          ? `已暂停：正在下载的 ${running} 首会下完，其余排队等你恢复`
          : '已暂停下载队列'
        : '已恢复下载队列',
    )
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 'error')
  }
}

async function clearAll() {
  if (!(await confirmDialog('清空已完成的记录？（文件仍保留在下载目录）', { okLabel: '清空' }))) return
  const n = await clearFinished()
  toast(`已清理 ${n} 条记录`)
}

onMounted(() => {
  void refreshDownloads()
  startPolling()
})
onBeforeUnmount(stopPolling)
</script>

<template>
  <div class="page downloads">
    <div class="head">
      <h1 class="page-title">下载</h1>
      <div class="head-actions">
        <button v-if="active.length || dl.paused" class="pill-btn small ghost" @click="togglePause">
          <Icon :name="dl.paused ? 'play' : 'pause'" :size="14" />{{ dl.paused ? '继续全部' : '全部暂停' }}
        </button>
        <button class="pill-btn small ghost" :disabled="!finished.length" @click="clearAll">
          <Icon name="trash" :size="14" />清空记录
        </button>
      </div>
    </div>

    <div class="card folder">
      <Icon name="folder" :size="16" />
      <span class="path ellipsis" :title="dl.dir">{{ dl.dir || '（未设置）' }}</span>
      <span class="muted">{{ sizeText(dl.bytes) }} · 已完成 {{ dl.done }}</span>
      <button class="pill-btn small ghost" @click="open">打开目录</button>
    </div>

    <div v-if="dl.paused && active.length" class="card notice paused">
      <Icon name="pause" :size="15" />
      <span>队列已暂停：正在下载的那一首会先下完，其余任务停在这里等你点「继续全部」。</span>
    </div>

    <template v-if="active.length">
      <h2 class="group-title">进行中 · {{ active.length }}</h2>
      <div class="card">
        <div v-for="j in active" :key="j.id" class="row">
          <Cover :src="j.pic" :source="j.source" :px="96" :radius="4" :seed="j.name" class="art" />
          <div class="info">
            <div class="name ellipsis">{{ j.name }}</div>
            <div class="sub ellipsis">{{ j.singer }}</div>
          </div>
          <div class="qual">{{ jobQual(j) }}</div>
          <div class="prog">
            <div class="bar"><i :style="{ width: progressWidth(j) }" /></div>
            <div class="sub tiny">{{ progressText(j) }} · {{ pct(j) }}</div>
          </div>
          <button class="act" title="取消" @click="drop(j)"><Icon name="x" :size="15" /></button>
        </div>
      </div>
    </template>

    <template v-if="finished.length">
      <h2 class="group-title">已结束 · {{ finished.length }}</h2>
      <div class="card">
        <div v-for="j in finished" :key="j.id" class="row" :class="j.state">
          <Cover :src="j.pic" :source="j.source" :px="96" :radius="4" :seed="j.name" class="art" />
          <div class="info">
            <div class="name ellipsis">{{ j.name }}</div>
            <div class="sub ellipsis">{{ j.singer }}<template v-if="j.album"> · {{ j.album }}</template></div>
          </div>
          <div class="qual">{{ jobQual(j) }}</div>
          <div class="prog">
            <template v-if="j.state === 'done'">
              <div class="sub">{{ sizeText(j.total) }} · {{ (j.ext || '').toUpperCase() }}</div>
            </template>
            <template v-else>
              <div class="sub err ellipsis" :title="j.error">{{ j.error || '失败' }}</div>
            </template>
          </div>
          <div class="acts">
            <button v-if="j.state === 'done'" class="act" title="打开下载目录" @click="open">
              <Icon name="folder" :size="15" />
            </button>
            <button v-if="j.state === 'failed'" class="act" title="重试" @click="retry(j)">
              <Icon name="refresh" :size="15" />
            </button>
            <button class="act" title="移除记录" @click="drop(j)"><Icon name="x" :size="15" /></button>
          </div>
        </div>
      </div>
    </template>

    <div v-if="dl.loaded && !dl.jobs.length" class="empty">
      <Icon name="download" :size="34" :stroke="1.4" />
      <p>还没有下载</p>
      <span>在歌曲上右键 →「下载」，或在歌单、榜单里批量下载</span>
    </div>
  </div>
</template>

<style scoped>
.downloads {
  max-width: 900px;
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.head-actions {
  display: flex;
  gap: 8px;
}
.notice.paused {
  color: var(--accent);
}
.card {
  border-radius: 10px;
  background: var(--row-alt);
  box-shadow: inset 0 0 0 1px var(--sep);
  overflow: hidden;
}
.folder {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 14px;
  color: var(--text-2);
}
.folder .path {
  flex: 1;
  min-width: 0;
  color: var(--text);
  font-size: 12.5px;
  user-select: text;
}
.notice {
  display: flex;
  gap: 8px;
  align-items: flex-start;
  margin-top: 10px;
  padding: 9px 14px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-2);
}
.group-title {
  margin: 22px 0 8px 4px;
  font-size: 13px;
  font-weight: 700;
  color: var(--text-2);
}
.row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 14px;
  min-height: 56px;
}
.row + .row {
  border-top: 1px solid var(--sep);
}
.row.failed .name {
  color: var(--text-2);
}
.art {
  width: 40px;
  flex: none;
}
.art :deep(.cover) {
  width: 40px;
  height: 40px;
}
.info {
  flex: 1;
  min-width: 0;
}
.name {
  font-size: 13px;
  font-weight: 600;
}
.sub {
  font-size: 12px;
  color: var(--text-2);
}
.sub.err {
  color: #e5383b;
}
.tiny {
  font-size: 11px;
}
.qual {
  width: 96px;
  flex: none;
  font-size: 11.5px;
  color: var(--text-2);
}
.prog {
  width: 190px;
  flex: none;
}
.bar {
  height: 4px;
  border-radius: 2px;
  background: var(--fill-strong);
  overflow: hidden;
  margin-bottom: 4px;
}
.bar i {
  display: block;
  height: 100%;
  border-radius: 2px;
  background: var(--accent);
  transition: width 0.4s var(--ease-spring);
}
.acts {
  display: flex;
  gap: 2px;
  flex: none;
}
.act {
  width: 28px;
  height: 28px;
  border-radius: 6px;
  display: grid;
  place-items: center;
  color: var(--text-2);
}
.act:hover {
  background: var(--fill);
  color: var(--text);
}
.muted {
  color: var(--text-2);
  font-size: 12px;
  flex: none;
}
.empty {
  margin-top: 60px;
  text-align: center;
  color: var(--text-3);
}
.empty :deep(.icon) {
  display: block;
  margin: 0 auto;
}
.empty p {
  margin: 12px 0 4px;
  font-size: 14px;
  font-weight: 600;
  color: var(--text-2);
}
.empty span {
  font-size: 12px;
}
</style>