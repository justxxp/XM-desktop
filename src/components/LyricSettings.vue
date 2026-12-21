<script setup lang="ts">
// 歌词外观设置 —— 从「设置 → 歌词外观」整页搬过来，现在是播放页左侧浮窗的内容。
// 只读同一份 settings，改动即时生效（歌词组件本身是 watch settings 的）。
import { DL_COLORS } from '../lib/lyricColors'
import { settings } from '../stores/settings'
</script>

<template>
  <div class="ls">
    <div class="r">
      <span class="k">颜色<span class="h"> · 全屏与侧栏歌词共用</span></span>
      <select v-model="settings.lyricColor" class="sel">
        <option value="theme">跟随主题</option>
        <option v-for="c in DL_COLORS" :key="c.key" :value="c.key">{{ c.name }}</option>
      </select>
    </div>

    <div class="r">
      <span class="k">字号<span class="h"> · {{ settings.lyricFontSize }}px</span></span>
      <input v-model.number="settings.lyricFontSize" type="range" min="16" max="56" step="2" class="rng" />
    </div>

    <div class="r">
      <span class="k">行距<span class="h"> · {{ settings.lyricLineGap }}px</span></span>
      <input v-model.number="settings.lyricLineGap" type="range" min="0" max="40" step="2" class="rng" />
    </div>

    <div class="r">
      <span class="k">对齐</span>
      <select v-model="settings.lyricAlign" class="sel">
        <option value="left">靠左</option>
        <option value="center">居中</option>
        <option value="right">靠右</option>
      </select>
    </div>

    <div class="r">
      <span class="k">远处行模糊<span class="h"> · 只压暗不聚焦的行</span></span>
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
.h {
  color: var(--text-3);
  font-size: 12px;
}
.sel {
  flex: none;
  height: 30px;
  min-width: 96px;
  padding: 0 26px 0 10px;
  border-radius: 8px;
  font-size: 12.5px;
  color: var(--text);
  background: var(--fill) no-repeat right 9px center /
    9px 6px
    url("data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 6'><path d='M1 1l4 4 4-4' fill='none' stroke='%238a8f9c' stroke-width='1.5' stroke-linecap='round'/></svg>");
  appearance: none;
  cursor: pointer;
}
.sel:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
.rng {
  flex: none;
  width: 150px;
  accent-color: var(--accent);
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
