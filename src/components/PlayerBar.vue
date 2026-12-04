<script setup lang="ts">
import { computed, ref } from 'vue'
import { fmtTime } from '../lib/format'
import { isLiked, toggleLike } from '../stores/library'
import { current, cycleRepeat, next, player, prev, seek, toggle, toggleShuffle } from '../stores/player'
import { settings } from '../stores/settings'
import { ui } from '../stores/ui'
import { QUALITY_NAMES } from '../lib/types'
import Cover from './Cover.vue'
import Icon from './Icon.vue'
import Slider from './Slider.vue'

const scrub = ref<number | null>(null)
const shownTime = computed(() => scrub.value ?? player.time)
const lastVolume = ref(0.8)
const volIcon = computed(() => (settings.volume === 0 ? 'mute' : settings.volume < 0.5 ? 'volumeLow' : 'volume'))
function toggleMute() {
  if (settings.volume > 0) {
    lastVolume.value = settings.volume
    settings.volume = 0
  } else settings.volume = lastVolume.value || 0.6
}
function side(p: 'queue' | 'lyrics') {
  ui.sidePanel = ui.sidePanel === p ? null : p
}
</script>

<template>
  <header class="bar" >
    <div class="controls">
      <button class="ctl small" :class="{ on: settings.shuffle }" title="随机播放" @click="toggleShuffle">
        <Icon name="shuffle" :size="17" />
      </button>
      <button class="ctl" title="上一首" @click="prev"><Icon name="prev" :size="21" /></button>
      <button class="ctl play" :title="player.playing ? '暂停' : '播放'" @click="toggle">
        <Icon :name="player.playing ? 'pause' : 'play'" :size="25" />
      </button>
      <button class="ctl" title="下一首" @click="next()"><Icon name="next" :size="21" /></button>
      <button class="ctl small" :class="{ on: settings.repeat !== 'off' }" :title="settings.repeat === 'one' ? '单曲循环' : settings.repeat === 'all' ? '列表循环' : '不循环'" @click="cycleRepeat">
        <Icon :name="settings.repeat === 'one' ? 'repeat1' : 'repeat'" :size="17" />
      </button>
    </div>

    <div class="lcd">
      <template v-if="current">
        <button class="art" title="打开播放页" @click="ui.nowPlaying = true">
          <Cover :src="player.cover || current.meta.picUrl" :source="current.source" :px="120" :radius="0" eager />
          <span class="expand"><Icon name="maximize" :size="16" :stroke="2" /></span>
        </button>
        <div class="meta">
          <div class="line1">
            <span class="title ellipsis">{{ current.name }}</span>
            <span v-if="player.loading" class="spin" />
          </div>
          <div class="line2 ellipsis">
            {{ current.singer }}<template v-if="current.meta.albumName"> — {{ current.meta.albumName }}</template>
          </div>
          <div class="prog">
            <span class="tm">{{ fmtTime(shownTime) }}</span>
            <Slider
              class="pslider"
              :value="shownTime"
              :max="player.duration"
              :buffered="player.buffered"
              :thick="2"
              @input="v => (scrub = v)"
              @change="v => { seek(v); scrub = null }"
            />
            <span class="tm">-{{ fmtTime(Math.max(0, player.duration - shownTime)) }}</span>
          </div>
        </div>
        <div class="lcd-right">
          <span v-if="player.quality" class="q" :title="QUALITY_NAMES[player.quality]">{{ player.quality.toUpperCase() }}</span>
          <button class="ic" :class="{ liked: isLiked(current) }" title="喜欢" @click="toggleLike(current)">
            <Icon :name="isLiked(current) ? 'heartFill' : 'heart'" :size="15" />
          </button>
        </div>
        <div v-if="player.error" class="err ellipsis" :title="player.error">{{ player.error }}</div>
      </template>
      <div v-else class="idle"><Icon name="snow" :size="22" :stroke="1.6" /></div>
    </div>

    <div class="right">
      <button class="ic" title="静音" @click="toggleMute"><Icon :name="volIcon" :size="17" /></button>
      <Slider class="vol" :value="settings.volume" :max="1" @input="v => (settings.volume = v)" />
      <button class="ic tog" :class="{ on: ui.sidePanel === 'lyrics' }" title="歌词" @click="side('lyrics')">
        <Icon name="lyrics" :size="18" />
      </button>
      <button class="ic tog" :class="{ on: ui.sidePanel === 'queue' }" title="待播清单" @click="side('queue')">
        <Icon name="queue" :size="18" />
      </button>
    </div>
  </header>
