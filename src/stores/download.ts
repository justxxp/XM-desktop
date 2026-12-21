import { reactive } from 'vue'
import { api } from '../lib/api'
import type { DownloadJob, MusicInfo, Quality } from '../lib/types'

/** Shared download state; polled rather than pushed (see downloads.rs). */
export const dl = reactive({
  jobs: [] as DownloadJob[],
  dir: '',
  bytes: 0,
  done: 0,
  active: 0,
  ffmpeg: null as string | null,
  paused: false,
  loaded: false,
})

let timer: number | null = null
let busy = false

export async function refreshDownloads() {
  if (busy) return
  busy = true
  try {
    const r = await api.downloadList()
    dl.jobs = r.jobs
    dl.dir = r.dir
    dl.bytes = r.bytes
    dl.done = r.done
    dl.active = r.active
    dl.ffmpeg = r.ffmpeg
    dl.paused = Boolean(r.paused)
    dl.loaded = true
  } catch {
    // The bridge is gone (app closing); leave the last snapshot on screen.
  } finally {
    busy = false
  }
}

/**
 * Cheap adaptive polling: 600 ms while something is downloading, 4 s when idle.
 * A push channel would need an AppHandle thread in `Service`; with a handful of
 * jobs this is invisible and can never desync.
 */
async function tick() {
  timer = null
  await refreshDownloads()
  const delay = dl.active > 0 ? 600 : 4000
  timer = window.setTimeout(tick, delay)
}

export function startPolling() {
  if (timer !== null) return
  void tick()
}

export function stopPolling() {
  if (timer !== null) {
    clearTimeout(timer)
    timer = null
  }
}

/** Queues songs and starts polling. Returns how many were accepted. */
export async function addDownloads(songs: MusicInfo[], quality: Quality | 'best'): Promise<number> {
  const r = await api.downloadAdd(songs, quality)
  startPolling()
  await refreshDownloads()
  return r.queued
}

export async function retryDownload(id: string) {
  await api.downloadRetry(id)
  startPolling()
  await refreshDownloads()
}

export async function removeDownload(id: string) {
  await api.downloadRemove(id)
  await refreshDownloads()
}

export async function clearFinished() {
  const r = await api.downloadClear()
  await refreshDownloads()
  return r.removed
}

export async function setPaused(paused: boolean) {
  const r = await api.downloadPause(paused)
  dl.paused = r.paused
  if (!paused) startPolling()
  await refreshDownloads()
}

export async function openDownloadDir() {
  await api.downloadOpenDir()
}

/** 0..1, or null when the size is still unknown. */
export function progressOf(job: DownloadJob): number | null {
  if (job.state === 'done') return 1
  if (!job.total) return null
  return Math.min(1, job.done / job.total)
}

export function activeCount(): number {
  return dl.jobs.filter(j => j.state === 'running' || j.state === 'pending').length
}