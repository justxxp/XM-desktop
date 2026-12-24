import { describe, expect, it, vi } from 'vitest'

// settings.ts 顶层会碰 window/api，这里给最小环境再动态导入
vi.stubGlobal('window', {
  matchMedia: () => ({ matches: false, addEventListener() {} }),
})
vi.mock('../src/lib/api', () => ({
  isTauri: false,
  api: { storeGet: async () => null, storeSet: async () => true },
}))

const { migrateSettings, SETTINGS_SCHEMA_VERSION } = await import('../src/stores/settings')

describe('migrateSettings', () => {
  it('无版本号的存量数据按 v1 迁移：早期别名映射 + 下线字段清理', () => {
    const out = migrateSettings({ fontSize: 30, dlDesktopLayer: true, dlMaxLines: 6, volume: 0.5 })
    expect(out.dlFontSize).toBe(30) // 旧别名 → 新键
    expect(out.dlDesktopLayer).toBeUndefined() // 下线字段被清
    expect(out.dlMaxLines).toBeUndefined() // 行数改为跟窗口自适应，字段下线
    expect(out.volume).toBe(0.5) // 正常字段保留
    expect(out.schemaVersion).toBe(SETTINGS_SCHEMA_VERSION)
  })

  it('已是当前版本：不做任何改写', () => {
    const cur = { schemaVersion: SETTINGS_SCHEMA_VERSION, dlFontSize: 24, theme: 'dark' }
    const out = migrateSettings({ ...cur })
    expect(out.dlFontSize).toBe(24)
    expect(out.theme).toBe('dark')
  })

  it('未知脏键被丢弃，不污染设置对象', () => {
    const out = migrateSettings({ schemaVersion: SETTINGS_SCHEMA_VERSION, hacked: 1, volume: 0.2 })
    expect(out.hacked).toBeUndefined()
    expect(out.volume).toBe(0.2)
  })

  it('新字段缺失时保持默认值（不写入 undefined）', () => {
    const out = migrateSettings({ schemaVersion: SETTINGS_SCHEMA_VERSION, volume: 0.9 })
    expect('dlAlignPos' in out).toBe(false) // 由默认 reactive 对象兜底
    expect(out.volume).toBe(0.9)
  })
})
