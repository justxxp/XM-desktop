<script setup lang="ts">
// 播放页（全面参照 CyShineMusic 的 DesktopPlayerView / DesktopVinylStage）：
// 左边一张大封面 + 它的倒影（底下渐隐），下面是极小的一行字；
// 播放控制不在这页里重造，直接用底部那条胶囊播放条（和主界面同一个组件）。
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { img, nativeLights, platform } from '../lib/api'
import { current, player } from '../stores/player'
import { songMenu } from '../stores/songMenu'
import { ui } from '../stores/ui'
import ArtBackground from './ArtBackground.vue'
import Cover from './Cover.vue'
import Icon from './Icon.vue'
import LyricsView from './LyricsView.vue'
import PlayerBar from './PlayerBar.vue'
import PlayerPanel from './PlayerPanel.vue'
import SpectrumBar from './SpectrumBar.vue'
import TrafficLights from './TrafficLights.vue'
import WindowControls from './WindowControls.vue'

const router = useRouter()
/** 封面右键：弹跟胶囊「⋯」一模一样的歌曲菜单，位置跟随鼠标 */
function coverMenu(e: MouseEvent) {
  if (!current.value) return
  songMenu(e, [current.value], { router })
}

const cover = computed(() => player.cover || current.value?.meta.picUrl || '')
const bgSrc = computed(() => (cover.value && current.value ? img(cover.value, current.value.source, 300) : ''))
const hasLyrics = computed(() => player.lyric.loading || player.lyric.lines.length > 0)
const showLights = !nativeLights && platform !== 'windows'

// ---- 舞台：封面可点（居中 / 回左侧），指针移动时轻微 3D 倾斜 ----
// 参数照 CyShineMusic 的 desktop_interactive_disc.dart：
// 最大倾斜 0.135rad(≈7.74°)、视深 0.0011、视差 6px、按下缩放 0.025，
// 跟踪速率 26（这里换算成"每帧向目标靠 18%"，60fps 下非常接近）。
const TILT_DEG = (0.135 * 180) / Math.PI
const PARALLAX = 6
const PRESS_SCALE = 0.025
const EASE = 0.18
const EPS = 0.0004

const centered = ref(false)
/** 没有歌词时没必要分左右，直接居中。 */
const stageCentered = computed(() => centered.value || !hasLyrics.value)

const tiltEl = ref<HTMLElement>()
let raf = 0
let cur = { x: 0, y: 0, press: 0, scale: 1 }
let goal = { x: 0, y: 0, press: 0 }

function paint() {
  const el = tiltEl.value
  raf = 0
  if (!el) return
  const scaleGoal = (player.playing ? 1 : 0.94) * (1 - goal.press * PRESS_SCALE)
  cur.x += (goal.x - cur.x) * EASE
  cur.y += (goal.y - cur.y) * EASE
  cur.press += (goal.press - cur.press) * EASE
  cur.scale += (scaleGoal - cur.scale) * EASE
  const near =
    Math.abs(goal.x - cur.x) < EPS &&
    Math.abs(goal.y - cur.y) < EPS &&
    Math.abs(scaleGoal - cur.scale) < EPS
  if (near) {
    cur.x = goal.x
    cur.y = goal.y
    cur.press = goal.press
    cur.scale = scaleGoal
  }
  el.style.transform =
    `perspective(900px) translate3d(${(-cur.x * PARALLAX).toFixed(2)}px, ${(-cur.y * PARALLAX).toFixed(2)}px, 0) ` +
    `rotateX(${(cur.y * TILT_DEG).toFixed(3)}deg) rotateY(${(-cur.x * TILT_DEG).toFixed(3)}deg) ` +
    `scale(${cur.scale.toFixed(4)})`
  if (!near) raf = requestAnimationFrame(paint)
}

function kick() {
  if (!raf) raf = requestAnimationFrame(paint)
}

function onMove(e: PointerEvent) {
  const el = tiltEl.value
  if (!el) return
  const r = el.getBoundingClientRect()
  const nx = (e.clientX - (r.left + r.width / 2)) / (r.width / 2)
  const ny = (e.clientY - (r.top + r.height / 2)) / (r.height / 2)
  const d = Math.max(1, Math.hypot(nx, ny))
  goal.x = nx / d
  goal.y = ny / d
  kick()
}

function onLeave() {
  goal.x = 0
  goal.y = 0
  goal.press = 0
  kick()
}

