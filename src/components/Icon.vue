<script setup lang="ts">
// Original line icons on a 24px grid (not SF Symbols).
const props = withDefaults(defineProps<{ name: string; size?: number; stroke?: number }>(), { size: 18, stroke: 1.8 })

const P: Record<string, string> = {
  play: '<path fill="currentColor" stroke="none" d="M7.5 5.3v13.4c0 .8.86 1.28 1.53.86l10.7-6.7a1 1 0 0 0 0-1.72L9.03 4.44c-.67-.42-1.53.06-1.53.86z"/>',
  pause: '<rect fill="currentColor" stroke="none" x="6.2" y="4.8" width="4" height="14.4" rx="1.1"/><rect fill="currentColor" stroke="none" x="13.8" y="4.8" width="4" height="14.4" rx="1.1"/>',
  next: '<path fill="currentColor" stroke="none" d="M2.6 6.4v11.2c0 .7.77 1.13 1.37.75L11.6 13.6v4c0 .7.77 1.13 1.37.75l8.6-5.6a.9.9 0 0 0 0-1.5l-8.6-5.6a.9.9 0 0 0-1.37.75v4L3.97 5.65a.9.9 0 0 0-1.37.75z"/>',
  prev: '<path fill="currentColor" stroke="none" transform="matrix(-1 0 0 1 24 0)" d="M2.6 6.4v11.2c0 .7.77 1.13 1.37.75L11.6 13.6v4c0 .7.77 1.13 1.37.75l8.6-5.6a.9.9 0 0 0 0-1.5l-8.6-5.6a.9.9 0 0 0-1.37.75v4L3.97 5.65a.9.9 0 0 0-1.37.75z"/>',
  shuffle: '<path d="M3 7.5h3.2c1.9 0 2.9.9 4.1 2.8l2.5 3.9c1.2 1.9 2.2 2.8 4.1 2.8H20.5"/><path d="M3 16.5h3.2c1.4 0 2.3-.5 3.2-1.5"/><path d="M14.3 9c.9-1 1.8-1.5 3.2-1.5h3"/><path d="m18 5 2.6 2.5L18 10"/><path d="m18 14 2.6 2.5L18 19"/>',
  repeat: '<path d="M4 12V9.8A3.3 3.3 0 0 1 7.3 6.5H19.5"/><path d="m17 4 2.6 2.5L17 9"/><path d="M20 12v2.2a3.3 3.3 0 0 1-3.3 3.3H4.5"/><path d="M7 20 4.4 17.5 7 15"/>',
  repeat1: '<path d="M4 12V9.8A3.3 3.3 0 0 1 7.3 6.5H19.5"/><path d="m17 4 2.6 2.5L17 9"/><path d="M20 12v2.2a3.3 3.3 0 0 1-3.3 3.3H4.5"/><path d="M7 20 4.4 17.5 7 15"/><path stroke-width="1.6" d="M11.2 10.6 12.6 9.6v5.2"/>',
  volume: '<path fill="currentColor" stroke="none" d="M3.5 9.4c0-.5.4-.9.9-.9h2.8l4.3-3.6c.6-.5 1.5-.1 1.5.7v12.8c0 .8-.9 1.2-1.5.7l-4.3-3.6H4.4a.9.9 0 0 1-.9-.9z"/><path d="M15.8 9.3a4 4 0 0 1 0 5.4"/><path d="M18.4 6.8a7.6 7.6 0 0 1 0 10.4"/>',
  volumeLow: '<path fill="currentColor" stroke="none" d="M3.5 9.4c0-.5.4-.9.9-.9h2.8l4.3-3.6c.6-.5 1.5-.1 1.5.7v12.8c0 .8-.9 1.2-1.5.7l-4.3-3.6H4.4a.9.9 0 0 1-.9-.9z"/><path d="M15.8 9.3a4 4 0 0 1 0 5.4"/>',
  mute: '<path fill="currentColor" stroke="none" d="M3.5 9.4c0-.5.4-.9.9-.9h2.8l4.3-3.6c.6-.5 1.5-.1 1.5.7v12.8c0 .8-.9 1.2-1.5.7l-4.3-3.6H4.4a.9.9 0 0 1-.9-.9z"/><path d="m16 9.5 5 5m0-5-5 5"/>',
  lyrics: '<path d="M6 4.8h12a2.6 2.6 0 0 1 2.6 2.6v7.2a2.6 2.6 0 0 1-2.6 2.6h-6.3l-4.4 3.3v-3.3H6a2.6 2.6 0 0 1-2.6-2.6V7.4A2.6 2.6 0 0 1 6 4.8z"/><path fill="currentColor" stroke="none" d="M8.2 9.2h2.4v2.5c0 1.3-.6 2.2-1.8 2.6l-.4-.8c.6-.3.9-.7 1-1.3H8.2zm5.2 0h2.4v2.5c0 1.3-.6 2.2-1.8 2.6l-.4-.8c.6-.3.9-.7 1-1.3h-1.2z"/>',
  queue: '<path d="M9 6.5h11M9 12h11M9 17.5h11"/><circle fill="currentColor" stroke="none" cx="4.6" cy="6.5" r="1.3"/><circle fill="currentColor" stroke="none" cx="4.6" cy="12" r="1.3"/><circle fill="currentColor" stroke="none" cx="4.6" cy="17.5" r="1.3"/>',
  search: '<circle cx="10.5" cy="10.5" r="6.3"/><path d="m15.2 15.2 5 5"/>',
  sidebar: '<rect x="3.2" y="4.4" width="17.6" height="15.2" rx="3.2"/><path d="M9.4 4.9v14.2" />',
  home: '<path d="M4 10.6 12 4.2l8 6.4v8.2a1.2 1.2 0 0 1-1.2 1.2H15v-5.6H9v5.6H5.2A1.2 1.2 0 0 1 4 18.8z"/>',
  grid: '<rect x="4" y="4" width="6.8" height="6.8" rx="1.8"/><rect x="13.2" y="4" width="6.8" height="6.8" rx="1.8"/><rect x="4" y="13.2" width="6.8" height="6.8" rx="1.8"/><rect x="13.2" y="13.2" width="6.8" height="6.8" rx="1.8"/>',
  chart: '<path d="M5 20v-7M10 20V5M15 20v-9.5M20 20v-5"/>',
  clock: '<circle cx="12" cy="12" r="8.2"/><path d="M12 7.3V12l3.2 2"/>',
  heart: '<path d="M12 19.6s-7.6-4.5-7.6-10a4.3 4.3 0 0 1 7.6-2.8 4.3 4.3 0 0 1 7.6 2.8c0 5.5-7.6 10-7.6 10z"/>',
  heartFill: '<path fill="currentColor" d="M12 19.6s-7.6-4.5-7.6-10a4.3 4.3 0 0 1 7.6-2.8 4.3 4.3 0 0 1 7.6 2.8c0 5.5-7.6 10-7.6 10z"/>',
  playlist: '<path d="M4 6.5h11M4 11h11M4 15.5h6"/><path d="M18.5 9v7.6"/><circle cx="16.4" cy="17" r="2.1"/><path d="M18.5 9c1 .2 1.8.8 2.3 1.6"/>',
  gear: '<circle cx="12" cy="12" r="7" stroke-width="3" stroke-dasharray="2.6 2.9"/><circle cx="12" cy="12" r="5.4"/><circle cx="12" cy="12" r="2"/>',
  /* 方框 + 笔：播放页的「歌词设置」 */
  edit: '<rect x="3.2" y="3.6" width="10.4" height="10.4" rx="2.2"/><path d="m13.6 19.2 5.6-5.6 1.9 1.9-5.6 5.6-2.4.5z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  minus: '<path d="M5 12h14"/>',
  check: '<path d="m5 12.5 4.2 4.2L19 7"/>',
  x: '<path d="m6.5 6.5 11 11m0-11-11 11"/>',
  lock: '<rect x="4.8" y="10.4" width="14.4" height="9.2" rx="2.6"/><path d="M8.4 10.4V8a3.6 3.6 0 0 1 7.2 0v2.4"/><circle fill="currentColor" stroke="none" cx="12" cy="15" r="1.2"/>',
  unlock: '<rect x="4.8" y="10.4" width="14.4" height="9.2" rx="2.6"/><path d="M8.4 10.4V8a3.6 3.6 0 0 1 7.2 0"/><circle fill="currentColor" stroke="none" cx="12" cy="15" r="1.2"/>',
  textSize: '<path d="M3.6 18.4 9.2 5.8l5.6 12.6"/><path d="M5.9 13.9h6.6"/><path d="M17.4 18.4v-6.2"/><path d="m15.6 13.9 1.8-1.8 1.8 1.8"/>',
  chevronRight: '<path d="m9.5 5.5 6.5 6.5-6.5 6.5"/>',
  chevronLeft: '<path d="M14.5 5.5 8 12l6.5 6.5"/>',
  chevronDown: '<path d="m5.5 9 6.5 6.5L18.5 9"/>',
  ellipsis: '<circle fill="currentColor" stroke="none" cx="5.5" cy="12" r="1.6"/><circle fill="currentColor" stroke="none" cx="12" cy="12" r="1.6"/><circle fill="currentColor" stroke="none" cx="18.5" cy="12" r="1.6"/>',
  note: '<path d="M9 17.5V6.3l10-2.1v11.2"/><circle cx="6.6" cy="17.6" r="2.4"/><circle cx="16.6" cy="15.5" r="2.4"/>',
  trash: '<path d="M4.5 7h15M9.5 7V5.2h5V7M6.5 7l.9 12a1.3 1.3 0 0 0 1.3 1.2h6.6a1.3 1.3 0 0 0 1.3-1.2l.9-12"/>',
  sparkle: '<path d="M12 3.8c.6 3.7 2.5 5.6 6.2 6.2-3.7.6-5.6 2.5-6.2 6.2-.6-3.7-2.5-5.6-6.2-6.2 3.7-.6 5.6-2.5 6.2-6.2z"/><path d="M18.5 15.5c.3 1.6 1 2.3 2.5 2.5-1.5.3-2.2 1-2.5 2.5-.3-1.5-1-2.2-2.5-2.5 1.5-.2 2.2-.9 2.5-2.5z"/>',
  snow: '<path d="M12 3v18M4.2 7.5l15.6 9M4.2 16.5l15.6-9"/><path d="m9.8 4.6 2.2 2 2.2-2M9.8 19.4l2.2-2 2.2 2"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.2 1.2"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.2-1.2"/>',
  file: '<path d="M7 3.5h6.5l4.5 4.5v12.5H7z"/><path d="M13.5 3.5V8H18"/>',
  maximize: '<path d="M5 9V5h4M19 15v4h-4M15 5h4v4M9 19H5v-4"/>',
  minimize: '<path d="M9 5v4H5M15 19v-4h4M19 9h-4V5M5 15h4v4"/>',
  download: '<path d="M12 4v10.5"/><path d="m7.5 10.5 4.5 4.5 4.5-4.5"/><path d="M5 19.5h14"/>',
  folder: '<path d="M3.5 7.2a1.7 1.7 0 0 1 1.7-1.7h3.9l2 2.4h7.7a1.7 1.7 0 0 1 1.7 1.7v8.7a1.7 1.7 0 0 1-1.7 1.7H5.2a1.7 1.7 0 0 1-1.7-1.7z"/>',
  refresh: '<path d="M20 12a8 8 0 1 1-2.3-5.6"/><path d="M20 4v4.5h-4.5"/>',
  // 桌面歌词：一块电脑桌面（显示器 + 支架），屏里面横着两条歌词
  display:
    '<rect x="3" y="4.4" width="18" height="11.8" rx="2.2"/><path d="M12 16.2v3.6M9.2 20.2h5.6"/><path d="M7.4 8.4h9.2M7.4 11.6h6"/>',
  radio: '<circle cx="12" cy="12" r="2"/><path d="M8 8a5.6 5.6 0 0 0 0 8M16 8a5.6 5.6 0 0 1 0 8M5.2 5.2a9.6 9.6 0 0 0 0 13.6M18.8 5.2a9.6 9.6 0 0 1 0 13.6"/>',
}
</script>

<template>
  <svg
    class="icon"
    viewBox="0 0 24 24"
    :width="props.size"
    :height="props.size"
    fill="none"
    stroke="currentColor"
    :stroke-width="props.stroke"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    v-html="P[props.name] ?? ''"
  />
</template>

<style scoped>
.icon {
  flex: none;
  display: block;
}
</style>
