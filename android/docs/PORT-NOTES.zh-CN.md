# 移植笔记：把 lx-am 音源接入 YAQMC-Android

> 目标：一份"开工前先写清楚"的契约文档。代码可以改，这份文档先行。
> 上游基准：YAQMC-Android `v0.1.8`（克隆时 HEAD），GPL-3.0（自用，不分发）。

## 1. 目标与边界

| 项 | 决定 |
| --- | --- |
| 用途 | 个人自用，不发布商店 |
| 界面 | 沿用 YAQMC-Android 原生 Compose UI，不改结构（后续再微调） |
| 音源 | **只用我们自己的**：内置五家（tx/kw/kg/wy/mg）+ 自定义源脚本 |
| 不要的 | QQ 音乐官方源、账号、评论、推荐、追星 |
| 要的 | 搜索、播放、歌词、歌单、下载、悬浮歌词（第一版就有） |
| 下载落点 | 系统 Music 目录（Android 10+ 走 MediaStore 写入） |
| 包名 | `com.justxxp.lxam`（改名待执行） |

## 2. 接入点

上游 `crates/yaqmc-core/src/bootstrap.rs`：

```rust
let qq_music = create_intree_provider(...)?;
let providers = Arc::new(ProviderRegistry::new("qqmusic", [Arc::clone(&qq_music)])?);
```

我们的改动：把 `ProviderRegistry::new("qqmusic", [qq])` 换成
`ProviderRegistry::new("lx", [lx_provider])`，作为**唯一（默认）provider**。

新增 crate：`crates/lx-provider`（feature `lx-sources`），内部包含：

- 我们的 `lx-core`（HTTP/JSON/通用类型）
- `lx-tx / lx-kw / lx-kg / lx-wy / lx-mg`（五家实现）
- `lx-userapi`（QuickJS 自定义源引擎）
- 一个 `LxProvider`，实现上游 trait，做数据翻译

## 3. trait ↔ 我们的能力 映射

| 上游 trait / 方法 | 我们对应 | 说明 |
| --- | --- | --- |
| `CatalogProvider::catalog_search` | `searchAll`（五源聚合） | 只实现 `CatalogSearchKind::Song`，其余返回空页 |
| `CatalogProvider::catalog_song` | 从搜索结果缓存按 id 取 | id 格式：`<source>:<songmid>` |
| `CatalogProvider::catalog_home` / `discover` / `area` | 不支持 | 返回空 feed，UI 降级 |
| `CatalogProvider::catalog_album` / `artist` / `playlist` | 不支持 | 同上 |
| `PlaybackSourceResolver::resolve` | 各源 `getUrl` + 音质降级 | 返回 `PlaybackLocation::Http { url, headers }` |
| `LyricsProvider::lyrics_for_song` | 各源歌词 + 本地/在线回退 | 产出 `LyricDocument`（逐字优先） |
| `ProviderAccount`（MusicProvider 必须实现） | 全部 stub | 无账号：快照空、歌单空、收藏不可用 |
| `ProviderCapabilities` | 显式声明 | 见下表 |

## 4. 能力矩阵（决定 UI 显示）

| 能力 | 声明 | UI 后果 |
| --- | --- | --- |
| Search | ✅ | 搜索页可用 |
| PlaybackSource | ✅ | 播放可用 |
| Lyrics | ✅ | 歌词页/悬浮歌词可用 |
| Playlist（本地） | ✅ | 本地歌单（我们自己的存储） |
| Account / Login | ❌ | 账号页隐藏 |
| Comments | ❌ | 评论入口隐藏 |
| Recommendations / Discover / Area | ❌ | 首页推荐区显示空态 |
| Album / Artist 详情 | ❌ | 相关入口隐藏 |
| Share | ❌ | 分享按钮隐藏 |
| Download | ✅（我们自己的下载器） | 下载按钮可用 |

## 5. 数据字段对照（`Song` ← 我们的 `MusicInfo`）

| Song 字段 | 来源 |
| --- | --- |
| `id` | `"{source}:{songmid}"` |
| `title` | `name` |
| `artists[].name` | `singer`（按 `/`、`、`、`&` 拆分） |
| `album.title` | `meta.albumName` |
| `artwork.url` | 封面 URL（`img()` 统一换尺寸） |
| `duration_ms` | `interval`（秒）× 1000 |
| `quality` | 我们的 `quality` 映射：128k→Standard, 320k→High, flac→Lossless, flac24bit→HiRes |
| `provider` | `ProviderTrackReference { provider_id: "lx", ... }` |
| `availability` | 可用性未知时一律 `Unknown`（不谎报） |

## 6. 里程碑

1. **环境验证**：原样构建出 APK（不改代码）
2. **音源接入（只搜索+取流）**：五家源 + `PlaybackLocation::Http`，真机播一首
3. **歌词**：`LyricDocument` + 悬浮歌词跟随
4. **自定义源**：`lx-userapi` 编译进 core，脚本导入/启用
5. **下载**：MediaStore 写入 Music 目录
6. **UI 收敛**：能力矩阵降级后逐页检查空态
7. **包名/图标/签名**

## 7. 风险登记（含上游踩过的坑）

| 风险 | 应对 |
| --- | --- |
| `resolve` 返回的 URL 格式不被 rodio 支持 | rodio 已启用 flac/mp3/mp4/wav；实测各源 320k/flac 直链 |
| 自定义源脚本依赖 `lx-userapi` 的宿主 API（`lx.request` 等） | QuickJS 引擎整包搬入，宿主能力按需实现（网络/存储/加密） |
| JNI 符号名改名导致 `UnsatisfiedLinkError` | 沿用上游 `@JvmStatic private external` 形状，不写 `internal external` |
| Media3 seek 关闭数据源导致断流 | 流所有权留在 Rust 注册表，Kotlin 只租用（上游 lease 设计） |
| 负错误码被当 EOF 导致静默截断 | 负数一律抛异常（上游审计 F-02） |
| 悬浮窗锁定后触摸被系统拦截 | `FLAG_NOT_TOUCHABLE` + 窗口 alpha（Android 12+） |
| GPL-3.0 | 自用不分发；如分发需开源全部修改 |

## 8. 明确不做

- QQ 音乐 provider（保留代码但注册为 inactive，便于对照）
- 托盘/全局快捷键/本地回环 API（Android 无此概念）
- 厂商灵动岛/流体云歌词适配（需厂商授权，上游也未接）
- 插件商店与 wasm 插件加载（我们的自定义源走 QuickJS，不走插件体系）