// 点一下封面：居中并藏起歌词；再点回左侧显示歌词
// 注意：倾斜由 pointermove 驱动（鼠标划过就倾斜），这里只管"按下缩放 + 轻点判定"。
// 右键会走 contextmenu 出菜单，所以这两个处理只认左键，否则右键松手会被误判成轻点。
let down: { x: number; y: number; t: number } | null = null
function onDown(e: PointerEvent) {
  if (e.button !== 0) return
  goal.press = 1
  down = { x: e.clientX, y: e.clientY, t: performance.now() }
  kick()
}
function onUp(e: PointerEvent) {
  if (e.button !== 0) return
  goal.press = 0
  kick()
  if (!down) return
  const moved = Math.hypot(e.clientX - down.x, e.clientY - down.y)
  const quick = performance.now() - down.t < 600
  down = null
  if (moved < 8 && quick) centered.value = !centered.value
}
function onCancel() {
  goal.press = 0
  down = null
  kick()
}

watch(
  () => player.playing,
  () => kick(),
)

onBeforeUnmount(() => {
  if (raf) cancelAnimationFrame(raf)
  raf = 0
})
</script>

<template>
  <Transition name="np">
    <div v-if="ui.nowPlaying" class="np">
      <ArtBackground :src="bgSrc" />

      <div class="top" :class="{ 'native-lights': nativeLights, win: platform === 'windows' }" data-tauri-drag-region>
        <TrafficLights v-if="showLights" class="lights" />
        <button class="round" title="收起" @click="ui.nowPlaying = false">
          <Icon name="chevronDown" :size="18" :stroke="2.2" />
        </button>
        <!-- 第三颗：歌词设置（样式照第一颗那颗圆形按钮） -->
        <button
          class="round"
          data-panel-toggle
          :class="{ on: ui.lyricPanelOpen }"
          title="歌词设置"
          @click="ui.lyricPanelOpen = !ui.lyricPanelOpen"
        >
          <Icon name="edit" :size="17" :stroke="2" />
        </button>
        <div class="spacer" data-tauri-drag-region />
        <WindowControls v-if="platform === 'windows'" light class="wc" />
      </div>

      <div v-if="current" class="body" :class="{ centered: stageCentered }">
        <!-- 封面舞台：默认在左 25%，点一下滑到正中并藏起歌词，再点回来 -->
        <div class="stagewrap" :class="{ centered: stageCentered }">
          <div
            ref="tiltEl"
            class="tilt"
            @pointermove="onMove"
            @pointerleave="onLeave"
            @pointerdown="onDown"
            @pointerup="onUp"
            @pointercancel="onCancel"
            @contextmenu.prevent="coverMenu"
          >
            <div class="disc">
              <Cover :src="cover" :source="current.source" :px="640" :radius="10" eager />
            </div>
            <div class="mirror" aria-hidden="true">
              <div class="flip">
                <Cover :src="cover" :source="current.source" :px="640" :radius="10" eager />
              </div>
            </div>
          </div>
        </div>

        <section class="right" :class="{ off: stageCentered }">
          <!-- 播放页只放歌词；待播清单走胶囊上的播放列表按钮（半屏浮窗） -->
          <LyricsView light />
        </section>
      </div>
      <div v-else class="nothing">没有在播放的歌曲</div>

      <!-- 左侧歌词设置浮窗（不挡右边的歌词） -->
      <PlayerPanel v-if="ui.lyricPanelOpen" />

      <!-- 音波条：垫在胶囊下面、贴着窗口底，柱子往上跳时可以穿过胶囊那一条 -->
      <div v-if="current" class="wave" :class="{ idle: !player.playing }">
        <SpectrumBar />
      </div>

      <!-- 底部：整条胶囊播放条（同一个组件，深色玻璃覆盖） -->
      <div class="dockwrap">
        <PlayerBar />
      </div>
    </div>
  </Transition>
</template>

<style scoped>
.np {
  position: fixed;
  inset: 0;
  z-index: 100;
  color: #fff;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: #1c1a20;
}
.top {
  position: relative;
  z-index: 2;
  height: 52px;
  flex: none;
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 0 18px;
}
.lights {
  margin-right: 4px;
}
.top.native-lights {
  padding-left: 84px;
}
.top.win {
  padding-right: 0;
}
.wc {
  height: 52px;
  margin-left: 10px;
}
.spacer {
  flex: 1;
  align-self: stretch;
}
.round {
  flex: none;
  width: 32px;
  height: 32px;
  border-radius: 10px;
  display: grid;
  place-items: center;
  color: rgba(255, 255, 255, 0.9);
  background: rgba(255, 255, 255, 0.12);
  transition: background 0.12s;
}
.round:hover {
  background: rgba(255, 255, 255, 0.2);
}
.round.on {
  background: rgba(255, 255, 255, 0.28);
}
.body {
  position: relative;
  z-index: 1;
  flex: 1;
  min-height: 0;
}
/* 舞台定位：CY 里封面中心在水平 25%，点开歌词后在 50% */
.stagewrap {
  position: absolute;
  top: 50%;
  left: 25%;
  width: min(460px, 40vh);
  transform: translate(-50%, -50%);
  transition: left 0.55s var(--ease-spring);
  will-change: left;
}
.stagewrap.centered {
  left: 50%;
}
.tilt {
  transform-style: preserve-3d;
  transform-origin: 50% 42%;
  cursor: pointer;
  touch-action: none;
  will-change: transform;
}
.disc {
  border-radius: 10px;
  box-shadow: 0 26px 60px rgba(0, 0, 0, 0.4), 0 4px 14px rgba(0, 0, 0, 0.22);
}
.disc :deep(.cover) {
  width: 100%;
}
/* 倒影：同一张封面绕自身水平中轴翻转，露出 62%（CY reflectionHeight = disc*0.62），
   间隔 2px，靠渐变淡出；CY 不用模糊，之前的 blur 反而糊了边缘。 */
