<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { emit } from '@tauri-apps/api/event'
import { api, isWebUrl, openExternal } from '../lib/api'
import { DL_COLORS } from '../lib/lyricColors'
import type { Quality, Source } from '../lib/types'
import { QUALITY_NAMES, SOURCES, SOURCE_NAMES } from '../lib/types'
import { settings } from '../stores/settings'
import { refreshUserApi, userApiLabel, userApiState } from '../stores/userapi'
import { confirmDialog, toast } from '../stores/ui'
import Icon from '../components/Icon.vue'
import Segmented from '../components/Segmented.vue'

const url = ref('')
const dlDir = ref('')
const dlFfmpeg = ref('')
const dlFound = ref<string | null>(null)
const dlPace = ref<'fast' | 'gentle' | 'real'>('fast')
const dlParallel = ref(3)
const dlFileName = ref<'title-artist' | 'artist-title' | 'title'>('title-artist')
const dlSkipExisting = ref(true)

async function loadDownload() {
  try {
    const s = await api.downloadSettings()
    dlDir.value = s.dir
    dlFfmpeg.value = s.ffmpeg
    dlFound.value = s.ffmpegFound
    dlPace.value = s.pace ?? 'fast'
    dlParallel.value = s.parallel ?? 3
    dlFileName.value = s.fileName ?? 'title-artist'
    dlSkipExisting.value = s.skipExisting ?? true
  } catch {
    /* the bridge may not be up yet */
  }
}

