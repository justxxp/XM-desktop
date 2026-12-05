# 参考项目踩坑与经验（C 方案：混合接入）

> 阅读对象：`xcqm12/lx-music-rust`（Rust 五家源 + RN）与 `bmizhou/lx-music-tv`（Kotlin QuickJS）。
> 目的：动手前把两个轮子的坑、边界、坑的成因记清楚，避免重复踩。

## 一、`xcqm12/lx-music-rust`

### 1. 许可与合规
- Apache-2.0 + 附加条款：**仅限技术研究、非商业、24 小时内清除版权数据**。
- 与我们 GPL-3.0 仓库混用时，附加条款与 GPL 的自由度冲突 → **只能自用参考，不能原样并入分发**。
- README 1.2 明确写着：**它本身不产生音频 URL，取流全部来自"自定义源"**。这条最关键：连 Rust 重写版也没走"内置直链"。

### 2. 五家取流的实际成色（逐条读代码后的判断）
| 源 | 实现 | 判断 |
| --- | --- | --- |
| 酷我 | `www.kuwo.cn/api/v1/www/music/playUrl` + `csfr` 用 `random_string(10)` 伪造 | **大概率失效**：酷我要求真 csrf cookie 与 security 参数 |
| 酷狗 | `wwwapi.kugou.com/yy/index.php?r=play/getdata` + hash + 随机 mid/dfid/appid | 结构可行，但缺 cookie/dfid 时会拿不到 `play_url` |
| QQ | `u.y.qq.com/cgi-bin/musicu.fcg` vkey，uin=0 | **purl 只是路径**，必须拼 `https://ws.stream.qqmusic.qq.com/`，且需要 media_mid |
| 网易 | weapi `song/enhance/player/url` 匿名 | **匿名多半返回 null**，需要 token/cookie |
| 咪咕 | `listenSongData.do` + 兜底伪造 `freetyst.nf.migu.cn/{id}.mp3` | **兜底是假 URL**，必然 404 |

**结论：URL 层不能抄。** 抄了要修 3/5，且接口随时变；这正是我们桌面版把取流交给自定义源的原因。

### 3. 值得借鉴的部分
- **KRC 解码**：base64 → 跳过 4 字节头 → 16 字节密钥循环 XOR → zlib inflate。
- **KRC 解析**：`[language:...]` 里的 base64 JSON 取出翻译/罗马音；`[毫秒,时长]` → `[mm:ss.mmm]` 毫秒补 3 位（上游 1.9.1 修过）。
- 我们桌面版的 kg 歌词没做逐字 KRC，这段可以直接借。

### 4. 绝对不能带进我们包的东西
- **防重打包自毁**（校验失败清数据退出 + 服务器白名单）→ 自用包会误伤。
- **错误自动上报**（含 SSH 中转私钥、GitHub token）。
- 它们的混淆凭证文件、签名指纹白名单。

### 5. 它自己暴露的问题（issue 自动上报）
- `response too large: 208440` —— JS 源请求体过大要有上限与明确报错。
- `UNHANDLED REJECTION ReferenceError` —— 脚本异常必须捕获，不能冒泡到 RN。
- API23 低版本原生崩溃 —— minSdk 26 以下不保证。

## 二、`bmizhou/lx-music-tv`（QuickJS on Android）

### 1. 依赖与可行性（已验证）
- 依赖：`wang.harlon.quickjs:wrapper-android:3.2.3`（Maven Central 有，latest=3.2.3）。
- 包名 `com.whl.quickjs.wrapper`，`QuickJSLoader.init()` 加载自带 so。
- **不需要我们编 NDK、不需要 libclang** → 直接绕开 rquickjs 的 Android 绑定问题。

### 2. 线程模型（最硬的一条）
- `QuickJSContext` **必须单线程访问**，跨线程直接抛异常。
- 做法：专用单线程 executor（daemon），跨线程只通过 `ConcurrentHashMap` 交换数据。
- 引擎线程内的 native 回调**必须立即返回**，任何阻塞（HTTP）都要甩到 IO 线程。