.mirror {
  position: relative;
  height: 0;
  padding-bottom: 62%;
  margin-top: 2px;
  overflow: hidden;
  -webkit-mask-image: linear-gradient(
    180deg,
    rgba(0, 0, 0, 0.62) 0%,
    rgba(0, 0, 0, 0.34) 28%,
    rgba(0, 0, 0, 0.12) 62%,
    rgba(0, 0, 0, 0) 88%
  );
  mask-image: linear-gradient(
    180deg,
    rgba(0, 0, 0, 0.62) 0%,
    rgba(0, 0, 0, 0.34) 28%,
    rgba(0, 0, 0, 0.12) 62%,
    rgba(0, 0, 0, 0) 88%
  );
}
.flip {
  position: absolute;
  left: 0;
  top: 0;
  width: 100%;
  transform: scaleY(-1);
  pointer-events: none;
}
.flip :deep(.cover) {
  width: 100%;
}
/* 歌词占右半（CY 是右半），封面居中时淡出 */
.right {
  position: absolute;
  top: 8px;
  right: 4vw;
  bottom: 8px;
  width: 46%;
  min-height: 0;
  transition: opacity 0.22s ease;
}
.right.off {
  opacity: 0;
  pointer-events: none;
}
.nothing {
  position: relative;
  flex: 1;
  display: grid;
  place-items: center;
  font-size: 15px;
  color: rgba(255, 255, 255, 0.7);
}
/* 胶囊在深色页面上换一套变量：白字、白描边的环绕进度、深色玻璃底 */
.wave {
  position: absolute;
  /* 拉长到与胶囊同宽（.pill 是 1400 - 两侧 18 padding），柱子只在胶囊这段里
     往上穿，两端不会跑到胶囊外面去。原来是写死 520px。 */
  left: 50%;
  width: min(1400px, calc(100% - 36px));
  transform: translateX(-50%);
  /* 贴着窗口底，层级压在胶囊（.dockwrap z-index 2）下面：
     柱子长高时从胶囊背后穿上去，胶囊始终是浮在最上面那一层 */
  bottom: 0;
  z-index: 1;
  opacity: 0.92;
  transition: opacity 0.35s ease;
  pointer-events: none;
}
/* 暂停时柱子只剩 2px 基线，铺满宽度后会被看成一条虚线，索性整条淡出 */
.wave.idle {
  opacity: 0;
}
.dockwrap {
  position: relative;
  z-index: 2;
  flex: none;
  --text: #ffffff;
  --text-2: rgba(255, 255, 255, 0.62);
  --text-3: rgba(255, 255, 255, 0.5);
  --sep: rgba(255, 255, 255, 0.16);
  --fill: rgba(255, 255, 255, 0.12);
  --fill-strong: rgba(255, 255, 255, 0.2);
  --accent: #ffffff;
  --accent-soft: rgba(255, 255, 255, 0.16);
  --bg-elev: rgba(26, 26, 31, 0.52);
  --card: rgba(255, 255, 255, 0.1);
}
.dockwrap :deep(.pill) {
  box-shadow: 0 18px 46px rgba(0, 0, 0, 0.42), inset 0 0 0 0.5px rgba(255, 255, 255, 0.14);
  -webkit-backdrop-filter: blur(22px) saturate(1.5);
  backdrop-filter: blur(22px) saturate(1.5);
}
/* 深色底上环绕进度用白描边，比蓝色干净 */
.dockwrap :deep(.ring-fill) {
  stroke: #fff;
}
.np-enter-active,
.np-leave-active {
  transition: transform 0.55s var(--ease-spring), opacity 0.4s ease;
}
.np-enter-from,
.np-leave-to {
  transform: translateY(100%);
  opacity: 0.6;
}
@media (max-width: 900px) {
  .stagewrap {
    left: 50%;
    width: min(60vw, 44vh);
  }
  .right {
    display: none;
  }
}
</style>
