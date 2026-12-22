<script setup lang="ts">
// 歌词外观设置 —— 从「设置 → 歌词外观」整页搬过来，现在是播放页左侧浮窗的内容。
// 只读同一份 settings，改动即时生效（歌词组件本身是 watch settings 的）。
import { computed } from 'vue'
import Icon from './Icon.vue'
import { DL_COLORS } from '../lib/lyricColors'
import { settings } from '../stores/settings'
import { openMenu } from '../stores/ui'

/* 原生 <select> 的展开列表是系统画的（Windows 上是一块灰白方块），跟这套深色玻璃
   UI 完全不是一个路数。这里换成项目自己的浮层菜单 —— 跟胶囊右键菜单同一套样式。 */
const colorLabel = computed(() =>
  settings.lyricColor === 'theme'
    ? '跟随主题'
    : DL_COLORS.find(c => c.key === settings.lyricColor)?.name ?? '跟随主题',
)
const alignLabel = computed(
  () => ({ left: '靠左', center: '居中', right: '靠右' })[settings.lyricAlign] ?? '居中',
)

function pickColor(e: MouseEvent) {
  openMenu(e, [
    { label: `${settings.lyricColor === 'theme' ? '✓ ' : ''}跟随主题`, action: () => (settings.lyricColor = 'theme') },
    ...DL_COLORS.map(c => ({
      label: `${settings.lyricColor === c.key ? '✓ ' : ''}${c.name}`,
      action: () => (settings.lyricColor = c.key),
    })),
  ])
}

function pickAlign(e: MouseEvent) {
  const items: { key: 'left' | 'center' | 'right'; name: string }[] = [
    { key: 'left', name: '靠左' },
    { key: 'center', name: '居中' },
    { key: 'right', name: '靠右' },
  ]
  openMenu(
    e,
    items.map(it => ({
      label: `${settings.lyricAlign === it.key ? '✓ ' : ''}${it.name}`,
      action: () => (settings.lyricAlign = it.key),
    })),
  )
}
</script>

<template>
  <div class="ls">
    <div class="r">
      <span class="k">颜色</span>
      <button class="sel" @click="pickColor">
        <span class="ellipsis">{{ colorLabel }}</span>
        <Icon name="chevronDown" :size="11" :stroke="2" />
      </button>
    </div>

    <div class="r">
      <span class="k">字号</span>
      <input v-model.number="settings.lyricFontSize" type="range" min="16" max="56" step="2" class="rng" />
      <span class="val">{{ settings.lyricFontSize }}px</span>
    </div>

    <div class="r">
      <span class="k">字重</span>
      <input v-model.number="settings.lyricWeight" type="range" min="300" max="900" step="100" class="rng" />
      <span class="val">{{ settings.lyricWeight }}</span>
    </div>

    <div class="r">
      <span class="k">行距</span>
      <input v-model.number="settings.lyricLineGap" type="range" min="0" max="40" step="2" class="rng" />
      <span class="val">{{ settings.lyricLineGap }}px</span>
    </div>

    <div class="r">
      <span class="k">对齐</span>
      <button class="sel" @click="pickAlign">
        <span class="ellipsis">{{ alignLabel }}</span>
        <Icon name="chevronDown" :size="11" :stroke="2" />
      </button>
    </div>

    <div class="r">
      <span class="k">远处行模糊</span>
      <input v-model="settings.lyricBlur" type="checkbox" class="sw" />
    </div>

    <div class="r">
      <span class="k">显示歌词翻译</span>
      <input v-model="settings.showTranslation" type="checkbox" class="sw" />
    </div>

    <div class="r">
      <span class="k">显示罗马音</span>
      <input v-model="settings.showRoma" type="checkbox" class="sw" />
    </div>
  </div>
</template>

<style scoped>
.ls {
  display: flex;
  flex-direction: column;
}
/* 行高/字号跟设置页其他节保持一致（9px 16px 内边距 + 50px 行高 + 13.5px 主字）。
   --ls-x / --ls-fs 由复用方覆盖：设置页用默认值，播放页窄浮窗收窄留白、字号降 0.5px。 */
.r {
  min-height: 50px;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 9px var(--ls-x, 16px);
}
.r + .r {
  border-top: 1px solid var(--sep);
}
.k {
  flex: 1;
  min-width: 0;
  font-size: var(--ls-fs, 13.5px);
  color: var(--text);
}
.sel {
  flex: none;
  height: 30px;
  min-width: 96px;
  max-width: 150px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 0 9px 0 10px;
  border-radius: 8px;
  font-size: 12.5px;
  color: var(--text);
  background: var(--fill);
  cursor: pointer;
}
.sel:hover {
  background: var(--fill-strong);
}
.sel:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
/* 和桌面歌词那几条滑杆完全同款（base.css 的 input[type=range].slider）：
   4px 圆角轨道 + 14px 主色圆点。以前这里只给 accent-color、走浏览器原生外观，
   于是播放器歌词是原生小钮、桌面歌词是自定义圆点，同一个 App 里两套控件。 */
/* 数值徽标：和开关一样高（19），挂在滑杆右边 */
.val {
  flex: none;
  min-width: 38px;
  height: 19px;
  padding: 0 7px;
  border-radius: 999px;
  background: var(--fill);
  color: var(--text-2);
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  display: grid;
  place-items: center;
  white-space: nowrap;
}
.rng {
  flex: none;
  width: 118px;
  height: 18px;
  appearance: none;
  -webkit-appearance: none;
  background: transparent;
  cursor: pointer;
}
.rng::-webkit-slider-runnable-track {
  height: 4px;
  border-radius: 999px;
  background: var(--fill-strong);
}
.rng::-webkit-slider-thumb {
  appearance: none;
  -webkit-appearance: none;
  width: 14px;
  height: 14px;
  margin-top: -5px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 1px 4px rgba(16, 24, 40, 0.3);
}
.rng::-moz-range-track {
  height: 4px;
  border-radius: 999px;
  background: var(--fill-strong);
}
.rng::-moz-range-thumb {
  width: 14px;
  height: 14px;
  border: 0;
  border-radius: 50%;
  background: var(--accent);
}
.sw {
  flex: none;
  width: 34px;
  height: 19px;
  appearance: none;
  border-radius: 999px;
  background: var(--fill-strong);
  position: relative;
  cursor: pointer;
  transition: background 0.16s;
}
.sw::after {
  content: '';
  position: absolute;
  top: 2px;
  left: 2px;
  width: 15px;
  height: 15px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.28);
  transition: transform 0.16s var(--ease-spring);
}
.sw:checked {
  background: var(--accent);
}
.sw:checked::after {
  transform: translateX(15px);
}
</style>