### 3. 看门狗与自愈
- 单任务 15s 超时 → 判定脚本死循环/阻塞 → **重建引擎**（旧 context 无法安全销毁，直接丢弃，泄漏一次可接受）。
- 看门狗时长必须 ≥ 派发超时，否则会误杀慢请求。

### 4. 每次执行脚本都要重建 context
- 同一 scope 重复顶层 `const/let` 会 `redeclaration` 报错 → 每次 `destroyContext()` + `createContext()`，再注入 preload。

### 5. 注入-驱动闭环
- `__lx_dispatch__` 返回 `holder{done,value,error}`，外部轮询；
- 轮询里：注入已完成 HTTP / 到期定时器 → `evaluate("0")` 驱动 Promise job → 检查 holder。
- **在途请求计数**：请求发出 +1、响应注入 -1；否则"请求刚发出、Java 还没登记"时 drain 会误判空闲提前退出 —— 异步注册型音源（如六音）会永远等不到响应。

### 6. 超时分级的经验值
| 环节 | 值 | 原因 |
| --- | --- | --- |
| 事件派发 | 15s | 聚合源内部逐个子源尝试，断网子源秒级失败 |
| JS 源 HTTP 连接 | 15s | 取播放链接慢，不能套平台接口 5s |
| JS 源 HTTP 读取 | 30s | 同上 |
| 初始化 drain | 3s | 顶层版本检查是异步 send(inited) |

### 7. 脚本兼容性的三个坑
1. **脚本抛错但已注册 handler / 已发 inited → 视为初始化成功**（混淆源自校验会抛，照洛雪规则容忍）。
2. 必须填 `currentScriptInfo`（name/version/rawScript）：部分源校验版本，缺失直接报初始化失败。
3. 内存沙箱 128MB，防止脚本失控。

### 8. 请求 payload 的字段陷阱
- `musicId` 可能是 **`songMid_mediaMid`（QQ）** 或 **`hash_albumId`（酷狗）** 的拼接串，JS 源只要纯 id → **必须 `substringBefore("_")`**。
- musicUrl 事件：`{source, action:'musicUrl', info:{type: quality, musicInfo:{songmid, hash, name, singer, albumName}}}`。
- **歌词事件必须带 source/name/singer**（他们踩过：硬编码 source=kw，导致 JS 源歌词全失败）。
- handler 必须返回 Promise，resolve 字符串即 URL；`""/"undefined"/"null"` 一律判失败。

### 9. 其他实际坑
- `HttpURLConnection.headerFields` 状态行挂在 null 键下，`JSONObject.put(null, …)` 抛 `Names must be non-null` → 跳过 null 键。
- 注入 HTTP 响应用"可取消的挂起版 onEngineThread"，否则 `future.get` 阻塞让协程取消失效。

## 三、对 C 方案的落地结论

1. **内置五家只做搜索/歌词/封面**（我们自己的 crate 成熟），**URL 全部走自定义源**。
2. **自定义源用 Kotlin QuickJS**（`wang.harlon.quickjs:wrapper-android:3.2.3`）+ 自写 preload 垫片，不碰 Rust bindgen。
3. Rust `resolve()` 通过桥调用 Kotlin 引擎拿 URL，返回 `PlaybackLocation::Http`。
4. 需要实现/移植：`lx.request / lx.send / lx.on / lx.utils（aes/md5/randomBytes/base64/zlib）`、`setTimeout`。
5. 不引入：xcqm12 的自毁与上报、咪咕伪 URL、酷我随机 csrf。

## 四、动工前还需要实测的三件事
1. `wrapper-android:3.2.3` 在 arm64 + Android 13(API 33)/平板上的加载与稳定性。
2. 我们的自定义源脚本（洛雪生态）在 Kotlin 垫片下的兼容率（重点：`lx.utils.crypto` 的 AES/RSA 覆盖度）。
3. 引擎 → Rust 桥的调用开销与超时联动（15s 派发 vs 我们的 resolve 超时）。