async function saveDownload() {
  try {
    const s = await api.downloadSettings({
      dir: dlDir.value,
      ffmpeg: dlFfmpeg.value,
      pace: dlPace.value,
      parallel: dlParallel.value,
      fileName: dlFileName.value,
      skipExisting: dlSkipExisting.value,
    })
    dlDir.value = s.dir
    dlFound.value = s.ffmpegFound
    dlPace.value = s.pace ?? 'fast'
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
    if (settings.desktopLyrics) await api.lyricsOpen()
    else await api.lyricsClose()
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

// 钉在桌面层 / 恢复普通窗口
async function applyDesktopLayer() {
  try {
    await api.lyricsDesktopLayer(settings.dlDesktopLayer)
    toast(settings.dlDesktopLayer ? '已钉在桌面层（鼠标不可交互）' : '已恢复普通窗口，可拖动')
  } catch (e) {
    settings.dlDesktopLayer = false
    toast(e instanceof Error ? e.message : String(e), 'error', 4000)
  }
}

async function doExport() {
  busyData.value = true
  try {
    const path = await api.exportData()
    toast(`已导出到 ${path}`)
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (msg !== '已取消') toast(msg, 'error', 4000)
  } finally {
    busyData.value = false
  }
}

async function doImport() {
  const ok = await confirmDialog('导入会覆盖现有设置与歌单（音源按内容去重），继续？', { okLabel: '导入' })
  if (!ok) return
  busyData.value = true
  try {
    const r = await api.importData()
    toast(`已导入 ${r.storeKeys} 项数据与 ${r.sources} 个音源；部分设置重启应用后完全生效`)
    await loadDownload()
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (msg !== '已取消') toast(msg, 'error', 4000)
  } finally {
    busyData.value = false
  }
}
const cacheInfo = ref({ bytes: 0, count: 0, label: '0B' })
const fileInput = ref<HTMLInputElement>()
const showLogs = ref(false)
const st = computed(() => userApiState.status)
const caps = computed(() => st.value.sources?.sources ?? {})
const scriptById = computed(() => Object.fromEntries((st.value.scripts ?? []).map(s => [s.id, s])))

function rateText(id: string) {
  const s = scriptById.value[id]
  if (!s || s.ok + s.fail === 0) return ''
  return `${Math.round((100 * s.ok) / (s.ok + s.fail))}% · ${s.ok}/${s.ok + s.fail}`
}
function rowStatus(id: string) {
  return scriptById.value[id]?.status ?? 'none'
}
function rowMessage(id: string) {
  return scriptById.value[id]?.message ?? ''
}

const themeOpts = [
  { value: 'auto' as const, label: '自动' },
  { value: 'light' as const, label: '浅色' },
  { value: 'dark' as const, label: '深色' },
]
const qualities: Quality[] = ['128k', '320k', 'flac', 'flac24bit']

async function afterImport(id: string, name: string) {
  toast(`已导入「${name}」`)
  if (!st.value.activeId || st.value.status !== 'ok') await activate(id)
  else await refreshUserApi()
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
onMounted(() => {
  void refreshUserApi()
  void refreshCache()
  void loadDownload()
})
</script>

<template>
  <div class="page settings">
    <h1 class="page-title">设置</h1>

    <h2 class="group-title">自定义源</h2>
    <p class="hint">
      本应用不提供任何音乐资源，播放链接由你导入的洛雪音乐（LX Music）自定义源脚本提供。脚本在 Rust 内置的 QuickJS 沙盒里运行，只能通过受控的网络请求访问外部。导入多个源后，播放先问首选源；拿不到能用的链接时，同时问其余的源，用最先给出能播放链接的那个。都不行时，再换别的平台上的同一首歌。
    </p>
    <div class="card">
      <div v-if="!userApiState.list.length" class="row muted">还没有导入自定义源</div>
      <div v-for="a in userApiState.list" :key="a.id" class="row api" :class="{ active: st.activeId === a.id }">
        <button class="radio" :class="{ on: st.activeId === a.id }" :disabled="busy" @click="activate(st.activeId === a.id ? null : a.id)">
          <span />
        </button>
        <div class="api-info">
          <div class="api-name">
            {{ a.name }} <span v-if="a.version" class="ver">v{{ a.version }}</span>
            <span v-if="st.activeId === a.id" class="status" :class="st.status">
              {{ st.status === 'ok' ? '首选' : st.status === 'loading' ? '加载中' : st.status === 'error' ? '出错' : '' }}
            </span>
            <span v-else-if="rowStatus(a.id) === 'ok'" class="status ok">备用</span>
            <span v-else-if="rowStatus(a.id) === 'error'" class="status error">出错</span>
            <span v-if="rateText(a.id)" class="ver">{{ rateText(a.id) }}</span>
          </div>
          <div class="api-desc">
            {{ a.description || '—' }}<template v-if="a.author"> · {{ a.author }}</template>
          </div>
          <div v-if="st.activeId === a.id && st.status === 'error'" class="api-err">{{ st.message }}</div>
          <div v-else-if="st.activeId !== a.id && rowStatus(a.id) === 'error'" class="api-err">{{ rowMessage(a.id) }}</div>
          <div v-if="st.activeId === a.id && st.status === 'ok'" class="caps">
            <span v-for="s in SOURCES" :key="s" class="cap" :class="{ off: !caps[s] }">
              {{ SOURCE_NAMES[s] }}<template v-if="caps[s]"> · {{ caps[s]!.qualitys.join('/') }}</template>
            </span>
          </div>
        </div>
        <a v-if="isWebUrl(a.homepage)" class="link" :href="a.homepage" :title="a.homepage" @click.prevent="openLink(a.homepage)"><Icon name="link" :size="15" /></a>
        <button class="del" title="移除" @click="remove(a.id, a.name)"><Icon name="trash" :size="15" /></button>
      </div>
      <div class="row import">
        <button class="pill-btn small" :disabled="busy" @click="fileInput?.click()"><Icon name="file" :size="14" />从文件导入</button>
        <input ref="fileInput" type="file" accept=".js,text/javascript" hidden @change="importFile" />
        <input v-model="url" class="text-input" placeholder="或粘贴脚本链接 https://…" @keydown.enter="importUrl" />
        <button class="pill-btn small ghost" :disabled="busy || !url" @click="importUrl">导入</button>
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

    <h2 class="group-title">播放</h2>
    <div class="card">
      <div class="row">
        <span class="label">首选音质</span>
        <select v-model="settings.quality" class="select">
          <option v-for="q in qualities" :key="q" :value="q">{{ QUALITY_NAMES[q] }}</option>
        </select>
      </div>
      <div class="row">
        <span class="label">播放出错时自动播放下一首</span>
        <input v-model="settings.autoSkip" type="checkbox" class="switch" />
      </div>
      <div class="row">
        <span class="label">主页、排行榜和歌单的默认平台</span>
        <select v-model="settings.source" class="select">
          <option v-for="s in SOURCES" :key="s" :value="s as Source">{{ SOURCE_NAMES[s] }}</option>
        </select>
      </div>
      <div class="row">
        <span class="label">音频缓存<span class="muted"> · 听过的歌下次走本地，最多约 2 GB</span></span>
        <span class="muted">{{ cacheInfo.count ? `${cacheInfo.label} · ${cacheInfo.count} 首` : '空' }}</span>
        <button class="pill-btn small ghost" :disabled="!cacheInfo.count" @click="clearCache">清除</button>
      </div>
    </div>

    <h2 class="group-title">下载</h2>
    <p class="hint">
      下载的文件按下方模板命名，写入歌名、歌手、专辑、封面与歌词。流式音源（m3u8/mpd）需要 FFmpeg，直链下载与写标签不再需要。
    </p>
    <div class="card">
      <div class="row">
        <span class="label">下载目录</span>
        <input v-model="dlDir" class="text-input" placeholder="默认为系统音乐目录" @keydown.enter="saveDownload" />
        <button class="pill-btn small ghost" @click="saveDownload">保存</button>
      </div>
      <div class="row">
        <span class="label">并行数<span class="muted"> · 同时下载的任务数，越高越快也越容易触发音源风控</span></span>
        <select v-model.number="dlParallel" class="select" @change="saveDownload">
          <option :value="1">1（最稳）</option>
          <option :value="2">2</option>
          <option :value="3">3（官方默认）</option>
          <option :value="4">4</option>
          <option :value="5">5</option>
          <option :value="6">6（最快）</option>
        </select>
      </div>
      <div class="row">
        <span class="label">文件命名</span>
        <select v-model="dlFileName" class="select" @change="saveDownload">
          <option value="title-artist">歌名 - 歌手</option>
          <option value="artist-title">歌手 - 歌名</option>
          <option value="title">歌名</option>
        </select>
      </div>
      <div class="row">
        <span class="label">跳过已存在<span class="muted"> · 下载目录里已有同名同格式文件时不重复下载</span></span>
        <input v-model="dlSkipExisting" type="checkbox" class="switch" @change="saveDownload" />
      </div>
      <div class="row">
        <span class="label">下载速度<span class="muted"> · 批量下载时避免被音源限流</span></span>
        <select v-model="dlPace" class="select" @change="saveDownload">
          <option value="fast">极速（不限速）</option>
          <option value="gentle">温和（512 KB/s，间隔 2 秒）</option>
          <option value="real">真人听歌（按音质码率，间隔 3.5 秒）</option>
        </select>
      </div>
      <div class="row">
        <span class="label">FFmpeg<span class="muted"> · 仅流式音源（m3u8/mpd）需要</span></span>
        <span class="muted" :title="dlFound || ''">{{ dlFound ? '已找到' : '未找到（不影响直链下载与标签）' }}</span>
      </div>
      <div class="row">
        <input v-model="dlFfmpeg" class="text-input" placeholder="留空则自动探测（程序目录 / 系统 PATH）" @keydown.enter="saveDownload" />
        <button class="pill-btn small ghost" @click="saveDownload">保存</button>
      </div>
    </div>

    <h2 class="group-title">桌面歌词</h2>
    <div class="card">
      <div class="row">
        <span class="label">桌面歌词<span class="muted"> · 独立悬浮窗，默认关闭（开启约占 30–60MB 内存，关闭即释放）</span></span>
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
          <span class="label">解锁悬浮窗<span class="muted"> · 锁定（鼠标穿透）后从这里解锁</span></span>
          <button class="pill-btn small ghost" @click="unlockLyrics">解锁</button>
        </div>
        <div class="row">
          <span class="label">字号<span class="muted"> · {{ settings.dlFontSize }}px</span></span>
          <input
            v-model.number="settings.dlFontSize"
            type="range"
            min="16"
            max="48"
            step="2"
            class="slider"
            @change="applyLyricsSize"
          />
        </div>
        <div class="row">
          <span class="label">宽度<span class="muted"> · {{ settings.dlWidth }}px</span></span>
          <input
            v-model.number="settings.dlWidth"
            type="range"
            min="400"
            max="1100"
            step="20"
            class="slider"
            @change="applyLyricsSize"
          />
        </div>
        <div class="row">
          <span class="label">颜色</span>
          <select v-model="settings.dlColor" class="select">
            <option v-for="c in DL_COLORS" :key="c.key" :value="c.key">{{ c.name }}</option>
          </select>
        </div>
        <div class="row">
          <span class="label">显示行数<span class="muted"> · 实际行数随窗口高度自适应</span></span>
          <select v-model.number="settings.dlMaxLines" class="select">
            <option :value="1">1 行</option>
            <option :value="2">2 行</option>
            <option :value="3">3 行</option>
            <option :value="4">4 行</option>
            <option :value="5">5 行</option>
            <option :value="6">6 行</option>
          </select>
        </div>
        <div class="row">
          <span class="label">翻译位置</span>
          <select v-model="settings.dlTransPos" class="select">
            <option value="below">当前行下方</option>
            <option value="above">当前行上方</option>
          </select>
        </div>
        <div class="row">
          <span class="label">当前行放大</span>
          <input v-model="settings.dlZoomActive" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="label">双色歌词<span class="muted"> · 当前行主题色，未播放行暗色</span></span>
          <input v-model="settings.dlDualColor" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="label">透明度<span class="muted"> · {{ Math.round(settings.dlOpacity * 100) }}%</span></span>
          <input
            v-model.number="settings.dlOpacity"
            type="range"
            min="0.3"
            max="1"
            step="0.05"
            class="slider"
          />
        </div>
        <div class="row">
          <span class="label">暂停时隐藏<span class="muted"> · 恢复播放自动显示</span></span>
          <input v-model="settings.dlPauseHide" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="label">钉在桌面层<span class="muted"> · 仅 Windows：挂在壁纸上，不被任何应用窗口盖住（此时不可拖动，取消勾选恢复）</span></span>
          <input v-model="settings.dlDesktopLayer" type="checkbox" class="switch" @change="applyDesktopLayer" />
        </div>
        <div class="row">
          <span class="label">对齐</span>
          <select v-model="settings.dlAlign" class="select">
            <option value="left">靠左</option>
            <option value="center">居中</option>
            <option value="right">靠右</option>
          </select>
        </div>
        <div class="row">
          <span class="label">粗体</span>
          <input v-model="settings.dlBold" type="checkbox" class="switch" />
        </div>
        <div class="row">
          <span class="hint" style="flex: 1">
            歌词窗口可拖动，位置自动记忆；🔒 锁定为鼠标穿透（防误点），锁定后用上面的「解锁」按钮恢复。
          </span>
        </div>
      </template>
    </div>

    <h2 class="group-title">数据</h2>
    <p class="hint">
      备份与恢复「设置、歌单（我喜欢的/自建歌单/最近播放）、音源」。导入时同名文件覆盖，音源按内容去重；部分设置重启应用后完全生效。
    </p>
    <div class="card">
      <div class="row">
        <span class="label">导出用户数据</span>
        <button class="pill-btn small ghost" :disabled="busyData" @click="doExport">{{ busyData ? '导出中…' : '导出到文件…' }}</button>
      </div>
      <div class="row">
        <span class="label">导入用户数据<span class="muted"> · 会覆盖现有设置与歌单</span></span>
        <button class="pill-btn small ghost" :disabled="busyData" @click="doImport">{{ busyData ? '导入中…' : '从文件导入…' }}</button>
      </div>
    </div>

    <h2 class="group-title">外观</h2>
    <div class="card">
      <div class="row">
        <span class="label">外观</span>
        <Segmented v-model="settings.theme" :options="themeOpts" />
      </div>
      <div class="row">
        <span class="label">播放页动态背景</span>
        <input v-model="settings.animatedBackground" type="checkbox" class="switch" />
      </div>
      <div class="row">
        <span class="label">歌词远处行模糊</span>
        <input v-model="settings.lyricBlur" type="checkbox" class="switch" />
      </div>
      <div class="row">
        <span class="label">显示歌词翻译</span>
        <input v-model="settings.showTranslation" type="checkbox" class="switch" />
      </div>
      <div class="row">
        <span class="label">显示罗马音</span>
        <input v-model="settings.showRoma" type="checkbox" class="switch" />
      </div>
    </div>

    <h2 class="group-title">关于</h2>
    <div class="card">
      <div class="row about">
        <div>
          <b>洛雪音乐 AM</b> 0.1.0 · Rust + Tauri<br />
          <span class="muted">
            搜索、排行榜、歌单与歌词接口移植自 LX Music（lyswhut/lx-music-desktop，Apache-2.0）。界面风格参考 Apple Music，与 Apple 无关。
          </span>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.settings {
  max-width: 820px;
}
.group-title {
  margin: 28px 0 8px 4px;
  font-size: 13px;
  font-weight: 700;
  color: var(--text-2);
}
.hint {
  margin: 0 4px 10px;
  color: var(--text-2);
  font-size: 12px;
  line-height: 1.55;
}
.card {
  border-radius: 10px;
  background: var(--row-alt);
  box-shadow: inset 0 0 0 1px var(--sep);
  overflow: hidden;
}
.row {
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 44px;
  padding: 8px 14px;
}
.row + .row {
  border-top: 1px solid var(--sep);
}
.label {
  flex: 1;
}
.muted {
  color: var(--text-2);
}
.api {
  align-items: flex-start;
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
.api-info {
  flex: 1;
  min-width: 0;
}
.api-name {
  font-weight: 600;
  display: flex;
  align-items: center;
  gap: 8px;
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
}
.api-err {
  margin-top: 6px;
  font-size: 12px;
  color: #e5383b;
  user-select: text;
}
.caps {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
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
.import .text-input {
  flex: 1;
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
.select {
  height: 28px;
  border-radius: 6px;
  border: 0;
  padding: 0 8px;
  background: var(--fill);
  color: var(--text);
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
  background: #30d158;
}
.switch:checked::after {
  transform: translateX(16px);
}
.about {
  line-height: 1.6;
}
</style>
