<script setup lang="ts">
import { nextTick, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Sidebar from './components/Sidebar.vue'
import TopBar from './components/TopBar.vue'
import PlayerBar from './components/PlayerBar.vue'
import NowPlaying from './components/NowPlaying.vue'
import LyricsView from './components/LyricsView.vue'
import QueuePopup from './components/QueuePopup.vue'
import ContextMenu from './components/ContextMenu.vue'
import { installTips } from './lib/tips'
import Toasts from './components/Toasts.vue'
import ConfirmDialog from './components/ConfirmDialog.vue'
import Icon from './components/Icon.vue'
import { adoptLiteSession, current, handOffToLite, next, prev, seek, player, toggle } from './stores/player'
import { api, isTauri } from './lib/api'
import { settings } from './stores/settings'
import { emit as emitToWindows } from '@tauri-apps/api/event'
import { ui } from './stores/ui'

const route = useRoute()
const router = useRouter()
const content = ref<HTMLElement>()
const scrollMemo = new Map<string, number>()
let lastPath = route.fullPath

watch(
  () => route.fullPath,
  async path => {
    if (content.value) scrollMemo.set(lastPath, content.value.scrollTop)
    lastPath = path
    await nextTick()
    requestAnimationFrame(() => {
      if (content.value) content.value.scrollTop = scrollMemo.get(path) ?? 0
    })
  },
)

// 设置一变就把快照推给桌面歌词窗，透明度/字号/颜色立即生效（那边还有 8s 轮询兜底）。
// 80ms 节流：拖动滑条时不会一次拖动压满 IPC。
let settingsPush: ReturnType<typeof setTimeout> | undefined
watch(
  settings,
  () => {
    if (!isTauri) return
    clearTimeout(settingsPush)
    settingsPush = setTimeout(() => {
      void emitToWindows('dl-settings', { ...settings }).catch(() => {})
    }, 80)
  },
  { deep: true },
)

function typing(e: KeyboardEvent) {
  const t = e.target as HTMLElement
  return t.closest('input, textarea, select, [contenteditable]')
}
/**
 * Windows 任务栏缩略图上的三个按钮：由 Rust 侧 tauri-plugin-thumbar 挂上，
 * 点击发 `thumbar:prev|toggle|next` 事件过来；这边的播放状态再推回去换图标 / 置灰。
 */
async function setupTaskbar() {
  try {
    const { listen } = await import('@tauri-apps/api/event')
    await listen('thumbar:prev', () => prev())
    await listen('thumbar:toggle', () => toggle())
    await listen('thumbar:next', () => next())
    // 托盘右键菜单里的「轻量模式」：队列只有前端知道，所以交接放在这边做，
    // 交完（把队列和进度推给 Rust）再让 Rust 销毁窗口。进程留着，托盘和声音都在。
    // auto:true = 最小化到点自动进；auto:false / 旧版裸 true 之外的形态 = 手动点勾。
    // 两者规则不同：手动连桌面歌词一起收，自动则保留成「仅桌面歌词」。
    await listen('tray-lite', e => {
      const p = e.payload as { auto?: boolean } | boolean | null
      const auto = typeof p === 'object' && p !== null ? p.auto !== false : true
      if (auto) void enterLiteFromTray()
      else void enterLiteManual()
    })
    await listen('tray-lyrics-only', () => void enterLyricsOnlyFromTray())
  } catch {
    /* 非 Windows 或旧版运行时：静默跳过 */
  }
}

/**
 * 交接队列给 Rust 播放器，然后把主窗口拆掉。
 * keepLyrics = true 时只杀主窗口、留桌面歌词（「仅桌面歌词」），否则连歌词窗一起杀。
 * 防连点：交接完 350ms 才真的拆窗口，跟设置页那条路径一致。
 */
let liteBusy = false
async function goLite(keepLyrics: boolean) {
  if (liteBusy || !isTauri) return
  liteBusy = true
  window.setTimeout(() => (liteBusy = false), 1500)
  // 两个开关互斥：liteMode = 纯轻量，lyricsOnly = 仅桌面歌词（也是轻量态，但菜单上只勾它）
  settings.liteMode = !keepLyrics
  settings.lyricsOnly = keepLyrics
  await handOffToLite(settings.quality).catch(() => false)
  window.setTimeout(() => {
    const enter = keepLyrics ? api.lyricsOnlyEnter() : api.liteEnter()
    // 进不去就复位开关。以前这里会「仅桌面歌词失败 → 退成纯轻量」，
    // 结果自动进后台时把桌面歌词一起关了；现在宁可什么都不动。
    void enter.catch(() => {
      settings.liteMode = false
      settings.lyricsOnly = false
    })
  }, 350)
}

/** 托盘 / 最小化自动进入：**桌面歌词开着就只杀主窗口**，没开就进纯轻量（规则见设置页注释） */
function enterLiteFromTray() {
  void goLite(settings.desktopLyrics)
}

/** 托盘手动点「轻量模式」：连桌面歌词一起收（自动进入才按桌面歌词开关分叉） */
function enterLiteManual() {
  void goLite(false)
}

/** 托盘「仅桌面歌词」：主窗口还在时走这里 */
function enterLyricsOnlyFromTray() {
  void goLite(true)
}

// 播放状态变化 → 推给任务栏（换播放/暂停图标、没歌时置灰）
if (isTauri) {
  watch(
    [() => player.playing, () => current.value?.id ?? ''],
    () => {
      api.taskbarSync(player.playing, !!current.value).catch(() => {})
    },
    { immediate: true },
  )
}

/**
 * 建桌面歌词窗（幂等）。位置/宽度从上次保存的 lyricsWindow 恢复。
 * 失败要复位标志，否则这一次启动就再也不重试了。
 */
let lyricsWinOpened = false
async function openLyricsWin() {
  if (lyricsWinOpened) return
  lyricsWinOpened = true
  const g = await api
    .storeGet<{ x?: number; y?: number; width?: number; height?: number }>('lyricsWindow')
    .catch(() => null)
  const ok = await api
    .lyricsOpen(g ?? undefined)
    .then(() => true)
    .catch(() => false)
  if (!ok) lyricsWinOpened = false
}

onMounted(() => {
  // 全站 title="" 统一换成自绘气泡（原生那层灰白方块跟主题对不上）
  installTips()
  if (isTauri) {
    setupTaskbar()
    // 从轻量模式回来：窗口刚重建，Rust 那边还在放，把队列和进度接回来再让它停。
    // 窗口能重建起来本身就说明已经不在轻量里了，设置页的开关要跟着弹回去。
    // 「仅桌面歌词」同理：主窗口回来了，那一项也该复位（Rust 侧 ensure_main 已经置回来了）。
    settings.liteMode = false
    settings.lyricsOnly = false
    void adoptLiteSession()
    // 进轻量时 Rust 把桌面歌词窗口一起销毁了（它也是 webview），按开关状态重建。
    // 但「暂停隐藏」开着且当前没在播时先不建——歌词窗是第二个 webview，冷启动要再执行
    // 一遍整份 bundle，白白和主窗口抢首帧，建完还得立刻 hide。等真正开始播放再建。
    if (settings.desktopLyrics && !settings.dlPauseHide) void openLyricsWin()
    watch(
      () => player.playing,
      playing => {
        if (!playing) return
        if (settings.desktopLyrics && !lyricsWinOpened) void openLyricsWin()
      },
    )
    // 最小化 N 分钟后自动进轻量：分钟数交给 Rust 看门狗（0 = 关闭），
    // 之后改设置要跟着推。看门狗到点只发 `tray-lite`，交接逻辑和托盘菜单完全共用。
    void api.liteAuto(settings.liteAutoMin).catch(() => {})
    watch(
      () => settings.liteAutoMin,
      m => void api.liteAuto(m).catch(() => {}),
    )
  }
  // 鼠标侧键 = 后退/前进，对齐系统默认习惯（Windows WebView2 里是 XButton1/XButton2，
  // 在 DOM 里表现为 mouse 的 button 3 与 4）。
  // 坑：一次物理按键会同时产生 mouseup 和 auxclick，两边都导航就会退两步（跳过上一页）。
  // 所以两个事件都接住，但共用一个 200ms 闸门，一次按键只认第一次。
  let lastSideNav = 0
  const sideNav = (dir: 1 | -1) => {
    const now = performance.now()
    if (now - lastSideNav < 200) return
    lastSideNav = now
    if (dir < 0) {
      // 播放页是覆盖层（ui.nowPlaying），不在路由栈里：后退先收它，
      // 跟左上角那颗「收起」一个动作，也符合「后退 = 退一层」的直觉
      if (ui.nowPlaying) {
        ui.nowPlaying = false
        return
      }
      router.back()
    } else router.forward()
  }
  const onSideButton = (e: MouseEvent) => {
    if (e.button !== 3 && e.button !== 4) return
    e.preventDefault()
    sideNav(e.button === 3 ? -1 : 1)
  }
  window.addEventListener('mouseup', onSideButton)
  window.addEventListener('auxclick', onSideButton)
  window.addEventListener('keydown', e => {
    if (typing(e)) return
    const mod = e.ctrlKey || e.metaKey
    if (e.code === 'Space') {
      e.preventDefault()
      toggle()
    } else if (mod && e.key === 'ArrowRight') next()
    else if (mod && e.key === 'ArrowLeft') prev()
    else if (e.key === 'ArrowRight' && ui.nowPlaying) seek(player.time + 5)
    else if (e.key === 'ArrowLeft' && ui.nowPlaying) seek(player.time - 5)
    else if (mod && e.key === 'ArrowUp') settings.volume = Math.min(1, settings.volume + 0.1)
    else if (mod && e.key === 'ArrowDown') settings.volume = Math.max(0, settings.volume - 0.1)
    else if (e.key === 'Escape' && ui.nowPlaying) ui.nowPlaying = false
  })
  window.addEventListener('blur', () => document.documentElement.classList.add('window-blurred'))
  window.addEventListener('focus', () => document.documentElement.classList.remove('window-blurred'))
})
</script>

<template>
  <!-- 桌面歌词悬浮窗：无侧栏无顶栏的裸布局，窗口本身透明 -->
  <RouterView v-if="route.path.startsWith('/lyrics-float')" />
  <div v-else class="app">
    <div class="body">
      <Sidebar />
      <div class="main">
        <TopBar />
        <div class="main-row">
          <main ref="content" class="content">
            <RouterView v-slot="{ Component, route: r }">
              <KeepAlive :max="10">
                <component :is="Component" :key="r.fullPath" />
              </KeepAlive>
            </RouterView>
          </main>
          <Transition name="side">
            <aside v-if="ui.sidePanel" class="side">
              <div class="side-head">
                <span>歌词</span>
                <button class="expand" title="全屏" @click="ui.nowPlaying = true">
                  <Icon name="maximize" :size="14" />
                </button>
              </div>
              <LyricsView v-if="ui.sidePanel === 'lyrics'" compact />
            </aside>
          </Transition>
        </div>
      </div>
    </div>
    <PlayerBar />
    <NowPlaying />
    <ContextMenu />
    <Toasts />
    <ConfirmDialog />
    <QueuePopup v-if="ui.queueOpen" :dark="ui.nowPlaying" />
  </div>
</template>

<style scoped>
.app {
  height: 100%;
  display: flex;
  flex-direction: column;
  /* 播放条改成绝对定位浮在内容上（见 PlayerBar 的 .dock），
     所以这里要有定位上下文 */
  position: relative;
  /* 窗口最底层：浅灰底色，侧栏/顶栏/底部播放区都透这层 */
  background: var(--shell);
}
/* Sidebar + content share the row above the full-width player bar. */
.body {
  flex: 1;
  min-height: 0;
  display: flex;
  /* 底下不再给播放条让位：内容区一路铺到窗口最底，播放条（胶囊或贴底条）
     浮在它上面。这样歌曲/歌单能滚到胶囊底下，从胶囊和窗口底之间那道缝里露出来。
     留白交给 .content 自己的 padding-bottom（滚动内边距），滚到底时最后一项
     正好停在胶囊上沿，不会被永久压住。 */
  /* 原来这里还有 8px 的 padding-top：顶栏自身上下虽然各 7px，但加上这 8px
     就变成「上 15 / 下 7」，看着永远偏下。顶栏要贴住窗口顶才算居中。 */
  padding: 0 10px 0 0;
}
.main {
  flex: 1;
  min-width: 0;
  /* QUE 的 mainContent 用的是 secondaryColor —— 跟侧栏同一个色（main.qml:491）。
     只有里面的卡片才浮起来（primaryColor）。所以这里不能用 --panel。 */
  background: var(--shell);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
/* 云母 / 模糊窗口 / 图片背景：整窗只有 .app 一层半透明底，
   内容区再叠一层会变实、又跟四周拉出色差（就是之前那些"大色块"） */
:root[data-bg='mica'] .main,
:root[data-bg='blur'] .main,
:root[data-bg='image'] .main {
  background: transparent;
}
.main-row {
  flex: 1;
  min-height: 0;
  display: flex;
}
.content {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
  overflow-x: hidden;
  /* 滚动内边距：内容可以滚进播放条下面的区域，滚到底时最后一项停在它上沿。
     贴底条模式同一条规则 —— 底条不透明，直接盖住内容。 */
  padding-bottom: 88px;
}
.side {
  width: 320px;
  flex: none;
  display: flex;
  flex-direction: column;
  border-left: 1px solid var(--sep);
  /* 右侧栏同属页面层，跟侧栏/内容区一个底 */
  background: transparent;
}
.side-head {
  height: 44px;
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 16px 0 20px;
  font-weight: 700;
  font-size: 15px;
}
.side > :last-child {
  flex: 1;
  min-height: 0;
}
.expand {
  width: 26px;
  height: 26px;
  border-radius: 6px;
  display: grid;
  place-items: center;
  color: var(--text-2);
}
.expand:hover {
  background: var(--fill);
}
.side-enter-active,
.side-leave-active {
  transition: margin-right 0.35s var(--ease-spring), opacity 0.25s;
}
.side-enter-from,
.side-leave-to {
  margin-right: -320px;
  opacity: 0;
}
</style>