</template>

<style scoped>
.bar {
  height: var(--toolbar-h);
  flex: none;
  display: grid;
  /* Side columns never shrink below their content, so the LCD gives way instead. */
  grid-template-columns: minmax(max-content, 1fr) minmax(220px, 560px) minmax(max-content, 1fr);
  align-items: center;
  gap: 16px;
  padding: 0 18px;
  background: var(--toolbar);
  border-top: 1px solid var(--sep);
  backdrop-filter: saturate(1.8) blur(24px);
  -webkit-backdrop-filter: saturate(1.8) blur(24px);
  position: relative;
  z-index: 5;
}
.controls {
  display: flex;
  align-items: center;
  gap: 6px;
  justify-self: start;
}
.ctl {
  width: 34px;
  height: 34px;
  display: grid;
  place-items: center;
  border-radius: 8px;
  color: var(--text);
  opacity: 0.86;
}
.ctl:hover {
  opacity: 1;
  background: var(--fill);
}
.ctl:active {
  transform: scale(0.94);
}
.ctl.small {
  color: var(--text-2);
  width: 30px;
}
.ctl.small.on {
  color: var(--accent);
}
.ctl.play {
  width: 40px;
}
.lcd {
  position: relative;
  height: 44px;
  display: flex;
  align-items: stretch;
  border-radius: 7px;
  background: var(--lcd);
  box-shadow: inset 0 0 0 1px var(--lcd-border);
  overflow: hidden;
}
.art {
  position: relative;
  width: 44px;
  flex: none;
}
.art :deep(.cover) {
  width: 44px;
}
.expand {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  color: #fff;
  background: rgba(0, 0, 0, 0.42);
  opacity: 0;
  transition: opacity 0.15s;
}
.art:hover .expand {
  opacity: 1;
}
.meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 3px 12px 0;
  position: relative;
}
.line1 {
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  font-size: 12.5px;
  font-weight: 600;
  line-height: 15px;
}
.line1 .spin {
  width: 11px;
  height: 11px;
  border-width: 1.5px;
}
.line2 {
  max-width: 100%;
  font-size: 11.5px;
  line-height: 14px;
  color: var(--text-2);
}
.prog {
  position: absolute;
  left: 0;
  right: 0;
  bottom: -5px;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 4px;
}
.tm {
  font-size: 10px;
  font-variant-numeric: tabular-nums;
  color: var(--text-2);
  opacity: 0;
  width: 0;
  overflow: hidden;
  transition: opacity 0.15s;
}
.lcd:hover .tm {
  opacity: 1;
  width: auto;
}
.lcd:hover .line1,
.lcd:hover .line2 {
  transform: translateY(-3px);
}
.line1,
.line2 {
  transition: transform 0.2s;
}
.pslider {
  flex: 1;
}
.pslider :deep(.track) {
  border-radius: 0;
  background: var(--fill);
}
.pslider :deep(.buf) {
  background: transparent;
}
.pslider :deep(.fill) {
  background: var(--text-3);
}
.lcd:hover .pslider :deep(.fill) {
  background: var(--text-2);
}
.lcd-right {
  display: flex;
  align-items: center;
  gap: 4px;
  padding-right: 8px;
}
.q {
  font-size: 9px;
  font-weight: 700;
  letter-spacing: 0.04em;
  padding: 1px 4px;
  border-radius: 3px;
  border: 1px solid var(--text-3);
  color: var(--text-2);
}
.ic {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 7px;
  color: var(--text-2);
}
.ic:hover {
  background: var(--fill);
  color: var(--text);
}
.ic.liked {
  color: var(--accent);
}
.ic.tog.on {
  color: var(--accent);
  background: var(--accent-soft);
}
.err {
  position: absolute;
  left: 44px;
  right: 0;
  bottom: 0;
  padding: 0 10px;
  font-size: 10.5px;
  line-height: 14px;
  color: #fff;
  background: rgba(220, 40, 60, 0.92);
}
.idle {
  flex: 1;
  display: grid;
  place-items: center;
  color: var(--text-3);
}
.right {
  display: flex;
  align-items: center;
  gap: 6px;
  justify-self: end;
}
.vol {
  width: 96px;
  margin-right: 8px;
}
@media (max-width: 1180px) {
  .vol {
    width: 64px;
  }
}
@media (max-width: 1020px) {
  .vol,
  .ctl.small {
    display: none;
  }
}
</style>
