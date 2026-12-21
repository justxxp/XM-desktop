// vitest 自己的配置（优先于 vite.config.ts）。
//
// 加它的唯一原因是 `android/scripts/ci/*.test.mjs`：那批是 node:test 的用例
// （`# Subtest:` / `ok N -` 那套语法），默认 include 的 `**/*.test.mjs` 会把它们
// 一起收进来，跑起来只会报 “No test suite found” 让整步失败。它们本来就该用
// `node --test` 单独跑（各 workflow 里都没有引用），这里直接排除。
import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  plugins: [vue()],
  test: {
    exclude: ['**/node_modules/**', '**/dist/**', 'android/**'],
  },
})
