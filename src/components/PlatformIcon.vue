<script setup lang="ts">
/**
 * 平台小图标（取自 CyShineMusic 的 assets/platform_icons，缩到 40px 后内联）。
 * 只负责画图，尺寸跟着字号走，胶囊上用它替代原来那串纯文字平台名。
 */
import { computed } from 'vue'
import kg from '../assets/platform/kg.png'
import kw from '../assets/platform/kw.png'
import mg from '../assets/platform/mg.png'
import qs from '../assets/platform/qs.png'
import tx from '../assets/platform/tx.png'
import wy from '../assets/platform/wy.png'

const props = defineProps<{ source?: string | null; size?: number }>()

const ICONS: Record<string, string> = { kg, kw, mg, qs, tx, wy }
const src = computed(() => (props.source ? ICONS[props.source] || '' : ''))
const px = computed(() => `${props.size ?? 14}px`)
</script>

<template>
  <img v-if="src" class="pico" :src="src" :style="{ width: px, height: px }" alt="" draggable="false" />
  <Icon v-else-if="source === 'local'" name="folder" :size="12" />
</template>

<style scoped>
.pico {
  flex: none;
  border-radius: 3px;
  object-fit: contain;
  display: block;
}
</style>
